import * as nodePath from "node:path";
import * as fs from "node:fs";
import { randomUUID } from "node:crypto";
import { app } from "electron";

import appData from "../appData";
import { type Commands, type WorkshopOptimizerHousekeepResult, type OptimizerModRecord } from "../backend/bindings";
import { BackendCommandError } from "../backend/client";
import { getMainBackend, createMainCommands, subscribeBackendEvents } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import type {
  WorkshopStagingOptimizer,
  WorkshopStagingOptimizerContext,
  WorkshopStagingOptimizerMod,
  WorkshopStagingOptimizerPlan,
  WorkshopStagingOptimizerResult,
} from "../utility/workshopModStaging";
import { vanillaCacheGeneration } from "../vanillaCacheNative";
import { getVanillaPackFilesCachePath } from "../vanillaPackFilesCache";
import { toUtf16Units as units } from "../utility/launchIoNative";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { WORKSHOP_OPTIMIZED_MODS_FOLDER } from "../utility/workshopModStaging";
import { normalizeWorkshopOptimizerOptions, type WorkshopOptimizerOptions } from "./options";

const fromUnits = (value: number[] | null | undefined): string | undefined =>
  value ? String.fromCharCode(...value) : undefined;
const comparable = (value: string) => value.replace(/\//g, "\\").toLowerCase();
const abortError = () => Object.assign(new Error("Workshop mod optimization canceled"), { name: "AbortError" });
const isAbort = (error: unknown) => error instanceof Error && error.name === "AbortError";
const isHandleGone = (error: unknown) => error instanceof BackendCommandError && error.code === "HANDLE_GONE";

const isNativeAvailable = () => {
  try {
    return !!getNativeBinding();
  } catch {
    return false;
  }
};

const request = async <T>(
  run: (commands: Commands, requestId: string) => Promise<T>,
  signal?: AbortSignal,
  preferredRequestId?: string,
  cancelRequest?: (requestId: string) => void,
  commands?: Commands,
): Promise<T> => {
  if (signal?.aborted) throw abortError();
  const requestId = preferredRequestId ?? `workshop-optimizer-${randomUUID()}`;
  const backend = cancelRequest || commands ? undefined : getMainBackend();
  const cancel = () => {
    try { if (cancelRequest) cancelRequest(requestId); else backend?.cancel(requestId); } catch { /* the command may already be complete */ }
  };
  signal?.addEventListener("abort", cancel, { once: true });
  try {
    return await run(commands ?? createMainCommands(), requestId);
  } catch (error) {
    if (signal?.aborted || (error instanceof BackendCommandError && error.code === "CANCELLED")) throw abortError();
    throw error;
  } finally {
    signal?.removeEventListener("abort", cancel);
  }
};

export interface OptimizerCacheApi {
  readonly root: string;
  getInfo(): Promise<{ size: number; entryCount: number; hasContents: boolean }>;
  clear(): Promise<void>;
  housekeep(): Promise<WorkshopOptimizerHousekeepResult>;
  unpinAll(): Promise<void>;
  evict(): Promise<void>;
  reportPathFor(name: string): string;
}

export class NativeOptimizerCache implements OptimizerCacheApi {
  readonly root: string;
  private readonly cacheRootUnits: number[] | null;

  constructor(gameFolder: string, cacheRoot?: string, private readonly commands: Commands = createMainCommands()) {
    this.root = cacheRoot ?? nodePath.join(gameFolder, WORKSHOP_OPTIMIZED_MODS_FOLDER);
    this.cacheRootUnits = cacheRoot ? units(cacheRoot) : null;
  }

  private args(gameFolder: string) {
    return { gameFolderUnits: units(gameFolder), cacheRootUnits: this.cacheRootUnits };
  }

  async getInfo() {
    const info = await this.commands.workshopOptimizerCacheInfo(this.args(nodePath.dirname(this.root)));
    return { size: info.size ?? 0, entryCount: info.entryCount ?? 0, hasContents: info.hasContents };
  }
  async clear() {
    if (!(await this.commands.workshopOptimizerCacheClear(this.args(nodePath.dirname(this.root)))))
      throw new Error("The optimizer cache could not be cleared.");
  }
  housekeep() { return this.commands.workshopOptimizerCacheHousekeep(this.args(nodePath.dirname(this.root))); }
  async unpinAll() { if (isNativeAvailable()) await this.commands.workshopOptimizerCacheUnpinAll(this.args(nodePath.dirname(this.root))); }
  async evict() { if (isNativeAvailable()) await this.commands.workshopOptimizerCacheEvict(this.args(nodePath.dirname(this.root))); }
  reportPathFor(name: string) { return nodePath.join(this.root, "reports", `${nodePath.basename(name)}.report.txt`); }
}

export interface WorkshopOptimizerEnabledMod {
  name: string;
  path: string;
  workshopId?: string;
  reqModIdToName?: [string, string][];
  dependencyPacks?: string[];
}

export interface CreateNativeOptimizerOptions {
  cache: OptimizerCacheApi;
  loadOrder: readonly WorkshopOptimizerEnabledMod[];
  dataFolder: string;
  hostExecutablePath: string;
  vanillaPackNames: string[];
  schemaPath?: string;
  lowPriority?: boolean;
  optimizerOptions?: WorkshopOptimizerOptions;
  compressRigidModels?: boolean;
  log?: (message: string) => void;
  /** Test seam; production builds this snapshot from Electron and the configured game. */
  openArgs?: Omit<import("../backend/bindings").WorkshopOptimizerOpenArgs, "handleId">;
  subscribeProgress?: (listener: (name: string, payload: string) => void) => () => void;
}

export class NativeWorkshopOptimizer implements WorkshopStagingOptimizer {
  readonly warnings: string[] = [];
  private readonly handleId = randomUUID();
  private opened = false;
  private closed = false;
  private readonly records = new Map<string, OptimizerModRecord>();
  private readonly planIds = new WeakMap<
    WorkshopStagingOptimizerPlan,
    string
  >();
  private readonly commands: Commands;
  private readonly nativeAvailable: boolean;
  private readonly cancelRequest?: (requestId: string) => void;

  get backendHandleId() { return this.opened ? this.handleId : undefined; }

  /** Opens the session so the Rust staging command can own prepare/plan/restore/produce for this launch. */
  async openForStaging() {
    return this.open();
  }

  constructor(
    private readonly options: CreateNativeOptimizerOptions,
    commands?: Commands,
    nativeAvailable = isNativeAvailable(),
    cancelRequest?: (requestId: string) => void,
  ) {
    this.commands = commands ?? createMainCommands();
    this.nativeAvailable = nativeAvailable;
    this.cancelRequest = cancelRequest ?? (commands ? () => undefined : (requestId) => {
      try { getMainBackend().cancel(requestId); } catch { /* the backend may already be gone */ }
    });
  }

  getRecord(path: string) { return this.records.get(comparable(path)); }

  private record(value: OptimizerModRecord | null | undefined) {
    if (!value?.path) return;
    this.records.set(comparable(value.path), {
      path: value.path,
      keyKind: value.keyKind,
      probeSeconds: value.probeSeconds ?? undefined,
      probeBatchSize: value.probeBatchSize ?? undefined,
      joinedBackground: value.joinedBackground ?? undefined,
      relevantConsumers: value.relevantConsumers ?? [],
      probeError: value.probeError ?? undefined,
      skipReason: value.skipReason,
      failureMarker: value.failureMarker
        ? {
            message: value.failureMarker.message,
            createdAt: value.failureMarker.createdAt ?? 0,
          }
        : undefined,
      seconds: value.seconds ?? undefined,
      exitCode: value.exitCode,
      hostLogPath: value.hostLogPath ?? undefined,
    });
  }

  private addWarnings(values: readonly string[] | null | undefined) {
    for (const warning of values ?? []) if (!this.warnings.includes(warning)) this.warnings.push(warning);
  }

  private unavailable(path?: string) {
    this.addWarnings([
      "The optimizer session is no longer available; plain copies are used.",
    ]);
    if (path)
      this.records.set(comparable(path), {
        path,
        relevantConsumers: [],
        skipReason: "host-unavailable",
      });
  }

  private async open() {
    if (this.opened) return true;
    if (this.closed || !this.nativeAvailable) return false;
    const gameFolder = nodePath.dirname(this.options.cache.root);
    const openArgs = this.options.openArgs ? { ...this.options.openArgs, handleId: this.handleId } : {
      handleId: this.handleId,
      gameFolderUnits: units(gameFolder),
      cacheRootUnits: null,
      dataFolderUnits: units(this.options.dataFolder),
      hostExeUnits: units(this.options.hostExecutablePath),
      schemaPathUnits: this.options.schemaPath ? units(this.options.schemaPath) : null,
      userDataUnits: units(app.getPath("userData")),
      game: appData.currentGame,
      vanillaPackNames: this.options.vanillaPackNames,
      wvfcGeneration: vanillaCacheGeneration.capture(),
      options: normalizeWorkshopOptimizerOptions(this.options.optimizerOptions),
      compressRigidModels: this.options.compressRigidModels ?? appData.isRigidModelV2CompressionEnabled,
      lowPriority: this.options.lowPriority ?? false,
      parentPid: process.pid,
      loadOrder: this.options.loadOrder.map((mod) => ({
        name: mod.name,
        pathUnits: units(mod.path),
        workshopId: mod.workshopId ?? null,
        reqModIdToName: mod.reqModIdToName ?? null,
        dependencyPacks: mod.dependencyPacks ?? null,
      })),
    };
    const opened = await this.commands.workshopOptimizerOpen(openArgs);
    this.opened = opened.ok;
    if (!opened.ok) this.addWarnings(["The mod optimizer (WH3AssetHost.exe) was not found; plain copies are used."]);
    return this.opened;
  }

  private subscribeProgress(requestId: string, onProgress: WorkshopStagingOptimizerContext["onProgress"]) {
    return (this.options.subscribeProgress ?? subscribeBackendEvents)((name, payload) => {
      if (name !== "workshop_optimizer_progress") return;
      try {
        const event = JSON.parse(payload) as { requestId: string; stage: string; item?: string | null; fraction?: number | null; fromCache?: boolean | null };
        if (event.requestId === requestId) onProgress({ stage: event.stage, item: event.item ?? undefined, fraction: event.fraction ?? undefined, fromCache: event.fromCache ?? undefined });
      } catch { /* ignore malformed backend event */ }
    });
  }

  async prepare(mods: WorkshopStagingOptimizerMod[], signal?: AbortSignal) {
    if (!(await this.open())) return;
    try {
      const snapshot = await request((commands, requestId) => commands.workshopOptimizerPrepare({
        handleId: this.handleId,
        mods: mods.map((mod) => ({ name: mod.name, pathUnits: units(mod.path), size: mod.sourceFingerprint.size, mtimeMs: mod.sourceFingerprint.mtimeMs })),
      }, requestId), signal, undefined, this.cancelRequest, this.commands);
      snapshot.records.forEach((value) => this.record(value));
      this.addWarnings(snapshot.warnings);
      snapshot.logLines.forEach((line) => this.options.log?.(line));
    } catch (error) {
      if (!isHandleGone(error)) throw error;
      mods.forEach((mod) => this.unavailable(mod.path));
    }
  }

  async plan(mod: WorkshopStagingOptimizerMod, signal?: AbortSignal): Promise<WorkshopStagingOptimizerPlan | undefined> {
    if (!(await this.open())) return undefined;
    let result: Awaited<ReturnType<Commands["workshopOptimizerPlan"]>>;
    try {
      result = await request((commands, requestId) => commands.workshopOptimizerPlan({
        handleId: this.handleId,
        mod: { name: mod.name, pathUnits: units(mod.path), size: mod.sourceFingerprint.size, mtimeMs: mod.sourceFingerprint.mtimeMs },
      }, requestId), signal, undefined, this.cancelRequest, this.commands);
    } catch (error) {
      if (!isHandleGone(error)) throw error;
      this.unavailable(mod.path);
      return undefined;
    }
    this.record(result.record);
    this.addWarnings(result.warnings);
    result.logLines.forEach((line) => this.options.log?.(line));
    if (!result.plan) return undefined;
    const plan: WorkshopStagingOptimizerPlan = { key: result.plan.key, cached: result.plan.cached };
    this.planIds.set(plan, result.plan.planId);
    return plan;
  }

  async produce(mod: WorkshopStagingOptimizerMod, plan: WorkshopStagingOptimizerPlan, context: WorkshopStagingOptimizerContext): Promise<WorkshopStagingOptimizerResult> {
    if (!(await this.open())) return { status: "failed", message: "The mod optimizer is unavailable; plain copies are used.", warnings: this.warnings.slice() };
    const planId = this.planIds.get(plan);
    if (!planId) return { status: "failed", message: "The optimizer plan was not prepared.", warnings: [] };
    const args = { handleId: this.handleId, mod: { name: mod.name, pathUnits: units(mod.path), size: mod.sourceFingerprint.size, mtimeMs: mod.sourceFingerprint.mtimeMs }, planId };
    const restore = async () => request((commands, requestId) => commands.workshopOptimizerRestore(args, requestId), context.signal, undefined, this.cancelRequest, this.commands);
    let restored;
    try { restored = await restore(); }
    catch (error) {
      if (!isHandleGone(error)) throw error;
      this.unavailable(mod.path);
      return { status: "skipped" };
    }
    this.record(restored.record); this.addWarnings(restored.warnings); restored.logLines.forEach((line) => this.options.log?.(line));
    if (restored.result) {
      if (restored.result.status === "ready") context.onProgress({ stage: "Restoring", fraction: 1, fromCache: true });
      return this.mapResult(restored.result, mod.name);
    }
    const mergedSignal = mergeSignals(context.signal, context.skipSignal);
    try {
      return await this.produceNative(args, context, mergedSignal.signal);
    } finally { mergedSignal.dispose(); }
  }

  private async produceNative(
    args: { handleId: string; mod: { name: string; pathUnits: number[]; size: number; mtimeMs: number }; planId: string },
    context: WorkshopStagingOptimizerContext,
    signal: AbortSignal,
  ): Promise<WorkshopStagingOptimizerResult> {
    const requestId = `workshop-optimizer-${randomUUID()}`;
    const unsubscribe = this.subscribeProgress(requestId, context.onProgress);
    try {
      const envelope = await request((commands, id) => {
        // Keep event correlation with the request id used by the backend command.
        if (id !== requestId) throw new Error("Optimizer request id mismatch.");
        return commands.workshopOptimizerProduce({
          ...args,
          afterJoin: false,
          background: this.options.lowPriority === true,
        }, id);
      }, signal, requestId, this.cancelRequest, this.commands);
      this.record(envelope.record); this.addWarnings(envelope.warnings); envelope.logLines.forEach((line) => this.options.log?.(line));
      if (context.signal?.aborted) throw abortError();
      if (context.skipSignal?.aborted) return { status: "skipped" };
      return this.mapResult(envelope.result, args.mod.name);
    } catch (error) {
      if (context.signal?.aborted) throw abortError();
      if (context.skipSignal?.aborted) return { status: "skipped" };
      if (isHandleGone(error)) {
        this.unavailable(fromUnits(args.mod.pathUnits));
        return { status: "skipped" };
      }
      throw error;
    } finally { unsubscribe(); }
  }

  private mapResult(result: import("../backend/bindings").WorkshopOptimizerProduceResult, sourceName: string): WorkshopStagingOptimizerResult {
    if (result.status !== "ready") return result;
    const packPath = fromUnits(result.packPathUnits);
    if (!packPath) return { status: "failed", message: "The optimizer returned an invalid output path.", warnings: result.warnings };
    return {
      status: "ready", packPath, fromCache: result.fromCache,
      reportPath: fromUnits(result.reportPathUnits) ?? this.options.cache.reportPathFor(sourceName),
      warnings: result.warnings,
      ...(result.summary ? { summary: {
        sourceBytes: result.summary.sourceBytes ?? 0, outputBytes: result.summary.outputBytes ?? 0,
        textureBytesSaved: result.summary.textureBytesSaved ?? 0, drawCallsEliminated: result.summary.drawCallsEliminated ?? 0,
        mergedModelsGenerated: result.summary.mergedModelsGenerated ?? 0,
      } } : {}),
    };
  }

  async close() {
    if (!this.opened || this.closed) return;
    this.closed = true;
    try {
      const result = await this.commands.workshopOptimizerClose({ handleId: this.handleId });
      result.records.forEach((value) => this.record(value)); this.addWarnings(result.warnings);
    } catch (error) {
      if (!isHandleGone(error)) throw error;
    }
  }
}

const mergeSignals = (...signals: (AbortSignal | undefined)[]) => {
  const controller = new AbortController();
  const listeners: [AbortSignal, () => void][] = [];
  for (const signal of signals) {
    if (!signal) continue;
    if (signal.aborted) controller.abort();
    else {
      const listener = () => controller.abort();
      signal.addEventListener("abort", listener, { once: true });
      listeners.push([signal, listener]);
    }
  }
  return { signal: controller.signal, dispose: () => listeners.forEach(([signal, listener]) => signal.removeEventListener("abort", listener)) };
};

export const runNativeVisualAssetCheck = async (
  mod: { name: string; path: string },
  options: {
    dataFolder: string; hostExecutablePath?: string; dependencyPackPaths?: string[]; signal?: AbortSignal;
    reportsDirectory: string; tempDirectory: string; hostCacheDirectory: string;
    onProgress?: (progress: { stage: string; item?: string; fraction: number }) => void;
    commands?: Commands; nativeAvailable?: boolean;
    vanillaFileIndexPath?: string;
    userDataPath?: string; game?: string; vanillaPackNames?: string[]; wvfcGeneration?: number | null;
    subscribeProgress?: (listener: (name: string, payload: string) => void) => () => void;
  },
) => {
  let hostExe: string;
  try { hostExe = options.hostExecutablePath ?? resolveWh3AssetHostExecutablePath(); }
  catch { hostExe = ""; }
  if (!(options.nativeAvailable ?? isNativeAvailable())) return {
    status: "failed" as const,
    code: "HOST_MISSING" as const,
    message: `The native backend is unavailable (${getNativeUnavailableReason() ?? "unknown reason"}); the visual asset check needs it.`,
  };
  if (!hostExe) return { status: "failed" as const, code: "HOST_MISSING" as const, message: "WH3AssetHost.exe is not available." };
  const vanillaFileIndexPath = options.vanillaFileIndexPath ?? getVanillaPackFilesCachePath();
  if (!vanillaFileIndexPath) return { status: "failed" as const, code: "INDEX_FAILED" as const, message: "The vanilla pack index could not be prepared." };
  const requestId = `workshop-visual-check-${randomUUID()}`;
  const schema = nodePath.join(__dirname, "../schema/schema_wh3.json.zst");
  const unsubscribe = (options.subscribeProgress ?? subscribeBackendEvents)((name, payload) => {
    if (name !== "workshop_visual_check_progress") return;
    try {
      const event = JSON.parse(payload) as { requestId: string; stage: string; item?: string | null; fraction?: number | null };
      if (event.requestId === requestId) options.onProgress?.({ stage: event.stage, item: event.item ?? undefined, fraction: event.fraction ?? 0 });
    } catch { /* ignore malformed backend event */ }
  });
  try { return await request((commands, id) => commands.workshopVisualCheckRun({
    hostExeUnits: units(hostExe), dataFolderUnits: units(options.dataFolder), schemaPathUnits: fs.existsSync(schema) ? units(schema) : null,
    userDataUnits: units(options.userDataPath ?? app.getPath("userData")), vanillaFileIndexPathUnits: units(vanillaFileIndexPath),
    reportsDirUnits: units(options.reportsDirectory), tempDirUnits: units(options.tempDirectory), hostCacheDirUnits: units(options.hostCacheDirectory),
    game: options.game ?? appData.currentGame, vanillaPackNames: options.vanillaPackNames ?? [...appData.allVanillaPackNames],
    wvfcGeneration: options.wvfcGeneration ?? vanillaCacheGeneration.capture(),
    modName: mod.name, modPathUnits: units(mod.path), dependencyPackPathsUnits: (options.dependencyPackPaths ?? []).map(units), parentPid: process.pid,
  }, id), options.signal, requestId, undefined, options.commands); }
  catch (error) {
    if (isAbort(error)) return { status: "canceled" as const };
    return { status: "failed" as const, code: "HOST_FAILED" as const, message: error instanceof Error ? error.message : String(error) };
  }
  finally { unsubscribe(); }
};

/** Starts the Rust-owned visual-check state machine; completion and progress arrive on backend events. */
export const startNativeVisualAssetCheck = async (
  mod: { name: string; path: string },
  options: {
    dataFolder: string; hostExecutablePath?: string; dependencyPackPaths?: string[];
    reportsDirectory: string; tempDirectory: string; hostCacheDirectory: string;
    commands?: Commands; nativeAvailable?: boolean; vanillaFileIndexPath?: string; userDataPath?: string;
    game?: string; vanillaPackNames?: string[]; wvfcGeneration?: number | null;
  },
) => {
  let hostExe: string;
  try { hostExe = options.hostExecutablePath ?? resolveWh3AssetHostExecutablePath(); }
  catch { hostExe = ""; }
  if (!(options.nativeAvailable ?? isNativeAvailable())) return { success: false, code: "HOST_MISSING" };
  if (!hostExe) return { success: false, code: "HOST_MISSING" };
  const vanillaFileIndexPath = options.vanillaFileIndexPath ?? getVanillaPackFilesCachePath();
  if (!vanillaFileIndexPath) return { success: false, code: "INDEX_FAILED" };
  const schema = nodePath.join(__dirname, "../schema/schema_wh3.json.zst");
  return request((commands, id) => commands.workshopVisualCheckStart({
    hostExeUnits: units(hostExe), dataFolderUnits: units(options.dataFolder), schemaPathUnits: fs.existsSync(schema) ? units(schema) : null,
    userDataUnits: units(options.userDataPath ?? app.getPath("userData")), vanillaFileIndexPathUnits: units(vanillaFileIndexPath),
    reportsDirUnits: units(options.reportsDirectory), tempDirUnits: units(options.tempDirectory), hostCacheDirUnits: units(options.hostCacheDirectory),
    game: options.game ?? appData.currentGame, vanillaPackNames: options.vanillaPackNames ?? [...appData.allVanillaPackNames],
    wvfcGeneration: options.wvfcGeneration ?? vanillaCacheGeneration.capture(),
    modName: mod.name, modPathUnits: units(mod.path), dependencyPackPathsUnits: (options.dependencyPackPaths ?? []).map(units), parentPid: process.pid,
  }, id), undefined, `workshop-visual-check-${randomUUID()}`, undefined, options.commands);
};
