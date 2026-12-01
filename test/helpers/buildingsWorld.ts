// A small synthetic world for the Buildings data (S3d-2): a game data folder with a `db.pack` (the vanilla tables), a
// `ui2.pack` (the building frame, building / effect / unit icons, a faction flag, a diplomacy icon), `local_en.pack`
// (loc) and three mods exercising the rules: a mod adding a chain and a culture variant icon, row priority between two
// mods (the first sorted mod wins), loc priority with a `{{tr:..}}` replacement, a mod icon overriding a vanilla one,
// and a translation-only mod. Tables are written with the real bundled schema so the TypeScript and Rust readers see
// the same layout.
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import { writeRawPack } from "../../src/packCore";
import type { DBVersion } from "../../src/packFileTypes";
import { locTable } from "./vanillaCacheSynthetic";
import { metadata, table, type Row, type SchemaFor } from "./visualsUnitsWorld";

export interface BuildingsWorld {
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

export const buildBuildingsWorld = async (root: string, schemaFor: SchemaFor): Promise<BuildingsWorld> => {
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

  const levelCols = ["level_name", "chain", "level", "visible_in_ui", "building_instance_key"];
  await writeRawPack(
    path.join(dataFolder, "db.pack"),
    [
      t("campaigns_tables", rowsOf(["campaign_name"], ["camp_main"])),
      t("regions_tables", rowsOf(["key"], ["region_a"], ["region_b"])),
      t("cultures_tables", rowsOf(["key"], ["cul_emp"], ["cul_dwf"])),
      t(
        "cultures_subcultures_tables",
        rowsOf(["subculture", "culture"], ["sub_emp", "cul_emp"], ["sub_dwf", "cul_dwf"]),
      ),
      t(
        "factions_tables",
        rowsOf(
          ["key", "subculture", "flags_path"],
          ["fac_emp", "sub_emp", "ui/Flags/emp_fac"],
          ["fac_dwf", "sub_dwf", ""],
        ),
      ),
      t("slot_templates_tables", rowsOf(["key", "resource"], ["tmpl_a", "res_a"], ["tmpl_b", ""])),
      t(
        "start_pos_region_slot_templates_tables",
        rowsOf(
          ["campaign", "id", "region", "slot_template", "slot_type"],
          ["camp_main", "1", "region_a", "tmpl_a", "primary"],
          ["camp_main", "2", "region_b", "tmpl_b", "secondary"],
        ),
      ),
      t(
        "building_chains_tables",
        rowsOf(["key", "building_superchain"], ["chain_a", "super_a"], ["chain_b", "super_a"]),
      ),
      t("building_instances_tables", rowsOf(["key", "num_instances"], ["inst_a", "1"])),
      t(
        "building_levels_tables",
        rowsOf(
          levelCols,
          ["a_1", "chain_a", "0", "true", "inst_a"],
          ["a_2", "chain_a", "1", "true", "inst_a"],
          ["b_1", "chain_b", "0", "true", ""],
          ["b_hidden", "chain_b", "1", "false", ""],
        ),
      ),
      t(
        "building_culture_variants_tables",
        rowsOf(
          ["building", "culture", "subculture", "faction", "disables", "icon"],
          ["a_1", "cul_emp", "", "", "false", "ic_a"],
          ["a_1", "cul_dwf", "", "", "true", ""],
          ["a_2", "", "", "", "false", "ic_b.png"],
          ["b_1", "", "", "", "false", "ic_a"],
        ),
      ),
      t(
        "building_sets_tables",
        rowsOf(["key", "sort_order", "show_in_ui"], ["set_one", "1", "true"], ["set_two", "2", "true"]),
      ),
      t(
        "building_set_to_building_junctions_tables",
        rowsOf(
          ["building_chain", "building_level", "building_set", "exclude"],
          ["chain_a", "", "set_one", "false"],
          ["chain_b", "", "set_two", "false"],
        ),
      ),
      t("building_upgrades_junction_tables", rowsOf(["from", "to"], ["a_1", "a_2"])),
      t(
        "slot_template_permitted_building_chains_tables",
        rowsOf(
          ["slot_template", "chain", "chain_set", "super_chain", "remove"],
          ["tmpl_a", "chain_a", "", "", "false"],
          ["tmpl_a", "chain_b", "", "", "false"],
          ["tmpl_b", "chain_b", "", "", "false"],
        ),
      ),
      t(
        "effects_tables",
        rowsOf(
          ["effect", "icon", "is_positive_value_good"],
          ["eff_a", "a.png", "true"],
          ["eff_up", "daemon/Up.png", "true"],
        ),
      ),
      t(
        "building_effects_junction_tables",
        rowsOf(
          ["building", "effect", "effect_scope", "value"],
          ["a_1", "eff_a", "province_to_province_own", "5"],
          ["a_2", "eff_a", "province_to_province_own", "9"],
          ["a_2", "eff_up", "province_to_province_own", "2"],
        ),
      ),
      t(
        "building_units_allowed_tables",
        rowsOf(["key", "building", "unit", "enabled"], ["1", "a_2", "unit_spear", "true"]),
      ),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "ui2.pack"),
    [
      png("ui\\skins\\default\\building_frame.png", "frame"),
      png("ui\\buildings\\icons\\ic_a.png", "ic a"),
      png("ui\\buildings\\icons\\ic_b.png", "ic b"),
      png("ui\\buildings\\icons\\browse_only.png", "browse"),
      png("ui\\campaign ui\\effect_bundles\\a.png", "effect a"),
      png("ui\\campaign ui\\effect_bundles\\daemon\\up.png", "effect up"),
      png("ui\\flags\\emp_fac\\mon_64.png", "flag emp"),
      png("ui\\campaign ui\\diplomacy_icons\\diplomatic_option_soft_access.png", "diplomacy"),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [
      loc(
        [
          ["building_chains_encyclopedia_name_chain_a", "Chain A"],
          ["building_chains_encyclopedia_name_chain_b", "Chain B {{tr:tok}}"],
          ["building_levels_onscreen_name_a_1", "Level A1"],
          ["building_levels_onscreen_name_a_2", "Level A2"],
          ["building_sets_onscreen_name_set_one", "Set One"],
          ["effects_description_eff_a", "Income: %+n"],
          ["effects_description_eff_up", "Upkeep: %+n"],
          ["ui_text_replacements_localised_text_tok", "(vanilla)"],
        ],
        "vanilla",
      ),
    ],
    metadata,
  );
  const mods: BuildingsWorld["mods"] = [];
  const addMod = async (name: string, humanName: string, entries: Array<{ name: string; buffer: Buffer }>) => {
    const file = path.join(modFolder, name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  // adds a chain, a variant with its own icon, overrides a level, renames a chain and overrides a vanilla icon
  await addMod("a_mod.pack", "Mod A", [
    t("building_chains_tables", rowsOf(["key", "building_superchain"], ["chain_c", "super_c"])),
    t(
      "building_levels_tables",
      rowsOf(levelCols, ["c_1", "chain_c", "0", "true", ""], ["a_2", "chain_a", "1", "true", "inst_a"]),
    ),
    t(
      "building_culture_variants_tables",
      rowsOf(
        ["building", "culture", "subculture", "faction", "disables", "icon"],
        ["c_1", "", "", "", "false", "ic_c"],
      ),
    ),
    t(
      "building_set_to_building_junctions_tables",
      rowsOf(["building_chain", "building_level", "building_set", "exclude"], ["chain_c", "", "set_one", "false"]),
    ),
    t(
      "slot_template_permitted_building_chains_tables",
      rowsOf(["slot_template", "chain", "chain_set", "super_chain", "remove"], ["tmpl_a", "chain_c", "", "", "false"]),
    ),
    loc(
      [
        ["building_chains_encyclopedia_name_chain_a", "Chain A (mod A)"],
        ["building_chains_encyclopedia_name_chain_c", "Chain C"],
        ["ui_text_replacements_localised_text_tok", "(mod A)"],
      ],
      "a",
    ),
    png("ui\\buildings\\icons\\ic_c.png", "mod a ic c"),
    png("ui\\buildings\\icons\\ic_a.png", "mod a ic a"),
  ]);
  // overrides the same level as A (the first sorted mod wins) and renames the chain too
  await addMod("b_mod.pack", "Mod B", [
    t("building_levels_tables", rowsOf(levelCols, ["a_2", "chain_b", "3", "true", ""])),
    t(
      "building_effects_junction_tables",
      rowsOf(["building", "effect", "effect_scope", "value"], ["a_1", "eff_a", "province_to_province_own", "50"]),
    ),
    loc([["building_chains_encyclopedia_name_chain_a", "Chain A (mod B)"]], "b"),
  ]);
  // translation only: no rows, an empty text for a key without a row of its own does not shadow vanilla
  await addMod("c_translation.pack", "Mod C", [
    loc(
      [
        ["building_chains_encyclopedia_name_chain_b", ""],
        ["building_levels_onscreen_name_a_1", "Stufe A1"],
        ["building_sets_onscreen_name_set_one", "Satz Eins"],
      ],
      "c",
    ),
  ]);
  if (problems.length) throw new Error([...new Set(problems)].join("\n"));
  return { root, dataFolder, mods };
};
