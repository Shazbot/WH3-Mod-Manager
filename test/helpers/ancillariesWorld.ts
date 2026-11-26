// A small synthetic world for the Ancillaries data (S3d-1): a game data folder with a `db.pack` (the vanilla tables and
// icons), `local_en.pack` (loc) and four mods exercising the rules: override priority between two mods (the first sorted
// mod wins), loc priority with an empty mod text (with a row that records the key: shadows; without: does not) and an
// empty vanilla text, a `{{tr:..}}` replacement, icons overridden by a mod, a mod type with its own icon, new effects,
// a damaged table and a translation-only mod. Tables are written with the real bundled schema so the TypeScript and
// Rust readers see the same layout.
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import { writeRawPack } from "../../src/packCore";
import type { DBVersion } from "../../src/packFileTypes";
import { locTable } from "./vanillaCacheSynthetic";
import { metadata, table, type Row, type SchemaFor } from "./visualsUnitsWorld";

export interface AncillariesWorld {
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

export const buildAncillariesWorld = async (root: string, schemaFor: SchemaFor): Promise<AncillariesWorld> => {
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

  const ancillaryCols = ["key", "category", "subcategory", "type", "uniqueness_score"];
  await writeRawPack(
    path.join(dataFolder, "db.pack"),
    [
      t(
        "ancillaries_categories_tables",
        rowsOf(
          ["category", "icon_name", "sort_order"],
          ["weapon", "icon_w", "1"],
          ["armour", "icon_a", "2"],
          ["talisman", "", "3"],
        ),
      ),
      t("ancillaries_subcategories_tables", rowsOf(["subcategory"], ["sub_b"], ["sub_a"])),
      t(
        "ancillary_uniqueness_groupings_tables",
        rowsOf(
          ["group_key", "uniqueness_min", "uniqueness_max", "col_r", "col_g", "col_b", "ui_state"],
          ["common", "0", "50", "100", "110", "120", "state_common"],
          ["rare", "51", "100", "300", "20", "-5", ""],
        ),
      ),
      t(
        "ancillary_types_tables",
        rowsOf(
          ["type", "ui_icon"],
          ["t_sword", "ui/campaign ui/ancillaries/sword.png"],
          ["t_shield", "ui\\campaign ui\\ancillaries\\shield.png"],
          ["t_none", ""],
        ),
      ),
      t(
        "effects_tables",
        rowsOf(
          ["effect", "icon", "is_positive_value_good"],
          ["eff_a", "a.png", "true"],
          ["eff_b", "b.png", "false"],
          ["eff_c", "", "true"],
          ["eff_unused", "a.png", "true"],
        ),
      ),
      t(
        "ancillaries_tables",
        rowsOf(
          ancillaryCols,
          ["anc_sword", "weapon", "", "t_sword", "10"],
          ["anc_shield", "armour", "sub_a", "t_shield", "70"],
          ["anc_charm", "talisman", "sub_b", "t_none", "40"],
          ["anc_plain", "weapon", "", "t_sword", "95"],
        ),
      ),
      t("ancillary_info_tables", rowsOf(["ancillary"], ["anc_sword"], ["anc_shield"], ["anc_plain"])),
      t(
        "ancillary_to_effects_tables",
        rowsOf(
          ["ancillary", "effect", "effect_scope", "value"],
          ["anc_sword", "eff_a", "faction_to_faction_own", "5"],
          ["anc_sword", "eff_b", "character_to_character_own", "-3"],
          ["anc_shield", "eff_a", "character_to_character_own", "2"],
          ["anc_shield", "eff_c", "character_to_character_own", "1"],
          ["anc_charm", "eff_a", "faction_to_faction_own", "4"],
        ),
      ),
      png("ui\\campaign ui\\ancillaries\\sword.png", "vanilla sword"),
      png("ui\\campaign ui\\ancillaries\\shield.png", "vanilla shield"),
      png("ui\\skins\\default\\icon_w.png", "icon w"),
      png("ui\\skins\\default\\icon_a.png", "icon a"),
      png("ui\\campaign ui\\effect_bundles\\a.png", "effect a"),
      png("ui\\campaign ui\\effect_bundles\\b.png", "effect b"),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [
      loc(
        [
          ["ancillaries_onscreen_name_anc_sword", "Sword"],
          ["ancillaries_onscreen_name_anc_shield", "Shield"],
          ["ancillaries_onscreen_name_anc_charm", "Charm"],
          ["ancillaries_onscreen_name_anc_plain", "Plain"],
          ["ancillaries_explanation_text_anc_sword", "Cuts {{tr:foe}}"],
          ["ancillaries_explanation_text_anc_charm", ""],
          ["ancillaries_colour_text_anc_sword", "It is old."],
          ["ancillaries_categories_onscreen_name_weapon", "Weapons"],
          ["ancillaries_categories_onscreen_name_armour", "Armour"],
          ["ancillaries_subcategories_onscreen_name_sub_a", "Sub A"],
          ["ancillary_uniqueness_groupings_onscreen_name_common", "Common"],
          ["ancillary_uniqueness_groupings_onscreen_name_rare", "Rare"],
          ["ancillary_uniqueness_groupings_description_rare", "Rare things"],
          ["effects_description_eff_a", "Melee attack: %+n"],
          ["effects_description_eff_b", "Speed: %+n%%"],
          ["effects_description_eff_unused", "Unused {{tr:foe}}"],
          ["ui_text_replacements_localised_text_foe", "enemies"],
        ],
        "vanilla",
      ),
    ],
    metadata,
  );
  const mods: AncillariesWorld["mods"] = [];
  const addMod = async (name: string, humanName: string, entries: Array<{ name: string; buffer: Buffer }>) => {
    const file = path.join(modFolder, name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  await addMod("a_mod.pack", "Mod A", [
    t(
      "ancillaries_tables",
      rowsOf(
        ancillaryCols,
        ["anc_sword", "armour", "", "t_sword", "80"],
        ["anc_a_new", "weapon", "sub_a", "t_a", "55"],
        // a row that records the key, so the empty text below shadows the vanilla name
        ["anc_shield", "armour", "sub_a", "t_shield", "70"],
      ),
    ),
    t("ancillary_info_tables", rowsOf(["ancillary"], ["anc_a_new"])),
    t("ancillary_types_tables", rowsOf(["type", "ui_icon"], ["t_a", "ui/campaign ui/ancillaries/a_type.png"])),
    t("effects_tables", rowsOf(["effect", "icon", "is_positive_value_good"], ["eff_new", "new.png", "true"])),
    t(
      "ancillary_to_effects_tables",
      rowsOf(
        ["ancillary", "effect", "effect_scope", "value"],
        ["anc_a_new", "eff_new", "faction_to_faction_own", "9"],
        ["anc_a_new", "eff_a", "character_to_character_own", "1.5"],
        ["anc_sword", "eff_a", "faction_to_faction_own", "50"],
      ),
    ),
    loc(
      [
        ["ancillaries_onscreen_name_anc_sword", "Sword (mod A)"],
        ["ancillaries_onscreen_name_anc_a_new", "Newcomer"],
        ["ancillaries_onscreen_name_anc_shield", ""],
        ["ancillaries_explanation_text_anc_a_new", "Brand {{tr:foe}}"],
        ["effects_description_eff_new", "New effect: %+n"],
        ["ui_text_replacements_localised_text_foe", "foes (A)"],
      ],
      "a",
    ),
    png("ui\\campaign ui\\ancillaries\\a_type.png", "mod a type"),
    png("ui\\campaign ui\\effect_bundles\\new.png", "mod a new effect"),
    // overrides a vanilla icon: the mod wins
    png("ui\\campaign ui\\ancillaries\\sword.png", "mod a sword"),
  ]);
  await addMod("b_mod.pack", "Mod B", [
    t(
      "ancillaries_tables",
      rowsOf(
        ancillaryCols,
        ["anc_sword", "talisman", "sub_b", "t_shield", "20"],
        ["anc_b_new", "talisman", "", "t_none", "30"],
      ),
    ),
    t("ancillary_info_tables", rowsOf(["ancillary"], ["anc_b_new"])),
    t("ancillaries_categories_tables", rowsOf(["category", "icon_name", "sort_order"], ["talisman", "icon_w", "0"])),
    t(
      "ancillary_to_effects_tables",
      rowsOf(
        ["ancillary", "effect", "effect_scope", "value"],
        ["anc_b_new", "eff_b", "character_to_character_own", "7"],
        ["anc_sword", "eff_a", "faction_to_faction_own", "60"],
      ),
    ),
    loc(
      [
        ["ancillaries_onscreen_name_anc_sword", "Sword (mod B)"],
        ["ancillaries_onscreen_name_anc_b_new", "Brother"],
        ["ancillaries_categories_onscreen_name_talisman", "Talismans (B)"],
      ],
      "b",
    ),
    png("ui\\skins\\default\\icon_w.png", "mod b icon w"),
  ]);
  // a table the reader cannot parse completely
  await addMod("c_damaged.pack", "Mod C", [
    t(
      "ancillaries_tables",
      rowsOf(
        ancillaryCols,
        ["anc_damaged", "weapon", "", "t_sword", "1"],
        ["anc_damaged_2", "weapon", "", "t_sword", "2"],
      ),
      "data",
      5,
    ),
    t("ancillary_info_tables", rowsOf(["ancillary"], ["anc_damaged"])),
  ]);
  // translation only: no rows. Its empty text for a key without a row of its own does not shadow vanilla
  await addMod("d_translation.pack", "Mod D", [
    loc(
      [
        ["ancillaries_onscreen_name_anc_charm", ""],
        ["ancillaries_onscreen_name_anc_plain", "Schlicht"],
        ["ancillaries_explanation_text_anc_shield", "Mod D explanation"],
        ["ancillaries_categories_onscreen_name_weapon", "Waffen"],
        ["effects_description_eff_c", "Effect C: %+n"],
      ],
      "d",
    ),
  ]);
  if (problems.length) throw new Error([...new Set(problems)].join("\n"));
  return { root, dataFolder, mods };
};
