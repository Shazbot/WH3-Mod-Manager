/**
 * Freezes the rows the save paths build together with the bytes the TypeScript serialiser writes for them, so
 * `save_serialisation_tests.rs` can hold the Rust encoder to the same bytes. Run with UPDATE_GOLDENS=1 to rewrite.
 */
import { readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

vi.mock("../src/native/zstd", () => ({ decompress: vi.fn(async (input: Uint8Array) => input) }));
vi.mock("electron-is-dev", () => ({ default: false }));

import { buildPackedFilesFromNewRows as buildAncillaries } from "../src/ancillariesData/save";
import { ancillariesEditReducer, emptyAncillariesEditState } from "../src/ancillariesData/edits";
import { buildPackedFilesFromNewRows as buildBuildings } from "../src/buildingsData/save";
import { buildingsEditReducer, emptyBuildingsEditState } from "../src/buildingsData/edits";
import { serializePackFileDataToBuffer } from "../src/packFileSerializer";
import { LocVersion, type DBField, type DBVersion, type PackedFile } from "../src/packFileTypes";
import { buildRowFromValues } from "../src/utility/dbRowCells";

const field = (name: string, field_type: DBField["field_type"], default_value = "", is_key = false): DBField => ({
  name,
  field_type,
  default_value,
  is_key,
  is_filename: false,
  is_reference: [],
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const ancillaries: DBVersion = {
  version: 4,
  fields: [
    field("key", "StringU8", "", true),
    field("subcategory", "OptionalStringU8"),
    field("uniqueness_score", "I32", "0"),
    field("transferrable", "Boolean", "true"),
    field("legendary_item", "Boolean", "false"),
  ],
};
const effects: DBVersion = {
  version: 0,
  fields: [field("ancillary", "StringU8", "", true), field("effect", "StringU8", "", true), field("value", "F32", "0")],
};
const buildings: DBVersion = {
  version: 3,
  fields: [
    field("level_name", "StringU8", "", true),
    field("optional_set", "OptionalStringU8"),
    field("optional_empty", "OptionalStringU8"),
    field("level", "I32", "0"),
    field("cost", "I64", "0"),
    field("weight", "F32", "0"),
    field("visible_in_ui", "Boolean", "true"),
    field("disabled", "Boolean", "false"),
  ],
};

const newRows = (table: string, values: Record<string, string>[]) =>
  values.map((row) => ({ table, origin: "manual" as const, values: row }));

const ancillaryFiles = (table: string, schema: DBVersion, values: Record<string, string>[]) =>
  buildAncillaries({
    state: ancillariesEditReducer(emptyAncillariesEditState(), { type: "addRows", rows: newRows(table, values) }),
    tableSchemas: { [table]: schema },
    fileName: "!!!me_ancillaries",
  }).files;

const buildingFiles = (values: Record<string, string>[]) =>
  buildBuildings({
    state: buildingsEditReducer(emptyBuildingsEditState(), {
      type: "addRows",
      rows: newRows("building_levels_tables", values),
    }),
    tableSchemas: { building_levels_tables: buildings },
    fileName: "!!!me_buildings",
  }).files;

const locFile = (rows: [string, string, string][]): PackedFile =>
  ({
    name: "text\\db\\my_mod.loc",
    schemaFields: rows.flatMap(([key, text, tooltip]) => buildRowFromValues(LocVersion, { key, text, tooltip })),
    tableSchema: LocVersion,
  }) as PackedFile;

const text = (name: string, values: string[]) =>
  buildingFiles(values.map((value) => ({ level_name: name, optional_set: value })));

const cases: Record<string, PackedFile[]> = {
  ancillaries: ancillaryFiles("ancillaries_tables", ancillaries, [
    { key: "my_anc_1", subcategory: "", uniqueness_score: "80", transferrable: "true", legendary_item: "false" },
    { key: "x", uniqueness_score: "not a number" },
  ]),
  effects: ancillaryFiles("ancillary_to_effects_tables", effects, [
    { ancillary: "my_anc_1", effect: "wh_main_effect_character_stat_weapon_strength", value: "12.5" },
  ]),
  buildings: buildingFiles([
    {
      level_name: "my_building_1",
      optional_set: "something",
      optional_empty: "",
      level: "3",
      cost: "1500",
      weight: "2.5",
      visible_in_ui: "true",
      disabled: "false",
    },
    { level_name: "second", level: "not a number" },
  ]),
  "non-ascii string cells": text("Éé日", ["café ünï 日本", ""]),
  "one loc row": [locFile([["land_units_onscreen_name_pj_unit", "My Unit", "false"]])],
  "non-ascii loc text": [locFile([["k", "Épée des Ténèbres — 剣", "true"]])],
  "several loc rows": [
    locFile([
      ["a", "first", "false"],
      ["b", "second", "true"],
      ["c", "", "false"],
    ]),
  ],
  "empty loc": [locFile([])],
};

const goldenPath = path.join(__dirname, "fixtures", "rustSaveSerialisationGolden.json");

describe("the save serialisation golden", () => {
  it("is what the TypeScript save paths build and write", () => {
    const built = Object.entries(cases).map(([name, files]) => ({
      name,
      files: files.map((file) => ({
        name: file.name,
        version: file.version ?? null,
        tableSchema: file.tableSchema,
        schemaFields: file.schemaFields,
        bytes: serializePackFileDataToBuffer(file).toString("base64"),
      })),
    }));
    const json = JSON.stringify(built, null, 1) + "\n";
    if (process.env.UPDATE_GOLDENS) writeFileSync(goldenPath, json);
    expect(JSON.parse(readFileSync(goldenPath, "utf8"))).toEqual(JSON.parse(json));
  });
});
