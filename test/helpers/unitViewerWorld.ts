// A small synthetic world for the Unit Viewer data (S3c): a game data folder with a `db.pack` (the vanilla tables, a few
// icons), `local_en.pack` (loc) and four mods exercising the rules: override priority between two mods (the first
// sorted mod wins), loc priority and an empty mod loc value, abilities with phase bonuses and extra UI effects,
// attributes, engines/mounts/personality riders (visual parts and the mount group), lord options and agent subtype
// units, character experience, a stat icon overridden by a mod, and a damaged table. Tables are written with the real
// bundled schema so the TypeScript and Rust readers see the same layout.
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import { writeRawPack } from "../../src/packCore";
import type { DBVersion } from "../../src/packFileTypes";
import { locTable } from "./vanillaCacheSynthetic";
import { metadata, table, type Row, type SchemaFor } from "./visualsUnitsWorld";

export interface UnitViewerWorld {
  root: string;
  dataFolder: string;
  mods: Array<{ path: string; humanName: string; name: string; loadOrder: number }>;
}

type Cells = Array<Record<string, string>>;
/** `cols` once, then one array of cell texts per row. */
const rowsOf = (cols: string[], ...rows: string[][]): Cells =>
  rows.map((row) => Object.fromEntries(cols.map((col, i) => [col, row[i] ?? ""])));

const problems: string[] = [];
const typed = (schemaFor: SchemaFor, name: string, rows: Cells): Row[] => {
  const schema: DBVersion = schemaFor(name);
  return rows.map((row) => {
    const out: Row = {};
    for (const [key, value] of Object.entries(row)) {
      const field = schema.fields.find((candidate) => candidate.name === key);
      if (!field) {
        problems.push(`${name} has no column ${key}; columns: ${schema.fields.map((f) => f.name).join(",")}`);
        continue;
      }
      if (field.field_type === "Boolean") out[key] = value === "true" || value === "1";
      else if (["I16", "I32", "F32", "F64", "ColourRGB"].includes(field.field_type)) out[key] = Number(value);
      else out[key] = value;
    }
    return out;
  });
};

export const buildUnitViewerWorld = async (root: string, schemaFor: SchemaFor): Promise<UnitViewerWorld> => {
  const dataFolder = path.join(root, "game", "data");
  const modFolder = path.join(root, "mods");
  mkdirSync(dataFolder, { recursive: true });
  mkdirSync(modFolder, { recursive: true });
  const t = (name: string, cells: Cells, file?: string, cut?: number) =>
    table(schemaFor, name, typed(schemaFor, name, cells), file, cut);
  const png = (name: string, tag: string) => ({ name, buffer: Buffer.from(`png:${tag}`) });
  const loc = (rows: Array<[string, string]>, name: string) => ({
    name: `text\\db\\${name}.loc`,
    buffer: locTable(rows),
  });

  await writeRawPack(
    path.join(dataFolder, "db.pack"),
    [
      t(
        "main_units_tables",
        rowsOf(
          ["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"],
          ["u_inf", "l_inf", "melee_infantry", "40", "g_inf"],
          ["u_lord", "l_lord", "lord", "1", "g_lord"],
          ["u_cannon", "l_cannon", "melee_infantry", "3", "g_inf"],
          ["u_dummy", "l_dummy", "melee_infantry", "5", "g_inf"],
          ["u_rider", "l_rider", "lord", "1", "g_lord"],
        ),
      ),
      t(
        "land_units_tables",
        rowsOf(
          ["key", "man_entity", "mount", "engine", "category", "morale", "attribute_group", "shield", "num_mounts"],
          ["l_inf", "e_man", "", "", "infantry", "55", "ag", "sh", "0"],
          ["l_lord", "e_man", "m1", "", "commander", "70", "", "", "1"],
          ["l_cannon", "e_man", "", "eng", "artillery", "40", "", "", "0"],
          ["l_dummy", "e_man", "m_dummy", "", "infantry", "40", "", "", "2"],
          ["l_rider", "e_man", "m1", "", "commander", "60", "", "", "1"],
        ),
      ),
      t(
        "battle_entities_tables",
        rowsOf(
          ["key", "type", "walk_speed", "fly_speed", "hit_points"],
          ["e_man", "man", "4.5", "0", "100"],
          ["e_horse", "horse", "9", "0", "300"],
        ),
      ),
      t(
        "mounts_tables",
        rowsOf(
          ["key", "entity", "variant", "animation"],
          ["m1", "e_horse", "v_horse", " horse_anim "],
          ["m_dummy", "e_horse", "v_dummy", ""],
        ),
      ),
      t(
        "battlefield_engines_tables",
        rowsOf(
          ["key", "variant", "model", "tech_folder", "rider_attachment_point", "gun_animation_table"],
          ["eng", "v_eng", "", "units/cannon/tech", " ap_gun ", "gat"],
        ),
      ),
      t(
        "variants_tables",
        rowsOf(
          ["variant_name", "variant_filename", "tech_folder", "scale"],
          ["v_man", "man_vmd", "", "1"],
          ["v_horse", "horse_vmd", "", "1.5"],
          ["v_eng", "cannon_vmd", "", "2"],
          ["v_dummy", "dummy_variant", "", "0"],
          ["v_crew", "crew_vmd", "", "0"],
          ["v_other", "dummy_x", "", "0"],
        ),
      ),
      t(
        "unit_variants_tables",
        rowsOf(
          ["unit", "variant", "faction", "unit_card", "name"],
          ["l_inf", "v_man", "", "card_inf", "n1"],
          ["l_lord", "v_man", "", "", "n2"],
          ["l_cannon", "v_other", "", "", ""],
          ["l_dummy", "v_man", "", "", ""],
          ["l_rider", "v_man", "", "", ""],
        ),
      ),
      t(
        "battle_personalities_tables",
        rowsOf(["key", "variant", "man_animations_table"], ["bp", "v_crew", " tbl "], ["bp2", "v_other", ""]),
      ),
      t(
        "land_units_to_battle_personalities_junctions_tables",
        rowsOf(
          ["land_unit", "battle_personality", "riders_attachment_point"],
          ["l_cannon", "bp", "ap_seat_1"],
          ["l_cannon", "bp", "ap_seat_2"],
          ["l_cannon", "bp2", "ap_prop"],
        ),
      ),
      t("units_custom_battle_mounts_tables", rowsOf(["mounted_unit", "base_unit"], ["u_rider", "u_lord"])),
      t("unit_shield_types_tables", rowsOf(["key", "missile_block_chance"], ["sh", "30"])),
      t("factions_tables", rowsOf(["key", "subculture"], ["f_b", "sc_b"], ["f_a", "sc_a"])),
      t(
        "units_custom_battle_permissions_tables",
        rowsOf(
          ["unit", "faction", "general_portrait"],
          ["u_lord", "f_b", "ui/portholes/Lord.png"],
          ["u_inf", "f_b", ""],
          ["u_cannon", "f_a", ""],
          ["u_rider", "f_b", ""],
        ),
      ),
      t(
        "ui_unit_groupings_tables",
        rowsOf(["key", "parent_group"], ["g_inf", "infantry"], ["g_lord", "heroes_agents"]),
      ),
      t(
        "ui_unit_group_parents_tables",
        rowsOf(["key", "order"], ["infantry", "3"], ["commander", "1"], ["heroes_agents", "2"]),
      ),
      t(
        "land_units_to_unit_abilites_junctions_tables",
        rowsOf(["land_unit", "ability"], ["l_inf", "ab_b"], ["l_inf", "ab_a"], ["l_inf", "missing"]),
      ),
      t("special_ability_groups_to_units_junctions_tables", rowsOf(["unit", "ability_group"], ["u_inf", "grp"])),
      t(
        "special_ability_groups_to_unit_abilities_junctions_tables",
        rowsOf(["special_ability_groups", "unit_special_abilities"], ["grp", "ab_spell"], ["grp", "ab_a"]),
      ),
      t(
        "unit_abilities_tables",
        rowsOf(
          ["key", "type", "source_type", "icon_name"],
          ["ab_a", "t", "s", "Icon_A"],
          ["ab_b", "t", "s", "icon_b.PNG"],
          ["ab_spell", "t", "s", ""],
        ),
      ),
      t(
        "unit_special_abilities_tables",
        rowsOf(
          ["key", "passive", "recharge_time", "miscast_chance", "active_time"],
          ["ab_a", "true", "30", "0.25", "0"],
          ["ab_b", "false", "0", "0", "5"],
        ),
      ),
      t(
        "special_ability_to_special_ability_phase_junctions_tables",
        rowsOf(["special_ability", "phase"], ["ab_a", "p1"], ["ab_a", "p1"]),
      ),
      t("special_ability_phases_tables", rowsOf(["id", "fatigue_change_ratio"], ["p1", "-0.1"])),
      t(
        "special_ability_phase_stat_effects_tables",
        rowsOf(
          ["phase", "stat", "how", "value"],
          ["p1", "stat_armour", "add", "5.456"],
          ["p1", "scalar_speed", "add", "-10"],
          ["p1", "stat_melee_attack", "mult", "1.2"],
          ["p1", "stat_armour", "add", "7"],
          ["p1", "", "add", "1"],
        ),
      ),
      t(
        "ui_unit_stats_tables",
        rowsOf(
          ["key", "icon"],
          ["stat_armour", "UI/Unit Stats//Armour.png"],
          ["stat_unused", "x.png"],
          ["stat_melee_attack", "melee.png"],
        ),
      ),
      t(
        "unit_abilities_to_additional_ui_effects_juncs_tables",
        rowsOf(["ability", "effect"], ["ab_a", "e2"], ["ab_a", "e1"]),
      ),
      t(
        "unit_abilities_additional_ui_effects_tables",
        rowsOf(["key", "sort_order", "effect_state"], ["e1", "1", "on"], ["e2", "2", ""]),
      ),
      t(
        "unit_attributes_to_groups_junctions_tables",
        rowsOf(["attribute_group", "attribute"], ["ag", "fire"], ["ag", "cold"]),
      ),
      t(
        "character_experience_skill_tiers_tables",
        rowsOf(
          ["agent_key", "skill_rank", "experience_threshold", "optional_campaign_key", "for_army", "for_navy"],
          ["general", "1", "100", "", "true", "false"],
          ["colonel", "2", "300", " Main ", "false", "false"],
          ["General", "1", "150", "", "true", "false"],
          ["x", "2", "-5", "", "false", "false"],
        ),
      ),
      t(
        "faction_agent_permitted_subtypes_tables",
        rowsOf(
          ["faction", "agent", "subtype", "mod_disabled"],
          ["f", "general", "s1", "false"],
          ["f", "general", "s2", "true"],
          ["F", "general", "S1", "false"],
          ["", "general", "s3", "false"],
        ),
      ),
      t(
        "unit_experience_bonuses_tables",
        rowsOf(["stat", "growth_rate", "growth_scalar"], ["a", "1", "2"], ["a", "3", "4"]),
      ),
      t(
        "unit_stats_land_experience_bonuses_tables",
        rowsOf(["xp_level", "fatigue", "mp_fixed_cost", "mp_experience_cost_multiplier"], ["3", "1", "10", "0"]),
      ),
      t(
        "unit_stat_to_size_scaling_values_tables",
        rowsOf(["stat", "size", "single_entity_value", "multi_entity_value"], ["s", "large", "0", "2"]),
      ),
      t(
        "unit_fatigue_effects_tables",
        rowsOf(
          ["fatigue_level", "stat", "value"],
          ["threshold_tired", "stat_a", "-5"],
          ["threshold_tired", "stat_a", "-6"],
          ["threshold_fresh", "stat_b", "1"],
        ),
      ),
      t("_kv_morale_tables", rowsOf(["key", "value"], ["ume_concerned_tired", "-3"])),
      t(
        "agent_subtypes_tables",
        rowsOf(["key", "associated_unit_override"], ["Sub_Z", "u_lord"], ["sub_a", "u_inf"], ["sub_none", "nope"]),
      ),
      t(
        "agent_subtype_subculture_overrides_tables",
        rowsOf(
          ["subtype", "subculture", "associated_unit_override"],
          ["sub_a", "sc_b", "u_lord"],
          ["sub_a", "sc_x", "u_inf"],
          ["sub_none", "sc_b", "u_inf"],
        ),
      ),
      t(
        "unit_variants_colours_tables",
        rowsOf(
          [
            "key",
            "unit_variant",
            "faction",
            "primary_colour_r",
            "primary_colour_g",
            "primary_colour_b",
            "secondary_colour_r",
            "secondary_colour_g",
            "secondary_colour_b",
            "tertiary_colour_r",
            "tertiary_colour_g",
            "tertiary_colour_b",
          ],
          ["1", "n1", "f_b", "255", "0", "0", "0", "255", "0", "0", "0", "255"],
          ["2", "n1", "f_a", "10", "20", "30", "40", "50", "60", "70", "80", "90"],
        ),
      ),
      png("ui\\unit stats\\armour.png", "vanilla armour"),
      png("ui\\unit stats\\melee.png", "vanilla melee"),
      png("ui\\battle ui\\ability_icons\\icon_a.png", "icon a"),
      png("ui\\battle ui\\ability_icons\\icon_b.png", "icon b"),
      png("ui\\battle ui\\ability_icons\\fire.png", "fire"),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [
      loc(
        [
          ["land_units_onscreen_name_l_inf", "Spearmen"],
          ["land_units_onscreen_name_l_lord", "[[col:red]]Warlord[[/col]]"],
          ["land_units_onscreen_name_l_cannon", "Cannon"],
          ["land_units_onscreen_name_l_rider", "Rider"],
          ["cultures_subcultures_name_sc_b", "Bees"],
          ["cultures_subcultures_name_sc_a", "Ants"],
          ["ui_unit_group_parents_onscreen_name_commander", "Commanders"],
          ["unit_abilities_onscreen_name_ab_a", "Zeal"],
          ["unit_abilities_onscreen_name_ab_b", "Alpha {{tr:x}}"],
          ["ui_text_replacements_localised_text_x", "Beta"],
          ["unit_attributes_bullet_text_fire", "Fire||Burns||more"],
          ["unit_stat_localisations_onscreen_name_stat_armour", "Armour"],
          ["unit_abilities_additional_ui_effects_localised_text_e1", "Effect one"],
          ["units_custom_battle_mounts_mount_name_u_lordu_rider", "Warhorse"],
          ["agent_subtypes_onscreen_name_Sub_Z", "Zed"],
          ["agent_subtypes_onscreen_name_override_sub_a", "Able"],
        ],
        "vanilla",
      ),
    ],
    metadata,
  );
  const mods: UnitViewerWorld["mods"] = [];
  const addMod = async (name: string, humanName: string, entries: Array<{ name: string; buffer: Buffer }>) => {
    const file = path.join(modFolder, name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  await addMod("a_mod.pack", "Mod A", [
    t(
      "main_units_tables",
      rowsOf(
        ["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"],
        ["u_inf", "l_inf", "melee_infantry", "99", "g_inf"],
        ["u_mod", "l_mod", "hero", "1", "g_inf"],
      ),
    ),
    t(
      "land_units_tables",
      rowsOf(["key", "man_entity", "category"], ["l_mod", "e_man", "hero"], ["l_inf", "e_man", "changed_a"]),
    ),
    t(
      "unit_variants_tables",
      rowsOf(["unit", "variant", "faction", "unit_card", "name"], ["l_mod", "v_man", "", "", ""]),
    ),
    t("units_custom_battle_permissions_tables", rowsOf(["unit", "faction", "general_portrait"], ["u_mod", "f_a", ""])),
    t("ui_unit_stats_tables", rowsOf(["key", "icon"], ["stat_armour", "ui/unit stats/armour.png"])),
    loc(
      [
        ["land_units_onscreen_name_l_inf", "Spearmen (mod A)"],
        ["land_units_onscreen_name_l_mod", "Modded"],
        ["land_units_onscreen_name_l_cannon", ""],
        ["unit_abilities_onscreen_name_ab_a", "Zeal (A)"],
      ],
      "a",
    ),
    png("ui\\unit stats\\armour.png", "mod a armour"),
  ]);
  await addMod("b_mod.pack", "Mod B", [
    t(
      "main_units_tables",
      rowsOf(
        ["unit", "land_unit", "caste", "num_men", "ui_unit_group_land"],
        ["u_inf", "l_inf", "melee_infantry", "77", "g_inf"],
      ),
    ),
    t("land_units_tables", rowsOf(["key", "man_entity", "category"], ["l_inf", "e_man", "changed_b"])),
    t("units_custom_battle_mounts_tables", rowsOf(["mounted_unit", "base_unit"], ["u_dummy", "u_inf"])),
    t("agent_subtypes_tables", rowsOf(["key", "associated_unit_override"], ["sub_b", "u_mod"])),
    loc(
      [
        ["land_units_onscreen_name_l_inf", "Spearmen (mod B)"],
        ["units_custom_battle_mounts_mount_name_u_infu_dummy", "Boar"],
        ["agent_subtypes_onscreen_name_sub_b", "Bee lord"],
      ],
      "b",
    ),
  ]);
  // a table the reader cannot parse completely
  await addMod("c_damaged.pack", "Mod C", [
    t("land_units_tables", rowsOf(["key", "man_entity", "category"], ["l_cannon", "e_man", "damaged"]), "data", 5),
    t("battle_entities_tables", rowsOf(["key", "type", "walk_speed"], ["e_man", "man", "6"])),
  ]);
  await addMod("d_plain.pack", "Mod D", [{ name: "script\\x.lua", buffer: Buffer.from("-- nothing") }]);
  if (problems.length) throw new Error([...new Set(problems)].join("\n"));
  return { root, dataFolder, mods };
};
