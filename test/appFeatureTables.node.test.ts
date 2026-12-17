import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { SKILLS_TABLE_NAMES } from "../src/backend/skills";
import { TECH_TABLE_NAMES } from "../src/backend/tech";
import { BUILDINGS_TABLES } from "../src/buildingsData/data";
import { getSchemaFileName } from "../src/schema";
import { gameToPackWithDBTablesName, type SupportedGames } from "../src/supportedGames";

// The Rust feature layer (`native/crates/whmm-backend/src/app/feature/tables.rs`, `app/games.rs`) chooses the vanilla packs
// a build reads by these lists and names the schema and db pack of each game. They are copies of the TypeScript tables
// (which the renderer and the headless tools still use): any drift is a build that reads other packs than it should.
const crates = path.resolve(__dirname, "../native/crates");
const read = (file: string) => fs.readFileSync(path.join(crates, file), "utf8");

/** `UNIT_VIEWER_TABLE_NAMES` of `src/backend/unitViewer.ts`, which T3c deleted (the Rust list is the only one now): pinned here. */
const UNIT_VIEWER_TABLE_NAMES: readonly string[] = [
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

/** The former TypeScript Ancillaries table list, pinned across the T3d move. */
const ANCILLARIES_TABLE_NAMES: readonly string[] = [
  "ancillaries_tables",
  "ancillary_info_tables",
  "ancillary_types_tables",
  "ancillary_uniqueness_groupings_tables",
  "ancillaries_categories_tables",
  "ancillaries_subcategories_tables",
  "ancillary_to_effects_tables",
  "effects_tables",
];

const rustList = (source: string, name: string): string[] => {
  const match = new RegExp(`pub const ${name}: &\\[&str\\] = &\\[([\\s\\S]*?)\\];`).exec(source);
  if (!match) throw new Error(`${name} is not in the Rust source`);
  return [...match[1].matchAll(/"([^"]+)"/g)].map((entry) => entry[1]);
};

describe("the Rust feature table lists are the TypeScript ones (the Unit Viewer one is pinned above)", () => {
  const tables = read("whmm-backend/src/app/feature/tables.rs");
  it.each([
    ["SKILLS_TABLE_NAMES", SKILLS_TABLE_NAMES],
    ["TECH_TABLE_NAMES", TECH_TABLE_NAMES],
    ["UNIT_VIEWER_TABLE_NAMES", UNIT_VIEWER_TABLE_NAMES],
    ["ANCILLARIES_TABLE_NAMES", ANCILLARIES_TABLE_NAMES],
    ["BUILDINGS_TABLES", BUILDINGS_TABLES],
  ] as const)("%s", (name, typescript) => {
    const rust = rustList(tables, name);
    expect(rust.length).toBeGreaterThan(0);
    expect(rust).toEqual([...typescript]);
  });
});

describe("the Rust game tables are the TypeScript ones", () => {
  const games = Object.keys(gameToPackWithDBTablesName) as SupportedGames[];

  it("names the schema file of every game", () => {
    const source = read("whmm-backend/src/app/games.rs");
    const body = /pub fn schema_file_name[\s\S]*?\n}\n/.exec(source)?.[0] ?? "";
    const rust = Object.fromEntries([...body.matchAll(/"(\w+)" => "([^"]+)"/g)].map((entry) => [entry[1], entry[2]]));
    expect(Object.keys(rust).sort()).toEqual([...games].sort());
    for (const game of games) expect(rust[game], game).toBe(getSchemaFileName(game));
  });

  it("names the pack with the DB tables of every game", () => {
    const source = read("whmm-flows/src/nodes/sources.rs");
    const body = /pub fn base_pack_name[\s\S]*?\n}\n/.exec(source)?.[0] ?? "";
    const rust: Record<string, string> = {};
    for (const line of body.matchAll(/((?:"\w+"(?: \| )?)+) => "([^"]+)"/g))
      for (const game of line[1].matchAll(/"(\w+)"/g)) rust[game[1]] = line[2];
    expect(Object.keys(rust).sort()).toEqual([...games].sort());
    for (const game of games) expect(rust[game], game).toBe(gameToPackWithDBTablesName[game]);
  });
});
