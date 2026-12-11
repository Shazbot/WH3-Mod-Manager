import * as nodePath from "node:path";
import * as fs from "node:fs";
import { app } from "electron";

import appData from "../appData";
import { createMainCommands } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import { WORKSHOP_OPTIMIZED_MODS_FOLDER } from "../utility/workshopModStaging";
import { NativeOptimizerCache, NativeWorkshopOptimizer, type CreateNativeOptimizerOptions, type OptimizerCacheApi, type WorkshopOptimizerEnabledMod } from "./nativeOptimizer";
import type { OptimizerBackgroundJoin } from "./background";
import type { WorkshopStagingOptimizer } from "../utility/workshopModStaging";
import type { WorkshopOptimizerOptions } from "./options";
import { getVanillaPackFilesCachePath } from "../vanillaPackFilesCache";
import { resolveWh3AssetHostExecutablePath } from "../wh3AssetHostSetup";
import { toUtf16Units } from "../utility/launchIoNative";
import { getVanillaPackPathsFor } from "../utility/vanillaPackPaths";

export { WORKSHOP_OPTIMIZED_MODS_FOLDER };
export type { OptimizerBackgroundJoin } from "./background";
export type { WorkshopOptimizerEnabledMod } from "./nativeOptimizer";
export type { OptimizerCacheApi } from "./nativeOptimizer";

const caches = new Map<string, OptimizerCacheApi>();
const comparable = (path: string) => nodePath.resolve(path).toLowerCase();
export const isWorkshopOptimizerNativeAvailable = () => {
  try { return !!getNativeBinding(); } catch { return false; }
};
export { getNativeUnavailableReason };

export const getWorkshopOptimizerCache = (gameFolder: string): OptimizerCacheApi => {
  const key = comparable(gameFolder);
  let cache = caches.get(key);
  if (!cache) {
    cache = new NativeOptimizerCache(gameFolder);
    caches.set(key, cache);
  }
  return cache;
};
let legacyCacheChecked = false;
export const removeLegacyOptimizerCacheOnce = async (): Promise<void> => {
  if (legacyCacheChecked) return;
  legacyCacheChecked = true;
  if (!isWorkshopOptimizerNativeAvailable()) return;
  try {
  if (await createMainCommands().workshopOptimizerCacheRemoveLegacy({ userDataUnits: toUtf16Units(app.getPath("userData")) }))
      console.log("Optimizer: removed the old optimized mods cache from the app data folder (it is not migrated).");
  } catch (error) {
    console.warn("Optimizer: could not remove the old optimized mods cache:", error);
  }
};
export const getBundledSchemaPath = () => nodePath.join(__dirname, "../schema/schema_wh3.json.zst");

export interface CreateWorkshopModOptimizerOptions {
  cache: OptimizerCacheApi;
  loadOrder: readonly WorkshopOptimizerEnabledMod[];
  dataFolder: string;
  lowPriority?: boolean;
  optimizerOptions?: WorkshopOptimizerOptions;
  compressRigidModels?: boolean;
  background?: OptimizerBackgroundJoin;
  onHostStarted?: (pid: number | undefined) => void;
  log?: (message: string) => void;
}

export const createWorkshopModOptimizer = (options: CreateWorkshopModOptimizerOptions): NativeWorkshopOptimizer | undefined => {
  if (!isWorkshopOptimizerNativeAvailable()) return undefined;
  let hostExecutablePath: string;
  try { hostExecutablePath = resolveWh3AssetHostExecutablePath(); }
  catch (error) { console.warn("Mod optimizer unavailable:", error); return undefined; }
  const vanillaFileIndexPath = getVanillaPackFilesCachePath();
  if (!vanillaFileIndexPath) return undefined;
  const schemaPath = getBundledSchemaPath();
  return new NativeWorkshopOptimizer({
    cache: options.cache,
    loadOrder: options.loadOrder,
    dataFolder: options.dataFolder,
    hostExecutablePath,
    vanillaPackNames: getVanillaPackPathsFor(appData.currentGame, options.dataFolder, appData.allVanillaPackNames)
      .map((packPath) => nodePath.relative(options.dataFolder, packPath)),
    schemaPath: fs.existsSync(schemaPath) ? schemaPath : undefined,
    lowPriority: options.lowPriority,
    optimizerOptions: options.optimizerOptions,
    compressRigidModels: options.compressRigidModels ?? appData.isRigidModelV2CompressionEnabled,
    background: options.background,
    log: options.log ?? ((message) => console.log(`[optimizer] ${message}`)),
  });
};

export const computeNativeGameIdentity = async (): Promise<string> => {
  const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
  if (!dataFolder || !isWorkshopOptimizerNativeAvailable()) return "";
  return createMainCommands().workshopOptimizerGameIdentity({
    dataFolderUnits: units(dataFolder),
    packNames: getVanillaPackPathsFor(appData.currentGame, dataFolder, appData.allVanillaPackNames)
      .map((packPath) => nodePath.relative(dataFolder, packPath)),
  });
};

export const inspectWorkshopOptimizerPacks = async (paths: string[]): Promise<boolean[]> => {
  if (!paths.length || !isWorkshopOptimizerNativeAvailable()) return paths.map(() => false);
  return createMainCommands().workshopOptimizerInspect({ pathsUnits: paths.map(units) });
};

export const resetWorkshopOptimizerSessions = async (): Promise<void> => {
  if (!isWorkshopOptimizerNativeAvailable()) return;
  try { await createMainCommands().workshopOptimizerReset({}); }
  catch (error) { console.warn("Could not reset workshop optimizer sessions:", error); }
};

export const packHasOptimizableVisuals = async (packPath: string): Promise<boolean> =>
  (await inspectWorkshopOptimizerPacks([packPath]))[0] ?? false;

const units = toUtf16Units;

const formatBytes = (bytes: number) => {
  if (bytes >= 1024 ** 3) return `${(bytes / 1024 ** 3).toFixed(1)} GB`;
  if (bytes >= 1024 ** 2) return `${Math.round(bytes / 1024 ** 2)} MB`;
  return `${Math.max(1, Math.round(bytes / 1024))} KB`;
};

export const formatOptimizerHousekeepingLine = (result: Awaited<ReturnType<OptimizerCacheApi["housekeep"]>>) => {
  const reasonOrder = ["missing source", "expired", "over budget", "per-source cap", "orphan files"] as const;
  const parts = reasonOrder
    .map((reason) => [reason, result.removed[reason]] as const)
    .filter(([, value]) => (value.count ?? 0) > 0)
    .map(([reason, value]) => `${reason} ${value.count} (${formatBytes(value.bytes ?? 0)})`);
  if (parts.length === 0) return undefined;
  const count = Object.values(result.removed).reduce((total, value) => total + (value.count ?? 0), 0);
  const bytes = Object.values(result.removed).reduce((total, value) => total + (value.bytes ?? 0), 0);
  return `Optimizer cache housekeeping: removed ${count} item(s), ${formatBytes(bytes)}: ${parts.join(", ")}` +
    ((result.skipped ?? 0) > 0 ? `; ${result.skipped} in use, retried next time` : "");
};
