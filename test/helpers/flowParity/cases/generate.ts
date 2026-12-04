import { baseModEntries, overrideModEntries, run, standardSchemas } from "./data";
import { buildFixture, col, dumpNode, edge, node, saveNode, schemaOf, textEntry } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };

const landTransformations = (handle: string) => [
  {
    sourceColumn: "category",
    transformationType: "filterequal",
    filterValue: "cavalry",
    outputColumnName: "skip",
    targetTableHandleId: handle,
  },
  {
    sourceColumn: "key",
    transformationType: "prefix",
    prefix: "gen_",
    outputColumnName: "key",
    targetTableHandleId: handle,
  },
  { sourceColumn: "category", transformationType: "none", outputColumnName: "category", targetTableHandleId: handle },
  {
    sourceColumn: "hit_points",
    transformationType: "multiply",
    numericValue: 1.5,
    outputColumnName: "hit_points",
    targetTableHandleId: handle,
  },
  {
    sourceColumn: "damage",
    transformationType: "add",
    numericValue: 0.5,
    outputColumnName: "damage",
    targetTableHandleId: handle,
  },
  {
    sourceColumn: "speed",
    transformationType: "divide",
    numericValue: 0,
    outputColumnName: "speed",
    targetTableHandleId: handle,
  },
  { sourceColumn: "is_ranged", transformationType: "none", outputColumnName: "is_ranged", targetTableHandleId: handle },
  {
    sourceColumn: "cost",
    transformationType: "counter",
    startNumber: 0,
    outputColumnName: "cost",
    targetTableHandleId: handle,
  },
];

const generateConfig = (versions: Record<string, unknown>) => ({
  transformations: [
    ...landTransformations("out_land"),
    {
      sourceColumn: "category",
      transformationType: "prefix",
      prefix: "cat_",
      outputColumnName: "key",
      targetTableHandleId: "out_cat",
    },
    {
      sourceColumn: "category",
      transformationType: "suffix",
      suffix: " units",
      outputColumnName: "label",
      targetTableHandleId: "out_cat",
    },
  ],
  outputTables: [
    { handleId: "out_land", name: "Land", existingTableName: "land_units_tables", tableVersion: 1, columnMapping: [] },
    {
      handleId: "out_cat",
      name: "Categories",
      existingTableName: "unit_categories_tables",
      tableVersion: 1,
      columnMapping: [],
      staticValues: { label: "static" },
    },
  ],
  DBNameToDBVersions: versions,
});

export const generateCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "generate-rows-counters",
      description:
        "Generate Rows with two output handles, every simple transformation, the || defaults (startNumber 0 -> 10000, numericValue 0 -> 1 on divide), a Boolean cell, a counter. Launch context: the same graph runs twice without a counter reset (counters carry across flows), then once with a reset.",
      context: "launch",
      packs: twoMods,
      environment: { schemas },
      runs: [
        ...[
          { name: "first flow", resetCounters: false },
          { name: "second flow, no reset", resetCounters: false },
          { name: "third flow, reset", resetCounters: true },
        ].map((options, runIndex) =>
          run(
            [
              node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
              node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
              node("gen", "generaterows", generateConfig(schemas as any)),
              saveNode("save_land", "gen_land"),
              saveNode("save_cat", "gen_cat"),
              dumpNode("dump_land", `gen_land_${runIndex}`),
              dumpNode("dump_cat", `gen_cat_${runIndex}`),
            ],
            [
              edge("packs", "land"),
              edge("land", "gen"),
              edge("gen", "save_land", "out_land"),
              edge("gen", "save_cat", "out_cat"),
              edge("gen", "dump_land", "out_land"),
              edge("gen", "dump_cat", "out_cat"),
            ],
            { ...options, flowFileName: `whmmflows\\${options.name}` },
          ),
        ),
      ],
      nodes: ["generaterows", "savechanges", "dumptotsv", "tableselectiondropdown", "packedfiles"],
      rules: ["E1", "E11"],
      bugs: ["B5"],
    }),
    await buildFixture({
      name: "generate-rows-schema",
      engineText: [
        { path: "runs/0/nodes/range_no_input/error", prefix: "", source: "V8 TypeError from a TS crash on null input" },
        { path: "runs/0/nodes/big/error", prefix: "The number ", source: "V8 BigInt RangeError" },
      ],
      description:
        "Generate Rows (Schema) writing a custom-schema table from counter_range alone (no input rows), a custom-schema output without schema data (error), an I64 column fed a non-integer (B7: BigInt RangeError), a missing output schema (error), and no input at all (error).",
      packs: twoMods,
      environment: {
        schemas: {
          ...schemas,
          big_ids_tables: [schemaOf([col("id", "I64", { key: true }), col("label", "StringU8")])],
        },
      },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("nothing", "tableselectiondropdown", { selectedTable: "nothing_tables" }),
            node("range_no_input", "generaterowsschema", {
              transformations: [
                {
                  sourceColumn: "n",
                  transformationType: "counter_range",
                  rangeStart: "1",
                  endNumber: "3",
                  rangeIncrement: "1",
                  outputColumnName: "id",
                  targetTableHandleId: "r",
                },
              ],
              outputTables: [{ handleId: "r", name: "R", existingTableName: "__custom_schema__", columnMapping: [] }],
              customSchemaData: [{ id: "c1", name: "id", type: "I32" }],
              DBNameToDBVersions: {},
            }),
            node("range", "generaterowsschema", {
              transformations: [
                {
                  sourceColumn: "n",
                  transformationType: "counter_range",
                  rangeStart: "5",
                  endNumber: "11",
                  rangeIncrement: "2",
                  outputColumnName: "id",
                  targetTableHandleId: "range_out",
                },
                {
                  sourceColumn: "n",
                  transformationType: "prefix",
                  prefix: "row_",
                  outputColumnName: "name",
                  targetTableHandleId: "range_out",
                },
              ],
              outputTables: [
                { handleId: "range_out", name: "Range", existingTableName: "__custom_schema__", columnMapping: [] },
              ],
              customSchemaData: [
                { id: "c1", name: "id", type: "I32" },
                { id: "c2", name: "name", type: "StringU8" },
              ],
              DBNameToDBVersions: {},
            }),
            node("no_schema", "generaterowsschema", {
              transformations: [
                { sourceColumn: "key", transformationType: "none", outputColumnName: "id", targetTableHandleId: "x" },
              ],
              outputTables: [{ handleId: "x", name: "X", existingTableName: "__custom_schema__", columnMapping: [] }],
              DBNameToDBVersions: {},
            }),
            node("big", "generaterows", {
              transformations: [
                {
                  sourceColumn: "hit_points",
                  transformationType: "add",
                  numericValue: 0.5,
                  outputColumnName: "id",
                  targetTableHandleId: "big_out",
                },
                {
                  sourceColumn: "key",
                  transformationType: "none",
                  outputColumnName: "label",
                  targetTableHandleId: "big_out",
                },
              ],
              outputTables: [
                {
                  handleId: "big_out",
                  name: "Big",
                  existingTableName: "big_ids_tables",
                  tableVersion: 1,
                  columnMapping: [],
                },
              ],
              DBNameToDBVersions: {
                big_ids_tables: [schemaOf([col("id", "I64", { key: true }), col("label", "StringU8")])],
              },
            }),
            node("missing_table", "generaterows", {
              transformations: [
                { sourceColumn: "key", transformationType: "none", outputColumnName: "k", targetTableHandleId: "m" },
              ],
              outputTables: [
                { handleId: "m", name: "M", existingTableName: "not_a_table", tableVersion: 1, columnMapping: [] },
              ],
              DBNameToDBVersions: { land_units_tables: schemas.land_units_tables },
            }),
            node("colon_handle", "generaterows", {
              transformations: [
                {
                  sourceColumn: "key",
                  transformationType: "none",
                  outputColumnName: "key",
                  targetTableHandleId: "t:1",
                },
              ],
              outputTables: [
                {
                  handleId: "t:1",
                  name: "T",
                  existingTableName: "land_units_tables",
                  tableVersion: 1,
                  columnMapping: [],
                },
              ],
              DBNameToDBVersions: { land_units_tables: schemas.land_units_tables },
            }),
            dumpNode("dump_colon", "gen_colon"),
            node("lonely", "generaterows", {
              transformations: [
                { sourceColumn: "key", transformationType: "none", outputColumnName: "k", targetTableHandleId: "m" },
              ],
              outputTables: [{ handleId: "m", name: "M", existingTableName: "land_units_tables", columnMapping: [] }],
              DBNameToDBVersions: {},
            }),
            saveNode("save_range", "gen_range"),
            dumpNode("dump_range", "gen_range"),
          ],
          [
            edge("packs", "land"),
            edge("packs", "nothing"),
            edge("nothing", "range"),
            edge("land", "big"),
            edge("land", "colon_handle"),
            edge("colon_handle", "dump_colon", "t:1"),
            edge("land", "missing_table"),
            edge("land", "no_schema"),
            edge("range", "save_range", "range_out"),
            edge("range", "dump_range", "range_out"),
          ],
        ),
      ],
      nodes: [
        "generaterowsschema",
        "generaterows",
        "savechanges",
        "dumptotsv",
        "tableselectiondropdown",
        "packedfiles",
      ],
      rules: ["E4"],
      bugs: ["B6", "B7", "B8"],
    }),
    await buildFixture({
      name: "generate-add-columns-counter",
      description:
        "Get Counter Column, Add Or Transform Columns (prefix, add, rename_substring with $ in the replacement, regex_replace, a condition, overwrite, filters), Custom Schema + Custom Rows Input, and Read TSV From Pack (CRLF file, suffix name match).",
      packs: {
        ...twoMods,
        "tsv_mod.pack": [
          textEntry("text\\import.tsv", "key\tvalue\r\nalpha\t1\r\nbeta\t2\r\n\r\ngamma\t3\r\n"),
          textEntry("text\\other\\ximport.tsv", "key\tvalue\r\nwrong\t0\r\n"),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
            node("tsv_packs", "packedfiles", { textValue: "tsv_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("counter", "getcountercolumn", {
              selectedTable: "land_units_tables",
              selectedColumn: "cost",
              newColumnName: "used_cost",
            }),
            node("counter_empty", "getcountercolumn", { selectedTable: "", selectedColumn: "" }),
            node("addcol", "addnewcolumn", {
              transformations: [
                {
                  sourceColumn: "key",
                  outputColumnName: "key",
                  transformationType: "rename_substring",
                  findSubstring: "wh_",
                  replaceValue: "$&new_",
                  overwriteSource: true,
                },
                {
                  sourceColumn: "category",
                  outputColumnName: "category_tag",
                  transformationType: "prefix",
                  prefix: "tag:",
                },
                {
                  sourceColumn: "hit_points",
                  outputColumnName: "hit_points",
                  transformationType: "add",
                  numericValue: 5,
                  overwriteSource: true,
                  conditionColumn: "category",
                  conditionOperator: "equals",
                  conditionValue: "infantry",
                },
                {
                  sourceColumn: "key",
                  outputColumnName: "key_clean",
                  transformationType: "regex_replace",
                  regexPattern: "_(\\w)$",
                  regexReplacement: "-$1",
                },
                {
                  sourceColumn: "category",
                  outputColumnName: "drop_ranged",
                  transformationType: "filterequal",
                  filterValue: "ranged",
                },
              ],
              DBNameToDBVersions: { land_units_tables: schemas.land_units_tables },
            }),
            node("schema", "customschema", {
              schemaColumns: [
                { id: "c1", name: "effect_key", type: "StringU8" },
                { id: "c2", name: "value", type: "I32" },
              ],
            }),
            node("rows", "customrowsinput", {
              tableName: "contet_effects",
              customRows: [
                { effect_key: "bonus_a", value: "10" },
                { effect_key: "bonus_b", value: "-3" },
              ],
            }),
            node("tsv_schema", "customschema", {
              schemaColumns: [
                { id: "t1", name: "key", type: "StringU8" },
                { id: "t2", name: "value", type: "StringU8" },
              ],
            }),
            node("tsv", "readtsvfrompack", { tsvFileName: "text/import.tsv" }),
            node("tsv_missing", "readtsvfrompack", { tsvFileName: "absent.tsv" }),
            node("bad_rows", "customrowsinput", { tableName: "x", customRows: [] }),
            dumpNode("dump_counter", "counter"),
            dumpNode("dump_addcol", "addcol"),
            dumpNode("dump_rows", "rows"),
            dumpNode("dump_tsv", "tsv"),
            saveNode("save_rows", "custom_rows"),
            saveNode("save_counter", "counter_out"),
          ],
          [
            edge("packs", "land"),
            edge("packs", "counter"),
            edge("packs", "counter_empty"),
            edge("land", "addcol"),
            edge("schema", "rows"),
            edge("tsv_schema", "tsv", undefined, "input-schema"),
            edge("tsv_packs", "tsv", undefined, "input-packs"),
            edge("tsv_schema", "tsv_missing", undefined, "input-schema"),
            edge("tsv_packs", "tsv_missing", undefined, "input-packs"),
            edge("packs", "bad_rows"),
            edge("counter", "dump_counter"),
            edge("addcol", "dump_addcol"),
            edge("rows", "dump_rows"),
            edge("tsv", "dump_tsv"),
            edge("rows", "save_rows"),
            edge("counter", "save_counter"),
          ],
        ),
      ],
      nodes: [
        "getcountercolumn",
        "addnewcolumn",
        "customschema",
        "customrowsinput",
        "readtsvfrompack",
        "dumptotsv",
        "savechanges",
        "tableselectiondropdown",
        "packedfiles",
      ],
      rules: ["E10"],
      bugs: ["B1", "B11"],
    }),
  ];
};
