import {
  baseModEntries,
  CATEGORY_ROWS,
  landUnits,
  locLike,
  mainUnits,
  overrideModEntries,
  run,
  standardSchemas,
  unitCategories,
} from "./data";
import { buildFixture, dbEntry, dumpNode, edge, locBytes, node, saveNode, schemaOf, col, textEntry } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };

/** An output pack an earlier mod's flow could have left in whmm_flows: decoded DB, a partial DB, a LOC, a patch contribution. */
const seededOutputPack = () => [
  dbEntry(mainUnits, "main_units_tables", "seed_data", [["seed_unit", "wh_inf_a", "seed", 1, 1]]),
  dbEntry(unitCategories, "unit_categories_tables", "seed_partial", CATEGORY_ROWS.slice(0, 2), 5),
  { name: "text\\db\\seed.loc", buffer: locBytes([["seed_key", "seed text"]]) },
  textEntry("whmm_patch_contributions\\v1\\seed.wh3patchcontrib.json", '{"seed":true}'),
  textEntry("readme_seed.txt", "seed readme"),
];

const landFromBase = (id = "land") => node(id, "tableselectiondropdown", { selectedTable: "land_units_tables" });

export const writerCases = async () => {
  const schemas = standardSchemas();
  return [
    await buildFixture({
      name: "save-merge-two-mods",
      description:
        "Launch: two mods' flows write the same output pack (one context per mod, the second re-reads the pack from disk). The pack already holds a decoded table, a partial table, a LOC, a patch contribution and a text file left by an earlier mod. Pins what merging keeps raw, what it decodes and re-encodes, and replacement of same-named entries (audit B15; byte parity required).",
      context: "launch",
      packs: twoMods,
      seedPacks: { "whmm_flows/shared_out.pack": seededOutputPack() },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            landFromBase(),
            node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            saveNode("save_land", "shared_out"),
            saveNode("save_main", "shared_out"),
          ],
          [edge("packs", "land"), edge("packs", "main"), edge("land", "save_land"), edge("main", "save_main")],
          { flowFileName: "whmmflows\\mod_a", flowSourcePackName: "base_mod.pack" },
        ),
        run(
          [
            node("packs", "packedfiles", { textValue: "override_mod.pack" }),
            landFromBase(),
            saveNode("save_land", "shared_out"),
            saveNode("save_again", "other_out"),
          ],
          [edge("packs", "land"), edge("land", "save_land"), edge("land", "save_again")],
          { flowFileName: "whmmflows\\mod_b", flowSourcePackName: "override_mod.pack", freshContext: true },
        ),
      ],
      nodes: ["packedfiles", "tableselectiondropdown", "savechanges"],
      rules: ["E1", "E10"],
      bugs: ["B15"],
      acceptedDifferences: ["D-ATOMIC"],
    }),
    await buildFixture({
      name: "save-manual-ignores-existing",
      description:
        "Manual run: the first save to a path starts from an empty pack and overwrites the seeded one; a second save in the same run merges with the first through the context. Also the data folder route (empty flow execution id) for a TableSelection.",
      packs: twoMods,
      seedPacks: { "whmm_flows/manual_out.pack": seededOutputPack() },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            landFromBase(),
            node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            saveNode("save_land", "manual_out"),
            saveNode("save_main", "manual_out"),
            saveNode("save_data", "to_data", { flowExecutionId: "" }),
          ],
          [
            edge("packs", "land"),
            edge("packs", "main"),
            edge("land", "save_land"),
            edge("main", "save_main"),
            edge("land", "save_data"),
          ],
        ),
      ],
      nodes: ["packedfiles", "tableselectiondropdown", "savechanges"],
      rules: ["E1"],
      acceptedDifferences: ["D-ATOMIC"],
    }),
    await buildFixture({
      name: "save-partial-refusal",
      description:
        "Partial-table refusal (taint). A table cut short in one mod: Save Changes refuses with the partial-save text and writes nothing for it, a clean branch beside it still saves, a filter that keeps nothing from the partial table is still refused (ghost taint), and a clean table from a complete peer is not tainted. Results carry the refusal marker and taint.",
      packs: {
        ...twoMods,
        "partial_mod.pack": [
          dbEntry(unitCategories, "unit_categories_tables", "aa_partial", CATEGORY_ROWS.slice(0, 2), 5),
          dbEntry(landUnits, "land_units_tables", "zz_partial", [["wh_part_x", "infantry", 1, 1, 1, false, 1]], 3),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack\npartial_mod.pack" }),
            node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
            node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
            landFromBase(),
            node("keeps_nothing", "filter", {
              filters: [{ column: "key", value: "nothing_like_this", operator: "AND", not: false, matchMode: "full" }],
            }),
            node("land_cols", "columnselectiondropdown", { selectedColumn: "hit_points" }),
            node("adjust", "numericadjustment", { textValue: "x + 1" }),
            saveNode("save_categories", "refused_categories"),
            saveNode("save_main", "clean_main"),
            saveNode("save_nothing", "refused_nothing"),
            saveNode("save_adjusted", "refused_adjusted"),
            dumpNode("dump_categories", "refused_dump"),
          ],
          [
            edge("packs", "categories"),
            edge("packs", "main"),
            edge("packs", "land"),
            edge("categories", "keeps_nothing"),
            edge("land", "land_cols"),
            edge("land_cols", "adjust"),
            edge("categories", "save_categories"),
            edge("main", "save_main"),
            edge("keeps_nothing", "save_nothing"),
            edge("adjust", "save_adjusted"),
            edge("categories", "dump_categories"),
          ],
        ),
      ],
      nodes: [
        "packedfiles",
        "tableselectiondropdown",
        "filter",
        "columnselectiondropdown",
        "numericadjustment",
        "savechanges",
        "dumptotsv",
      ],
      rules: ["E17"],
    }),
    await buildFixture({
      name: "save-dump-misc",
      engineText: [
        {
          path: "runs/0/nodes/dump_nested/error",
          prefix: "ENOENT: no such file or directory, open ",
          source: "Node fs error",
        },
      ],
      description:
        "Dump to TSV: default file names (UTC clock), values with tabs, newlines and CR, a ChangedColumnSelection dump, an empty selection. Escaping the game folder (`..\\`) writes outside it today (accepted difference D-B12: Rust fails the node).",
      packs: {
        "loc_mod.pack": [
          dbEntry(locLike, "loc_like_tables", "data__", [
            ["loc_greeting", "Hello world, Hello"],
            ["loc_tab", "a\tb\nc\r\nd"],
            ["LOC_upper", "hello HELLO"],
          ]),
          dbEntry(landUnits, "land_units_tables", "data__", [["wh_inf_a", "infantry", 100, 20, 5.5, false, 500]]),
        ],
      },
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "loc_mod.pack" }),
            node("loc", "tableselectiondropdown", { selectedTable: "loc_like_tables" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("empty", "tableselectiondropdown", { selectedTable: "nothing_tables" }),
            node("cols", "columnselectiondropdown", { selectedColumn: "hit_points" }),
            node("adjust", "numericadjustment", { textValue: "x * 2" }),
            dumpNode("dump_default", ""),
            dumpNode("dump_named", "loc_values.tsv"),
            dumpNode("dump_changed_default", ""),
            dumpNode("dump_empty", "empty_dump"),
            dumpNode("dump_nested", "sub\\folder\\nested"),
            dumpNode("dump_escape", "..\\escaped_dump"),
          ],
          [
            edge("packs", "loc"),
            edge("packs", "land"),
            edge("packs", "empty"),
            edge("land", "cols"),
            edge("cols", "adjust"),
            edge("land", "dump_default"),
            edge("loc", "dump_named"),
            edge("adjust", "dump_changed_default"),
            edge("empty", "dump_empty"),
            edge("loc", "dump_nested"),
            edge("loc", "dump_escape"),
          ],
        ),
      ],
      nodes: ["dumptotsv", "packedfiles", "tableselectiondropdown", "columnselectiondropdown", "numericadjustment"],
      rules: ["E5"],
      bugs: ["B12"],
      acceptedDifferences: ["D-B12"],
      rustExpected: {
        differences: ["D-B12"],
        note: "Dump to TSV rejects an output path that escapes the game folder: the node fails with an error (text not fixed yet) and nothing is written outside <GAME>.",
        edits: [
          { op: "set", path: "runs/0/nodes/dump_escape/success", value: false },
          { op: "set", path: "runs/0/nodes/dump_escape/error", value: "<any>" },
          { op: "set", path: "runs/0/nodes/dump_escape/taint", value: "<any>" },
          { op: "set", path: "runs/0/successCount", value: 10 },
          { op: "set", path: "runs/0/failureCount", value: 2 },
          { op: "deleteWhere", path: "files", where: { path: "escaped_dump.tsv" } },
        ],
      },
    }),
    await buildFixture({
      name: "edit-loc-remove-combine",
      description:
        "Edit Loc Text (prefix match case-insensitive, find/replace, prepend/append, a no-match rule), Remove Tables (bare and db\\ names, an empty list), Combine Same Tables (several mods, different schema versions of one table with the mismatch warning).",
      packs: {
        ...twoMods,
        "loc_mod.pack": [
          dbEntry(locLike, "loc_like_tables", "data__", [
            ["loc_greeting", "Hello world, Hello"],
            ["LOC_upper", "hello HELLO"],
            ["misc_text", "Hello untouched"],
          ]),
        ],
        "v2_mod.pack": [
          dbEntry(
            schemaOf(
              [
                col("key", "StringU8", { key: true }),
                col("category", "StringU8", { ref: ["unit_categories_tables", "key"] }),
                col("hit_points", "I32"),
                col("damage", "I32"),
                col("speed", "F32"),
                col("is_ranged", "Boolean"),
                col("cost", "I32"),
                col("extra", "StringU8"),
              ],
              2,
            ),
            "land_units_tables",
            "data__",
            [["wh_v2_x", "infantry", 70, 12, 3, false, 250, "v2"]],
          ),
        ],
      },
      environment: {
        schemas: {
          ...schemas,
          land_units_tables: [
            landUnits,
            schemaOf(
              [
                col("key", "StringU8", { key: true }),
                col("category", "StringU8", { ref: ["unit_categories_tables", "key"] }),
                col("hit_points", "I32"),
                col("damage", "I32"),
                col("speed", "F32"),
                col("is_ranged", "Boolean"),
                col("cost", "I32"),
                col("extra", "StringU8"),
              ],
              2,
            ),
          ],
        },
      },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack\nv2_mod.pack\nloc_mod.pack" }),
            node("loc", "tableselectiondropdown", { selectedTable: "loc_like_tables" }),
            node("all_tables", "tableselection", {
              textValue: "land_units_tables\nmain_units_tables\nunit_categories_tables",
            }),
            node("loc_edit", "editloctext", {
              locRules: [
                { keyPrefix: "loc_", find: "Hello", replaceWith: "Hi", prepend: "[", append: "]" },
                { keyPrefix: "LOC_", find: "HELLO", replaceWith: "", prepend: "", append: "!" },
                { keyPrefix: "nothing_", find: "x", replaceWith: "y" },
              ],
            }),
            node("remove", "removetables", { tablesToRemove: ["main_units_tables", "db\\unit_categories_tables"] }),
            node("remove_none", "removetables", { tablesToRemove: [] }),
            node("combine", "combinesametables"),
            saveNode("save_loc_edit", "loc_edit_out"),
            saveNode("save_remove", "remove_out"),
            saveNode("save_remove_none", "remove_none_out"),
            saveNode("save_combine", "combine_out"),
            dumpNode("dump_loc_edit", "loc_edit"),
          ],
          [
            edge("packs", "loc"),
            edge("packs", "all_tables"),
            edge("loc", "loc_edit"),
            edge("all_tables", "remove"),
            edge("all_tables", "remove_none"),
            edge("all_tables", "combine"),
            edge("loc_edit", "save_loc_edit"),
            edge("remove", "save_remove"),
            edge("remove_none", "save_remove_none"),
            edge("combine", "save_combine"),
            edge("loc_edit", "dump_loc_edit"),
          ],
        ),
      ],
      nodes: [
        "editloctext",
        "removetables",
        "combinesametables",
        "tableselection",
        "tableselectiondropdown",
        "packedfiles",
        "savechanges",
        "dumptotsv",
      ],
      rules: ["E10"],
    }),
  ];
};
