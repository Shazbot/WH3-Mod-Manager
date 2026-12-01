// Main process only (see `renderer-no-main-backend` in .dependency-cruiser.renderer.cjs). Pure helpers for the skills
// handlers: building the `skills_build` arguments, grouping icon loads by pack and reading backend error codes. Kept
// free of Electron so they can be unit tested.
import * as nodePath from "path";
import type { IconLoad, SkillsBuildArgs, VanillaPackIndexArg } from "./bindings";
import { BackendCommandError } from "./client";

/** The vanilla core cache of one game, under the user data folder. */
export const skillsCoreCacheRelativePath = (game: string) => nodePath.join("skills", `core-cache-${game}.bin`);

/** Every table the skills build reads (core and ability tables); the vanilla packs holding any of them are read. */
export const SKILLS_TABLE_NAMES: readonly string[] = [
  "effects_tables",
  "character_skill_node_sets_tables",
  "cultures_subcultures_tables",
  "factions_tables",
  "faction_agent_permitted_subtypes_tables",
  "character_skill_node_set_items_tables",
  "character_skill_node_links_tables",
  "character_skill_nodes_tables",
  "character_skills_tables",
  "character_skills_to_level_reached_criterias_tables",
  "ui_tagged_images_tables",
  "effect_bonus_value_unit_attribute_junctions_tables",
  "character_skill_nodes_skill_locks_tables",
  "character_skill_level_to_effects_junctions_tables",
  "effect_bonus_value_unit_ability_junctions_tables",
  "unit_abilities_tables",
  "unit_special_abilities_tables",
  "projectile_bombardments_tables",
  "projectiles_tables",
  "projectiles_explosions_tables",
  "battle_vortexs_tables",
  "special_ability_to_special_ability_phase_junctions_tables",
  "special_ability_phases_tables",
  "special_ability_phase_stat_effects_tables",
  "ui_unit_stats_tables",
  "_kv_unit_ability_scaling_rules_tables",
  "unit_abilities_to_additional_ui_effects_juncs_tables",
  "unit_abilities_additional_ui_effects_tables",
  "special_ability_to_auto_deactivate_flags_tables",
  "special_ability_groups_to_unit_abilities_junctions_tables",
  "special_ability_groups_tables",
];

/** The `db\<table>\` prefixes the pack index is asked about. */
export const skillsTablePathPrefixes = (): string[] => SKILLS_TABLE_NAMES.map((table) => `db\\${table}\\`);

/**
 * The key a built model is remembered under in the main process: the data signature of the enabled mods and game plus
 * the language (the loc texts depend on it).
 */
export const buildSkillsHandleKey = (baseSignature: string, language: string) => `${baseSignature}|${language}`;

export interface SkillsBuildInputs {
  game: string;
  language: string;
  schemaPath: string;
  dbPackPath: string;
  /** The packs holding skills tables in load order; empty means `db.pack` alone. */
  vanillaTablePackPaths: string[];
  vanillaDbCachePath?: string;
  vanillaLocCachePath?: string;
  /** Required: null only when no index can exist; identity + null path when it is not confirmed. */
  vanillaPackIndex: VanillaPackIndexArg | null;
  vanillaPackPaths: string[];
  /** In `sortByNameAndLoadOrder` order. */
  sortedMods: ReadonlyArray<{ path: string; loadOrder?: number | null; lastChangedLocal?: number | null }>;
  cachePath: string;
  appVersion: string;
}

export const buildSkillsBuildArgs = (inputs: SkillsBuildInputs): SkillsBuildArgs => ({
  game: inputs.game,
  language: inputs.language,
  schemaPath: inputs.schemaPath,
  dbPackPath: inputs.dbPackPath,
  vanillaTablePackPaths: inputs.vanillaTablePackPaths,
  ...(inputs.vanillaDbCachePath ? { vanillaDbCachePath: inputs.vanillaDbCachePath } : {}),
  ...(inputs.vanillaLocCachePath ? { vanillaLocCachePath: inputs.vanillaLocCachePath } : {}),
  vanillaPackIndex: inputs.vanillaPackIndex,
  vanillaPackPaths: inputs.vanillaPackPaths,
  mods: inputs.sortedMods.map((mod) => ({
    path: mod.path,
    ...(mod.loadOrder != null ? { loadOrder: mod.loadOrder } : {}),
    ...(mod.lastChangedLocal != null ? { lastChangedLocal: mod.lastChangedLocal } : {}),
  })),
  cachePath: inputs.cachePath,
  appVersion: inputs.appVersion,
});

/** The icon paths to read per pack, packs in first-seen order. */
export const groupIconLoadsByPack = (loads: readonly IconLoad[]): Array<{ packPath: string; paths: string[] }> => {
  const byPack = new Map<string, string[]>();
  for (const load of loads) {
    const paths = byPack.get(load.packPath);
    if (paths) paths.push(load.path);
    else byPack.set(load.packPath, [load.path]);
  }
  return [...byPack].map(([packPath, paths]) => ({ packPath, paths }));
};

/** The `code` of a backend command error (its message is the `CommandError` JSON), if any. */
export const backendErrorCode = (error: unknown): string | undefined => {
  if (error instanceof BackendCommandError) return error.code;
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : undefined;
  if (!message) return undefined;
  try {
    const parsed = JSON.parse(message) as { code?: unknown };
    return typeof parsed.code === "string" ? parsed.code : undefined;
  } catch {
    return undefined;
  }
};

/** Codes that mean the model in the backend is not the one asked for: the handle is dropped and rebuilt on demand. */
export const isSkillsModelGone = (error: unknown) => {
  const code = backendErrorCode(error);
  return code === "SKILLS_MODEL_MISSING" || code === "SKILLS_MODEL_STALE";
};
