import * as nodePath from "node:path";
import { randomUUID } from "node:crypto";

import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../backend/main";
import type { StageArgs, StageError, StageReply, StageResult, StagingProgress } from "../backend/bindings";
import { BackendCommandError } from "../backend/client";
import { requireNativeBinding } from "../native/loader";
import {
  cleanupWorkshopStagingRoot,
  getWorkshopStagingFolderInfo as getNativeWorkshopStagingFolderInfo,
} from "./workshopStagingNative";

export const WORKSHOP_MOD_STAGING_FOLDER = "whmm_copied_mods";
export const WORKSHOP_OPTIMIZED_MODS_FOLDER = "whmm_optimized_mods";
export const WORKSHOP_STAGING_PROGRESS_EVENT = "workshop_staging_progress";

export type WorkshopModStagingMode = "disabled" | "copy" | "symlink";
export type WorkshopStagingAction = "copy" | "symlink" | "unchanged";
export type WorkshopStagingProgressPhase =
  | "planning"
  | "pruning"
  | "copying"
  | "optimizing"
  | "compressing"
  | "checkpointing"
  | "completed"
  | "canceled";
export type WorkshopStagingCompressionStatus = "compressed" | "noEligibleFiles" | "failed";

export const effectiveWorkshopModStagingMode = (
  configuredMode: unknown,
  nativeAvailable: boolean,
): WorkshopModStagingMode =>
  nativeAvailable && (configuredMode === "copy" || configuredMode === "symlink") ? configuredMode : "disabled";

export interface WorkshopStagingMod {
  name: string;
  path: string;
  isEnabled: boolean;
}

export interface WorkshopStagingProgress {
  phase: WorkshopStagingProgressPhase;
  current: number;
  total: number;
  modName?: string;
  fileIndex?: number;
  fileCount?: number;
  bytesCopied?: number;
  totalBytes?: number;
  message?: string;
  fraction?: number;
  modsDone?: number;
  modsTotal?: number;
  fromCache?: boolean;
}

export interface WorkshopStagingFingerprint {
  size: number;
  mtimeMs: number;
}

export interface WorkshopStagingCompressionResult {
  name: string;
  status: WorkshopStagingCompressionStatus;
  success: boolean;
  compressedFileCount: number;
  originalSize?: number;
  compressedSize?: number;
  warnings: string[];
}

export interface WorkshopStagingOptimizerMod {
  name: string;
  path: string;
  sourceFingerprint: WorkshopStagingFingerprint;
}

export interface WorkshopStagingOptimizerPlan {
  key: string;
  cached?: boolean;
}

export interface WorkshopStagingOptimizerProgress {
  stage: string;
  item?: string;
  fraction?: number;
  fromCache?: boolean;
}

export interface WorkshopStagingOptimizerContext {
  signal?: AbortSignal;
  skipSignal?: AbortSignal;
  onProgress(progress: WorkshopStagingOptimizerProgress): void;
}

export interface WorkshopStagingOptimizerSummary {
  sourceBytes: number;
  outputBytes: number;
  textureBytesSaved: number;
  drawCallsEliminated: number;
  mergedModelsGenerated: number;
}

export type WorkshopStagingOptimizerResult =
  | {
      status: "ready";
      packPath: string;
      fromCache: boolean;
      reportPath?: string;
      warnings: string[];
      summary?: WorkshopStagingOptimizerSummary;
    }
  | { status: "skipped" }
  | { status: "failed"; message: string; warnings: string[] };

export interface WorkshopStagingOptimizerOutcome {
  name: string;
  status: "optimized" | "restored" | "skipped" | "failed";
  message?: string;
  reportPath?: string;
  placement?: "hard link" | "copy";
  placementReason?: string;
  summary?: WorkshopStagingOptimizerSummary;
}

export interface WorkshopStagingOptimizer {
  prepare?(mods: WorkshopStagingOptimizerMod[], signal?: AbortSignal): Promise<void>;
  plan(mod: WorkshopStagingOptimizerMod, signal?: AbortSignal): Promise<WorkshopStagingOptimizerPlan | undefined>;
  produce(
    mod: WorkshopStagingOptimizerMod,
    plan: WorkshopStagingOptimizerPlan,
    context: WorkshopStagingOptimizerContext,
  ): Promise<WorkshopStagingOptimizerResult>;
}

export interface WorkshopStagingPlanEntry {
  name: string;
  sourcePath: string;
  destinationPath: string;
  sourceSize: number;
  sourceMtimeMs: number;
  sourceFingerprint: WorkshopStagingFingerprint;
  action: WorkshopStagingAction;
  optimizerPlan?: WorkshopStagingOptimizerPlan;
}

export interface WorkshopStagingPlan {
  destinationPath: string;
  manifestPath: string;
  entries: WorkshopStagingPlanEntry[];
  stagedModNames: string[];
  requiredBytes: number;
  availableBytes: number;
  reclaimableBytes: number;
  staleOutputPaths: string[];
  recreateDestination: boolean;
  mode: Exclude<WorkshopModStagingMode, "disabled">;
  compressMods: boolean;
  includeRigidModelV2: boolean;
  compressionWarnings: string[];
  optimizerProfile?: string;
}

export interface WorkshopStagingFolderInfo {
  size: number;
  hasContents: boolean;
}

export interface WorkshopStagingResult extends WorkshopStagingPlan {
  changedEntries: WorkshopStagingPlanEntry[];
  compressionResults: WorkshopStagingCompressionResult[];
  optimizerResults: WorkshopStagingOptimizerOutcome[];
}

export type WorkshopModStagingErrorCode =
  | "INSUFFICIENT_SPACE"
  | "SYMLINK_UNAVAILABLE"
  | "INVALID_DESTINATION"
  | "STAGING_FAILED"
  | "CLEANUP_FAILED"
  | "CANCELED";

export class WorkshopModStagingError extends Error {
  readonly code: WorkshopModStagingErrorCode;
  readonly requiredBytes?: number;
  readonly availableBytes?: number;
  readonly destinationPath?: string;

  constructor(
    code: WorkshopModStagingErrorCode,
    message: string,
    details: { requiredBytes?: number; availableBytes?: number; destinationPath?: string } = {},
  ) {
    super(message);
    this.name = "WorkshopModStagingError";
    this.code = code;
    this.requiredBytes = details.requiredBytes;
    this.availableBytes = details.availableBytes;
    this.destinationPath = details.destinationPath;
  }
}

export interface StageWorkshopModsOptions {
  gameFolder: string;
  dataFolder: string;
  mode: Exclude<WorkshopModStagingMode, "disabled">;
  workshopMods: WorkshopStagingMod[];
  realDataPackNames?: Iterable<string>;
  canCreateSymbolicLinks?: boolean;
  recreateDestination?: boolean;
  compressMods?: boolean;
  includeRigidModelV2?: boolean;
  optimizerHandle?: string;
  csvPath?: string;
  skipOptimization?: boolean;
  skipOptimizationSignal?: AbortSignal;
  signal?: AbortSignal;
  onProgress?: (progress: WorkshopStagingProgress) => void;
}

export interface WorkshopStagingWorkingDirectoryMod {
  name: string;
  modDirectory: string;
  isInModding?: boolean;
  isWorkshop: boolean;
}

export interface BuildWorkshopStagingWorkingDirectoryLinesOptions {
  dataFolder: string;
  destinationPath: string;
  stagedModNames: Iterable<string>;
  mods: WorkshopStagingWorkingDirectoryMod[];
  realDataPackNames?: Iterable<string>;
  pathPrefix?: string;
  stagedDirectories?: Iterable<string>;
}

const comparableName = (name: string) => name.toLowerCase();

/** Pure script formatting helper: it uses only the supplied launch snapshot. */
export const buildWorkshopStagingWorkingDirectoryLines = ({
  dataFolder,
  destinationPath,
  stagedModNames,
  mods,
  realDataPackNames = [],
  pathPrefix = "",
  stagedDirectories = [],
}: BuildWorkshopStagingWorkingDirectoryLinesOptions) => {
  const stagedFolders = new Set(stagedDirectories);
  const stagedNames = new Set([...stagedModNames].map(comparableName));
  const dataNames = new Set([...realDataPackNames].map(comparableName));
  const workingDirectories = new Set<string>();

  if (stagedNames.size > 0) workingDirectories.add(`${pathPrefix}${destinationPath}`);
  for (const mod of mods) {
    const name = comparableName(mod.name);
    if (mod.isInModding) continue;
    if (mod.isWorkshop && (stagedNames.has(name) || dataNames.has(name))) continue;
    if (stagedFolders.size > 0 && stagedFolders.has(nodePath.resolve(mod.modDirectory).toLowerCase())) continue;
    if (nodePath.relative(dataFolder, mod.modDirectory) === "") continue;
    workingDirectories.add(`${pathPrefix}${mod.modDirectory}`);
  }
  return [...workingDirectories].map((directory) => `add_working_directory "${directory}";`);
};

const toProgress = (progress: StagingProgress): WorkshopStagingProgress => ({
  phase: progress.phase as WorkshopStagingProgressPhase,
  current: progress.current ?? 0,
  total: progress.total ?? 0,
  ...(progress.fileIndex != null ? { fileIndex: progress.fileIndex } : {}),
  ...(progress.fileCount != null ? { fileCount: progress.fileCount } : {}),
  ...(progress.bytesCopied != null ? { bytesCopied: progress.bytesCopied } : {}),
  ...(progress.totalBytes != null ? { totalBytes: progress.totalBytes } : {}),
  ...(progress.modName ? { modName: progress.modName } : {}),
  ...(progress.message ? { message: progress.message } : {}),
  ...(progress.fraction != null ? { fraction: progress.fraction } : {}),
  ...(progress.modsDone != null ? { modsDone: progress.modsDone } : {}),
  ...(progress.modsTotal != null ? { modsTotal: progress.modsTotal } : {}),
  ...(progress.fromCache === true ? { fromCache: true } : {}),
});

const errorCode = (code: string): WorkshopModStagingErrorCode =>
  code === "INSUFFICIENT_SPACE" ||
  code === "SYMLINK_UNAVAILABLE" ||
  code === "INVALID_DESTINATION" ||
  code === "CLEANUP_FAILED" ||
  code === "CANCELED"
    ? code
    : "STAGING_FAILED";

const isStageError = (reply: StageReply): reply is StageError => "code" in reply;

export const stageWorkshopMods = async (options: StageWorkshopModsOptions): Promise<WorkshopStagingResult> => {
  if (options.signal?.aborted) {
    throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.", {
      destinationPath: nodePath.join(options.gameFolder, WORKSHOP_MOD_STAGING_FOLDER),
    });
  }
  const requestId = randomUUID();
  const skipRequestId = options.optimizerHandle ? randomUUID() : undefined;
  const args: StageArgs = {
    gameFolder: options.gameFolder,
    dataFolder: options.dataFolder,
    mode: options.mode,
    mods: options.workshopMods.map(({ name, path, isEnabled }) => ({ name, path, isEnabled })),
    realDataPackNames: options.realDataPackNames ? [...options.realDataPackNames] : undefined,
    compressMods: options.compressMods,
    includeRigidModelV2: options.includeRigidModelV2,
    canCreateSymbolicLinks: options.canCreateSymbolicLinks,
    recreateDestination: options.recreateDestination,
    optimizerHandle: options.optimizerHandle,
    csvPath: options.csvPath,
    skipOptimization: options.skipOptimization || options.skipOptimizationSignal?.aborted === true,
    skipRequestId,
  };

  let terminal = false;
  let stageCanceled = options.signal?.aborted === true;
  let skipCanceled = options.skipOptimization === true || options.skipOptimizationSignal?.aborted === true;
  let resolveTerminal!: () => void;
  const terminalSeen = new Promise<void>((resolve) => {
    resolveTerminal = resolve;
  });
  const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
    if (name !== WORKSHOP_STAGING_PROGRESS_EVENT) return;
    let payload: { requestId?: string | null } & StagingProgress;
    try {
      payload = JSON.parse(payloadJson) as typeof payload;
    } catch {
      return;
    }
    if (payload.requestId !== requestId) return;
    if (stageCanceled) cancelStage();
    if (skipCanceled) cancelSkip();
    const progress = toProgress(payload);
    try {
      options.onProgress?.(progress);
    } catch {
      // Progress listeners cannot fail native staging.
    }
    if (progress.phase === "completed" || progress.phase === "canceled") {
      terminal = true;
      resolveTerminal();
    }
  });
  const cancelStage = () => {
    stageCanceled = true;
    try {
      getMainBackend().cancel(requestId);
    } catch {
      // The command may not have registered yet; the command observes the token once it starts.
    }
  };
  const cancelSkip = () => {
    skipCanceled = true;
    if (!skipRequestId) return;
    try {
      getMainBackend().cancel(skipRequestId);
    } catch {
      // The skip token is registered with the staging command and will be canceled when it starts.
    }
  };
  options.signal?.addEventListener("abort", cancelStage, { once: true });
  options.skipOptimizationSignal?.addEventListener("abort", cancelSkip, { once: true });
  const cancelWatchdog = setInterval(() => {
    if (stageCanceled) cancelStage();
    if (skipCanceled) cancelSkip();
  }, 100);
  try {
    if (options.signal?.aborted) cancelStage();
    if (options.skipOptimizationSignal?.aborted) cancelSkip();
    const reply = await createMainCommands().workshopStagingStage(args, requestId);
    if (isStageError(reply)) {
      if (reply.code === "CANCELED" && !terminal) await Promise.race([terminalSeen, new Promise((resolve) => setTimeout(resolve, 50))]);
      throw new WorkshopModStagingError(errorCode(reply.code), reply.message, {
        requiredBytes: reply.requiredBytes ?? undefined,
        availableBytes: reply.availableBytes ?? undefined,
        destinationPath: reply.destinationPath ?? nodePath.join(options.gameFolder, WORKSHOP_MOD_STAGING_FOLDER),
      });
    }
    const expectsTerminal =
      reply.entries.length > 0 || reply.staleOutputPaths.length > 0 || reply.recreateDestination;
    if (expectsTerminal && !terminal) {
      await Promise.race([terminalSeen, new Promise((resolve) => setTimeout(resolve, 50))]);
    }
    return reply as unknown as WorkshopStagingResult;
  } catch (error) {
    if (error instanceof WorkshopModStagingError) throw error;
    if (options.signal?.aborted || (error instanceof BackendCommandError && error.code === "CANCELLED")) {
      throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.");
    }
    throw new WorkshopModStagingError(
      "STAGING_FAILED",
      error instanceof Error ? error.message : String(error),
    );
  } finally {
    clearInterval(cancelWatchdog);
    options.signal?.removeEventListener("abort", cancelStage);
    options.skipOptimizationSignal?.removeEventListener("abort", cancelSkip);
    unsubscribe();
  }
};

export const getWorkshopModStagingFolderInfo = async (gameFolder: string): Promise<WorkshopStagingFolderInfo> => {
  const destinationPath = nodePath.join(gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
  try {
    const nativeInfo = await getNativeWorkshopStagingFolderInfo(destinationPath);
    if (nativeInfo === undefined) requireNativeBinding("Workshop staging folder info");
    return { size: nativeInfo!.size ?? 0, hasContents: nativeInfo!.hasContents };
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return { size: 0, hasContents: false };
    if (error instanceof WorkshopModStagingError) throw error;
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Unable to inspect Workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }
};

export const cleanupWorkshopModStaging = async (gameFolder: string): Promise<boolean> => {
  const destinationPath = nodePath.join(gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
  try {
    const nativeResult = await cleanupWorkshopStagingRoot(destinationPath);
    if (nativeResult !== undefined) return nativeResult;
    requireNativeBinding("Workshop staging cleanup");
    return false;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
    if (error instanceof WorkshopModStagingError) throw error;
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      error instanceof Error ? error.message : String(error),
      { destinationPath },
    );
  }
};
