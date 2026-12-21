import * as nodePath from "node:path";
import * as fs from "node:fs";
import { randomUUID } from "node:crypto";
import { app } from "electron";

import appData from "../appData";
import { type Commands, type WorkshopOptimizerHousekeepResult } from "../backend/bindings";
import { BackendCommandError } from "../backend/client";
import { getMainBackend, createMainCommands, subscribeBackendEvents } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import { vanillaCacheGeneration } from "../vanillaCacheNative";
import { getVanillaPackFilesCachePath } from "../vanillaPackFilesCache";
import { toUtf16Units as units } from "../utility/launchIoNative";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { WORKSHOP_OPTIMIZED_MODS_FOLDER } from "../utility/workshopModStaging";

const comparable = (value: string) => value.replace(/\//g, "\\").toLowerCase();
const abortError = () => Object.assign(new Error("Workshop mod optimization canceled"), { name: "AbortError" });
const isAbort = (error: unknown) => error instanceof Error && error.name === "AbortError";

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
