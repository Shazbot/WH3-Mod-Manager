import { describe, expect, it } from "vitest";

import {
  dbClonePackedFilesToBuildingsRows,
  filterDuplicateBuildingsCloneRows,
  filterDuplicateDBCloneRows,
} from "../src/buildingsData/dbCloneRows";
import { LOC_TABLE } from "../src/buildingsData/edits";
import {
  LocVersion,
  type DBField,
  type DBVersion,
  type PackedFile,
  type SCHEMA_FIELD_TYPE,
} from "../src/packFileTypes";

const field = (name: string, type: SCHEMA_FIELD_TYPE, isKey: boolean, defaultValue: string): DBField => ({
  name,
  field_type: type,
  is_key: isKey,
  default_value: defaultValue,
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const schema: DBVersion = {
  version: 3,
  fields: [field("key", "StringU8", true, ""), field("cost", "I32", false, "0")],
};

const cell = (name: string, value: string, type: SCHEMA_FIELD_TYPE = "StringU8") => ({
  name,
  type,
  resolvedKeyValue: value,
  fields: [],
  isKey: name === "key",
});

describe("DB Clone rows for Buildings", () => {
  it("skips exact rows already pending while retaining changed overrides", () => {
    const existingRows = [
      {
        id: "row_1",
        groupId: "group_1",
        table: "example_tables",
        values: { key: "clone_a", cost: "100" },
        origin: "clone" as const,
      },
    ];
    const generatedRows = [
      { table: "example_tables", values: { key: "clone_a", cost: "100" }, origin: "clone" as const },
      { table: "example_tables", values: { key: "clone_a", cost: "200" }, origin: "clone" as const },
      { table: "example_tables", values: { key: "clone_b", cost: "300" }, origin: "clone" as const },
      { table: "example_tables", values: { key: "clone_b", cost: "300" }, origin: "clone" as const },
    ];

    expect(filterDuplicateBuildingsCloneRows(generatedRows, existingRows, { example_tables: schema })).toEqual([
      generatedRows[1],
      generatedRows[2],
    ]);
  });

  it("uses the same duplicate filter for ancillary-shaped pending rows", () => {
    const existingRows = [{ table: "ancillaries_tables", values: { key: "anc_a", type: "type_a" } }];
    const generatedRows = [
      { table: "ancillaries_tables", values: { key: "anc_a", type: "type_a" }, origin: "clone" as const },
      { table: "ancillaries_tables", values: { key: "anc_b", type: "type_a" }, origin: "clone" as const },
    ];

    expect(filterDuplicateDBCloneRows(generatedRows, existingRows, { ancillaries_tables: schema })).toEqual([
      generatedRows[1],
    ]);
  });

  it("converts generated DB and localization files into clone-origin pending rows", () => {
    const packedFiles: PackedFile[] = [
      {
        name: "db\\example_tables\\clone_",
        file_size: 0,
        start_pos: -1,
        tableSchema: schema,
        schemaFields: [
          cell("key", "clone_a"),
          cell("cost", "100", "I32"),
          cell("key", "clone_b"),
          cell("cost", "200", "I32"),
        ],
      },
      {
        name: "text\\db\\clone_.loc",
        file_size: 0,
        start_pos: -1,
        tableSchema: LocVersion,
        schemaFields: [
          cell("key", "building_clone_a"),
          cell("text", "Clone A", "StringU16"),
          cell("tooltip", "false", "Boolean"),
        ],
      },
    ];

    const result = dbClonePackedFilesToBuildingsRows(packedFiles);

    expect(result.tableSchemas).toEqual({ example_tables: schema });
    expect(result.rows).toEqual([
      { table: "example_tables", origin: "clone", values: { key: "clone_a", cost: "100" } },
      { table: "example_tables", origin: "clone", values: { key: "clone_b", cost: "200" } },
      {
        table: LOC_TABLE,
        origin: "clone",
        values: { key: "building_clone_a", text: "Clone A", tooltip: "false" },
      },
    ]);
  });
});
