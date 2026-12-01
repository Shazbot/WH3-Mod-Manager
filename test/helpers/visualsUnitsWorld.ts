// A small synthetic world for the Visuals unit list (S3a): a game data folder with a `db.pack` and a `local_en.pack`,
// and four mods that exercise every priority rule of the build (DB priority = first sorted mod wins, origin = last
// sorted mod first, replace-in-place by faction, text replacements, empty keys, a damaged table, an empty loc value).
// Tables are written with the real bundled schema so the TypeScript and the Rust readers see the same layout. The
// expected unit list was produced by the retired TypeScript build and by Rust, which agreed (see
// test/fixtures/visualsUnitsSyntheticGolden.json and test/visuals/visualsUnitsRustSynthetic.node.test.ts).
import { mkdirSync } from "node:fs";
import * as path from "node:path";
import { makeRowFields } from "../../src/automation/tables";
import { serializeDbTable, writeRawPack } from "../../src/packCore";
import type { DBVersion } from "../../src/packFileTypes";
import { locTable } from "./vanillaCacheSynthetic";

export type Row = Record<string, string | number | boolean>;
export type SchemaFor = (table: string) => DBVersion;

export const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [] as string[],
};

export interface VisualsWorld {
  root: string;
  dataFolder: string;
  dbPackPath: string;
  mods: Array<{ path: string; humanName?: string; name: string; loadOrder: number }>;
  /** The vanilla localisation entries (what `local_en.pack` holds). */
  vanillaLocs: Array<[string, string]>;
}

/** The real schema has many columns the build never reads; they get a neutral value of their type. */
const withDefaults = (schema: DBVersion, row: Row): Row => {
  const full: Row = {};
  for (const field of schema.fields) {
    if (field.name in row) full[field.name] = row[field.name];
    else if (field.field_type === "Boolean") full[field.name] = false;
    else if (field.field_type === "I64") full[field.name] = "0";
    else if (["I16", "I32", "F32", "F64", "ColourRGB"].includes(field.field_type)) full[field.name] = 0;
    else full[field.name] = "";
  }
  return full;
};

export const table = (schemaFor: SchemaFor, name: string, rows: Row[], file = "data", cut = 0) => {
  const schema = schemaFor(name);
  const buffer = serializeDbTable(
    schema,
    rows.map((row) => makeRowFields(schema, withDefaults(schema, row), true)),
    { version: schema.version },
  );
  return { name: `db\\${name}\\${file}`, buffer: cut ? buffer.subarray(0, buffer.length - cut) : buffer };
};

export const buildVisualsWorld = async (root: string, schemaFor: SchemaFor): Promise<VisualsWorld> => {
  const dataFolder = path.join(root, "game", "data");
  const modFolder = path.join(root, "mods");
  mkdirSync(dataFolder, { recursive: true });
  mkdirSync(modFolder, { recursive: true });
  const t = (name: string, rows: Row[], file?: string, cut?: number) => table(schemaFor, name, rows, file, cut);

  const vanillaLocs: Array<[string, string]> = [
    ["land_units_onscreen_name_u_a", "Alpha {{tr:rep}} and {{TR:nested}}"],
    ["ui_text_replacements_localised_text_rep", "Rep"],
    ["ui_text_replacements_localised_text_nested", "{{tr:rep}}"],
    ["land_units_onscreen_name_u_b", "Beta"],
    ["land_units_onscreen_name_u_d", ""],
    ["land_units_onscreen_name_u_f", "Fox {{tr:missing_key}}"],
    ["cultures_subcultures_name_sub1", "Sub One"],
    ["cultures_name_cult2", "Culture Two"],
    ["land_units_onscreen_name_u_e", "Echo vanilla"],
  ];
  const dbPackPath = path.join(dataFolder, "db.pack");
  await writeRawPack(
    dbPackPath,
    [
      t("land_units_tables", [
        { key: "u_a" },
        { key: "u_b" },
        { key: "u_c" },
        { key: "u_d" },
        { key: "" },
        { key: "u_f" },
      ]),
      t("main_units_tables", [
        { unit: "mu_a", land_unit: "u_a", caste: "melee_infantry" },
        { unit: "mu_b", land_unit: "u_b", caste: "cavalry" },
        { unit: "mu_orphan", land_unit: "", caste: "ignored" },
        { unit: "", land_unit: "u_d", caste: "monster" },
      ]),
      t("unit_variants_tables", [
        { unit: "u_a", faction: "f1", variant: "v1", name: "n1", unit_card: "c1" },
        { unit: "u_a", faction: "f2", variant: "v2", name: "", unit_card: "" },
        { unit: "u_a", faction: "f1", variant: "v1b", name: "n1b", unit_card: "c1b" },
        { unit: "u_b", faction: "f1", variant: "v_missing", name: "", unit_card: "" },
        { unit: "u_f", faction: "", variant: "v_blank", name: "", unit_card: "" },
        { unit: "", faction: "f1", variant: "v1", name: "", unit_card: "" },
      ]),
      t("variants_tables", [
        { variant_name: "v1", variant_filename: "a/b", tech_folder: "tf", scale: 1.5, mount_scale: 0.25 },
        {
          variant_name: "v1b",
          variant_filename: "variantmeshes\\variantmeshdefinitions\\x.variantmeshdefinition",
          scale: 1,
        },
        { variant_name: "v2", variant_filename: "VariantMeshes\\other\\Y", scale: 2.0005, scale_variation: 0.1 },
        { variant_name: "v_blank", variant_filename: "  ", scale: 1 },
        { variant_name: "", variant_filename: "dropped", scale: 1 },
      ]),
      t("units_custom_battle_permissions_tables", [
        { unit: "mu_a", faction: "f2" },
        { unit: "mu_a", faction: "f1" },
        { unit: "mu_b", faction: "f1" },
        { unit: "u_c", faction: "f3" },
        { unit: "mu_a", faction: "" },
        { unit: "ghost", faction: "f1" },
      ]),
      t("factions_tables", [
        { key: "f1", subculture: "sub1" },
        { key: "f2", subculture: "sub2" },
        { key: "f3", subculture: "" },
        { key: "", subculture: "sub1" },
      ]),
      t("cultures_subcultures_tables", [
        { subculture: "sub1", culture: "cult1" },
        { subculture: "sub2", culture: "cult2" },
      ]),
    ],
    metadata,
  );
  await writeRawPack(
    path.join(dataFolder, "local_en.pack"),
    [{ name: "text\\db\\vanilla.loc", buffer: locTable(vanillaLocs) }],
    metadata,
  );

  const modPath = (name: string) => path.join(modFolder, name);
  const mods: VisualsWorld["mods"] = [];
  const addMod = async (
    name: string,
    humanName: string | undefined,
    entries: Array<{ name: string; buffer: Buffer }>,
  ) => {
    const file = modPath(name);
    await writeRawPack(file, entries, metadata);
    mods.push({ path: file, humanName, name, loadOrder: mods.length });
  };
  // first sorted: wins the tables, owns u_e only when it is the first of the reversed order (it is not)
  await addMod("a_first.pack", " Mod A ", [
    t("land_units_tables", [{ key: "u_a" }, { key: "u_e" }]),
    t("main_units_tables", [{ unit: "mu_a", land_unit: "u_a", caste: "ranged_infantry" }]),
    t("unit_variants_tables", [
      { unit: "u_a", faction: "f1", variant: "v1_mod", name: "mod name", unit_card: "mod card" },
      { unit: "u_a", faction: "f9", variant: "v9", name: "", unit_card: "" },
    ]),
    t("variants_tables", [
      { variant_name: "v1_mod", variant_filename: "mod_a/file", scale: 3 },
      { variant_name: "v1", variant_filename: "mod_a/override", scale: 9 },
    ]),
    t("factions_tables", [{ key: "f9", subculture: "sub9" }]),
    t("cultures_subcultures_tables", [{ subculture: "sub9", culture: "cult9" }]),
    // two loc files: the later file in pack order wins, and a later empty value removes the key
    {
      name: "text\\db\\a_first.loc",
      buffer: locTable([
        ["land_units_onscreen_name_u_a", "Alpha A first"],
        ["cultures_subcultures_name_sub9", "Nine"],
        ["land_units_onscreen_name_u_e", "Echo A"],
      ]),
    },
    {
      name: "text\\db\\b_second.loc",
      buffer: locTable([
        ["land_units_onscreen_name_u_a", "Alpha A mod {{tr:rep}}"],
        ["land_units_onscreen_name_u_e", ""],
        ["_leading", "Leading"],
        ["", "no key"],
      ]),
    },
  ]);
  await addMod("b_second.pack", undefined, [
    t("land_units_tables", [{ key: "u_e" }, { key: "u_g" }]),
    t("unit_variants_tables", [{ unit: "u_e", faction: "f9", variant: "v1", name: "", unit_card: "" }]),
    t("variants_tables", [{ variant_name: "v1", variant_filename: "mod_b/file", scale: 5 }]),
    t("units_custom_battle_permissions_tables", [
      { unit: "u_e", faction: "f9" },
      { unit: "u_g", faction: "f1" },
    ]),
    {
      name: "text\\db\\only.loc",
      buffer: locTable([
        ["land_units_onscreen_name_u_e", "Echo B"],
        ["land_units_onscreen_name_u_g", "Golf"],
      ]),
    },
  ]);
  // a damaged table (cut inside the last row) and a table file the schema does not know
  await addMod("c_damaged.pack", "Mod C", [
    t(
      "unit_variants_tables",
      [
        { unit: "u_b", faction: "f2", variant: "v2", name: "kept", unit_card: "" },
        { unit: "u_b", faction: "f3", variant: "v2", name: "lost with the cut", unit_card: "" },
      ],
      "data",
      5,
    ),
    t("land_units_tables", [{ key: "u_c" }]),
    { name: "db\\no_such_tables\\data", buffer: Buffer.from([1, 2, 3]) },
    { name: "text\\db\\broken.loc", buffer: Buffer.from([0xff, 0xfe, 0x4c]) },
  ]);
  // a mod without any tables or locs
  await addMod("d_plain.pack", "Mod D", [{ name: "script\\x.lua", buffer: Buffer.from("-- nothing") }]);
  return { root, dataFolder, dbPackPath, mods, vanillaLocs };
};
