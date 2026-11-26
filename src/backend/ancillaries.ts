// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// Ancillaries handlers: the `ancillaries_build` arguments, the vanilla table prefixes, the cache paths and the
// model-gone check. Kept free of Electron so they can be unit tested. The argument contract is the unit viewer's.
import * as nodePath from "path";
import type { AncillariesBuildArgs } from "./bindings";
import { backendErrorCode, buildSkillsBuildArgs, type SkillsBuildInputs } from "./skills";

/** The tables the Ancillaries build reads (the backend's `ANCILLARY_TABLES`). */
export const ANCILLARIES_TABLE_NAMES: readonly string[] = [
  "ancillaries_tables",
  "ancillary_info_tables",
  "ancillary_types_tables",
  "ancillary_uniqueness_groupings_tables",
  "ancillaries_categories_tables",
  "ancillaries_subcategories_tables",
  "ancillary_to_effects_tables",
  "effects_tables",
];

/** The vanilla core cache of one game, under the user data folder. */
export const ancillariesCoreCacheRelativePath = (game: string) =>
  nodePath.join("ancillaries", `core-cache-${game}.bin`);

/** The finished model cache of one game, next to the core cache. */
export const ancillariesModelCacheRelativePath = (game: string) =>
  nodePath.join("ancillaries", `model-cache-${game}.bin`);

/**
 * The `db\<table>\` prefixes the vanilla packs are chosen by: the tables plus every table `resolveTable` pulls in for
 * them, deduplicated, in first-seen order.
 */
export const ancillariesTablePathPrefixes = (resolve: (tableName: string) => string[] = (tableName) => [tableName]) => {
  const prefixes: string[] = [];
  for (const tableName of ANCILLARIES_TABLE_NAMES) {
    for (const resolved of resolve(tableName)) {
      const prefix = `db\\${resolved}\\`;
      if (!prefixes.includes(prefix)) prefixes.push(prefix);
    }
  }
  return prefixes;
};

/**
 * `sortedMods` is in `sortByNameAndLoadOrder` order; the backend takes the mods in the order the TypeScript build used
 * them, the reverse (the first sorted mod wins rows and texts alike).
 */
export const buildAncillariesBuildArgs = (inputs: SkillsBuildInputs, cacheOnly = false): AncillariesBuildArgs => ({
  ...buildSkillsBuildArgs({ ...inputs, sortedMods: inputs.sortedMods.toReversed() }),
  modelCachePath: nodePath.join(nodePath.dirname(inputs.cachePath), `model-cache-${inputs.game}.bin`),
  ...(cacheOnly ? { cacheOnly: true } : {}),
});

/** The ancillaries model in the backend is missing or built for other mods: the handle is dropped and rebuilt. */
export const isAncillariesModelGone = (error: unknown) => {
  const code = backendErrorCode(error);
  return code === "ANCILLARIES_MODEL_MISSING" || code === "ANCILLARIES_MODEL_STALE";
};
