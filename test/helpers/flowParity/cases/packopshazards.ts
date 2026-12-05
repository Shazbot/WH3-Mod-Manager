import { landUnits, LAND_ROWS, run, standardSchemas } from "./data";
import { buildFixture, dbEntry, edge, node, saveNode, textEntry } from "./lib";

const rule = (id: string | undefined, fields: Record<string, unknown>) => ({
  ...(id === undefined ? {} : { id }),
  ...fields,
});

/** Pack File Operations beyond `pack-file-operations` (S7-3 step 2): the planner's corners and the Save Changes it reaches. */
export const packOpHazardCases = async () => {
  return [
    await buildFixture({
      name: "pack-file-operations-hazards",
      description:
        "Move Or Copy Files: the same file in two packs and a vanilla pack (priority order, vanilla skipped, two replaced packs named by the save), regex captures ($0, $1, an absent $3, $$1) and an invalid regex, rules sharing an id or without one, overlapping copies and moves (overwrite default and false, a rename that keeps the folder, a delete of a produced file), targetMatch input, a TableSelection input (renames and deletes of table entries and of raw ones, a copy of a table that is saved under its new name), a target that is not a string (a skipped pack on PackFiles, a failed node on a TableSelection), fileOperations that is not a list, no rules, a pack that is not loaded.",
      packs: {
        "main_mod.pack": [
          textEntry("a.lua", "main a"),
          textEntry("b.lua", "main b"),
          textEntry("dir\\c.lua", "main c"),
          textEntry("dir\\sub\\d.txt", "main d"),
          textEntry("ui\\x.png", Buffer.from([9, 8, 7])),
          textEntry("readme.txt", "readme"),
          dbEntry(landUnits, "land_units_tables", "data__", LAND_ROWS.slice(0, 2)),
        ],
        "second_mod.pack": [
          textEntry("a.lua", "second a"),
          textEntry("z.txt", "z"),
          textEntry("dir\\c.lua", "second c"),
        ],
        "third_mod.pack": [textEntry("t1.lua", "t1"), textEntry("t2.lua", "t2")],
      },
      dataPacks: { "db.pack": [textEntry("a.lua", "vanilla a"), textEntry("v.txt", "vanilla only")] },
      environment: {
        schemas: standardSchemas(),
        vanillaPackNames: ["db.pack"],
        enabledMods: ["main_mod.pack", "second_mod.pack", "third_mod.pack"],
      },
      runs: [
        run(
          [
            node("all", "allenabledmods"),
            node("main", "packedfiles", { textValue: "main_mod.pack" }),
            node("second", "packedfiles", { textValue: "second_mod.pack" }),
            node("third", "packedfiles", { textValue: "third_mod.pack" }),
            node("missing", "packedfiles", { textValue: "ghost_mod.pack\nmain_mod.pack" }),
            node("land", "tableselectiondropdown", { selectedTable: "land_units_tables" }),
            // Every enabled mod and the vanilla pack: vanilla skipped, a.lua copied out of two packs.
            node("priority", "packfileoperations", {
              fileOperations: [
                rule("p1", { operation: "copy", targetMatch: "name", target: "a.lua", destination: "out\\{name}" }),
                rule("p2", { operation: "copy", targetMatch: "name", target: "v.txt", destination: "out\\{name}" }),
              ],
            }),
            node("regex", "packfileoperations", {
              fileOperations: [
                rule("r1", {
                  operation: "copy",
                  targetMatch: "regex",
                  target: "^(\\w+)\\.(lua)$",
                  destination: "re\\$2\\$1_$3_$0_$$1",
                }),
                rule("r2", {
                  operation: "copy",
                  targetMatch: "regex",
                  target: "(",
                  destination: "never\\{name}",
                  required: true,
                }),
                rule("r3", {
                  operation: "move",
                  targetMatch: "regex",
                  target: "DIR\\\\SUB\\\\(.*)",
                  destination: "moved\\$1",
                }),
              ],
            }),
            node("shared_ids", "packfileoperations", {
              fileOperations: [
                rule("same", { operation: "copy", targetMatch: "name", target: "a.lua", destination: "s1\\{name}" }),
                rule("same", {
                  operation: "copy",
                  targetMatch: "name",
                  target: "nothing.lua",
                  destination: "s2\\{name}",
                }),
                rule(undefined, {
                  operation: "copy",
                  targetMatch: "name",
                  target: "nothing2.lua",
                  destination: "s3\\{name}",
                }),
                rule(undefined, {
                  operation: "copy",
                  targetMatch: "name",
                  target: "nothing3.lua",
                  destination: "s4\\{name}",
                }),
                { id: "no_target", operation: "delete", target: "" },
                null,
                { id: "blank", operation: "delete", targetMatch: "name", target: "   " },
              ],
            }),
            node("overlap", "packfileoperations", {
              fileOperations: [
                rule("o1", { operation: "copy", targetMatch: "path", target: "a.lua", destination: "x.lua" }),
                rule("o2", { operation: "move", targetMatch: "path", target: "x.lua", destination: "y.lua" }),
                rule("o3", { operation: "copy", targetMatch: "path", target: "b.lua", destination: "x.lua" }),
                rule("o4", { operation: "move", targetMatch: "path", target: "a.lua", destination: "b.lua" }),
                rule("o5", { operation: "rename", targetMatch: "path", target: "dir\\c.lua", destination: "e.lua" }),
                rule("o6", {
                  operation: "rename",
                  targetMatch: "path",
                  target: "dir\\sub\\d.txt",
                  destination: "d2.txt",
                  overwrite: false,
                }),
                rule("o7", {
                  operation: "copy",
                  targetMatch: "path",
                  target: "readme.txt",
                  destination: "b.lua",
                  overwrite: false,
                }),
                rule("o8", {
                  operation: "unknown",
                  targetMatch: "path",
                  target: "readme.txt",
                  destination: "viaunknown.txt",
                }),
                rule("o9", { operation: "copy", targetMatch: "path", target: "a.lua", destination: "a.lua" }),
                rule("o10", { operation: "copy", targetMatch: "path", target: "a.lua" }),
              ],
            }),
            node("deletes", "packfileoperations", {
              fileOperations: [
                rule("d1", { operation: "copy", targetMatch: "name", target: "a.lua", destination: "tmp\\{name}" }),
                rule("d2", { operation: "delete", targetMatch: "path", target: "tmp\\a.lua" }),
                rule("d3", { operation: "delete", targetMatch: "name", target: "readme.txt" }),
                rule("d4", { operation: "move", targetMatch: "name", target: "b.lua", destination: "gone.lua" }),
                rule("d4b", {
                  operation: "copy",
                  targetMatch: "name",
                  target: "readme.txt",
                  destination: "b.lua",
                  overwrite: false,
                }),
                rule("d5", { operation: "delete", targetMatch: "path", target: "GONE.LUA" }),
                rule("d6", { operation: "copy", targetMatch: "name", target: "a.lua", destination: "b.lua" }),
              ],
            }),
            node("input_all", "packfileoperations", {
              fileOperations: [
                rule("i1", { operation: "copy", targetMatch: "input", target: "*", destination: "{dir}\\copy_{name}" }),
              ],
            }),
            node("bad_target_packs", "packfileoperations", {
              fileOperations: [rule("b1", { operation: "copy", targetMatch: "path", target: 5, destination: "x" })],
            }),
            node("not_a_list", "packfileoperations", { fileOperations: "oops" }),
            node("no_rules", "packfileoperations", { fileOperations: [] }),
            node("no_config", "packfileoperations"),
            node("unloaded", "packfileoperations", {
              fileOperations: [
                rule("u1", { operation: "copy", targetMatch: "name", target: "a.lua", destination: "u\\{name}" }),
              ],
            }),
            // A TableSelection of table entries, then of raw ones.
            node("table_ops", "packfileoperations", {
              fileOperations: [
                rule("t1", {
                  operation: "copy",
                  targetMatch: "regex",
                  target: "land_units",
                  destination: "copy_of_{name}",
                }),
                rule("t2", {
                  operation: "rename",
                  targetMatch: "regex",
                  target: "land_units",
                  destination: "moved_{name}",
                }),
                rule("t3", { operation: "delete", targetMatch: "name", target: "nothing" }),
              ],
            }),
            node("table_delete", "packfileoperations", {
              fileOperations: [rule("t4", { operation: "delete", targetMatch: "input", target: "*" })],
            }),
            node("chain_rename", "packfileoperations", {
              fileOperations: [
                rule("k1", {
                  operation: "rename",
                  targetMatch: "name",
                  target: "t1.lua",
                  destination: "t1_renamed.lua",
                }),
                rule("k2", { operation: "delete", targetMatch: "path", target: "t2.lua" }),
                rule("k3", { operation: "copy", targetMatch: "path", target: "t1.lua", destination: "kept\\t1.lua" }),
              ],
            }),
            node("chain_bad_target", "packfileoperations", {
              fileOperations: [
                rule("k4", { operation: "copy", targetMatch: "name", target: { not: "text" }, destination: "x" }),
              ],
            }),
            node("chain_bad_destination", "packfileoperations", {
              fileOperations: [
                rule("k5", { operation: "copy", targetMatch: "name", target: "t1.lua", destination: 7 }),
              ],
            }),
            saveNode("save_priority", "priority_out"),
            saveNode("save_overlap", "overlap_out"),
            saveNode("save_chain", "chain_out"),
            saveNode("save_table_ops", "table_ops_out"),
            saveNode("save_deletes", "deletes_out", { flowExecutionId: "" }),
            saveNode("save_table_delete", "table_delete_out"),
          ],
          [
            edge("all", "priority"),
            edge("main", "regex"),
            edge("main", "shared_ids"),
            edge("main", "overlap"),
            edge("main", "deletes"),
            edge("second", "input_all"),
            edge("main", "bad_target_packs"),
            edge("main", "not_a_list"),
            edge("main", "no_rules"),
            edge("main", "no_config"),
            edge("missing", "unloaded"),
            edge("main", "land"),
            edge("land", "table_ops"),
            edge("land", "table_delete"),
            edge("third", "chain_rename"),
            edge("chain_rename", "chain_bad_target"),
            edge("chain_rename", "chain_bad_destination"),
            edge("priority", "save_priority"),
            edge("overlap", "save_overlap"),
            edge("chain_rename", "save_chain"),
            edge("table_ops", "save_table_ops"),
            edge("deletes", "save_deletes"),
            edge("table_delete", "save_table_delete"),
          ],
        ),
      ],
      nodes: ["packfileoperations", "packedfiles", "allenabledmods", "tableselectiondropdown", "savechanges"],
      rules: ["E10"],
      acceptedDifferences: ["D-B2"],
      rustExpected: {
        differences: ["D-B2"],
        note: "A manual run also reports every optional rule that matched nothing (rules sharing an id share one count; a rule without an id counts under `undefined`).",
        edits: [
          {
            op: "set",
            path: "runs/0/nodes/bad_target_packs/warnings",
            value: ["Rule targeting '5' matched nothing"],
          },
          {
            op: "set",
            path: "runs/0/nodes/overlap/warnings",
            value: [
              "Left 'b.lua' as it was",
              "Rule targeting 'x.lua' matched nothing",
              "Rule targeting 'readme.txt' matched nothing",
              "Rule targeting 'a.lua' matched nothing",
              "Rule targeting 'a.lua' matched nothing",
            ],
          },
          { op: "set", path: "runs/0/nodes/priority/warnings", value: ["Rule targeting 'v.txt' matched nothing"] },
          { op: "set", path: "runs/0/nodes/regex/warnings", value: ["Rule targeting '(' matched nothing"] },
          {
            op: "set",
            path: "runs/0/nodes/shared_ids/warnings",
            value: [
              "Rule targeting 'nothing2.lua' matched nothing",
              "Rule targeting 'nothing3.lua' matched nothing",
              "Rule targeting '   ' matched nothing",
            ],
          },
        ],
      },
    }),

    // The Save Changes a replacement reaches: the name of the replaced pack, the message suffix, an unreadable earlier output.
    await buildFixture({
      name: "pack-file-operations-replacement-saves",
      description:
        "Move Or Copy Files into Save Changes: the output is named after the replaced pack (the configured name is ignored), written to whmm_flows when the save has a flow execution id and to data when it has none (the message then adds `- disable the original when loading this pack manually`), two replaced packs fall back to the configured name and list both in the message, and an earlier output that is not a pack is written over.",
      packs: {
        "third_mod.pack": [textEntry("t1.lua", "t1"), textEntry("t2.lua", "t2")],
        "fourth_mod.pack": [textEntry("f1.lua", "f1")],
      },
      environment: {
        schemas: standardSchemas(),
        enabledMods: ["third_mod.pack", "fourth_mod.pack"],
        seedFiles: { "whmm_flows/third_mod.pack": "extra/not_a_pack.bin" },
      },
      extraFiles: { "extra/not_a_pack.bin": Buffer.from("this is not a pack file at all") },
      runs: [
        run(
          [
            node("third", "packedfiles", { textValue: "third_mod.pack" }),
            node("fourth", "packedfiles", { textValue: "fourth_mod.pack" }),
            node("both", "packedfiles", { textValue: "third_mod.pack\nfourth_mod.pack" }),
            node("ops", "packfileoperations", {
              fileOperations: [
                rule("f1", { operation: "copy", targetMatch: "name", target: "t1.lua", destination: "c\\{name}" }),
              ],
            }),
            node("ops_fourth", "packfileoperations", {
              fileOperations: [
                rule("f2", { operation: "copy", targetMatch: "name", target: "f1.lua", destination: "c\\{name}" }),
              ],
            }),
            node("ops_both", "packfileoperations", {
              fileOperations: [
                rule("f3", {
                  operation: "rename",
                  targetMatch: "regex",
                  target: "^(t|f)(\\d)\\.lua$",
                  destination: "$1$2.txt",
                }),
              ],
            }),
            saveNode("save_failed", "ignored"),
            saveNode("save_fourth", "ignored", { flowExecutionId: "" }),
            saveNode("save_both", "both_out"),
          ],
          [
            edge("third", "ops"),
            edge("fourth", "ops_fourth"),
            edge("both", "ops_both"),
            edge("ops", "save_failed"),
            edge("ops_fourth", "save_fourth"),
            edge("ops_both", "save_both"),
          ],
        ),
      ],
      nodes: ["packfileoperations", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
  ];
};
