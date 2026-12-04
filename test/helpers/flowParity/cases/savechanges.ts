import {
  baseModEntries,
  landUnits,
  overrideModEntries,
  run,
  standardSchemas,
  unitCategories,
  CATEGORY_ROWS,
} from "./data";
import { buildFixture, dbEntry, edge, node, saveNode } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };
const environment = { schemas: standardSchemas() };

/**
 * Save Changes of a TableSelection (S7-2 step 1) beyond the writers fixtures: hand-built tables (Group By floats in
 * `I32` fields, a left join's Buffer cells, rows that do not line up with the schema), a value `Buffer.write*`
 * refuses, the pack options (movie type, open requests, the data folder and the dated default name) and the
 * refusals of a partly read table with only covered nodes.
 */
export const saveChangesCases = async () => [
  await buildFixture({
    name: "save-synthetic-tables",
    description:
      "Save Changes of tables Group By, Lookup (left, anti, cross, nested then Flatten Nested) and Extract Table built by hand: floats in integer fields, Buffer cells for the unmatched side, short rows that shift the schema, and a Group By with a string aggregate.",
    packs: twoMods,
    environment,
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
          node("group", "groupby", {
            groupByColumns: ["category"],
            aggregations: [
              { sourceColumn: "speed", operation: "avg", outputName: "avg_speed" },
              { sourceColumn: "hit_points", operation: "sum", outputName: "total_hp" },
              { sourceColumn: "key", operation: "first", outputName: "first_key" },
              { sourceColumn: "key", operation: "count", outputName: "n" },
              { sourceColumn: "key", operation: "min", outputName: "min_key", defaultValue: "n/a" },
            ],
          }),
          node("left", "lookup", { lookupColumn: "land_unit", joinType: "left", indexJoinColumn: "key" }),
          node("anti", "lookup", { lookupColumn: "key", joinType: "anti", indexJoinColumn: "land_unit" }),
          node("cross", "lookup", { lookupColumn: "", joinType: "cross" }),
          node("nested", "lookup", { lookupColumn: "key", joinType: "nested", indexJoinColumn: "category" }),
          node("flat", "flattennested"),
          node("short", "lookup", { lookupColumn: "caste", joinType: "nested", indexJoinColumn: "key" }),
          node("flat_short", "flattennested"),
          node("extract", "extracttable", { tablePrefix: "main_units_tables_" }),
          saveNode("save_group", "synthetic_group"),
          saveNode("save_left", "synthetic_left"),
          saveNode("save_anti", "synthetic_anti"),
          saveNode("save_cross", "synthetic_cross"),
          saveNode("save_flat", "synthetic_flat"),
          saveNode("save_flat_short", "synthetic_flat_short"),
          saveNode("save_extract", "synthetic_extract"),
        ],
        [
          edge("packs", "land"),
          edge("packs", "main"),
          edge("packs", "categories"),
          edge("land", "group"),
          edge("main", "left", undefined, "input-source"),
          edge("land", "left", undefined, "input-index"),
          edge("land", "anti", undefined, "input-source"),
          edge("main", "anti", undefined, "input-index"),
          edge("categories", "cross", undefined, "input-source"),
          edge("main", "cross", undefined, "input-index"),
          edge("categories", "nested", undefined, "input-source"),
          edge("land", "nested", undefined, "input-index"),
          edge("nested", "flat"),
          edge("main", "short", undefined, "input-source"),
          edge("categories", "short", undefined, "input-index"),
          edge("short", "flat_short"),
          edge("flat_short", "extract"),
          edge("group", "save_group"),
          edge("left", "save_left"),
          edge("anti", "save_anti"),
          edge("cross", "save_cross"),
          edge("flat", "save_flat"),
          edge("flat_short", "save_flat_short"),
          edge("extract", "save_extract"),
        ],
      ),
    ],
    nodes: [
      "packedfiles",
      "tableselectiondropdown",
      "groupby",
      "lookup",
      "flattennested",
      "extracttable",
      "savechanges",
    ],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "save-value-out-of-range",
    description:
      "Save Changes of a Group By sum that does not fit an I32: Buffer.writeInt32LE throws a RangeError and the node fails with `Failed to save pack file:` and its text, once below and once above 2^32 (where the received value gets digit separators). A table saved beside them is still written.",
    packs: {
      "big_mod.pack": [
        dbEntry(landUnits, "land_units_tables", "data__", [
          ["wh_big_a", "infantry", 2147483647, 1, 1, false, 1],
          ["wh_big_b", "infantry", 2147483647, 1, 1, false, 1],
          ["wh_big_c", "cavalry", 2147483647, 1, 1, false, 1],
          ["wh_big_d", "cavalry", 2147483647, 1, 1, false, 1],
          ["wh_big_e", "cavalry", 2147483647, 1, 1, false, 1],
        ]),
        dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
      ],
    },
    environment,
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "big_mod.pack" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
          node("group_below", "groupby", {
            groupByColumns: ["category"],
            aggregations: [
              { sourceColumn: "hit_points", operation: "max", outputName: "peak" },
              { sourceColumn: "hit_points", operation: "sum", outputName: "total" },
            ],
          }),
          node("filter_infantry", "filter", {
            filters: [{ column: "category", value: "infantry", operator: "AND", not: false, matchMode: "full" }],
          }),
          node("group_infantry", "groupby", {
            groupByColumns: ["category"],
            aggregations: [{ sourceColumn: "hit_points", operation: "sum", outputName: "total" }],
          }),
          saveNode("save_below", "range_below"),
          saveNode("save_infantry", "range_infantry"),
          saveNode("save_categories", "range_ok"),
        ],
        [
          edge("packs", "land"),
          edge("packs", "categories"),
          edge("land", "group_below"),
          edge("land", "filter_infantry"),
          edge("filter_infantry", "group_infantry"),
          edge("group_below", "save_below"),
          edge("group_infantry", "save_infantry"),
          edge("categories", "save_categories"),
        ],
      ),
    ],
    nodes: ["packedfiles", "tableselectiondropdown", "groupby", "filter", "savechanges"],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "save-options-and-defaults",
    description:
      "Manual run: the movie pack type, a save that asks to open the file, the data folder with the dated default name (no pack name, no flow execution id), a save with a flow execution id and no pack name, and a selection with no table in it (`No changes to save`).",
    packs: twoMods,
    environment,
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("none", "tableselectiondropdown", { selectedTable: "no_such_tables" }),
          saveNode("save_movie", "movie_out", { saveAsMoviePack: true }),
          saveNode("save_open", "opened_out", { openInWindows: true, openInViewer: true }),
          saveNode("save_dated", "", { flowExecutionId: "" }),
          saveNode("save_flow_id", "", { flowExecutionId: "run42" }),
          saveNode("save_nothing", "nothing_out"),
        ],
        [
          edge("packs", "land"),
          edge("packs", "main"),
          edge("packs", "none"),
          edge("land", "save_movie"),
          edge("main", "save_open"),
          edge("land", "save_dated"),
          edge("main", "save_flow_id"),
          edge("none", "save_nothing"),
        ],
      ),
    ],
    nodes: ["packedfiles", "tableselectiondropdown", "savechanges"],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "save-partial-covered",
    description:
      "Partial-table refusals with only covered nodes: a table cut short in one mod is refused by Save Changes (also through a filter that keeps nothing of it), a clean branch beside it still saves, and a Group By over the partial table is refused too.",
    packs: {
      ...twoMods,
      "partial_mod.pack": [
        dbEntry(unitCategories, "unit_categories_tables", "aa_partial", CATEGORY_ROWS.slice(0, 2), 5),
        dbEntry(landUnits, "land_units_tables", "zz_partial", [["wh_part_x", "infantry", 1, 1, 1, false, 1]], 3),
      ],
    },
    environment,
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\npartial_mod.pack" }),
          node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
          node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("keeps_nothing", "filter", {
            filters: [{ column: "key", value: "nothing_like_this", operator: "AND", not: false, matchMode: "full" }],
          }),
          node("group", "groupby", {
            groupByColumns: ["category"],
            aggregations: [{ sourceColumn: "key", operation: "count", outputName: "n" }],
          }),
          saveNode("save_categories", "refused_categories"),
          saveNode("save_main", "clean_main"),
          saveNode("save_nothing", "refused_nothing"),
          saveNode("save_group", "refused_group"),
        ],
        [
          edge("packs", "categories"),
          edge("packs", "main"),
          edge("packs", "land"),
          edge("categories", "keeps_nothing"),
          edge("land", "group"),
          edge("categories", "save_categories"),
          edge("main", "save_main"),
          edge("keeps_nothing", "save_nothing"),
          edge("group", "save_group"),
        ],
      ),
    ],
    nodes: ["packedfiles", "tableselectiondropdown", "filter", "groupby", "savechanges"],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
];
