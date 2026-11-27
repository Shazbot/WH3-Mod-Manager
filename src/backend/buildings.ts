// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// Buildings handlers: the `buildings_build` arguments, the vanilla table prefixes, the cache paths and the model-gone
// check. Kept free of Electron so they can be unit tested. Same shape as `./ancillaries`.
import * as nodePath from "path";
import type { BuildingsBuildArgs } from "./bindings";
import { BUILDINGS_TABLES } from "../buildingsData/data";
import { backendErrorCode, buildSkillsBuildArgs, type SkillsBuildInputs } from "./skills";

/** The vanilla core cache of one game, under the user data folder. */
export const buildingsCoreCacheRelativePath = (game: string) => nodePath.join("buildings", `core-cache-${game}.bin`);

/**
 * The `db\<table>\` prefixes the vanilla packs are chosen by: the tables plus every table `resolveTable` pulls in for
 * them, deduplicated, in first-seen order.
 */
export const buildingsTablePathPrefixes = (resolve: (tableName: string) => string[] = (tableName) => [tableName]) => {
  const prefixes: string[] = [];
  for (const tableName of BUILDINGS_TABLES) {
    for (const resolved of resolve(tableName)) {
      const prefix = `db\\${resolved}\\`;
      if (!prefixes.includes(prefix)) prefixes.push(prefix);
    }
  }
  return prefixes;
};

/**
 * `sortedMods` is in `sortByNameAndLoadOrder` order; the backend takes the mods in the order the TypeScript build used
 * them, the reverse (the first sorted mod wins rows and texts alike). The backend reads the startpos slot template rows
 * itself (S3e) from the game's `data` folder and the mods, and caches them at `startpos.cachePath`.
 */
export const buildBuildingsBuildArgs = (
  inputs: SkillsBuildInputs,
  startpos: { dataFolder: string; cachePath: string },
  cacheOnly = false,
): BuildingsBuildArgs => ({
  ...buildSkillsBuildArgs({ ...inputs, sortedMods: inputs.sortedMods.toReversed() }),
  dataFolder: startpos.dataFolder,
  startposSlotTemplateCachePath: startpos.cachePath,
  modelCachePath: nodePath.join(nodePath.dirname(inputs.cachePath), `model-cache-${inputs.game}.bin`),
  ...(cacheOnly ? { cacheOnly: true } : {}),
});

/** The buildings model in the backend is missing or built for other mods: the handle is dropped and rebuilt. */
export const isBuildingsModelGone = (error: unknown) => {
  const code = backendErrorCode(error);
  return code === "BUILDINGS_MODEL_MISSING" || code === "BUILDINGS_MODEL_STALE";
};
