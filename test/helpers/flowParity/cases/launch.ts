import { baseModEntries, landUnits, overrideModEntries, standardSchemas, unitCategories, CATEGORY_ROWS } from "./data";
import { buildFixture, dbEntry, edge, flowEntry, node, saveNode, textEntry } from "./lib";
import type { SerializedConnection, SerializedNode } from "../../../../src/nodeGraph/types";

const schemas = standardSchemas();

/** packs -> land table -> Generate Rows (key prefix, cost counter) -> Save Changes `outName`. */
const counterFlow = (packName: string, outName: string, prefix: string) => {
  const nodes: SerializedNode[] = [
    node("packs", "packedfiles", { textValue: packName }),
    node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
    node("gen", "generaterows", {
      transformations: [
        {
          sourceColumn: "key",
          transformationType: "prefix",
          prefix,
          outputColumnName: "key",
          targetTableHandleId: "out",
        },
        {
          sourceColumn: "category",
          transformationType: "none",
          outputColumnName: "category",
          targetTableHandleId: "out",
        },
        {
          sourceColumn: "cost",
          transformationType: "counter",
          startNumber: 0,
          outputColumnName: "cost",
          targetTableHandleId: "out",
        },
      ],
      outputTables: [
        { handleId: "out", name: "Out", existingTableName: "land_units_tables", tableVersion: 1, columnMapping: [] },
      ],
      DBNameToDBVersions: { land_units_tables: schemas.land_units_tables },
    }),
    node("save", "savechanges", { packName: outName }),
  ];
  const connections: SerializedConnection[] = [edge("packs", "land"), edge("land", "gen"), edge("gen", "save", "out")];
  return { nodes, connections };
};

const withFlow = (
  entries: ReturnType<typeof baseModEntries>,
  name: string,
  flow: { nodes: SerializedNode[]; connections: SerializedConnection[] },
  options: unknown[] = [],
) => [...entries, flowEntry(name, flow.nodes, flow.connections, options)];

/** `<pack>.pack` replaced by a Move Or Copy Files rename, plus a save of a table cut short (refused). */
const replaceThenRefuse = (packName: string) => ({
  nodes: [
    node("packs", "packedfiles", { textValue: `${packName}\npartial_src.pack` }),
    node("ops", "packfileoperations", {
      fileOperations: [
        { id: "r1", operation: "rename", targetMatch: "name", target: "notes.txt", destination: "notes_renamed.txt" },
      ],
    }),
    node("categories", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
    node("save_replace", "savechanges", { packName: "" }),
    node("save_refused", "savechanges", { packName: "refused_out" }),
  ] as SerializedNode[],
  connections: [
    edge("packs", "ops"),
    edge("packs", "categories"),
    edge("ops", "save_replace"),
    edge("categories", "save_refused"),
  ],
});

const replaceThenFail = (packName: string) => ({
  nodes: [
    node("packs", "packedfiles", { textValue: packName }),
    node("ops", "packfileoperations", {
      fileOperations: [
        { id: "r1", operation: "rename", targetMatch: "name", target: "notes.txt", destination: "notes_renamed.txt" },
      ],
    }),
    node("broken", "tableselectiondropdown", { selectedTable: "" }),
    node("save_replace", "savechanges", { packName: "" }),
  ] as SerializedNode[],
  connections: [edge("packs", "ops"), edge("packs", "broken"), edge("ops", "save_replace")],
});

const notes = (packName: string) => textEntry("notes.txt", `notes of ${packName}`);
const partialSource = () => [
  dbEntry(unitCategories, "unit_categories_tables", "aa_partial", CATEGORY_ROWS.slice(0, 2), 5),
];

const withheldMods = () => ({
  "rep_mod.pack": withFlow([notes("rep_mod")], "replace_and_refuse", replaceThenRefuse("rep_mod.pack")),
  "partial_src.pack": partialSource(),
  "fail_mod.pack": withFlow([notes("fail_mod")], "replace_and_fail", replaceThenFail("fail_mod.pack")),
  "share_mod.pack": withFlow(baseModEntries(), "share_output", {
    nodes: [
      node("packs", "packedfiles", { textValue: "share_mod.pack" }),
      node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
      node("save", "savechanges", { packName: "fail_mod" }),
    ] as SerializedNode[],
    connections: [edge("packs", "land"), edge("land", "save")],
  }),
  "plain_flow_mod.pack": withFlow(baseModEntries(), "plain", {
    nodes: [
      node("packs", "packedfiles", { textValue: "plain_flow_mod.pack" }),
      node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
      node("save", "savechanges", { packName: "plain_out" }),
    ] as SerializedNode[],
    connections: [edge("packs", "land"), edge("land", "save")],
  }),
});

export const launchCases = async () => [
  await buildFixture({
    name: "launch-two-mods-merge",
    description:
      "Launch section: two mods' flows write the same output pack (the second merges what the first left on disk: audit B15, byte parity required) and both use a counter column, which is reset once per launch and carries across the mods. Records per-mod outcomes and created packs, the stamped cache entry and the stamp checks, and the mod list lines (flow packs after a whmm_flows working directory line; mods without flows stay).",
    context: "launch",
    packs: {
      "a_mod.pack": withFlow(baseModEntries(), "a_flow", counterFlow("a_mod.pack", "shared_out", "a_")),
      "b_mod.pack": withFlow(overrideModEntries(), "b_flow", counterFlow("b_mod.pack", "shared_out", "b_")),
      "plain_mod.pack": [textEntry("readme.txt", "no flows here")],
    },
    environment: { schemas, enabledMods: ["a_mod.pack", "plain_mod.pack", "b_mod.pack"] },
    launch: {},
    runs: [],
    nodes: [],
    rules: ["L4", "L5", "L7", "L8", "L9", "B15"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "launch-withheld-replacements",
    description:
      "A flow that replaces a pack and also has a save refused for partial data: the replacement is withheld and set aside as .withheld, the original stays in the mod list (L7). A failed flow's replacement is withheld too. A later flow that writes the same output file is withheld as shared. An unrelated flow still loads. Exact notice texts.",
    context: "launch",
    packs: withheldMods(),
    environment: {
      schemas,
      enabledMods: ["rep_mod.pack", "partial_src.pack", "fail_mod.pack", "share_mod.pack", "plain_flow_mod.pack"],
    },
    launch: {},
    runs: [],
    nodes: [],
    rules: ["L5", "L7", "L9"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "launch-withheld-setaside-failure",
    description:
      "As launch-withheld-replacements, but moving the withheld replacement of fail_mod aside fails while other flow packs still load: the launch stops with the 'withheld flow output could not be moved' error before the cache and mod list (L7). The rename failure is an injected set-aside op (EPERM).",
    context: "launch",
    packs: withheldMods(),
    environment: {
      schemas,
      enabledMods: ["rep_mod.pack", "partial_src.pack", "fail_mod.pack", "share_mod.pack", "plain_flow_mod.pack"],
    },
    launch: { setAsideFails: ["fail_mod.pack"] },
    runs: [],
    nodes: [],
    rules: ["L7"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "launch-failed-flow",
    description:
      "One flow fails (a node error) and another succeeds: the failed flow's saves do not load (status failed), the cache entry is not updated ('Skipping flow execution cache update'), the mod list still gets the good flow's pack.",
    context: "launch",
    packs: {
      "mixed_mod.pack": [
        ...baseModEntries(),
        flowEntry(
          "bad_flow",
          [
            node("packs", "packedfiles", { textValue: "mixed_mod.pack" }),
            node("broken", "tableselectiondropdown", { selectedTable: "" }),
            node("save", "savechanges", { packName: "bad_out" }),
          ],
          [edge("packs", "broken"), edge("broken", "save")],
        ),
        flowEntry(
          "good_flow",
          [
            node("packs", "packedfiles", { textValue: "mixed_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("save", "savechanges", { packName: "good_out" }),
          ],
          [edge("packs", "land"), edge("land", "save")],
        ),
        textEntry("whmmflows\\broken_json", "{ not json"),
        textEntry("whmmflows\\empty_flow", ""),
      ],
    },
    environment: { schemas },
    launch: {},
    runs: [],
    nodes: [],
    rules: ["L5", "L7", "L8"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "launch-native-patch-failure",
    description:
      "A Native Patch flow fails in the first mod: the launch aborts with 'Native Patch flow failed: <pack> :: <flow> :: node <id>: <reason>' (L6), the remaining mods' flows are not run and nothing is cached.",
    context: "launch",
    packs: {
      "np_mod.pack": [
        flowEntry(
          "np_flow",
          [
            node("schema", "customschema", { schemaColumns: [{ name: "flag", type: "StringU8" }] }),
            node("rows", "customrowsinput", { tableName: "rows", customRows: [{ flag: "a" }] }),
            node("patch", "nativepatch", {
              selectedPackName: "",
              templatePath: "elsewhere/x.wh3patchtemplate.json",
              scalarValues: {},
              scalarOptionBindings: {},
              tableBindings: ["mappings"],
            }),
          ],
          [edge("schema", "rows", "output", "input"), edge("rows", "patch", "output", "input-table:mappings")],
        ),
      ],
      "later_mod.pack": withFlow(baseModEntries(), "later", counterFlow("later_mod.pack", "later_out", "l_")),
    },
    environment: { schemas },
    launch: {},
    runs: [],
    nodes: [],
    rules: ["L5", "L6"],
  }),
  await buildFixture({
    name: "launch-overwrite-substitutes",
    description:
      "A mod with a data overwrite copy (whmm_overwrites): its flows are read from the copy and every pack read of the original path is served from the copy (packPathSubstitutes), so the output carries the copy's data (L1, L5). The mod without an overwrite reads its own pack.",
    context: "launch",
    packs: {
      "ow_mod.pack": withFlow(baseModEntries(), "ow_flow", counterFlow("ow_mod.pack", "from_original", "orig_")),
      "plain_mod.pack": withFlow(baseModEntries(), "plain_flow", counterFlow("plain_mod.pack", "from_plain", "plain_")),
    },
    seedPacks: {
      "whmm_overwrites/ow_mod.pack": [
        dbEntry(landUnits, "land_units_tables", "data__", [["wh_copy_a", "infantry", 777, 1, 1, false, 5]]),
        flowEntry(
          "ow_flow",
          counterFlow("ow_mod.pack", "from_copy", "copy_").nodes,
          counterFlow("ow_mod.pack", "from_copy", "copy_").connections,
        ),
      ],
    },
    environment: { schemas },
    launch: { overwrites: { "ow_mod.pack": "whmm_overwrites/ow_mod.pack" } },
    runs: [],
    nodes: [],
    rules: ["L1", "L5"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
  await buildFixture({
    name: "launch-clear-failure",
    description:
      "whmm_flows holds a stale pack and an entry that cannot be removed. Today the failure is only logged and the launch goes on (stale file stays, flows run, output is written). Accepted difference D-CLEAR: Rust stops the launch with a launch error before running any flow. The failing removal is an injected function in the driver.",
    context: "launch",
    packs: {
      "clear_mod.pack": withFlow(baseModEntries(), "clear_flow", counterFlow("clear_mod.pack", "clear_out", "c_")),
    },
    seedPacks: {
      "whmm_flows/stale.pack": [textEntry("stale.txt", "stale")],
      "whmm_flows/locked.pack": [textEntry("locked.txt", "locked")],
    },
    environment: { schemas },
    launch: { unremovable: ["locked.pack"] },
    runs: [],
    nodes: [],
    rules: ["L5", "B17"],
    acceptedDifferences: ["D-CLEAR", "D-ATOMIC"],
    rustExpected: {
      differences: ["D-CLEAR"],
      note: "Rust stops the launch with a launch error when whmm_flows cannot be cleared; no flow runs, no cache is written, and nothing in <GAME> changes.",
      edits: [
        {
          op: "set",
          path: "launch",
          value: {
            modsWithFlows: ["clear_mod.pack"],
            clearError: "<any>",
            launchError: "<any>",
            perMod: [],
          },
        },
        { op: "set", path: "files", value: [] },
      ],
    },
  }),
  await buildFixture({
    name: "launch-no-flow-mods",
    description:
      "No mod has flows: no clearing, no flow run; the cache entry is the short form (no mods, no files) and the mod list is the plain list.",
    context: "launch",
    packs: { "one.pack": baseModEntries(), "two.pack": overrideModEntries() },
    environment: { schemas },
    launch: {},
    runs: [],
    nodes: [],
    rules: ["L8", "L9"],
  }),
  await buildFixture({
    name: "launch-user-flow-options",
    description:
      "Player options at launch: an option value replaces the flow default in a placeholder (output pack name), and a flow the player switched off (graphEnabled false) is skipped without an outcome.",
    context: "launch",
    packs: {
      "opt_mod.pack": [
        ...baseModEntries(),
        flowEntry(
          "named_by_option",
          [
            node("packs", "packedfiles", { textValue: "opt_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("save", "savechanges", { packName: "{{outname}}" }),
          ],
          [edge("packs", "land"), edge("land", "save")],
          [{ id: "outname", name: "Out", type: "textbox", value: "default_name" }],
          { isGraphEnabled: true },
        ),
        flowEntry(
          "switched_off",
          [
            node("packs", "packedfiles", { textValue: "opt_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            node("save", "savechanges", { packName: "never_written" }),
          ],
          [edge("packs", "land"), edge("land", "save")],
          [],
          { isGraphEnabled: true },
        ),
      ],
    },
    environment: { schemas },
    launch: {
      userFlowOptions: {
        "opt_mod.pack": {
          "whmmflows\\named_by_option": { optionValues: { outname: "chosen_by_player" } },
          "whmmflows\\switched_off": { graphEnabled: false },
        },
      },
    },
    runs: [],
    nodes: [],
    rules: ["L5"],
    acceptedDifferences: ["D-ATOMIC"],
  }),
];
