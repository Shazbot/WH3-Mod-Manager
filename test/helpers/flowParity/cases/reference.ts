import {
  baseModEntries,
  CATEGORY_ROWS,
  landUnits,
  mainUnits,
  overrideModEntries,
  run,
  standardSchemas,
  unitCategories,
} from "./data";
import { buildFixture, col, dbEntry, edge, node, saveNode, schemaOf } from "./lib";

const plain = schemaOf([col("name", "StringU8"), col("note", "StringU8")]);
const links = schemaOf([
  col("id", "StringU8", { key: true }),
  col("plain", "StringU8", { ref: ["plain_tables", "name"] }),
]);
const catLinks = schemaOf([
  col("id", "StringU8", { key: true }),
  col("category", "StringU8", { ref: ["unit_categories_tables", "key"] }),
]);
const ghostLinks = schemaOf([
  col("id", "StringU8", { key: true }),
  col("to_nameless", "StringU8", { ref: ["nameless_tables", "key"] }),
]);

/** Reference Lookup and Reverse Reference Lookup (S7-3 step 1) beyond `tables-lookups`. */
export const referenceCases = async () => [
  await buildFixture({
    name: "reference-lookups",
    description:
      "Reference Lookup: the base pack added (and not added), blank and padded values (matched trimmed), a referenced table with no key column (the first column is the key), a referenced table the schema does not know (kept whole), no values and no table selected (empty selections that still carry the base pack). Reverse Reference Lookup: the explicit table, the table chosen alone, two candidates and none (empty), the identity of a connected table name with a `db\\` prefix, no base game, and blank keys.",
    packs: {
      "base_mod.pack": [
        ...baseModEntries(),
        dbEntry(plain, "plain_tables", "data__", [
          ["p1", "a"],
          ["p2", "b"],
          ["p3", "c"],
        ]),
        dbEntry(links, "link_tables", "data__", [
          ["l1", "p1"],
          ["l2", "p3"],
          ["l3", "   "],
          ["l4", " p2 "],
        ]),
        dbEntry(ghostLinks, "ghost_tables", "data__", [
          ["g1", "n1"],
          ["g2", "n2"],
        ]),
        dbEntry(plain, "nameless_tables", "data__", [["n1", "x"]]),
      ],
      "override_mod.pack": overrideModEntries(),
      "extra_mod.pack": [
        dbEntry(mainUnits, "main_units_tables", "extra__", [["u_vanilla", "vanilla_x", "melee_infantry", 10, 1]]),
        dbEntry(catLinks, "cat_link_tables", "data__", [["c1", "infantry"]]),
      ],
    },
    dataPacks: {
      "db.pack": [
        dbEntry(landUnits, "land_units_tables", "data__", [["vanilla_x", "infantry", 10, 1, 1, false, 1]]),
        dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
      ],
    },
    environment: {
      schemas: {
        ...standardSchemas(),
        plain_tables: [plain],
        link_tables: [links],
        cat_link_tables: [catLinks],
        ghost_tables: [ghostLinks],
      },
      vanillaPackNames: ["db.pack"],
    },
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack\nextra_mod.pack" }),
          node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("links", "tableselectiondropdown", { selectedTable: "link_tables" }),
          node("ghosts", "tableselectiondropdown", { selectedTable: "ghost_tables" }),
          node("ref_base", "referencelookup", { selectedReferenceTable: "land_units_tables", includeBaseGame: true }),
          node("ref_nobase", "referencelookup", {
            selectedReferenceTable: "land_units_tables",
            includeBaseGame: false,
          }),
          node("ref_default_base", "referencelookup", { selectedReferenceTable: "land_units_tables" }),
          node("ref_blank_table", "referencelookup", { selectedReferenceTable: "  " }),
          node("ref_no_values", "referencelookup", { selectedReferenceTable: "land_units_tables" }),
          node("ref_plain", "referencelookup", { selectedReferenceTable: "plain_tables", includeBaseGame: false }),
          node("ref_nameless", "referencelookup", {
            selectedReferenceTable: "nameless_tables",
            includeBaseGame: false,
          }),
          node("ref_wrong_input", "referencelookup", { selectedReferenceTable: "land_units_tables" }),
          node("ref_no_config", "referencelookup"),
          node("rev_explicit", "reversereferencelookup", { selectedReverseTable: "main_units_tables" }),
          node("rev_auto", "reversereferencelookup", { includeBaseGame: true }),
          node("rev_auto_two", "reversereferencelookup", {}),
          node("rev_auto_none", "reversereferencelookup", {}),
          node("rev_connected", "reversereferencelookup", { connectedTableName: "db\\land_units_tables\\generated" }),
          node("rev_nobase", "reversereferencelookup", {
            selectedReverseTable: "main_units_tables",
            includeBaseGame: false,
          }),
          node("rev_blank_keys", "reversereferencelookup", { selectedReverseTable: "link_tables" }),
          node("rev_wrong_input", "reversereferencelookup", {}),
          saveNode("save_ref", "ref_out"),
          saveNode("save_rev", "rev_out"),
        ],
        [
          edge("packs", "main"),
          edge("packs", "categories"),
          edge("packs", "land"),
          edge("packs", "links"),
          edge("packs", "ghosts"),
          edge("main", "ref_base"),
          edge("main", "ref_nobase"),
          edge("main", "ref_default_base"),
          edge("main", "ref_blank_table"),
          edge("categories", "ref_no_values"),
          edge("links", "ref_plain"),
          edge("ghosts", "ref_nameless"),
          edge("packs", "ref_wrong_input"),
          edge("main", "ref_no_config"),
          edge("land", "rev_explicit"),
          edge("land", "rev_auto"),
          edge("categories", "rev_auto_two"),
          edge("main", "rev_auto_none"),
          edge("land", "rev_connected"),
          edge("land", "rev_nobase"),
          edge("categories", "rev_blank_keys"),
          edge("packs", "rev_wrong_input"),
          edge("ref_base", "save_ref"),
          edge("rev_explicit", "save_rev"),
        ],
      ),
    ],
    nodes: ["packedfiles", "tableselectiondropdown", "referencelookup", "reversereferencelookup", "savechanges"],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "reference-lookups-base-in-sources",
    description:
      "Reference Lookup and Reverse Reference Lookup when the base game pack is itself one of the loaded packs: its path is already among the input's source files, so `includeBaseGame: false` still reads its tables and `includeBaseGame: true` adds nothing twice.",
    packs: { "base_mod.pack": baseModEntries() },
    dataPacks: {
      "db.pack": [
        dbEntry(landUnits, "land_units_tables", "data__", [["vanilla_x", "infantry", 10, 1, 1, false, 1]]),
        dbEntry(unitCategories, "unit_categories_tables", "data__", CATEGORY_ROWS),
        dbEntry(mainUnits, "main_units_tables", "data__", [["u_vanilla", "vanilla_x", "melee_infantry", 10, 1]]),
      ],
    },
    environment: { schemas: standardSchemas(), vanillaPackNames: ["db.pack"] },
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\ndb.pack" }),
          node("main", "tableselectiondropdown", { selectedTable: "main_units_tables" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("ref_nobase", "referencelookup", {
            selectedReferenceTable: "land_units_tables",
            includeBaseGame: false,
          }),
          node("ref_base", "referencelookup", { selectedReferenceTable: "land_units_tables", includeBaseGame: true }),
          node("rev_nobase", "reversereferencelookup", {
            selectedReverseTable: "main_units_tables",
            includeBaseGame: false,
          }),
          node("rev_base", "reversereferencelookup", {
            selectedReverseTable: "main_units_tables",
            includeBaseGame: true,
          }),
          saveNode("save_ref_nobase", "ref_nobase_out"),
          saveNode("save_ref_base", "ref_base_out"),
          saveNode("save_rev_nobase", "rev_nobase_out"),
          saveNode("save_rev_base", "rev_base_out"),
        ],
        [
          edge("packs", "main"),
          edge("packs", "land"),
          edge("main", "ref_nobase"),
          edge("main", "ref_base"),
          edge("land", "rev_nobase"),
          edge("land", "rev_base"),
          edge("ref_nobase", "save_ref_nobase"),
          edge("ref_base", "save_ref_base"),
          edge("rev_nobase", "save_rev_nobase"),
          edge("rev_base", "save_rev_base"),
        ],
      ),
    ],
    nodes: ["packedfiles", "tableselectiondropdown", "referencelookup", "reversereferencelookup", "savechanges"],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
];
