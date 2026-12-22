import { readPack } from "../../src/packFileSerializer";
import appData from "../../src/appData";
import { ensureNativeVanillaPackFilesCache } from "../../src/vanillaCacheNative";
import {
  hasCurrentVanillaPackIndex,
  saveVanillaPackFilesCache,
  shouldUseVanillaPackFilesCacheWriter,
} from "../../src/vanillaPackFilesCache";
import { getVanillaPackPathsInLoadOrder } from "../../src/utility/vanillaPackPaths";

export interface Wh3AssetHostVanillaCacheWarmResult {
  totalPacks: number;
  cacheHits: number;
  rebuiltPacks: number;
}

/**
 * WH3AssetHost needs the expanded index for every vanilla pack, not merely the
 * handful the manager happened to inspect during normal startup. The manager's
 * vanilla pack cache is otherwise intentionally lazy.
 *
 * Build only missing/stale indexes, using the existing authoritative pack
 * parser, and flush once at the end so the out-of-process host never observes
 * a partially warmed cache file.
 */
export const ensureWh3AssetHostVanillaCache = async (): Promise<Wh3AssetHostVanillaCacheWarmResult> => {
  const vanillaPackPaths = getVanillaPackPathsInLoadOrder();
  const game = appData.currentGame;
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
  if (dataFolder && !shouldUseVanillaPackFilesCacheWriter()) {
    const native = await ensureNativeVanillaPackFilesCache({
      game,
      dataFolder,
      packNames: [...appData.allVanillaPackNames],
    });
    if (native) {
      if (!native.path || (native.result.status !== "hit" && native.result.status !== "written")) {
        throw new Error(native.result.detail ?? `Native vanilla pack files cache ensure ${native.result.status}.`);
      }
      const skippedCurrentManifestPacks = native.result.skipped.filter((item) =>
        vanillaPackPaths.some((packPath) => packPath.toLowerCase() === item.path.toLowerCase()),
      ).length;
      return {
        totalPacks: vanillaPackPaths.length,
        cacheHits: Math.max(0, vanillaPackPaths.length - native.result.refreshed - skippedCurrentManifestPacks),
        rebuiltPacks: native.result.refreshed,
      };
    }
  }
  let cacheHits = 0;
  let rebuiltPacks = 0;

  for (const packPath of vanillaPackPaths) {
    if (await hasCurrentVanillaPackIndex(packPath)) {
      cacheHits++;
      continue;
    }

    await readPack(packPath, {
      skipParsingTables: true,
      skipSorting: true,
    });
    rebuiltPacks++;
  }

  await saveVanillaPackFilesCache();

  return {
    totalPacks: vanillaPackPaths.length,
    cacheHits,
    rebuiltPacks,
  };
};
