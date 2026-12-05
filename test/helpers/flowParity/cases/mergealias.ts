import { baseModEntries, overrideModEntries, run, standardSchemas } from "./data";
import { buildFixture, edge, node, saveNode } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };

/**
 * What a later Merge Changes does to the recorded results of the nodes it merged (S7-3 step 1, accepted-difference check).
 * Three numeric branches over two columns are merged; the second `damage` branch is the one whose column `data` entry
 * the merge pushes by reference and then assigns to. Everything that consumes those results afterwards - a numeric node
 * with two inputs that runs after the merge, Math Max and Math Ceil, a second merge, a save of each - must give the same
 * output on both engines.
 */
export const mergeAliasCases = async () => [
  await buildFixture({
    name: "merge-alias-downstream",
    description:
      "Merge Changes of three numeric branches (hit_points once, damage twice) followed by Math Max, Math Ceil, a numeric node, a second merge and a numeric node that reads one merged branch's result after the merge has run (it waits on a long chain). Every save is compared: a later merge changing an earlier node's recorded data entries must not reach an output.",
    packs: twoMods,
    environment: { schemas: standardSchemas() },
    runs: [
      run(
        [
          node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
          node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
          node("hp", "columnselectiondropdown", { selectedColumn: "hit_points" }),
          node("infantry", "filter", {
            filters: [{ column: "category", value: "infantry", operator: "AND", not: false, matchMode: "full" }],
          }),
          node("ranged", "filter", {
            filters: [{ column: "category", value: "ranged", operator: "AND", not: false, matchMode: "full" }],
          }),
          node("dmg", "columnselectiondropdown", { selectedColumn: "damage" }),
          node("dmg_again", "columnselectiondropdown", { selectedColumn: "damage" }),
          node("a1", "numericadjustment", { textValue: "x + 1" }),
          node("b1", "numericadjustment", { textValue: "x * 2" }),
          node("b2", "numericadjustment", { textValue: "x + 7" }),
          node("merge1", "mergechanges"),
          node("max", "mathmax", { textValue: "25" }),
          node("ceil", "mathceil", { textValue: "10" }),
          node("after", "numericadjustment", { textValue: "x - 1" }),
          node("slow1", "numericadjustment", { textValue: "x" }),
          node("slow2", "numericadjustment", { textValue: "x" }),
          node("slow3", "numericadjustment", { textValue: "x" }),
          node("slow4", "numericadjustment", { textValue: "x" }),
          node("late", "numericadjustment", { textValue: "x * 3" }),
          node("late_a", "numericadjustment", { textValue: "x + 100" }),
          node("merge2", "mergechanges"),
          saveNode("save_merge1", "alias_merge1"),
          saveNode("save_max", "alias_max"),
          saveNode("save_ceil", "alias_ceil"),
          saveNode("save_after", "alias_after"),
          saveNode("save_late", "alias_late"),
          saveNode("save_late_a", "alias_late_a"),
          saveNode("save_merge2", "alias_merge2"),
          saveNode("save_b1", "alias_b1"),
        ],
        [
          edge("packs", "land"),
          edge("land", "hp"),
          edge("land", "infantry"),
          edge("land", "ranged"),
          edge("infantry", "dmg"),
          edge("ranged", "dmg_again"),
          edge("hp", "a1"),
          edge("dmg", "b1"),
          edge("dmg_again", "b2"),
          edge("a1", "merge1"),
          edge("b1", "merge1"),
          edge("b2", "merge1"),
          edge("merge1", "max"),
          edge("merge1", "ceil"),
          edge("merge1", "after"),
          edge("a1", "slow1"),
          edge("slow1", "slow2"),
          edge("slow2", "slow3"),
          edge("slow3", "slow4"),
          edge("b1", "late"),
          edge("slow4", "late"),
          edge("b2", "late_a"),
          edge("slow4", "late_a"),
          edge("late", "merge2"),
          edge("late_a", "merge2"),
          edge("merge1", "save_merge1"),
          edge("max", "save_max"),
          edge("ceil", "save_ceil"),
          edge("after", "save_after"),
          edge("late", "save_late"),
          edge("late_a", "save_late_a"),
          edge("merge2", "save_merge2"),
          edge("b1", "save_b1"),
        ],
      ),
    ],
    nodes: [
      "packedfiles",
      "tableselectiondropdown",
      "filter",
      "columnselectiondropdown",
      "numericadjustment",
      "mergechanges",
      "mathmax",
      "mathceil",
      "savechanges",
    ],
    rules: ["E1"],
    acceptedDifferences: ["D-ATOMIC", "D-NODEDATA-ALIAS"],
  }),
];
