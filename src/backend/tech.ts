// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the
// technology handlers: the `tech_build` arguments and the vanilla table prefixes. Kept free of Electron so they can be
// unit tested. Icon grouping and backend error codes are shared with skills (`./skills`).
import * as nodePath from "path";
import type { TechBuildArgs } from "./bindings";
import { backendErrorCode, buildSkillsBuildArgs, type SkillsBuildInputs } from "./skills";

/** The vanilla core cache of one game, under the user data folder. */
export const techCoreCacheRelativePath = (game: string) => nodePath.join("technology", `core-cache-${game}.bin`);

/** The ten tables the technology build reads. */
export const TECH_TABLE_NAMES: readonly string[] = [
  "technology_node_sets_tables",
  "technology_nodes_tables",
  "technology_node_links_tables",
  "technology_ui_tabs_tables",
  "technology_ui_tabs_to_technology_nodes_junctions_tables",
  "technology_ui_groups_tables",
  "technology_ui_groups_to_technology_nodes_junctions_tables",
  "technologies_tables",
  "effects_tables",
  "technology_effects_junction_tables",
];

/**
 * The `db\<table>\` prefixes the vanilla packs are chosen by: the ten tables plus every table `resolveTable` pulls in
 * for them (what the TypeScript build asked `readVanillaTablePacks` for), deduplicated, in first-seen order.
 */
export const techTablePathPrefixes = (resolve: (tableName: string) => string[] = (tableName) => [tableName]) => {
  const prefixes: string[] = [];
  for (const tableName of TECH_TABLE_NAMES) {
    for (const resolved of resolve(tableName)) {
      const prefix = `db\\${resolved}\\`;
      if (!prefixes.includes(prefix)) prefixes.push(prefix);
    }
  }
  return prefixes;
};

export interface TechBuildInputs extends SkillsBuildInputs {
  /** Part of the signature; `vanillaLocCachePath` already is the one this option selects. */
  useEnglishLocalizations: boolean;
}

/**
 * `sortedMods` is in `sortByNameAndLoadOrder` order; the backend takes the mods in the order the TypeScript tech build
 * used them, the reverse (rows and icons: the first sorted mod wins; texts: the last sorted mod wins).
 */
export const buildTechBuildArgs = (inputs: TechBuildInputs): TechBuildArgs => ({
  ...buildSkillsBuildArgs({ ...inputs, sortedMods: inputs.sortedMods.toReversed() }),
  useEnglishLocalizations: inputs.useEnglishLocalizations,
});

/** The technology model in the backend is missing or built for other mods: the handle is dropped and rebuilt. */
export const isTechModelGone = (error: unknown) => {
  const code = backendErrorCode(error);
  return code === "TECH_MODEL_MISSING" || code === "TECH_MODEL_STALE";
};
