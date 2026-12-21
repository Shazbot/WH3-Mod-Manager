import * as nodePath from "node:path";
import { app } from "electron";

import appData from "../appData";
import { createMainCommands } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import { WORKSHOP_OPTIMIZED_MODS_FOLDER } from "../utility/workshopModStaging";
import { NativeOptimizerCache, type OptimizerCacheApi } from "./nativeOptimizer";
import { toUtf16Units } from "../utility/launchIoNative";

export { WORKSHOP_OPTIMIZED_MODS_FOLDER };
export type { OptimizerCacheApi } from "./nativeOptimizer";
export const getBundledSchemaPath = () => nodePath.join(__dirname, "../schema/schema_wh3.json.zst");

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
export const resetWorkshopOptimizerSessions = async (): Promise<void> => {
  if (!isWorkshopOptimizerNativeAvailable()) return;
  try {
    await createMainCommands().workshopOptimizerReset({});
  } catch (error) {
    console.warn("Could not reset workshop optimizer sessions:", error);
  }
};
