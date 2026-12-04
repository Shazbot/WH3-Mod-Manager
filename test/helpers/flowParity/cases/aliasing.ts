import { baseModEntries, overrideModEntries, run, standardSchemas } from "./data";
import { buildFixture, edge, node, saveNode } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };
const environment = { schemas: standardSchemas() };

/** The adjust-and-merge branch: the same table read, adjusted twice and merged. */
const mergeBranch = () => ({
  nodes: [
    node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
    node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
    node("cols", "columnselection", { textValue: "hit_points\ncost" }),
    node("double", "numericadjustment", { textValue: "x * 2" }),
    node("plus", "numericadjustment", { textValue: "x + 1" }),
    node("merge", "mergechanges"),
    node("max", "mathmax", { textValue: "150" }),
    saveNode("save_merge", "alias_merge"),
    saveNode("save_max", "alias_max"),
  ],
  edges: [
    edge("packs", "land"),
    edge("land", "cols"),
    edge("cols", "double"),
    edge("cols", "plus"),
    edge("double", "merge"),
    edge("plus", "merge"),
    edge("merge", "max"),
    edge("merge", "save_merge"),
    edge("max", "save_max"),
  ],
});

/**
 * Probes of TS's in-place mutation (S7-1 step 3): what a node that adjusts and merges cells does to the tables other
 * nodes read. Tables are cached per context, rows per PackedFile object, and Merge Changes edits cached row arrays in
 * place; these fixtures record what a later reader of the same table sees.
 */
export const aliasingCases = async () => [
  await buildFixture({
    name: "alias-branches-same-table",
    description:
      "Two branches read the same table. One adjusts it twice, merges and applies Math Max; the other branch (delayed by Remove Tables nodes, so it runs after the merge) saves the table untouched, and a second Table Dropdown of the same table (delayed by Remove Pack Source nodes) saves it too.",
    packs: twoMods,
    environment,
    runs: [
      (() => {
        const branch = mergeBranch();
        return run(
          [
            ...branch.nodes,
            node("rt1", "removetables", { tablesToRemove: [] }),
            node("rt2", "removetables", { tablesToRemove: [] }),
            saveNode("save_land", "alias_land"),
            node("rps1", "removepacksource", { selectedPack: "nothing.pack" }),
            node("rps2", "removepacksource", { selectedPack: "nothing.pack" }),
            node("land2", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            saveNode("save_land2", "alias_land2"),
          ],
          [
            ...branch.edges,
            edge("land", "rt1"),
            edge("rt1", "rt2"),
            edge("rt2", "save_land"),
            edge("packs", "rps1"),
            edge("rps1", "rps2"),
            edge("rps2", "land2"),
            edge("land2", "save_land2"),
          ],
        );
      })(),
    ],
    nodes: [
      "tableselectiondropdown",
      "columnselection",
      "numericadjustment",
      "mergechanges",
      "mathmax",
      "removetables",
      "removepacksource",
      "savechanges",
    ],
  }),
  ...(await Promise.all(
    (["same-mod-later-flow", "later-mod"] as const).map(async (kind) => {
      const branch = mergeBranch();
      return buildFixture({
        name: `alias-${kind}`,
        description:
          kind === "same-mod-later-flow"
            ? "A launch: a first flow adjusts and merges a table; a later flow of the same mod (shared context, counters kept) selects the same table again and saves it."
            : "A launch: a first flow adjusts and merges a table; a flow of a later mod (fresh context) selects the same table again and saves it.",
        context: "launch",
        packs: twoMods,
        environment,
        runs: [
          run(branch.nodes, branch.edges, { flowFileName: "first", resetCounters: true }),
          run(
            [
              node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
              node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
              saveNode("save_again", "alias_again"),
            ],
            [edge("packs", "land"), edge("land", "save_again")],
            { flowFileName: "second", resetCounters: false, ...(kind === "later-mod" ? { freshContext: true } : {}) },
          ),
        ],
        nodes: [
          "tableselectiondropdown",
          "columnselection",
          "numericadjustment",
          "mergechanges",
          "mathmax",
          "savechanges",
        ],
      });
    }),
  )),
];
