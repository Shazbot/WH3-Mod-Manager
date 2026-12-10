import * as nodePath from "node:path";

import type { WorkshopStagingOptimizerPlan } from "../../../src/utility/workshopModStaging";
import type { OptimizerModRecord } from "../../../src/workshopModOptimizer/logFormat";
import { WorkshopOptimizerCache, removeLegacyUserDataCache } from "../legacyOptimizer/cache";
import type { runHost } from "../legacyOptimizer/hostRunner";
import { WorkshopModOptimizer } from "../legacyOptimizer/optimizer";
import { computeGameIdentity, hashFileSha256, packHasOptimizableVisuals } from "../legacyOptimizer/packInspection";
import { runVisualAssetCheck } from "../legacyOptimizer/visualCheck";
import type {
  OptimizerBackendCommands,
  OptimizerCacheInfo,
  OptimizerCallLogs,
  OptimizerOpenArgs,
  OptimizerPlanResult,
  OptimizerProduceResult,
} from "./backendCommands";

/**
 * In-memory TS fake of the Rust commands, built on the frozen legacy copies of the optimizer code. Tests give it
 * the fake host (`makeFakeHost`, `makeScriptedHost`) and the stat and index seams; everything else is the old code,
 * so a surviving test that runs against this fake pins what the Rust implementation has to do.
 */
export interface LegacyBackendSeams {
  runHost: typeof runHost;
  statFile?: (path: string) => Promise<{ size: number; mtimeMs: number }>;
  hasVisualAssets?: (path: string) => Promise<boolean>;
  ensureVanillaIndex?: () => Promise<void>;
  /** Default: sha256 of the schema file, or "none". */
  schemaDigest?: () => Promise<string>;
  /** Default: the old identity over `packNames` in `dataFolder`. */
  gameIdentity?: () => Promise<string>;
  now?: () => number;
}

const MAX_HANDLES = 4;
const defaultCacheRoot = (gameFolder: string) => nodePath.join(gameFolder, "whmm_optimized_mods");

export const createLegacyBackend = (seams: LegacyBackendSeams): OptimizerBackendCommands => {
  interface Handle {
    optimizer: WorkshopModOptimizer;
    plans: Map<string, WorkshopStagingOptimizerPlan>;
    logLines: string[];
    lastWarnings: number;
    nextPlan: number;
    cache: WorkshopOptimizerCache;
  }
  const handles = new Map<string, Handle>();
  const caches = new Map<string, WorkshopOptimizerCache>();

  const cacheFor = (args: { gameFolder: string; cacheRoot?: string }) => {
    const root = args.cacheRoot ?? defaultCacheRoot(args.gameFolder);
    const key = nodePath.resolve(root).toLowerCase();
    let cache = caches.get(key);
    if (!cache) {
      cache = new WorkshopOptimizerCache({ root, now: seams.now });
      caches.set(key, cache);
    }
    return cache;
  };
  const handleFor = (handleId: string) => {
    const handle = handles.get(handleId);
    if (!handle) throw new Error(`The optimizer handle ${handleId} is not open.`);
    // A lookup counts as use (LRU).
    handles.delete(handleId);
    handles.set(handleId, handle);
    return handle;
  };
  const drain = (handle: Handle): OptimizerCallLogs => {
    const logLines = handle.logLines.splice(0);
    const warnings = handle.optimizer.warnings.slice(handle.lastWarnings);
    handle.lastWarnings = handle.optimizer.warnings.length;
    return { logLines, warnings };
  };
  const recordOf = (handle: Handle, path: string): OptimizerModRecord | null => {
    const record = handle.optimizer.getRecord(path);
    return record ? { ...record } : null;
  };

  return {
    async open(args: OptimizerOpenArgs) {
      handles.delete(args.handleId);
      const cache = cacheFor(args);
      const logLines: string[] = [];
      const optimizer = new WorkshopModOptimizer({
        cache,
        hostExecutablePath: args.hostExe,
        vanillaFileIndexPath: nodePath.join(args.userData, "vanilla-pack-files-cache.bin"),
        ensureVanillaIndex: seams.ensureVanillaIndex ?? (async () => undefined),
        gameDataFolder: args.dataFolder,
        dbSchemaPath: args.schemaPath,
        gameIdentity:
          seams.gameIdentity ??
          (() =>
            computeGameIdentity(
              args.vanillaPackNames.map((name) => nodePath.join(args.dataFolder, name)),
            )),
        schemaDigest:
          seams.schemaDigest ?? (async () => (args.schemaPath ? hashFileSha256(args.schemaPath) : "none")),
        compressRigidModels: args.compressRigidModels,
        options: args.options,
        loadOrder: args.loadOrder,
        hasVisualAssets: seams.hasVisualAssets ?? packHasOptimizableVisuals,
        parentProcessId: args.parentPid,
        runHost: seams.runHost,
        statFile: seams.statFile,
        log: (message) => logLines.push(message),
        lowPriority: args.lowPriority,
      });
      handles.set(args.handleId, { optimizer, plans: new Map(), logLines, lastWarnings: 0, nextPlan: 1, cache });
      while (handles.size > MAX_HANDLES) handles.delete(handles.keys().next().value as string);
    },

    async prepare(handleId, mods, signal) {
      const handle = handleFor(handleId);
      await handle.optimizer.prepare(mods, signal);
      return drain(handle);
    },

    async plan(handleId, mod, signal): Promise<OptimizerPlanResult> {
      const handle = handleFor(handleId);
      const plan = await handle.optimizer.plan(mod, signal);
      let result: OptimizerPlanResult["plan"] = null;
      if (plan) {
        const planId = `plan-${handle.nextPlan++}`;
        handle.plans.set(planId, plan);
        result = { planId, key: plan.key, cached: !!plan.cached };
      }
      return { plan: result, ...drain(handle), record: recordOf(handle, mod.path) };
    },

    async restore(handleId, mod, planId) {
      const handle = handleFor(handleId);
      const plan = handle.plans.get(planId);
      if (!plan) return null;
      const hit = await handle.cache.lookup(plan.key);
      if (!hit) return null;
      return {
        result: {
          status: "ready",
          packPath: hit.packPath,
          fromCache: true,
          reportPath: handle.cache.reportPathFor(mod.name),
          warnings: [],
          summary: hit.meta.summary as never,
        },
        ...drain(handle),
        record: recordOf(handle, mod.path),
      };
    },

    async produce(handleId, mod, planId, options): Promise<OptimizerProduceResult> {
      const handle = handleFor(handleId);
      const plan = handle.plans.get(planId) ?? ({ key: planId, cached: false } as WorkshopStagingOptimizerPlan);
      if (options.afterJoin && (await handle.cache.lookup(plan.key))) {
        handle.optimizer.recordFor(mod.path).joinedBackground = true;
      }
      const result = await handle.optimizer.produce(mod, plan, {
        signal: options.signal,
        skipSignal: options.skipSignal,
        compress: async () => {
          throw new Error("compress is not part of the backend commands");
        },
        onProgress: options.onProgress,
      });
      return { result: result as OptimizerProduceResult["result"], ...drain(handle), record: recordOf(handle, mod.path) };
    },

    async close(handleId) {
      const handle = handles.get(handleId);
      handles.delete(handleId);
      if (!handle) return { records: {}, warnings: [] };
      return { records: Object.fromEntries(handle.optimizer.records), warnings: [...handle.optimizer.warnings] };
    },

    async reset() {
      handles.clear();
    },

    async cacheInfo(args): Promise<OptimizerCacheInfo> {
      return cacheFor(args).getInfo();
    },
    async cacheClear(args) {
      await cacheFor(args).clear();
    },
    async cacheHousekeep(args) {
      return (await cacheFor(args).housekeep()) as never;
    },
    async cacheUnpinAll(args) {
      cacheFor(args).unpinAll();
    },
    async cacheEvict(args) {
      return cacheFor(args).evict();
    },
    async cacheRemoveLegacy(args) {
      return removeLegacyUserDataCache(args.userData);
    },

    async gameIdentity(args) {
      return computeGameIdentity(args.packNames.map((name) => nodePath.join(args.dataFolder, name)));
    },
    async inspect(args) {
      return Promise.all(args.paths.map((path) => (seams.hasVisualAssets ?? packHasOptimizableVisuals)(path)));
    },

    async visualCheckRun(args, options) {
      return runVisualAssetCheck(
        {
          hostExecutablePath: args.hostExe,
          vanillaFileIndexPath: nodePath.join(args.userData, "vanilla-pack-files-cache.bin"),
          gameDataFolder: args.dataFolder,
          reportsDirectory: args.reportsDir,
          tempDirectory: args.tempDir,
          hostCacheDirectory: args.hostCacheDir,
          dbSchemaPath: args.schemaPath,
          ensureVanillaIndex: seams.ensureVanillaIndex ?? (async () => undefined),
          parentProcessId: args.parentPid,
          runHost: seams.runHost,
          now: seams.now,
        },
        { name: args.modName, path: args.modPath },
        { dependencyPackPaths: args.dependencyPackPaths, signal: options.signal, onProgress: options.onProgress },
      ) as never;
    },
  };
};
