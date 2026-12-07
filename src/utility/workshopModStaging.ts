import * as fs from "node:fs";
import * as nodePath from "node:path";
import { randomUUID } from "node:crypto";

import {
  analyzeCompressionPacks,
  compressStagedPack,
  type CompressionCodecs,
  type CompressStagedPackResult,
  type CompressionAnalysisProgress,
} from "../compressionAnalysis";
import type { VanillaCompressionExtensionRecord } from "../compressionAnalysis/vanillaGuardrail";
import {
  cleanupWorkshopStagingRoot,
  copyWorkshopStagingFile,
  createWorkshopStagingDirectory,
  createWorkshopStagingSymlink,
  getWorkshopStagingFolderInfo as getNativeWorkshopStagingFolderInfo,
  getNativeFreeBytes,
  getWorkshopStagingReclaimableSize,
  inspectWorkshopStagingPath,
  listWorkshopStagingEntries,
  placeWorkshopStagingCachedPack,
  readWorkshopStagingText,
  removeWorkshopStagingEntry,
  writeWorkshopStagingText,
  type WorkshopStagingMetadata,
} from "./workshopStagingNative";
import {
  type StagingModKind,
  type StagingPhaseKey,
  StagingProgressModel,
  estimateStagingWeight,
} from "./workshopStagingProgressModel";

export const WORKSHOP_MOD_STAGING_FOLDER = "whmm_copied_mods";
/** The optimizer's cache: a sibling of the staging folder, never inside it. */
export const WORKSHOP_OPTIMIZED_MODS_FOLDER = "whmm_optimized_mods";
export const WORKSHOP_MOD_STAGING_MANIFEST_FILENAME = ".whmm-staging-manifest.json";
export const WORKSHOP_MOD_STAGING_MANIFEST_VERSION = 1;
export const WORKSHOP_MOD_STAGING_POLICY_ID = "workshop-mod-staging-v2";

export type WorkshopModStagingMode = "disabled" | "copy" | "symlink";

export interface WorkshopStagingMod {
  name: string;
  path: string;
  isEnabled: boolean;
}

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
  /** Overall progress of the run, 0..1, that never goes backwards (set while mods are being staged). */
  fraction?: number;
  /** Mods that have work to do, and how many of them are finished. */
  modsDone?: number;
  modsTotal?: number;
  /** The optimizing phase is restoring a cached result. */
  fromCache?: boolean;
}

export interface WorkshopStagingFingerprint {
  size: number;
  mtimeMs: number;
}

export type WorkshopStagingCompressionStatus = "compressed" | "noEligibleFiles" | "failed";

export interface WorkshopStagingCompressionResult {
  name: string;
  status: WorkshopStagingCompressionStatus;
  success: boolean;
  compressedFileCount: number;
  originalSize?: number;
  compressedSize?: number;
  warnings: string[];
}

export interface WorkshopStagingCompressionRunnerOptions {
  includeRigidModelV2: boolean;
  codecs?: Partial<CompressionCodecs>;
  signal?: AbortSignal;
  onProgress?: (progress: CompressionAnalysisProgress) => void;
}

/**
 * Overrides the default analyzer/compressor in focused tests and embedders. The default runner
 * only receives a path inside the manager-owned staging directory, so it cannot mutate a Workshop
 * source file.
 */
export type WorkshopStagingCompressionRunner = (
  packPath: string,
  options: WorkshopStagingCompressionRunnerOptions,
) => Promise<CompressStagedPackResult | WorkshopStagingCompressionResult>;

/** The optimizer step of staging (see `src/workshopModOptimizer`). */
export interface WorkshopStagingOptimizerMod {
  name: string;
  path: string;
  sourceFingerprint: WorkshopStagingFingerprint;
}

export interface WorkshopStagingOptimizerPlan {
  /** Identifies the optimized result for this mod and everything that can change it. */
  key: string;
  /** The result is already in the cache: staging only restores it. */
  cached?: boolean;
}

export interface WorkshopStagingOptimizerProgress {
  stage: string;
  item?: string;
  /** 0..1 share of this mod's optimization, when known. */
  fraction?: number;
  fromCache?: boolean;
}

export interface WorkshopStagingOptimizerContext {
  signal?: AbortSignal;
  /** Set when the user chose to launch without optimizing; the current mod falls back to a plain copy. */
  skipSignal?: AbortSignal;
  /** Compresses a pack in place with the staging compressor. */
  compress(packPath: string): Promise<WorkshopStagingCompressionResult>;
  onProgress(progress: WorkshopStagingOptimizerProgress): void;
}

/** What an optimization saved (bytes); the host reports it and the cache entry keeps it. */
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
      /** The cache entry. The caller hard-links it into the staging folder (copies it when linking fails); it never writes it. */
      packPath: string;
      fromCache: boolean;
      reportPath?: string;
      warnings: string[];
      summary?: WorkshopStagingOptimizerSummary;
    }
  | { status: "skipped" }
  | { status: "failed"; message: string; warnings: string[] };

export interface WorkshopStagingOptimizer {
  /**
   * Called once with every candidate mod before the first `plan`, so work shared by all of them (the
   * host's probe of the load order) is done in one go.
   */
  prepare?(mods: WorkshopStagingOptimizerMod[], signal?: AbortSignal): Promise<void>;
  /** Resolves whether and how a mod is optimized; undefined means a plain copy. */
  plan(mod: WorkshopStagingOptimizerMod, signal?: AbortSignal): Promise<WorkshopStagingOptimizerPlan | undefined>;
  /** Produces the final (optimized and compressed) pack; the caller copies it to the destination. */
  produce(
    mod: WorkshopStagingOptimizerMod,
    plan: WorkshopStagingOptimizerPlan,
    context: WorkshopStagingOptimizerContext,
  ): Promise<WorkshopStagingOptimizerResult>;
}

export interface WorkshopStagingOptimizerOutcome {
  name: string;
  status: "optimized" | "restored" | "skipped" | "failed";
  message?: string;
  reportPath?: string;
  /** How the result got into the staging folder: a hard link into the cache, or a copy (and why). */
  placement?: "hard link" | "copy";
  placementReason?: string;
  summary?: WorkshopStagingOptimizerSummary;
}

export interface WorkshopStagingManifestPolicy {
  id: string;
  mode: Exclude<WorkshopModStagingMode, "disabled">;
  compressMods: boolean;
  includeRigidModelV2: boolean;
  /** Present when the run optimizes eligible mods; a run without it never reuses optimized copies. */
  optimizerProfile?: string;
}

export interface WorkshopStagingManifestEntry {
  name: string;
  sourcePath: string;
  sourceFingerprint: WorkshopStagingFingerprint;
  destinationFingerprint: WorkshopStagingFingerprint;
  /** `true` means the destination was transformed; false means it is a source-identical copy. */
  compressed: boolean;
  /** A stable no-op is cacheable; failures are deliberately not written to the manifest. */
  compressionStatus: "compressed" | "noEligibleFiles" | "notRequested";
  /** The optimizer key of an optimized destination. */
  optimizerKey?: string;
}

export interface WorkshopStagingManifest {
  version: number;
  policy: WorkshopStagingManifestPolicy;
  entries: Record<string, WorkshopStagingManifestEntry>;
}

export interface WorkshopStagingPlanEntry {
  name: string;
  sourcePath: string;
  destinationPath: string;
  sourceSize: number;
  sourceMtimeMs: number;
  sourceFingerprint: WorkshopStagingFingerprint;
  action: WorkshopStagingAction;
  /** Set when this mod is optimized (the key of the result the destination must hold). */
  optimizerPlan?: WorkshopStagingOptimizerPlan;
}

export interface WorkshopStagingPlan {
  destinationPath: string;
  manifestPath: string;
  entries: WorkshopStagingPlanEntry[];
  stagedModNames: string[];
  requiredBytes: number;
  availableBytes: number;
  /** Bytes occupied by manager-owned .pack outputs that this plan will remove or replace. */
  reclaimableBytes: number;
  /** Managed .pack outputs absent from the selected set, removed before the next copy. */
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

const reportWorkshopProgress = (
  onProgress: BuildWorkshopStagingPlanOptions["onProgress"],
  progress: WorkshopStagingProgress,
) => {
  try {
    onProgress?.(progress);
  } catch {
    // A progress consumer must never abort staging.
  }
};

const throwIfStagingAborted = (signal: AbortSignal | undefined, destinationPath: string): void => {
  if (!signal?.aborted) return;
  throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.", { destinationPath });
};

export type GetFreeBytes = (path: string) => Promise<number>;

export interface BuildWorkshopStagingPlanOptions {
  gameFolder: string;
  mode: Exclude<WorkshopModStagingMode, "disabled">;
  workshopMods: WorkshopStagingMod[];
  realDataPackNames?: Iterable<string>;
  getFreeBytes?: GetFreeBytes;
  canCreateSymbolicLinks?: boolean;
  platform?: NodeJS.Platform;
  /** Cleanup-enabled launches rebuild the manager-owned directory instead of reusing cached entries. */
  recreateDestination?: boolean;
  /** Compress copied packs after staging. Ignored for symlink mode. */
  compressMods?: boolean;
  /** Include the conservative `.rigid_model_v2` compression path when compressing. */
  includeRigidModelV2?: boolean;
  /** Optional codec overrides for staging compression tests/embedders. */
  compressionCodecs?: Partial<CompressionCodecs>;
  /** Optional checked-in vanilla guardrail override for staging compression tests/embedders. */
  compressionVanillaCsv?: string;
  /** Optional parsed vanilla guardrail override for staging compression tests/embedders. */
  compressionVanillaRecords?: Map<string, VanillaCompressionExtensionRecord>;
  /** Optional staging compressor override for tests/embedders. */
  compressionRunner?: WorkshopStagingCompressionRunner;
  /**
   * Optimizes eligible mods (copy mode with compression). The destination is only ever replaced by
   * a complete result; a failure falls back to the plain copy and compression for that mod.
   */
  optimizer?: WorkshopStagingOptimizer;
  /** Aborted by "Launch without optimizing": remaining mods are copied and compressed, not optimized. */
  skipOptimizationSignal?: AbortSignal;
  /** Identifies the optimizer option set in the manifest policy. */
  optimizerProfile?: string;
  /** Cancels planning or staging at the next safe I/O boundary. */
  signal?: AbortSignal;
  /** Receives best-effort progress notifications; callback failures are ignored. */
  onProgress?: (progress: WorkshopStagingProgress) => void;
}

export type StageWorkshopModsOptions = BuildWorkshopStagingPlanOptions;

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
  /**
   * Folders (lowercase, resolved) whose mods are all staged this launch, so their line is dropped:
   * the custom mod folders the optimizer stages as a whole.
   */
  stagedDirectories?: Iterable<string>;
}

const defaultGetFreeBytes: GetFreeBytes = async (path) => {
  const native = await getNativeFreeBytes(path);
  if (native !== undefined) return native;
  const stats = await fs.promises.statfs(path);
  const blockSize = Number(stats.bsize || 1);
  return Number(stats.bavail) * blockSize;
};

const comparableName = (name: string) => name.toLowerCase();

// A copy can round-trip a timestamp with a tiny sub-millisecond difference depending on the
// filesystem. Treat that representation noise as the same mtime while still detecting ordinary edits.
const sameModificationTime = (first: number, second: number) => Math.abs(first - second) < 1;

const comparablePath = (path: string, platform = process.platform) => {
  const resolved = nodePath.resolve(path);
  return platform === "win32" ? resolved.toLowerCase() : resolved;
};

const isSafePackName = (name: string) => nodePath.basename(name) === name && name !== "." && name !== "..";

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const isFiniteNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

const isFingerprint = (value: unknown): value is WorkshopStagingFingerprint =>
  isRecord(value) && isFiniteNumber(value.size) && value.size >= 0 && isFiniteNumber(value.mtimeMs);

const isManifestEntry = (value: unknown): value is WorkshopStagingManifestEntry =>
  isRecord(value) &&
  typeof value.name === "string" &&
  typeof value.sourcePath === "string" &&
  isFingerprint(value.sourceFingerprint) &&
  isFingerprint(value.destinationFingerprint) &&
  typeof value.compressed === "boolean" &&
  (value.compressionStatus === "compressed" ||
    value.compressionStatus === "noEligibleFiles" ||
    value.compressionStatus === "notRequested") &&
  (value.optimizerKey === undefined || typeof value.optimizerKey === "string");

const isManifestPolicy = (value: unknown): value is WorkshopStagingManifestPolicy =>
  isRecord(value) &&
  typeof value.id === "string" &&
  (value.mode === "copy" || value.mode === "symlink") &&
  typeof value.compressMods === "boolean" &&
  typeof value.includeRigidModelV2 === "boolean" &&
  (value.optimizerProfile === undefined || typeof value.optimizerProfile === "string");

const isManifest = (value: unknown): value is WorkshopStagingManifest => {
  if (!isRecord(value) || value.version !== WORKSHOP_MOD_STAGING_MANIFEST_VERSION || !isManifestPolicy(value.policy)) {
    return false;
  }
  if (!isRecord(value.entries)) return false;
  return Object.values(value.entries).every(isManifestEntry);
};

const fingerprintMatches = (first: WorkshopStagingFingerprint, second: WorkshopStagingFingerprint) =>
  first.size === second.size && sameModificationTime(first.mtimeMs, second.mtimeMs);

interface WorkshopStagingStats {
  size: number;
  mtimeMs: number;
  blocks?: number;
  isFile(): boolean;
  isDirectory(): boolean;
  isSymbolicLink(): boolean;
  linkTarget?: string;
  native?: boolean;
}

const statsFromNative = (metadata: WorkshopStagingMetadata): WorkshopStagingStats => ({
  size: metadata.size ?? 0,
  mtimeMs: metadata.mtimeMs ?? 0,
  isFile: () => metadata.isFile,
  isDirectory: () => metadata.isDirectory,
  isSymbolicLink: () => metadata.isLink,
  native: true,
  ...(metadata.linkTargetUnits ? { linkTarget: String.fromCharCode(...metadata.linkTargetUnits) } : {}),
});

const inspectStagingPath = async (path: string, followLinks: boolean): Promise<WorkshopStagingStats | undefined> => {
  const native = await inspectWorkshopStagingPath(path, followLinks);
  if (native) return native.exists ? statsFromNative(native) : undefined;
  try {
    return followLinks ? await fs.promises.stat(path) : await fs.promises.lstat(path);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return undefined;
    throw error;
  }
};

const ensureStagingDirectory = async (path: string) => {
  const native = await createWorkshopStagingDirectory(path);
  if (native !== undefined) return;
  await fs.promises.mkdir(path, { recursive: true });
};

const fingerprintForStats = (stats: WorkshopStagingStats): WorkshopStagingFingerprint => ({
  size: stats.size,
  mtimeMs: stats.mtimeMs,
});

interface WorkshopStagingManifestRead {
  manifest?: WorkshopStagingManifest;
  present: boolean;
  warning?: string;
}

const manifestPathFor = (destinationPath: string) =>
  nodePath.join(destinationPath, WORKSHOP_MOD_STAGING_MANIFEST_FILENAME);

const readWorkshopStagingManifest = async (manifestPath: string): Promise<WorkshopStagingManifestRead> => {
  let contents: string;
  const nativeRead = await readWorkshopStagingText(manifestPath);
  if (nativeRead !== undefined) {
    if (nativeRead.contents === null) {
      if (nativeRead.errorCode === "ENOENT") return { present: false };
      return {
        present: true,
        warning: `Unable to read Workshop staging manifest ${manifestPath}: ${nativeRead.errorMessage ?? "unknown error"}`,
      };
    }
    contents = nativeRead.contents;
  } else {
    try {
      contents = await fs.promises.readFile(manifestPath, "utf8");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code === "ENOENT") return { present: false };
      return {
        present: true,
        warning: `Unable to read Workshop staging manifest ${manifestPath}: ${
          error instanceof Error ? error.message : String(error)
        }`,
      };
    }
  }

  try {
    const parsed: unknown = JSON.parse(contents);
    if (!isManifest(parsed)) {
      return {
        present: true,
        warning: `Ignoring invalid Workshop staging manifest ${manifestPath}; staged packs will be refreshed.`,
      };
    }
    return { manifest: parsed, present: true };
  } catch (error) {
    return {
      present: true,
      warning: `Ignoring unreadable Workshop staging manifest ${manifestPath}: ${
        error instanceof Error ? error.message : String(error)
      }`,
    };
  }
};

const writeWorkshopStagingManifestAtomically = async (
  manifestPath: string,
  manifest: WorkshopStagingManifest,
): Promise<void> => {
  const contents = `${JSON.stringify(manifest, null, 2)}\n`;
  const nativeWrite = await writeWorkshopStagingText(manifestPath, contents);
  if (nativeWrite !== undefined) return;
  const temporaryPath = `${manifestPath}.${randomUUID()}.tmp`;
  try {
    await fs.promises.writeFile(temporaryPath, contents, {
      encoding: "utf8",
      flag: "wx",
    });
    try {
      await fs.promises.rename(temporaryPath, manifestPath);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== "EEXIST" && code !== "EPERM" && code !== "ENOTEMPTY") throw error;
      // Windows does not replace an existing file with rename. Remove only the known manifest
      // path, then complete the same-directory rename; the temp file is never exposed as the
      // manifest itself.
      await fs.promises.rm(manifestPath, { force: true });
      await fs.promises.rename(temporaryPath, manifestPath);
    }
  } finally {
    await fs.promises.rm(temporaryPath, { force: true }).catch(() => undefined);
  }
};

const readDestination = async (destinationPath: string): Promise<WorkshopStagingStats | undefined> => {
  return inspectStagingPath(destinationPath, false);
};

const hasCorrectSymbolicLinkTarget = async (
  destinationPath: string,
  sourcePath: string,
  stats: WorkshopStagingStats,
  platform: NodeJS.Platform,
) => {
  if (!stats.isSymbolicLink()) return false;
  try {
    const target = stats.native ? stats.linkTarget : await fs.promises.readlink(destinationPath);
    if (target === undefined) return false;
    return (
      comparablePath(nodePath.resolve(nodePath.dirname(destinationPath), target), platform) ===
      comparablePath(sourcePath, platform)
    );
  } catch {
    return false;
  }
};

const validateDestinationDirectory = async (destinationPath: string) => {
  try {
    const stats = await inspectStagingPath(destinationPath, false);
    if (stats && (!stats.isDirectory() || stats.isSymbolicLink())) {
      throw new WorkshopModStagingError(
        "INVALID_DESTINATION",
        `Workshop staging destination is not a normal directory: ${destinationPath}`,
        { destinationPath },
      );
    }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return;
    if (error instanceof WorkshopModStagingError) throw error;
    throw new WorkshopModStagingError(
      "INVALID_DESTINATION",
      `Unable to inspect workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }
};

const getReclaimableBytes = async (destinationPath: string): Promise<number> => {
  const nativeSize = await getWorkshopStagingReclaimableSize(destinationPath);
  if (nativeSize !== undefined) return nativeSize;
  let stats: WorkshopStagingStats;
  try {
    const inspected = await inspectStagingPath(destinationPath, false);
    if (!inspected) return 0;
    stats = inspected;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return 0;
    throw error;
  }
  if (stats.isSymbolicLink()) return 0;
  if (stats.isFile()) return stats.blocks ? stats.blocks * 512 : stats.size;
  if (!stats.isDirectory()) return 0;

  const entries = await fs.promises.readdir(destinationPath);
  const childSizes = await Promise.all(
    entries.map((entry) => getReclaimableBytes(nodePath.join(destinationPath, entry))),
  );
  return childSizes.reduce((total, size) => total + size, 0);
};

const getFolderFileSize = async (folderPath: string): Promise<number> => {
  const entries = await fs.promises.readdir(folderPath, { withFileTypes: true });
  let size = 0;

  for (const entry of entries) {
    const entryPath = nodePath.join(folderPath, entry.name);
    const stats = await fs.promises.lstat(entryPath);
    if (stats.isSymbolicLink()) continue;
    if (stats.isDirectory()) size += await getFolderFileSize(entryPath);
    // A pack hard-linked from the optimizer's cache is counted there, once: this folder holds no
    // data of its own for it, and clearing the folder frees none.
    else if (stats.isFile() && stats.nlink <= 1) size += stats.size;
  }

  return size;
};

/** Reports the logical size and whether the manager-owned staging directory has anything in it. */
export const getWorkshopModStagingFolderInfo = async (gameFolder: string): Promise<WorkshopStagingFolderInfo> => {
  const destinationPath = nodePath.join(gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
  try {
    const nativeInfo = await getNativeWorkshopStagingFolderInfo(destinationPath);
    if (nativeInfo !== undefined) return nativeInfo;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "CLEANUP_FAILED") {
      throw new WorkshopModStagingError("CLEANUP_FAILED", error instanceof Error ? error.message : String(error), {
        destinationPath,
      });
    }
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Unable to inspect Workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }
  let stats: WorkshopStagingStats;
  try {
    const inspected = await inspectStagingPath(destinationPath, false);
    if (!inspected) return { size: 0, hasContents: false };
    stats = inspected;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return { size: 0, hasContents: false };
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Unable to inspect Workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }

  if (stats.isSymbolicLink() || !stats.isDirectory()) {
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Refusing to inspect a non-directory Workshop staging destination: ${destinationPath}`,
      { destinationPath },
    );
  }

  const entries = await fs.promises.readdir(destinationPath);
  return {
    size: await getFolderFileSize(destinationPath),
    hasContents: entries.length > 0,
  };
};

const isManagedPackOutputName = (name: string): boolean => nodePath.extname(name).toLowerCase() === ".pack";

/**
 * Workshop staging writes packs directly below its manager-owned directory. Only those direct
 * `.pack` outputs are candidates for automatic pruning; manifests, temporary files, and unrelated
 * user files are intentionally left alone.
 */
const listManagedPackOutputs = async (destinationPath: string): Promise<string[]> => {
  const nativeNames = await listWorkshopStagingEntries(destinationPath, true);
  if (nativeNames !== undefined) return nativeNames.map((name) => nodePath.join(destinationPath, name));
  let entries: fs.Dirent[];
  try {
    entries = await fs.promises.readdir(destinationPath, { withFileTypes: true });
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return [];
    throw error;
  }
  return entries
    .filter((entry) => isManagedPackOutputName(entry.name) && (entry.isFile() || entry.isSymbolicLink()))
    .map((entry) => nodePath.join(destinationPath, entry.name));
};

const dedupeWorkshopMods = (mods: WorkshopStagingMod[]) => {
  const seenNames = new Set<string>();
  return mods.filter((mod) => {
    const key = comparableName(mod.name);
    if (seenNames.has(key)) return false;
    seenNames.add(key);
    return true;
  });
};

const manifestEntryFor = (manifest: WorkshopStagingManifest | undefined, name: string) =>
  manifest?.entries[comparableName(name)];

const manifestPolicyMatches = (
  policy: WorkshopStagingManifestPolicy,
  mode: Exclude<WorkshopModStagingMode, "disabled">,
  compressMods: boolean,
  includeRigidModelV2: boolean,
  optimizerProfile?: string,
) =>
  policy.id === WORKSHOP_MOD_STAGING_POLICY_ID &&
  policy.mode === mode &&
  policy.compressMods === compressMods &&
  policy.includeRigidModelV2 === includeRigidModelV2 &&
  policy.optimizerProfile === optimizerProfile;

const manifestEntryCanBeReused = (
  manifestRead: WorkshopStagingManifestRead,
  policy: WorkshopStagingManifestPolicy,
  name: string,
  sourcePath: string,
  sourceFingerprint: WorkshopStagingFingerprint,
  destinationFingerprint: WorkshopStagingFingerprint | undefined,
  platform: NodeJS.Platform,
  optimizerKey?: string,
) => {
  if (
    !manifestRead.manifest ||
    !manifestPolicyMatches(
      manifestRead.manifest.policy,
      policy.mode,
      policy.compressMods,
      policy.includeRigidModelV2,
      policy.optimizerProfile,
    )
  ) {
    return false;
  }
  const entry = manifestEntryFor(manifestRead.manifest, name);
  if (!entry || !destinationFingerprint) return false;
  if (entry.name.toLowerCase() !== name.toLowerCase()) return false;
  if (comparablePath(entry.sourcePath, platform) !== comparablePath(sourcePath, platform)) return false;
  if (!fingerprintMatches(entry.sourceFingerprint, sourceFingerprint)) return false;
  if (!fingerprintMatches(entry.destinationFingerprint, destinationFingerprint)) return false;
  if (entry.optimizerKey !== optimizerKey) return false;
  if (policy.compressMods) {
    return entry.compressed ? entry.compressionStatus === "compressed" : entry.compressionStatus === "noEligibleFiles";
  }
  return !entry.compressed && entry.compressionStatus === "notRequested";
};

/**
 * Builds the complete plan without creating the destination folder or changing any staging entry.
 * This separation is what lets callers reject an insufficient disk before any staging mutation.
 */
export const buildWorkshopStagingPlan = async ({
  gameFolder,
  mode,
  workshopMods,
  realDataPackNames = [],
  getFreeBytes = defaultGetFreeBytes,
  canCreateSymbolicLinks = true,
  platform = process.platform,
  recreateDestination = false,
  compressMods = false,
  includeRigidModelV2 = false,
  optimizer,
  skipOptimizationSignal,
  optimizerProfile,
  signal,
  onProgress,
}: BuildWorkshopStagingPlanOptions): Promise<WorkshopStagingPlan> => {
  const destinationPath = nodePath.join(gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
  const manifestPath = manifestPathFor(destinationPath);
  throwIfStagingAborted(signal, destinationPath);
  const compressionEnabled = mode === "copy" && compressMods;
  const effectiveIncludeRigidModelV2 = compressionEnabled && includeRigidModelV2;
  const policy: WorkshopStagingManifestPolicy = {
    id: WORKSHOP_MOD_STAGING_POLICY_ID,
    mode,
    compressMods: compressionEnabled,
    includeRigidModelV2: effectiveIncludeRigidModelV2,
    // Optimization is part of compression-enabled copy staging only.
    ...(compressionEnabled && optimizer ? { optimizerProfile: optimizerProfile ?? "optimizer" } : {}),
  };
  const compressionWarnings: string[] = [];
  if (compressMods && mode !== "copy") {
    compressionWarnings.push('Workshop mod compression is only available with "copy mod files" staging.');
  }
  if (mode === "symlink" && platform === "win32" && !canCreateSymbolicLinks) {
    throw new WorkshopModStagingError(
      "SYMLINK_UNAVAILABLE",
      "Symbolic-link staging is unavailable. Run the manager as administrator or enable Windows Developer Mode.",
      { destinationPath },
    );
  }

  const selectedDataNames = new Set([...realDataPackNames].map(comparableName));
  const selectedMods = dedupeWorkshopMods(
    workshopMods.filter((mod) => mod.isEnabled && !selectedDataNames.has(comparableName(mod.name))),
  );
  await validateDestinationDirectory(destinationPath);
  const managedPackOutputs = await listManagedPackOutputs(destinationPath);
  const selectedNames = new Set(selectedMods.map((mod) => comparableName(mod.name)));
  const staleOutputPaths = recreateDestination
    ? managedPackOutputs
    : managedPackOutputs.filter((outputPath) => !selectedNames.has(comparableName(nodePath.basename(outputPath))));
  reportWorkshopProgress(onProgress, {
    phase: "planning",
    current: 0,
    total: selectedMods.length,
    message: `Planning ${selectedMods.length} Workshop mod(s)`,
  });

  const manifestRead: WorkshopStagingManifestRead =
    mode === "copy" ? await readWorkshopStagingManifest(manifestPath) : { present: false };
  if (manifestRead.warning) compressionWarnings.push(manifestRead.warning);

  if (policy.optimizerProfile && optimizer?.prepare && mode === "copy" && !skipOptimizationSignal?.aborted) {
    const candidates: WorkshopStagingOptimizerMod[] = [];
    for (const mod of selectedMods) {
      try {
        const stats = await inspectStagingPath(mod.path, true);
        if (stats?.isFile()) {
          candidates.push({ name: mod.name, path: mod.path, sourceFingerprint: fingerprintForStats(stats) });
        }
      } catch {
        // The loop below reports an unreadable mod.
      }
    }

    reportWorkshopProgress(onProgress, {
      phase: "planning",
      current: 0,
      total: selectedMods.length,
      message: "Checking the mods for optimization",
    });
    await optimizer.prepare(candidates, signal);
    throwIfStagingAborted(signal, destinationPath);
  }

  const entries: WorkshopStagingPlanEntry[] = [];
  for (const mod of selectedMods) {
    throwIfStagingAborted(signal, destinationPath);
    if (!isSafePackName(mod.name)) {
      throw new WorkshopModStagingError("STAGING_FAILED", `Invalid Workshop pack name: ${mod.name}`, {
        destinationPath,
      });
    }

    const sourceStats = await inspectStagingPath(mod.path, true);
    if (!sourceStats) {
      throw new WorkshopModStagingError("STAGING_FAILED", `Workshop mod is not a file: ${mod.path}`, {
        destinationPath,
      });
    }
    if (!sourceStats.isFile()) {
      throw new WorkshopModStagingError("STAGING_FAILED", `Workshop mod is not a file: ${mod.path}`, {
        destinationPath,
      });
    }

    const destinationPackPath = nodePath.join(destinationPath, mod.name);
    const destinationStats = recreateDestination ? undefined : await readDestination(destinationPackPath);
    const sourceFingerprint = fingerprintForStats(sourceStats);
    let action: WorkshopStagingAction = "copy";
    let optimizerPlan: WorkshopStagingOptimizerPlan | undefined;
    if (policy.optimizerProfile && optimizer && mode === "copy" && !skipOptimizationSignal?.aborted) {
      reportWorkshopProgress(onProgress, {
        phase: "planning",
        current: entries.length,
        total: selectedMods.length,
        modName: mod.name,
        message: `Checking ${mod.name} for optimization`,
      });
      optimizerPlan = await optimizer.plan({ name: mod.name, path: mod.path, sourceFingerprint }, signal);
      throwIfStagingAborted(signal, destinationPath);
    }

    if (mode === "symlink") {
      action =
        destinationStats &&
        (await hasCorrectSymbolicLinkTarget(destinationPackPath, mod.path, destinationStats, platform))
          ? "unchanged"
          : "symlink";
    } else if (destinationStats && !destinationStats.isSymbolicLink() && destinationStats.isFile()) {
      const destinationFingerprint = fingerprintForStats(destinationStats);
      if (manifestRead.present) {
        if (
          manifestEntryCanBeReused(
            manifestRead,
            policy,
            mod.name,
            mod.path,
            sourceFingerprint,
            destinationFingerprint,
            platform,
            optimizerPlan?.key,
          )
        ) {
          action = "unchanged";
        }
      } else if (!compressionEnabled && fingerprintMatches(sourceFingerprint, destinationFingerprint)) {
        // Legacy staging folders did not have a manifest. A stat match is safe for the original
        // uncompressed copy mode and the first successful run will migrate it to the manifest.
        action = "unchanged";
      }
    }

    entries.push({
      name: mod.name,
      sourcePath: mod.path,
      destinationPath: destinationPackPath,
      sourceSize: sourceStats.size,
      sourceMtimeMs: sourceStats.mtimeMs,
      sourceFingerprint,
      action,
      ...(optimizerPlan ? { optimizerPlan } : {}),
    });
  }

  const requiredBytes = entries.reduce((total, entry) => total + (entry.action === "copy" ? entry.sourceSize : 0), 0);
  // Existing destinations that are about to be replaced must stay in place while the atomic temp
  // copy is assembled, so only outputs removed in the pre-copy prune contribute reclaimable space.
  const reclaimableBytes = (
    await Promise.all(staleOutputPaths.map((outputPath) => getReclaimableBytes(outputPath)))
  ).reduce((total, size) => total + size, 0);
  const freeBytes = await getFreeBytes(gameFolder);
  throwIfStagingAborted(signal, destinationPath);
  const availableBytes = freeBytes + reclaimableBytes;

  return {
    destinationPath,
    manifestPath,
    entries,
    stagedModNames: entries.map((entry) => entry.name),
    requiredBytes,
    availableBytes,
    reclaimableBytes,
    staleOutputPaths,
    recreateDestination,
    mode,
    compressMods: compressionEnabled,
    includeRigidModelV2: effectiveIncludeRigidModelV2,
    compressionWarnings,
    ...(policy.optimizerProfile ? { optimizerProfile: policy.optimizerProfile } : {}),
  };
};

/** Builds the game-script working-directory lines without exposing the staging folder to mod scans. */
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

const removeDestination = async (destinationPath: string) => {
  const native = await removeWorkshopStagingEntry(destinationPath);
  if (native !== undefined) return;
  await fs.promises.rm(destinationPath, { recursive: true, force: true });
};

const STAGING_COPY_CHUNK_BYTES = 8 * 1024 * 1024;

const copyFileAtomically = async (
  entry: WorkshopStagingPlanEntry,
  signal?: AbortSignal,
  onBytesCopied?: (bytesCopied: number) => void,
) => {
  const native = await copyWorkshopStagingFile(
    entry.sourcePath,
    entry.destinationPath,
    entry.sourceSize,
    entry.sourceMtimeMs,
    signal,
    onBytesCopied,
  );
  if (native !== undefined) return;
  const temporaryPath = nodePath.join(
    nodePath.dirname(entry.destinationPath),
    `.${nodePath.basename(entry.destinationPath)}.${randomUUID()}.tmp`,
  );
  let source: fs.promises.FileHandle | undefined;
  let destination: fs.promises.FileHandle | undefined;
  try {
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
    source = await fs.promises.open(entry.sourcePath, "r");
    destination = await fs.promises.open(temporaryPath, "wx+");
    const chunk = Buffer.allocUnsafe(Math.min(STAGING_COPY_CHUNK_BYTES, Math.max(1, entry.sourceSize)));
    let copied = 0;
    while (copied < entry.sourceSize) {
      throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
      const bytes = Math.min(chunk.length, entry.sourceSize - copied);
      const read = await source.read(chunk, 0, bytes, copied);
      if (read.bytesRead !== bytes) throw new Error(`short source read at ${copied}`);
      let written = 0;
      while (written < bytes) {
        throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
        const result = await destination.write(chunk, written, bytes - written, copied + written);
        if (result.bytesWritten === 0) throw new Error(`short destination write at ${copied + written}`);
        written += result.bytesWritten;
      }
      copied += bytes;
      onBytesCopied?.(copied);
    }
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
    await destination.sync();
    await destination.close();
    destination = undefined;
    await source.close();
    source = undefined;
    // Pass fractional seconds rather than Date objects so filesystems that expose sub-millisecond
    // mtimes can round-trip the source timestamp and be recognized as unchanged next launch.
    const sourceMtime = entry.sourceMtimeMs / 1000;
    await fs.promises.utimes(temporaryPath, sourceMtime, sourceMtime);
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));

    try {
      // On POSIX this replaces the old entry atomically. Windows rejects the rename when the old
      // entry exists, in which case the fallback below still avoids exposing a partial copy.
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== "EEXIST" && code !== "EPERM" && code !== "ENOTEMPTY" && code !== "EISDIR" && code !== "ENOTDIR") {
        throw error;
      }
      throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
      await removeDestination(entry.destinationPath);
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    }
    await fs.promises.utimes(entry.destinationPath, sourceMtime, sourceMtime);
  } finally {
    await destination?.close().catch(() => undefined);
    await source?.close().catch(() => undefined);
    await fs.promises.rm(temporaryPath, { force: true }).catch(() => undefined);
  }
};

export interface CachedPackPlacement {
  method: "hard link" | "copy";
  /** Why a copy was made instead of a link (the error code), when it was. */
  reason?: string;
}

/**
 * Puts a pack of the optimizer's cache into the staging folder. A hard link costs no time or space and
 * the staged file is the cache entry itself, so nothing may write it in place (the entry is read-only).
 * When linking fails (another volume, a file system without hard links, a permission), the pack is
 * copied atomically instead, and the reason is returned for the log.
 */
export const placeCachedPack = async (
  entry: WorkshopStagingPlanEntry,
  signal?: AbortSignal,
  onBytesCopied?: (bytesCopied: number) => void,
): Promise<CachedPackPlacement> => {
  const native = await placeWorkshopStagingCachedPack(
    entry.sourcePath,
    entry.destinationPath,
    entry.sourceSize,
    entry.sourceMtimeMs,
    signal,
    onBytesCopied,
  );
  if (native !== undefined) {
    return { method: native.method, ...(native.reason ? { reason: native.reason } : {}) };
  }
  const temporaryPath = nodePath.join(
    nodePath.dirname(entry.destinationPath),
    `.${nodePath.basename(entry.destinationPath)}.${randomUUID()}.tmp`,
  );
  try {
    await fs.promises.link(entry.sourcePath, temporaryPath);
  } catch (error) {
    const reason = (error as NodeJS.ErrnoException).code ?? (error instanceof Error ? error.message : String(error));
    await copyFileAtomically(entry, signal, onBytesCopied);
    return { method: "copy", reason };
  }

  try {
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
    try {
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== "EEXIST" && code !== "EPERM" && code !== "ENOTEMPTY" && code !== "EISDIR" && code !== "ENOTDIR") {
        throw error;
      }
      await removeDestination(entry.destinationPath);
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    }
  } finally {
    await fs.promises.rm(temporaryPath, { force: true }).catch(() => undefined);
  }

  return { method: "hard link" };
};

const createSymlinkAtomically = async (entry: WorkshopStagingPlanEntry, signal?: AbortSignal) => {
  const native = await createWorkshopStagingSymlink(nodePath.resolve(entry.sourcePath), entry.destinationPath, signal);
  if (native !== undefined) return;
  const temporaryPath = nodePath.join(
    nodePath.dirname(entry.destinationPath),
    `.${nodePath.basename(entry.destinationPath)}.${randomUUID()}.tmp`,
  );
  try {
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
    await fs.promises.symlink(nodePath.resolve(entry.sourcePath), temporaryPath, "file");
    throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
    try {
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException).code;
      if (code !== "EEXIST" && code !== "EPERM" && code !== "ENOTEMPTY" && code !== "EISDIR" && code !== "ENOTDIR") {
        throw error;
      }
      throwIfStagingAborted(signal, nodePath.dirname(entry.destinationPath));
      await removeDestination(entry.destinationPath);
      await fs.promises.rename(temporaryPath, entry.destinationPath);
    }
  } finally {
    await fs.promises.rm(temporaryPath, { force: true }).catch(() => undefined);
  }
};

const uniqueWarnings = (warnings: Iterable<string>) => {
  const seen = new Set<string>();
  return [...warnings].filter((warning) => {
    if (seen.has(warning)) return false;
    seen.add(warning);
    return true;
  });
};

const defaultWorkshopStagingCompressionRunner = async (
  packPath: string,
  options: WorkshopStagingCompressionRunnerOptions & {
    vanillaCsv?: string;
    vanillaRecords?: Map<string, VanillaCompressionExtensionRecord>;
  },
): Promise<WorkshopStagingCompressionResult> => {
  let analysisResult;
  try {
    analysisResult = await analyzeCompressionPacks([packPath], {
      codecs: options.codecs,
      vanillaCsv: options.vanillaCsv,
      vanillaRecords: options.vanillaRecords,
      isCanceled: () => options.signal?.aborted === true,
      onProgress: options.onProgress,
    });
  } catch (error) {
    if (options.signal?.aborted) throw error;
    return {
      name: nodePath.basename(packPath),
      status: "failed",
      success: false,
      compressedFileCount: 0,
      warnings: [error instanceof Error ? error.message : String(error)],
    };
  }

  if (analysisResult.status === "canceled") {
    throw new Error("Compression analysis canceled");
  }

  const analysis = analysisResult.packs[0];
  if (!analysis) {
    return {
      name: nodePath.basename(packPath),
      status: "failed",
      success: false,
      compressedFileCount: 0,
      warnings: [analysisResult.error || "The staged pack could not be analyzed."],
    };
  }

  const hasEligibleFile = analysis.fileResults.some(
    (file) =>
      file.status === "accepted" && !!file.selectedCodec && (options.includeRigidModelV2 || !file.isRigidModelV2),
  );
  if (analysis.errorCount > 0 && !hasEligibleFile) {
    const firstFileError = analysis.fileResults.find((file) => file.error)?.error;
    return {
      name: nodePath.basename(packPath),
      status: "failed",
      success: false,
      compressedFileCount: 0,
      warnings: [analysis.errors[0] || firstFileError || "All eligible file compression checks failed."],
    };
  }

  const result = await compressStagedPack(packPath, analysis, {
    includeRigidModelV2: options.includeRigidModelV2,
    codecs: options.codecs,
    signal: options.signal,
    onProgress: options.onProgress,
  });
  return {
    name: nodePath.basename(packPath),
    status: result.status,
    success: result.success,
    compressedFileCount: result.compressedFileCount,
    originalSize: result.originalSize,
    compressedSize: result.compressedSize,
    warnings:
      result.status === "failed" ? [result.error || analysis.errors[0] || "Staged pack compression failed."] : [],
  };
};

const normalizeCompressionResult = (
  name: string,
  result: CompressStagedPackResult | WorkshopStagingCompressionResult,
): WorkshopStagingCompressionResult => {
  const warnings = "warnings" in result && Array.isArray(result.warnings) ? result.warnings : [];
  const status: WorkshopStagingCompressionStatus =
    result.success && (result.status === "compressed" || result.status === "noEligibleFiles")
      ? result.status
      : "failed";
  const error = "error" in result ? result.error : undefined;
  return {
    name,
    status,
    success: status !== "failed" && result.success,
    compressedFileCount: result.compressedFileCount || 0,
    originalSize: result.originalSize,
    compressedSize: result.compressedSize,
    warnings: status === "failed" ? uniqueWarnings([...warnings, ...(error ? [error] : [])]) : [],
  };
};

interface WorkshopStagingExecutionResult {
  compressionResults: WorkshopStagingCompressionResult[];
  compressionWarnings: string[];
  compressionByName: Map<string, WorkshopStagingCompressionResult>;
  /** Entries whose copy/symlink (and optional compression) reached a checkpoint boundary. */
  completedEntries: Set<string>;
  /** Optimizer key of every destination that holds an optimized result. */
  optimizerKeys: Map<string, string>;
  optimizerResults: WorkshopStagingOptimizerOutcome[];
  optimizerFailures: { name: string; message: string }[];
  /** The run's overall progress, for updates sent outside the execution (checkpoints). */
  progress?: () => Pick<WorkshopStagingProgress, "fraction" | "modsDone" | "modsTotal">;
}

const ensureRegularDestinationAfterCompressionFailure = async (entry: WorkshopStagingPlanEntry) => {
  try {
    const stats = await inspectStagingPath(entry.destinationPath, false);
    if (!stats) throw new Error("the staged destination is missing");
    if (stats.isSymbolicLink() || !stats.isFile()) {
      throw new Error("the destination is no longer a regular file");
    }
  } catch (error) {
    throw new WorkshopModStagingError(
      "STAGING_FAILED",
      `Compression failed for ${entry.name}, and its staged destination could not be preserved: ${
        error instanceof Error ? error.message : String(error)
      }`,
      { destinationPath: entry.destinationPath },
    );
  }
};

const executeWorkshopStagingPlan = async (
  plan: WorkshopStagingPlan,
  options: StageWorkshopModsOptions,
  onCheckpoint?: (execution: WorkshopStagingExecutionResult) => Promise<void>,
): Promise<WorkshopStagingExecutionResult> => {
  const compressionResults: WorkshopStagingCompressionResult[] = [];
  const compressionWarnings = [...plan.compressionWarnings];
  const compressionByName = new Map<string, WorkshopStagingCompressionResult>();
  const completedEntries = new Set<string>();
  const optimizerKeys = new Map<string, string>();
  const optimizerResults: WorkshopStagingOptimizerOutcome[] = [];
  const optimizerFailures: { name: string; message: string }[] = [];
  const execution: WorkshopStagingExecutionResult = {
    compressionResults,
    compressionWarnings,
    compressionByName,
    completedEntries,
    optimizerKeys,
    optimizerResults,
    optimizerFailures,
  };

  if (plan.staleOutputPaths.length > 0) {
    await ensureStagingDirectory(plan.destinationPath);
    for (const [index, staleOutputPath] of plan.staleOutputPaths.entries()) {
      throwIfStagingAborted(options.signal, plan.destinationPath);
      reportWorkshopProgress(options.onProgress, {
        phase: "pruning",
        current: index,
        total: plan.staleOutputPaths.length,
        modName: nodePath.basename(staleOutputPath),
        message: `Removing stale Workshop output ${nodePath.basename(staleOutputPath)}`,
      });
      await removeDestination(staleOutputPath);
      reportWorkshopProgress(options.onProgress, {
        phase: "pruning",
        current: index + 1,
        total: plan.staleOutputPaths.length,
        modName: nodePath.basename(staleOutputPath),
      });
    }
  }

  if (plan.entries.length === 0) return execution;
  await ensureStagingDirectory(plan.destinationPath);
  const optimizing = (entry: WorkshopStagingPlanEntry) =>
    !!entry.optimizerPlan && !!options.optimizer && !options.skipOptimizationSignal?.aborted;
  const kindOf = (entry: WorkshopStagingPlanEntry): StagingModKind =>
    entry.action !== "copy"
      ? "copy"
      : optimizing(entry)
        ? entry.optimizerPlan?.cached
          ? "restore"
          : "optimize"
        : plan.compressMods
          ? "copy-compress"
          : "copy";
  const progressModel = new StagingProgressModel(
    plan.entries.map((entry) => {
      const kind = kindOf(entry);
      return {
        name: entry.name,
        kind,
        weight: entry.action === "unchanged" ? 0 : estimateStagingWeight(kind, entry.sourceSize),
      };
    }),
  );
  execution.progress = () => ({
    fraction: progressModel.overall(),
    modsDone: progressModel.doneCount,
    modsTotal: progressModel.workCount,
  });
  // Every update carries the overall progress, which only grows and counts the mods that have work.
  const emit = (progress: WorkshopStagingProgress, phase?: StagingPhaseKey, within = 0) => {
    const fraction =
      phase && progress.modName ? progressModel.update(progress.modName, phase, within) : progressModel.overall();
    reportWorkshopProgress(options.onProgress, {
      ...progress,
      fraction,
      modsDone: progressModel.doneCount,
      modsTotal: progressModel.workCount,
    });
  };
  const finishEntry = (entry: WorkshopStagingPlanEntry) => {
    progressModel.complete(entry.name);
    completedEntries.add(comparableName(entry.name));
  };
  for (const entry of plan.entries) {
    throwIfStagingAborted(options.signal, plan.destinationPath);
    const completedCount = completedEntries.size;
    emit({
      phase: "copying",
      current: completedCount,
      total: plan.entries.length,
      modName: entry.name,
      message: entry.action === "unchanged" ? `Using cached ${entry.name}` : `Copying ${entry.name}`,
    });

    if (entry.action === "unchanged") {
      finishEntry(entry);
      await onCheckpoint?.(execution);
      emit({
        phase: "copying",
        current: completedEntries.size,
        total: plan.entries.length,
        modName: entry.name,
      });
      throwIfStagingAborted(options.signal, plan.destinationPath);
      continue;
    }
    if (entry.action === "copy") {
      const compressPackInPlace = async (packPath: string): Promise<WorkshopStagingCompressionResult> => {
        let compressionResult: WorkshopStagingCompressionResult;
        try {
          const onCompressionProgress = (progress: CompressionAnalysisProgress) =>
            emit(
              {
                phase: "compressing",
                current: completedEntries.size,
                total: plan.entries.length,
                modName: entry.name,
                fileIndex: progress.fileIndex,
                fileCount: progress.fileCount,
                message: progress.message || progress.fileName,
              },
              "compressing",
              (progress.fileCount ?? 0) > 0 ? (progress.fileIndex ?? 0) / (progress.fileCount ?? 1) : 0,
            );
          const rawResult = options.compressionRunner
            ? await options.compressionRunner(packPath, {
                includeRigidModelV2: plan.includeRigidModelV2,
                codecs: options.compressionCodecs,
                signal: options.signal,
                onProgress: onCompressionProgress,
              })
            : await defaultWorkshopStagingCompressionRunner(packPath, {
                includeRigidModelV2: plan.includeRigidModelV2,
                codecs: options.compressionCodecs,
                vanillaCsv: options.compressionVanillaCsv,
                vanillaRecords: options.compressionVanillaRecords,
                signal: options.signal,
                onProgress: onCompressionProgress,
              });
          compressionResult = normalizeCompressionResult(entry.name, rawResult);
        } catch (error) {
          if (options.signal?.aborted) throw error;
          compressionResult = {
            name: entry.name,
            status: "failed",
            success: false,
            compressedFileCount: 0,
            warnings: [error instanceof Error ? error.message : String(error)],
          };
        }
        return compressionResult;
      };

      let optimizedPackPath: string | undefined;
      let readyOutcome: WorkshopStagingOptimizerOutcome | undefined;
      if (entry.optimizerPlan && options.optimizer && !options.skipOptimizationSignal?.aborted) {
        const outcome = await options.optimizer.produce(
          { name: entry.name, path: entry.sourcePath, sourceFingerprint: entry.sourceFingerprint },
          entry.optimizerPlan,
          {
            signal: options.signal,
            skipSignal: options.skipOptimizationSignal,
            compress: compressPackInPlace,
            onProgress: (progress) =>
              emit(
                {
                  phase: "optimizing",
                  current: completedEntries.size,
                  total: plan.entries.length,
                  modName: entry.name,
                  message: progress.fromCache ? `Using optimized ${entry.name}` : progress.stage,
                  ...(progress.fromCache ? { fromCache: true } : {}),
                },
                "optimizing",
                progress.fraction ?? 0,
              ),
          },
        );
        throwIfStagingAborted(options.signal, plan.destinationPath);
        if (outcome.status === "ready") {
          optimizedPackPath = outcome.packPath;
          readyOutcome = {
            name: entry.name,
            status: outcome.fromCache ? "restored" : "optimized",
            reportPath: outcome.reportPath,
            ...(outcome.summary ? { summary: outcome.summary } : {}),
          };
          optimizerResults.push(readyOutcome);
          compressionWarnings.push(...outcome.warnings.map((warning) => `${entry.name}: ${warning}`));
        } else if (outcome.status === "failed") {
          optimizerResults.push({ name: entry.name, status: "failed", message: outcome.message });
          compressionWarnings.push(...outcome.warnings.map((warning) => `${entry.name}: ${warning}`));
          optimizerFailures.push({ name: entry.name, message: outcome.message });
        } else {
          optimizerResults.push({ name: entry.name, status: "skipped" });
        }
        if (outcome.status !== "ready")
          progressModel.changeKind(entry.name, plan.compressMods ? "copy-compress" : "copy");
      }

      if (optimizedPackPath) {
        const optimizedStats = await inspectStagingPath(optimizedPackPath, true);
        if (!optimizedStats) {
          const error = new Error(`ENOENT: no such file or directory, stat '${optimizedPackPath}'`);
          (error as NodeJS.ErrnoException).code = "ENOENT";
          throw error;
        }
        emit(
          {
            phase: "copying",
            current: completedEntries.size,
            total: plan.entries.length,
            modName: entry.name,
            message: `Linking optimized ${entry.name}`,
          },
          "copying",
          0,
        );
        const placement = await placeCachedPack(
          { ...entry, sourcePath: optimizedPackPath, sourceSize: optimizedStats.size },
          options.signal,
          (bytesCopied) =>
            emit(
              {
                phase: "copying",
                current: completedEntries.size,
                total: plan.entries.length,
                modName: entry.name,
                bytesCopied,
                totalBytes: optimizedStats.size,
              },
              "copying",
              optimizedStats.size > 0 ? bytesCopied / optimizedStats.size : 1,
            ),
        );
        if (readyOutcome) {
          readyOutcome.placement = placement.method;
          if (placement.reason) readyOutcome.placementReason = placement.reason;
        }
        const optimizedResult: WorkshopStagingCompressionResult = {
          name: entry.name,
          status: "compressed",
          success: true,
          compressedFileCount: 0,
          warnings: [],
        };
        compressionResults.push(optimizedResult);
        compressionByName.set(comparableName(entry.name), optimizedResult);
        optimizerKeys.set(comparableName(entry.name), entry.optimizerPlan!.key);
      } else {
        await copyFileAtomically(entry, options.signal, (bytesCopied) =>
          emit(
            {
              phase: "copying",
              current: completedEntries.size,
              total: plan.entries.length,
              modName: entry.name,
              bytesCopied,
              totalBytes: entry.sourceSize,
            },
            "copying",
            entry.sourceSize > 0 ? bytesCopied / entry.sourceSize : 1,
          ),
        );
        if (plan.compressMods) {
          emit(
            {
              phase: "compressing",
              current: completedEntries.size,
              total: plan.entries.length,
              modName: entry.name,
              message: `Compressing ${entry.name}`,
            },
            "compressing",
            0,
          );
          const compressionResult = await compressPackInPlace(entry.destinationPath);
          compressionResults.push(compressionResult);
          compressionByName.set(comparableName(entry.name), compressionResult);
          compressionWarnings.push(...compressionResult.warnings.map((warning) => `${entry.name}: ${warning}`));
          if (compressionResult.status === "failed") {
            // A failed compressor is retryable, but only when its rollback guarantees that the
            // freshly copied uncompressed destination still exists.
            await ensureRegularDestinationAfterCompressionFailure(entry);
          }
        }
      }
      finishEntry(entry);
      await onCheckpoint?.(execution);
      emit({
        phase: "copying",
        current: completedEntries.size,
        total: plan.entries.length,
        modName: entry.name,
      });
      throwIfStagingAborted(options.signal, plan.destinationPath);
      continue;
    }

    await createSymlinkAtomically(entry, options.signal);
    finishEntry(entry);
    await onCheckpoint?.(execution);
    emit({
      phase: "copying",
      current: completedEntries.size,
      total: plan.entries.length,
      modName: entry.name,
    });
    throwIfStagingAborted(options.signal, plan.destinationPath);
  }
  execution.compressionWarnings = uniqueWarnings(compressionWarnings);
  return execution;
};

const writePlanManifest = async (
  plan: WorkshopStagingPlan,
  execution: WorkshopStagingExecutionResult,
): Promise<string[]> => {
  if (plan.mode !== "copy") return [];

  const warnings: string[] = [];
  const previous = await readWorkshopStagingManifest(plan.manifestPath);
  if (previous.warning) warnings.push(previous.warning);
  const policy: WorkshopStagingManifestPolicy = {
    id: WORKSHOP_MOD_STAGING_POLICY_ID,
    mode: plan.mode,
    compressMods: plan.compressMods,
    includeRigidModelV2: plan.includeRigidModelV2,
    ...(plan.optimizerProfile ? { optimizerProfile: plan.optimizerProfile } : {}),
  };
  const entries: Record<string, WorkshopStagingManifestEntry> = {};

  for (const entry of plan.entries) {
    if (entry.action !== "unchanged" && !execution.completedEntries.has(comparableName(entry.name))) continue;
    let destinationStats: WorkshopStagingStats;
    try {
      const inspected = await inspectStagingPath(entry.destinationPath, false);
      if (!inspected) throw new Error("destination is missing");
      destinationStats = inspected;
    } catch (error) {
      warnings.push(
        `Unable to record Workshop staging cache for ${entry.name}: ${error instanceof Error ? error.message : String(error)}`,
      );
      continue;
    }
    if (destinationStats.isSymbolicLink() || !destinationStats.isFile()) {
      warnings.push(`Unable to record Workshop staging cache for ${entry.name}: destination is not a regular file.`);
      continue;
    }

    const compressionResult = execution.compressionByName.get(comparableName(entry.name));
    let optimizerKey = execution.optimizerKeys.get(comparableName(entry.name));
    if (entry.action === "unchanged" && !optimizerKey) optimizerKey = entry.optimizerPlan?.key;
    let compressionStatus: WorkshopStagingManifestEntry["compressionStatus"];
    if (plan.compressMods) {
      if (compressionResult?.status === "compressed") compressionStatus = "compressed";
      else if (compressionResult?.status === "noEligibleFiles") compressionStatus = "noEligibleFiles";
      else {
        const previousEntry = manifestEntryFor(previous.manifest, entry.name);
        if (entry.action === "unchanged" && previousEntry && previousEntry.compressed) {
          compressionStatus = "compressed";
        } else if (entry.action === "unchanged" && previousEntry) {
          compressionStatus = previousEntry.compressionStatus;
        } else {
          // A failed compression is intentionally absent from the new manifest. The next launch
          // will copy and retry rather than accepting an uncompressed result as a cache hit.
          continue;
        }
      }
    } else {
      compressionStatus = "notRequested";
    }

    entries[comparableName(entry.name)] = {
      name: entry.name,
      sourcePath: entry.sourcePath,
      sourceFingerprint: entry.sourceFingerprint,
      destinationFingerprint: fingerprintForStats(destinationStats),
      compressed: compressionStatus === "compressed",
      compressionStatus,
      ...(optimizerKey ? { optimizerKey } : {}),
    };
  }

  const manifest: WorkshopStagingManifest = {
    version: WORKSHOP_MOD_STAGING_MANIFEST_VERSION,
    policy,
    entries,
  };
  try {
    await ensureStagingDirectory(plan.destinationPath);
    await writeWorkshopStagingManifestAtomically(plan.manifestPath, manifest);
  } catch (error) {
    warnings.push(
      `Unable to persist Workshop staging manifest ${plan.manifestPath}: ${
        error instanceof Error ? error.message : String(error)
      }`,
    );
  }
  return uniqueWarnings(warnings);
};

export const stageWorkshopMods = async (options: StageWorkshopModsOptions): Promise<WorkshopStagingResult> => {
  let plan: WorkshopStagingPlan;
  try {
    plan = await buildWorkshopStagingPlan(options);
  } catch (error) {
    if (options.signal?.aborted || (error instanceof WorkshopModStagingError && error.code === "CANCELED")) {
      reportWorkshopProgress(options.onProgress, {
        phase: "canceled",
        current: 0,
        total: 0,
        message: "Workshop mod staging canceled",
      });
      if (error instanceof WorkshopModStagingError && error.code === "CANCELED") throw error;
      throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.", {
        destinationPath: nodePath.join(options.gameFolder, WORKSHOP_MOD_STAGING_FOLDER),
      });
    }
    if (error instanceof WorkshopModStagingError) throw error;
    const destinationPath = nodePath.join(options.gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
    throw new WorkshopModStagingError(
      "STAGING_FAILED",
      `Failed to prepare Workshop mod staging in ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }
  throwIfStagingAborted(options.signal, plan.destinationPath);
  if (plan.requiredBytes > plan.availableBytes) {
    throw new WorkshopModStagingError(
      "INSUFFICIENT_SPACE",
      `Not enough free space for Workshop mod staging: ${plan.requiredBytes} bytes required, ${plan.availableBytes} bytes available.`,
      {
        requiredBytes: plan.requiredBytes,
        availableBytes: plan.availableBytes,
        destinationPath: plan.destinationPath,
      },
    );
  }

  let execution: WorkshopStagingExecutionResult = {
    compressionResults: [],
    compressionWarnings: [...plan.compressionWarnings],
    compressionByName: new Map(),
    completedEntries: new Set(),
    optimizerKeys: new Map(),
    optimizerResults: [],
    optimizerFailures: [],
  };
  let latestExecution = execution;
  try {
    if (plan.entries.length > 0 || plan.recreateDestination || plan.staleOutputPaths.length > 0) {
      execution = await executeWorkshopStagingPlan(plan, options, async (checkpoint) => {
        latestExecution = checkpoint;
        reportWorkshopProgress(options.onProgress, {
          phase: "checkpointing",
          current: checkpoint.completedEntries.size,
          total: plan.entries.length,
          message: "Saving Workshop staging checkpoint",
          ...checkpoint.progress?.(),
        });
        checkpoint.compressionWarnings.push(...(await writePlanManifest(plan, checkpoint)));
      });
      execution.compressionWarnings.push(...(await writePlanManifest(plan, execution)));
      execution.compressionWarnings = uniqueWarnings(execution.compressionWarnings);
      reportWorkshopProgress(options.onProgress, {
        phase: "completed",
        current: execution.completedEntries.size,
        total: plan.entries.length,
        message: "Workshop mod staging complete",
      });
    }
  } catch (error) {
    if (error instanceof WorkshopModStagingError && error.code === "CANCELED") {
      reportWorkshopProgress(options.onProgress, {
        phase: "canceled",
        current: latestExecution.completedEntries.size,
        total: plan.entries.length,
        message: "Workshop mod staging canceled",
      });
      throw error;
    }
    if (options.signal?.aborted) {
      reportWorkshopProgress(options.onProgress, {
        phase: "canceled",
        current: latestExecution.completedEntries.size,
        total: plan.entries.length,
        message: "Workshop mod staging canceled",
      });
      throw new WorkshopModStagingError("CANCELED", "Workshop mod staging was canceled.", {
        destinationPath: plan.destinationPath,
      });
    }
    if (error instanceof WorkshopModStagingError) throw error;
    throw new WorkshopModStagingError(
      "STAGING_FAILED",
      `Failed to stage Workshop mods in ${plan.destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath: plan.destinationPath },
    );
  }

  return {
    ...plan,
    changedEntries: plan.entries.filter((entry) => entry.action !== "unchanged"),
    compressionResults: execution.compressionResults,
    compressionWarnings: execution.compressionWarnings,
    optimizerResults: execution.optimizerResults,
  };
};

export const cleanupWorkshopModStaging = async (gameFolder: string): Promise<boolean> => {
  const destinationPath = nodePath.join(gameFolder, WORKSHOP_MOD_STAGING_FOLDER);
  try {
    const removed = await cleanupWorkshopStagingRoot(destinationPath);
    if (removed !== undefined) return removed;
  } catch (error) {
    throw new WorkshopModStagingError("CLEANUP_FAILED", error instanceof Error ? error.message : String(error), {
      destinationPath,
    });
  }
  try {
    const stats = await inspectStagingPath(destinationPath, false);
    if (!stats) return false;
    if (stats.isSymbolicLink() || !stats.isDirectory()) {
      throw new WorkshopModStagingError(
        "CLEANUP_FAILED",
        `Refusing to remove a non-directory Workshop staging destination: ${destinationPath}`,
        { destinationPath },
      );
    }
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ENOENT") return false;
    if (error instanceof WorkshopModStagingError) throw error;
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Unable to inspect Workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }

  try {
    await fs.promises.rm(destinationPath, { recursive: true, force: true });
    return true;
  } catch (error) {
    throw new WorkshopModStagingError(
      "CLEANUP_FAILED",
      `Unable to clean Workshop staging destination ${destinationPath}: ${error instanceof Error ? error.message : String(error)}`,
      { destinationPath },
    );
  }
};
