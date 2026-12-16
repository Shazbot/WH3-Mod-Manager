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

/** The finished model cache of one game, next to the core cache. */
export const ancillariesModelCacheRelativePath = (game: string) =>
  nodePath.join("ancillaries", `model-cache-${game}.bin`);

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
