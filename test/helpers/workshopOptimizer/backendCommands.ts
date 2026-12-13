import type {
  WorkshopStagingOptimizerMod,
  WorkshopStagingOptimizerProgress,
} from "../legacyStaging/workshopModStaging";
import type { OptimizerModRecord } from "../legacyOptimizerBackground/logFormat";
import type { WorkshopOptimizerOptions } from "../../../src/workshopModOptimizer/options";

/**
 * The planned Rust command set of S20 (plan-16 "Plan changes after S20-A", audit section 11) as a TS interface.
 * The adapter `nativeOptimizer.ts` (S20-2) is written against this; the tests use the in-memory fake in
 * `legacyBackend.ts`. S20-2 moves the production interface into `src/` and types it from the generated bindings.
 * Paths are plain strings here; the real commands take UTF-16 units. Progress events (`workshop_optimizer_progress`,
 * `workshop_visual_check_progress`) arrive through the `onProgress` argument of the calls that emit them.
 */

export interface OptimizerEnabledModArgs {
  name: string;
  path: string;
  workshopId?: string;
  reqModIdToName?: [string, string][];
  dependencyPacks?: string[];
}

export interface OptimizerOpenArgs {
  /** TS-named handle; reopening the same id replaces it; the backend keeps at most 4 (LRU). */
  handleId: string;
  gameFolder: string;
  /** Only tests and the S20-3 live run pass it; default `<gameFolder>/whmm_optimized_mods`. */
  cacheRoot?: string;
  dataFolder: string;
  hostExe: string;
  schemaPath?: string;
  userData: string;
  game: string;
  vanillaPackNames: string[];
  /** `vanillaCacheGeneration.capture()` of the TS side. */
  wvfcGeneration: number;
  options: WorkshopOptimizerOptions;
  compressRigidModels: boolean;
  lowPriority: boolean;
  parentPid?: number;
  loadOrder: OptimizerEnabledModArgs[];
}

export interface OptimizerCallLogs {
  logLines: string[];
  warnings: string[];
}

export interface OptimizerPlanResult extends OptimizerCallLogs {
  plan: { planId: string; key: string; cached: boolean } | null;
  record: OptimizerModRecord | null;
}

export type OptimizerProduceResult = OptimizerCallLogs & {
  record: OptimizerModRecord | null;
  result:
    | {
        status: "ready";
        packPath: string;
        fromCache: boolean;
        reportPath?: string;
        warnings: string[];
        summary?: Record<string, number>;
      }
    | { status: "skipped" }
    | { status: "failed"; message: string; warnings: string[] };
};

export interface OptimizerCacheInfo {
  size: number;
  entryCount: number;
  hasContents: boolean;
}

export interface OptimizerHousekeepingResult {
  removed: Record<string, { count: number; bytes: number }>;
  skipped: number;
}

export interface VisualCheckRunArgs {
  hostExe: string;
  dataFolder: string;
  schemaPath?: string;
  userData: string;
  reportsDir: string;
  tempDir: string;
  hostCacheDir: string;
  game: string;
  vanillaPackNames: string[];
  wvfcGeneration: number;
  modName: string;
  modPath: string;
  dependencyPackPaths: string[];
  parentPid?: number;
}

export interface OptimizerBackendCommands {
  /** `workshop_optimizer_open` */
  open(args: OptimizerOpenArgs): Promise<void>;
  /** `workshop_optimizer_prepare`; cancel by `signal` rejects with an AbortError. */
  prepare(handleId: string, mods: WorkshopStagingOptimizerMod[], signal?: AbortSignal): Promise<OptimizerCallLogs>;
  /** `workshop_optimizer_plan` */
  plan(handleId: string, mod: WorkshopStagingOptimizerMod, signal?: AbortSignal): Promise<OptimizerPlanResult>;
  /** `workshop_optimizer_restore`: the cache lookup only, for the background-join split. */
  restore(handleId: string, mod: WorkshopStagingOptimizerMod, planId: string): Promise<OptimizerProduceResult | null>;
  /**
   * `workshop_optimizer_produce {afterJoin}`. `signal` is the launch cancel, `skipSignal` the skip; an abort of the
   * first rejects with an AbortError, an abort of the second resolves `skipped`.
   */
  produce(
    handleId: string,
    mod: WorkshopStagingOptimizerMod,
    planId: string,
    options: {
      afterJoin: boolean;
      signal?: AbortSignal;
      skipSignal?: AbortSignal;
      onProgress: (progress: WorkshopStagingOptimizerProgress) => void;
    },
  ): Promise<OptimizerProduceResult>;
  /** `workshop_optimizer_close`: returns what the adapter mirrors for `getRecord` and `warnings`. */
  close(handleId: string): Promise<{
    records: Record<string, OptimizerModRecord>;
    warnings: string[];
  }>;
  /** `workshop_optimizer_reset` (beside `resetVisualsSessions`, D-RESET-RULE). */
  reset(): Promise<void>;

  cacheInfo(args: { gameFolder: string; cacheRoot?: string }): Promise<OptimizerCacheInfo>;
  cacheClear(args: { gameFolder: string; cacheRoot?: string }): Promise<void>;
  cacheHousekeep(args: { gameFolder: string; cacheRoot?: string }): Promise<OptimizerHousekeepingResult>;
  cacheUnpinAll(args: { gameFolder: string; cacheRoot?: string }): Promise<void>;
  cacheEvict(args: { gameFolder: string; cacheRoot?: string }): Promise<string[]>;
  cacheRemoveLegacy(args: { userData: string }): Promise<boolean>;

  gameIdentity(args: { dataFolder: string; packNames: string[] }): Promise<string>;
  inspect(args: { paths: string[] }): Promise<boolean[]>;

  visualCheckRun(
    args: VisualCheckRunArgs,
    options: { signal?: AbortSignal; onProgress: (progress: { stage: string; item?: string; fraction: number }) => void },
  ): Promise<
    | { status: "done"; report: Record<string, unknown> }
    | { status: "failed"; code: "HOST_MISSING" | "HOST_TOO_OLD" | "INDEX_FAILED" | "HOST_FAILED"; message: string }
    | { status: "canceled" }
  >;
}
