// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the Unit
// Viewer handlers: the `unit_viewer_build` arguments, the vanilla table prefixes and the model-gone check. Kept free of
// Electron so they can be unit tested. Icon grouping and backend error codes are shared with skills (`./skills`).
import * as nodePath from "path";
import type { UnitViewerBuildArgs } from "./bindings";
import { backendErrorCode, buildSkillsBuildArgs, type SkillsBuildInputs } from "./skills";

/** The vanilla core cache of one game, under the user data folder. */
export const unitViewerCoreCacheRelativePath = (game: string) => nodePath.join("unit-viewer", `core-cache-${game}.bin`);

/** The tables the Unit Viewer build reads (the backend's `UNIT_VIEWER_TABLES`). */
export const UNIT_VIEWER_TABLE_NAMES: readonly string[] = [
  "main_units_tables",
  "land_units_tables",
  "battle_entities_tables",
  "mounts_tables",
  "battlefield_engines_tables",
  "land_unit_articulated_vehicles_tables",
  "unit_armour_types_tables",
  "unit_shield_types_tables",
  "melee_weapons_tables",
  "missile_weapons_tables",
  "projectiles_tables",
  "projectiles_explosions_tables",
  "units_custom_battle_mounts_tables",
  "units_custom_battle_permissions_tables",
  "factions_tables",
  "agent_subtypes_tables",
  "agent_subtype_subculture_overrides_tables",
  "character_experience_skill_tiers_tables",
  "faction_agent_permitted_subtypes_tables",
  "unit_variants_tables",
  "unit_variants_colours_tables",
  "land_units_to_unit_abilites_junctions_tables",
  "unit_attributes_to_groups_junctions_tables",
  "special_ability_groups_to_units_junctions_tables",
  "special_ability_groups_to_unit_abilities_junctions_tables",
  "unit_abilities_tables",
  "unit_special_abilities_tables",
  "special_ability_to_special_ability_phase_junctions_tables",
  "special_ability_phases_tables",
  "special_ability_phase_stat_effects_tables",
  "unit_abilities_to_additional_ui_effects_juncs_tables",
  "unit_abilities_additional_ui_effects_tables",
  "unit_experience_bonuses_tables",
  "unit_stats_land_experience_bonuses_tables",
  "unit_fatigue_effects_tables",
  "unit_stat_to_size_scaling_values_tables",
  "ui_unit_stats_tables",
  "ui_unit_groupings_tables",
  "ui_unit_group_parents_tables",
  "ground_type_to_stat_effects_tables",
  "_kv_morale_tables",
  "variants_tables",
  "warscape_animated_lod_tables",
  "land_units_to_battle_personalities_junctions_tables",
  "battle_personalities_tables",
];

/**
 * The `db\<table>\` prefixes the vanilla packs are chosen by: the tables plus every table `resolveTable` pulls in for
 * them, deduplicated, in first-seen order.
 */
export const unitViewerTablePathPrefixes = (resolve: (tableName: string) => string[] = (tableName) => [tableName]) => {
  const prefixes: string[] = [];
  for (const tableName of UNIT_VIEWER_TABLE_NAMES) {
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
export const buildUnitViewerBuildArgs = (inputs: SkillsBuildInputs, cacheOnly = false): UnitViewerBuildArgs => {
  // Same argument contract as `skills_build` (the field set is identical), plus the finished model cache beside the core.
  return {
    ...buildSkillsBuildArgs({ ...inputs, sortedMods: inputs.sortedMods.toReversed() }),
    modelCachePath: nodePath.join(nodePath.dirname(inputs.cachePath), `model-cache-${inputs.game}.bin`),
    ...(cacheOnly ? { cacheOnly: true } : {}),
  };
};

/** The unit viewer model in the backend is missing or built for other mods: the handle is dropped and rebuilt. */
export const isUnitViewerModelGone = (error: unknown) => {
  const code = backendErrorCode(error);
  return code === "UNIT_VIEWER_MODEL_MISSING" || code === "UNIT_VIEWER_MODEL_STALE";
};
