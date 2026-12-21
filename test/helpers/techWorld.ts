// A small synthetic world for the technology data (S3b-2): a game data folder with a `db.pack` (the vanilla tables and
// a few icons), `local_en.pack` and `local_fr.pack` (loc), and three mods exercising the rules: a mod row replacing a
// vanilla node, technology, set, tab and link, a new node set, new technologies with effect values, a loc override
// (highest priority mod first), `{{tr:}}` text, tabs and groups, an effect icon in a sub folder, a technology icon whose
// table name has capitals, a mod icon, and a technology with no loc. Tables are written with the real bundled schema so
// the TypeScript and Rust readers see the same layout.
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import type { DBVersion } from "../../src/packFileTypes";
import { writeRawPack } from "../../src/packCore";
import { locTable } from "./vanillaCacheSynthetic";
import { metadata, table, type Row, type SchemaFor } from "./visualsUnitsWorld";

export interface TechWorld {
  root: string;
  dataFolder: string;
  mods: Array<{ path: string; humanName: string; name: string; loadOrder: number }>;
}

const typed = (schemaFor: SchemaFor, name: string, rows: Array<Record<string, string | number>>): Row[] => {
  const schema: DBVersion = schemaFor(name);
  return rows.map((row) => {
    const out: Row = {};
    for (const [key, value] of Object.entries(row)) {
      const field = schema.fields.find((candidate) => candidate.name === key);
      if (!field) throw new Error(`${name} has no column ${key}`);
      if (field.field_type === "Boolean") out[key] = value === "true" || value === "1" || value === 1;
      else if (["I16", "I32", "F32", "F64", "ColourRGB"].includes(field.field_type)) out[key] = Number(value);
      else out[key] = value;
    }
    return out;
  });
};

const node = (
  key: string,
  tech: string,
  set: string,
  tier: number,
  indent: number,
  extra: Record<string, string | number> = {},
) => ({
  key,
  technology_key: tech,
  technology_node_set: set,
  tier,
  indent,
  research_points_required: 100 * tier,
  optional_ui_group: "",
  ...extra,
});

export const buildTechWorld = async (
  root: string,
  schemaFor: SchemaFor,
  /** Extra packed files of `db.pack` (the save goldens add tables with an older version). */
  extraDbFiles: Array<{ name: string; buffer: Buffer }> = [],
): Promise<TechWorld> => {
  const dataFolder = path.join(root, "game", "data");
  const modFolder = path.join(root, "mods");
  mkdirSync(dataFolder, { recursive: true });
  mkdirSync(modFolder, { recursive: true });
  const t = (name: string, rows: Array<Record<string, string | number>>) =>
    table(schemaFor, name, typed(schemaFor, name, rows));
  const png = (name: string, tag: string) => ({ name, buffer: Buffer.from(`png:${tag}`) });

  await writeRawPack(
    path.join(dataFolder, "db.pack"),
    [
      t("technology_node_sets_tables", [
        { key: "set_b", campaign_key: "main_warhammer", faction_key: "f_b", culture: "c1", subculture: "sub1" },
        { key: "set_a", campaign_key: "main_warhammer", faction_key: "f_a", culture: "c1", subculture: "sub1" },
        { key: "set_empty", campaign_key: "main_warhammer", faction_key: "f_e", culture: "c2", subculture: "sub2" },
      ]),
      t("technology_nodes_tables", [
        node("n_a1", "t_one", "set_a", 1, 0),
        node("n_a2", "t_two", "set_a", 2, 0, { optional_ui_group: "grp_a" }),
        node("n_a3", "t_three", "set_a", 2, 1, {}),
        node("n_a4", "t_four", "set_a", 3, 0, {}),
        node("n_b1", "t_five", "set_b", 1, 0, { campaign_key: "main_warhammer", faction_key: "f_b" }),
        node("n_b2", "t_one", "set_b", 2, 0, {}),
      ]),
      t("technology_node_links_tables", [
        {
          parent_key: "n_a1",
          child_key: "n_a2",
          parent_link_position: 3,
          child_link_position: 1,
          child_link_position_offset: 0.5,
        },
        { parent_key: "n_a1", child_key: "n_a3", parent_link_position: 3, child_link_position: 1 },
        { parent_key: "n_a2", child_key: "n_a4", parent_link_position: 3, child_link_position: 1 },
        { parent_key: "n_a3", child_key: "n_a4", parent_link_position: 3, child_link_position: 1 },
        { parent_key: "n_b1", child_key: "n_b2", parent_link_position: 3, child_link_position: 1 },
      ]),
      t("technology_ui_tabs_tables", [
        { key: "tab_mil", sort_order: 2, tier_offset: 0 },
        { key: "tab_civ", sort_order: 1, tier_offset: 1 },
      ]),
      t("technology_ui_tabs_to_technology_nodes_junctions_tables", [
        { tab: "tab_civ", node: "n_a1" },
        { tab: "tab_civ", node: "n_a2" },
        { tab: "tab_mil", node: "n_a3" },
        { tab: "tab_mil", node: "n_a4" },
        { tab: "tab_civ", node: "n_b1" },
      ]),
      t("technology_ui_groups_tables", [
        { key: "grp_a", colour_red: 200, colour_green: 100, colour_blue: 50 },
        { key: "grp_b", colour_red: 1, colour_green: 2, colour_blue: 3 },
      ]),
      t("technology_ui_groups_to_technology_nodes_junctions_tables", [
        { tech_ui_group: "grp_a", top_left_node: "n_a2", bottom_right_node: "n_a3" },
        { tech_ui_group: "grp_b", top_left_node: "n_b1", bottom_right_node: "n_b2" },
      ]),
      t("technologies_tables", [
        {
          key: "t_one",
          icon_name: "t1_icon",
          is_hidden: 0,
          building_level: "wh_main_chs_port_ruin",
          unique_index: "11",
        },
        { key: "t_two", icon_name: "T2_Icon", is_hidden: 0, building_level: "", unique_index: "12" },
        { key: "t_three", icon_name: "t3_missing", is_hidden: 1, building_level: "", unique_index: "13" },
        { key: "t_four", icon_name: "", is_hidden: 0, building_level: "wh_main_human_port_ruin", unique_index: "14" },
        { key: "t_five", icon_name: "t1_icon", is_hidden: 0, building_level: "", unique_index: "15" },
        { key: "t_unlisted", icon_name: "zz_extra", is_hidden: 0, building_level: "", unique_index: "16" },
      ]),
      t("effects_tables", [
        { effect: "e_atk", icon: "atk.png" },
        { effect: "e_hp", icon: "sub/hp.png" },
        { effect: "e_neg", icon: "" },
        { effect: "e_unused", icon: "unused.png" },
      ]),
      t("technology_effects_junction_tables", [
        { technology: "t_one", effect: "e_atk", effect_scope: "faction_to_faction_own", value: 5 },
        { technology: "t_one", effect: "e_hp", effect_scope: "character_to_character_own", value: -3 },
        { technology: "t_two", effect: "e_atk", effect_scope: "faction_to_faction_own", value: 10 },
        { technology: "t_two", effect: "e_neg", effect_scope: "faction_to_faction_own", value: 2 },
        { technology: "t_four", effect: "e_hp", effect_scope: "", value: 0 },
        { technology: "t_five", effect: "e_atk", effect_scope: "faction_to_faction_own", value: 1 },
      ]),
      png("ui\\campaign ui\\technologies\\t1_icon.png", "t1"),
      png("ui\\campaign ui\\technologies\\t2_icon.png", "t2"),
      png("ui\\campaign ui\\technologies\\zz_extra.png", "zz"),
      png("ui\\campaign ui\\technologies\\only_in_pack.jpg", "pack jpg"),
      png("ui\\campaign ui\\effect_bundles\\atk.png", "atk"),
      png("ui\\campaign ui\\effect_bundles\\sub\\hp.png", "hp"),
      png("ui\\campaign ui\\effect_bundles\\unused.png", "unused"),
      ...extraDbFiles,
    ],
    metadata,
  );
  const loc = (rows: Array<[string, string]>, name: string) => ({
    name: `text\\db\\${name}.loc`,
    buffer: locTable(rows),
  });
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [
      loc(
        [
          ["technology_node_sets_localised_name_set_a", "Set Alpha"],
          ["technologies_onscreen_name_t_one", "Tech One"],
          ["technologies_short_description_t_one", "Short {{tr:rep}}"],
          ["technologies_long_description_t_one", "Long text of one"],
          ["technologies_onscreen_name_t_two", "Tech Two"],
          ["technologies_short_description_t_two", "Short two"],
          ["technologies_onscreen_name_t_three", "Aardvark Three"],
          ["technologies_onscreen_name_t_four", "Tech Four"],
          ["technologies_onscreen_name_t_five", "Tech Five"],
          ["ui_text_replacements_localised_text_rep", "(rep)"],
          ["effects_description_e_atk", "Attack %n%"],
          ["effects_description_e_hp", "Health %+n [[img:tag_x]][[/img]]"],
          ["effects_description_e_neg", "Worse %n"],
          ["technology_ui_tabs_localised_name_tab_mil", "Military"],
          ["technology_ui_tabs_tooltip_string_tab_mil", "Military tab"],
          ["technology_ui_groups_optional_display_name_grp_a", "Group A"],
          ["technology_ui_groups_optional_display_desctiption_grp_a", "Group A description"],
        ],
        "vanilla",
      ),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_fr.pack"),
    [
      loc(
        [
          ["technologies_onscreen_name_t_one", "Technologie Une"],
          ["technologies_onscreen_name_t_two", "Technologie Deux"],
          ["effects_description_e_atk", "Attaque %n%"],
          ["technology_node_sets_localised_name_set_a", "Ensemble Alpha"],
        ],
        "vanilla_fr",
      ),
    ],
    metadata,
  );
  const mods: TechWorld["mods"] = [];
  const addMod = async (name: string, humanName: string, entries: Array<{ name: string; buffer: Buffer }>) => {
    const file = path.join(modFolder, name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  await addMod("a_mod.pack", "Mod A", [
    t("technology_node_sets_tables", [
      { key: "set_a", campaign_key: "main_warhammer", faction_key: "f_a2", culture: "c1", subculture: "sub1" },
      { key: "set_new", campaign_key: "mod_camp", faction_key: "f_n", culture: "c3", subculture: "sub3" },
    ]),
    t("technology_nodes_tables", [
      node("n_a1", "t_one", "set_a", 4, 0, { research_points_required: 999 }),
      node("n_n1", "t_new", "set_new", 1, 0),
      node("n_n2", "t_one", "set_new", 2, 0, {}),
    ]),
    t("technology_node_links_tables", [
      { parent_key: "n_n1", child_key: "n_n2", parent_link_position: 2, child_link_position: 0 },
      { parent_key: "n_a1", child_key: "n_a2", parent_link_position: 1, child_link_position: 1 },
    ]),
    t("technology_ui_tabs_tables", [{ key: "tab_new", sort_order: 5, tier_offset: 0 }]),
    t("technology_ui_tabs_to_technology_nodes_junctions_tables", [
      { tab: "tab_new", node: "n_n1" },
      { tab: "tab_new", node: "n_n2" },
    ]),
    t("technologies_tables", [
      { key: "t_one", icon_name: "t1_icon", is_hidden: 1, building_level: "", unique_index: "11" },
      { key: "t_new", icon_name: "mod_icon", is_hidden: 0, building_level: "", unique_index: "21" },
    ]),
    t("effects_tables", [
      { effect: "e_atk", icon: "atk2.png" },
      { effect: "e_modonly", icon: "modonly.png" },
    ]),
    t("technology_effects_junction_tables", [
      { technology: "t_one", effect: "e_atk", effect_scope: "faction_to_faction_own", value: 50 },
      { technology: "t_new", effect: "e_modonly", effect_scope: "faction_to_faction_own", value: 7 },
    ]),
    loc(
      [
        ["technologies_onscreen_name_t_one", "Tech One (mod A)"],
        ["technologies_onscreen_name_t_new", "New Tech"],
        ["effects_description_e_modonly", "Mod effect %n%"],
        ["technology_node_sets_localised_name_set_new", "Set New (loc)"],
        ["ui_text_replacements_localised_text_rep", "(rep A)"],
      ],
      "a",
    ),
    png("ui\\campaign ui\\technologies\\mod_icon.png", "mod a icon"),
    png("ui\\campaign ui\\effect_bundles\\atk2.png", "atk2"),
    png("ui\\campaign ui\\effect_bundles\\modonly.png", "modonly"),
  ]);
  await addMod("b_mod.pack", "Mod B", [
    t("technologies_tables", [
      { key: "t_two", icon_name: "T2_Icon", is_hidden: 0, building_level: "", unique_index: "12" },
    ]),
    t("technology_ui_groups_tables", [{ key: "grp_a", colour_red: 9, colour_green: 8, colour_blue: 7 }]),
    loc(
      [
        ["technologies_onscreen_name_t_one", "Tech One (mod B)"],
        ["technologies_long_description_t_one", "Long one (B) {{tr:rep}}"],
        ["effects_description_e_atk", "Strike %n%"],
        ["technology_ui_tabs_localised_name_tab_new", "Fresh Tab"],
      ],
      "b",
    ),
    png("ui\\campaign ui\\technologies\\mod_icon.png", "mod b icon (wins over A)"),
  ]);
  await addMod("c_plain.pack", "Mod C", [{ name: "script\\x.lua", buffer: Buffer.from("-- nothing") }]);
  return { root, dataFolder, mods };
};
