import { baseModEntries, overrideModEntries, run, standardSchemas } from "./data";
import { buildFixture, dumpNode, edge, node, saveNode } from "./lib";

const twoMods = { "base_mod.pack": baseModEntries(), "override_mod.pack": overrideModEntries() };
const sel = (id: string, table: string) => node(id, "tableselectiondropdown", { selectedTable: table });

/** The graph executor's rules (audit section 1), each with a small graph whose outputs show the order and the winner. */
export const executorCases = async () => {
  const schemas = standardSchemas();

  /** `disabled_main` feeds the join beside the live `land`. */
  const disabledJoinGraph = (withDisabledNode: boolean) =>
    run(
      [
        node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
        sel("land", "land_units_tables"),
        ...(withDisabledNode
          ? [
              {
                ...sel("main", "main_units_tables"),
                data: { ...sel("main", "main_units_tables").data, isDisabled: true },
              },
            ]
          : []),
        node("join", "combinesametables"),
        saveNode("save_join", "disabled_join"),
        {
          ...node("off_source", "tableselectiondropdown", { selectedTable: "unit_categories_tables" }),
          data: {
            label: "off_source",
            type: "tableselectiondropdown",
            selectedTable: "unit_categories_tables",
            isDisabled: true,
          },
        },
        node("off_child", "removetables", { tablesToRemove: [] }),
        node("off_grandchild", "removetables", { tablesToRemove: [] }),
        saveNode("save_beside", "disabled_beside"),
      ],
      [
        edge("packs", "land"),
        ...(withDisabledNode ? [edge("packs", "main"), edge("main", "join")] : []),
        edge("land", "join"),
        edge("join", "save_join"),
        edge("packs", "off_source"),
        edge("off_source", "off_child"),
        edge("off_child", "off_grandchild"),
        edge("land", "save_beside"),
      ],
    );

  return [
    await buildFixture({
      name: "exec-queue-order-diamond",
      description:
        "Queue order (E4, E5, E6): two starting nodes in nodes[] order, a diamond joining at Combine Same Tables, a third input from another chain, and a node listed before its inputs. The execution order is part of the golden.",
      packs: twoMods,
      environment: { schemas },
      runs: [
        run(
          [
            saveNode("save", "diamond_out"),
            node("join", "combinesametables"),
            node("left", "removetables", { tablesToRemove: [] }),
            node("right", "removetables", { tablesToRemove: [] }),
            node("other_packs", "packedfiles", { textValue: "override_mod.pack" }),
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            sel("land", "land_units_tables"),
            sel("other_land", "land_units_tables"),
            node("deep_a", "removetables", { tablesToRemove: [] }),
            node("deep_b", "removetables", { tablesToRemove: [] }),
          ],
          [
            edge("join", "save"),
            edge("packs", "land"),
            edge("other_packs", "other_land"),
            edge("land", "left"),
            edge("land", "right"),
            edge("left", "join"),
            edge("right", "join"),
            edge("other_land", "deep_a"),
            edge("deep_a", "deep_b"),
            edge("deep_b", "join"),
          ],
        ),
      ],
      nodes: ["combinesametables", "removetables", "tableselectiondropdown", "packedfiles", "savechanges"],
      rules: ["E4", "E5", "E6", "E10", "E15"],
    }),
    await buildFixture({
      name: "exec-last-edge-wins",
      description:
        "Two edges into a node that takes one input: the payload of the last incoming edge in connections[] order wins (E10). The same two sources in opposite edge order give different results. Ends in Save Changes, which takes the first Text, so a Text/Table mix is included.",
      packs: twoMods,
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            sel("land", "land_units_tables"),
            sel("main", "main_units_tables"),
            node("last_is_main", "removetables", { tablesToRemove: [] }),
            node("last_is_land", "removetables", { tablesToRemove: [] }),
            node("groups", "groupbycolumns", {
              selectedColumn1: "category",
              selectedColumn2: "key",
              onlyForMultiple: false,
            }),
            node("joined_text", "textjoin", { textValue: ";" }),
            saveNode("save_last_main", "last_main"),
            saveNode("save_last_land", "last_land"),
            saveNode("save_mixed", "mixed_save", { packedFileName: "mixed.txt" }),
          ],
          [
            edge("packs", "land"),
            edge("packs", "main"),
            edge("land", "last_is_main"),
            edge("main", "last_is_main"),
            edge("main", "last_is_land"),
            edge("land", "last_is_land"),
            edge("land", "groups"),
            edge("groups", "joined_text"),
            edge("last_is_main", "save_last_main"),
            edge("last_is_land", "save_last_land"),
            edge("land", "save_mixed"),
            edge("joined_text", "save_mixed"),
          ],
        ),
      ],
      nodes: ["removetables", "groupbycolumns", "textjoin", "tableselectiondropdown", "packedfiles", "savechanges"],
      rules: ["E10"],
    }),
    await buildFixture({
      name: "exec-disabled-nodes",
      description:
        "Disabled nodes (E7). A disabled node feeding a join beside a live node: today the join never runs, because the disabled node's edge never gets a result (accepted difference D-B3: Rust runs it with the live input, as FLOWS.md says). A disabled chain with children, which never run either way. Disabled nodes are in skippedNodeIds.",
      packs: twoMods,
      environment: { schemas },
      runs: [disabledJoinGraph(true)],
      nodes: ["combinesametables", "removetables", "tableselectiondropdown", "packedfiles", "savechanges"],
      rules: ["E7", "E14", "E15"],
      bugs: ["B3"],
      acceptedDifferences: ["D-B3"],
      rustExpected: {
        differences: ["D-B3"],
        equivalentFixture: "exec-disabled-nodes-live-only",
        note: "The join runs with the live input alone, so the observation is the one of the same graph without the disabled input node, except that the disabled node is listed as skipped.",
        edits: [{ op: "set", path: "runs/0/skippedNodeIds", value: ["main", "off_source"] }],
      },
    }),
    await buildFixture({
      name: "exec-disabled-nodes-live-only",
      description:
        "Reference for exec-disabled-nodes under D-B3: the same graph without the disabled input node of the join. Its TS result is what Rust is expected to produce for that fixture.",
      packs: twoMods,
      environment: { schemas },
      runs: [disabledJoinGraph(false)],
      nodes: ["combinesametables", "removetables", "tableselectiondropdown", "packedfiles", "savechanges"],
      rules: ["E7"],
    }),
    await buildFixture({
      name: "exec-branch-pruning",
      description:
        "Conditional Branch (checkbox true/false and radio choices): the pruned branch and everything only it feeds are skipped (E12), a join fed by both branches survives, an else handle and multi-output handles prune too, and a branch node that fails (no option, radio without choices) blocks its children without marking them skipped.",
      packs: twoMods,
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
            sel("land", "land_units_tables"),
            node("check", "conditionalbranch", {
              selectedFlowOptionId: "opt_a",
              flowOptionChecked: true,
              flowOptionKind: "checkbox",
              flowOptionChoiceId: "",
            }),
            node("true_child", "removetables", { tablesToRemove: [] }),
            node("false_child", "removetables", { tablesToRemove: [] }),
            node("false_grandchild", "removetables", { tablesToRemove: [] }),
            node("join_both", "combinesametables"),
            node("radio", "conditionalbranch", {
              selectedFlowOptionId: "opt_radio",
              flowOptionKind: "radio",
              flowOptionChoiceId: "b",
            }),
            node("choice_a", "removetables", { tablesToRemove: [] }),
            node("choice_b", "removetables", { tablesToRemove: [] }),
            node("no_option", "conditionalbranch", { selectedFlowOptionId: "", flowOptionKind: "checkbox" }),
            node("after_no_option", "removetables", { tablesToRemove: [] }),
            node("no_choices", "conditionalbranch", {
              selectedFlowOptionId: "opt_empty",
              flowOptionKind: "radio",
              flowOptionChoiceId: "",
            }),
            node("filtered", "filter", {
              filters: [{ column: "category", value: "infantry", operator: "AND", not: false, matchMode: "full" }],
            }),
            node("else_only", "removetables", { tablesToRemove: [] }),
            saveNode("save_true", "branch_true"),
            saveNode("save_false", "branch_false"),
            saveNode("save_both", "branch_both"),
            saveNode("save_a", "branch_a"),
            saveNode("save_b", "branch_b"),
            saveNode("save_else", "branch_else"),
          ],
          [
            edge("packs", "land"),
            edge("land", "check"),
            edge("check", "true_child", "output-true"),
            edge("check", "false_child", "output-false"),
            edge("false_child", "false_grandchild"),
            edge("true_child", "join_both"),
            edge("false_grandchild", "join_both"),
            edge("land", "radio"),
            edge("radio", "choice_a", "output-choice-a"),
            edge("radio", "choice_b", "output-choice-b"),
            edge("land", "no_option"),
            edge("no_option", "after_no_option", "output-true"),
            edge("land", "no_choices"),
            edge("land", "filtered"),
            edge("filtered", "else_only", "else"),
            edge("true_child", "save_true"),
            edge("false_grandchild", "save_false"),
            edge("join_both", "save_both"),
            edge("choice_a", "save_a"),
            edge("choice_b", "save_b"),
            edge("else_only", "save_else"),
          ],
        ),
      ],
      nodes: [
        "conditionalbranch",
        "removetables",
        "combinesametables",
        "filter",
        "tableselectiondropdown",
        "packedfiles",
        "savechanges",
      ],
      rules: ["E11", "E12", "E15"],
    }),
    await buildFixture({
      name: "exec-failures-and-graph-errors",
      description:
        "A failed node never queues its children (E6) while its siblings run; a cycle behind a starting node is silent (E14: success with fewer results); a graph that is one closed cycle has no starting node (E4: graph-level error); an unknown node type; a second run on the same manual context.",
      packs: twoMods,
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            sel("fails", ""),
            node("after_fail", "removetables", { tablesToRemove: [] }),
            sel("land", "land_units_tables"),
            node("cycle_a", "removetables", { tablesToRemove: [] }),
            node("cycle_b", "removetables", { tablesToRemove: [] }),
            node("mystery", "no_such_node_type"),
            saveNode("save_land", "failures_land"),
            saveNode("save_after_cycle", "failures_cycle"),
          ],
          [
            edge("packs", "fails"),
            edge("fails", "after_fail"),
            edge("packs", "land"),
            edge("land", "cycle_a"),
            edge("cycle_b", "cycle_a"),
            edge("cycle_a", "cycle_b"),
            edge("cycle_b", "save_after_cycle"),
            edge("land", "save_land"),
          ],
        ),
        run(
          [
            node("loop_a", "removetables", { tablesToRemove: [] }),
            node("loop_b", "removetables", { tablesToRemove: [] }),
          ],
          [edge("loop_a", "loop_b"), edge("loop_b", "loop_a")],
        ),
        run([], []),
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack" }),
            node("loop_a", "removetables", { tablesToRemove: [] }),
            node("loop_b", "removetables", { tablesToRemove: [] }),
          ],
          [edge("packs", "loop_a"), edge("loop_a", "loop_b"), edge("loop_b", "loop_a")],
        ),
      ],
      nodes: ["removetables", "tableselectiondropdown", "packedfiles", "savechanges"],
      rules: ["E4", "E6", "E13", "E14", "E15"],
    }),
    await buildFixture({
      name: "exec-connection-ids-and-defaults",
      description:
        "Connections without an id are identified by source|handle|target|targetHandle (E2), which pruning relies on; nodes with no data fields rely on the serializer defaults (E16): All Enabled Mods includes the base game, Reference Lookup includes the base game, Conditional Branch is an unchecked checkbox, Grouped Columns to Text uses its default pattern and separator.",
      packs: twoMods,
      dataPacks: { "db.pack": baseModEntries().slice(0, 3) },
      environment: { schemas, vanillaPackNames: ["db.pack"] },
      runs: [
        run(
          [
            {
              id: "packs",
              type: "packedfiles",
              position: { x: 0, y: 0 },
              data: { type: "packedfiles", textValue: "base_mod.pack" },
            } as any,
            { id: "all", type: "allenabledmods", position: { x: 0, y: 0 }, data: { type: "allenabledmods" } } as any,
            {
              id: "main",
              type: "tableselectiondropdown",
              position: { x: 0, y: 0 },
              data: { type: "tableselectiondropdown", selectedTable: "main_units_tables" },
            } as any,
            {
              id: "ref",
              type: "referencelookup",
              position: { x: 0, y: 0 },
              data: { type: "referencelookup", selectedReferenceTable: "land_units_tables" },
            } as any,
            {
              id: "branch",
              type: "conditionalbranch",
              position: { x: 0, y: 0 },
              data: { type: "conditionalbranch", selectedFlowOptionId: "o" },
            } as any,
            { id: "when_true", type: "removetables", position: { x: 0, y: 0 }, data: { type: "removetables" } } as any,
            { id: "when_false", type: "removetables", position: { x: 0, y: 0 }, data: { type: "removetables" } } as any,
            {
              id: "groups",
              type: "groupbycolumns",
              position: { x: 0, y: 0 },
              data: { type: "groupbycolumns", selectedColumn1: "caste", selectedColumn2: "unit" },
            } as any,
            {
              id: "text",
              type: "groupedcolumnstotext",
              position: { x: 0, y: 0 },
              data: { type: "groupedcolumnstotext" },
            } as any,
            {
              id: "save_text",
              type: "savechanges",
              position: { x: 0, y: 0 },
              data: { type: "savechanges", packName: "defaults_text", flowExecutionId: "parity" },
            } as any,
            {
              id: "save_false",
              type: "savechanges",
              position: { x: 0, y: 0 },
              data: { type: "savechanges", packName: "defaults_false", flowExecutionId: "parity" },
            } as any,
            {
              id: "save_ref",
              type: "savechanges",
              position: { x: 0, y: 0 },
              data: { type: "savechanges", packName: "defaults_ref", flowExecutionId: "parity" },
            } as any,
          ],
          [
            { sourceId: "all", targetId: "main" },
            { sourceId: "main", targetId: "ref" },
            { sourceId: "packs", targetId: "ref" },
            { sourceId: "main", targetId: "branch" },
            { sourceId: "branch", sourceHandle: "output-true", targetId: "when_true" },
            { sourceId: "branch", sourceHandle: "output-false", targetId: "when_false" },
            { sourceId: "main", targetId: "groups" },
            { sourceId: "groups", targetId: "text" },
            { sourceId: "text", targetId: "save_text" },
            { sourceId: "when_false", targetId: "save_false" },
            { sourceId: "ref", targetId: "save_ref" },
          ] as any,
        ),
      ],
      nodes: [
        "allenabledmods",
        "referencelookup",
        "conditionalbranch",
        "removetables",
        "groupbycolumns",
        "groupedcolumnstotext",
        "tableselectiondropdown",
        "packedfiles",
        "savechanges",
      ],
      rules: ["E2", "E12", "E16"],
    }),
    await buildFixture({
      name: "exec-node-configs",
      description:
        "Launch context: nodeConfigs win over node.data (E8): a bare string for a dropdown, objects for filter and Save Changes, a JSON string for Remove Tables, and a node with neither (falls back to the serializer). Also reset behaviour: counters are not reset between the two flows.",
      context: "launch",
      packs: twoMods,
      environment: { schemas },
      runs: [
        run(
          [
            node("packs", "packedfiles", { textValue: "base_mod.pack\noverride_mod.pack" }),
            sel("dropdown", "main_units_tables"),
            node("filter", "filter", { filters: [] }),
            node("remove", "removetables", { tablesToRemove: [] }),
            node("serialized", "removetables", { tablesToRemove: ["land_units_tables"] }),
            saveNode("save", "configs_default", { packName: "ignored_name" }),
            saveNode("save_serialized", "configs_serialized"),
          ],
          [
            edge("packs", "dropdown"),
            edge("dropdown", "filter"),
            edge("filter", "remove"),
            edge("dropdown", "serialized"),
            edge("remove", "save"),
            edge("serialized", "save_serialized"),
          ],
          {
            nodeConfigs: {
              dropdown: "land_units_tables",
              filter: {
                filters: [{ column: "category", value: "infantry", operator: "AND", not: false, matchMode: "full" }],
              },
              remove: JSON.stringify({ tablesToRemove: ["nothing_tables"] }),
              save: {
                packName: "configs_object",
                packedFileName: "",
                additionalConfig: "",
                flowExecutionId: "from_config",
                openInWindows: false,
              },
            },
            flowFileName: "whmmflows\\configs",
            flowSourcePackName: "base_mod.pack",
          },
        ),
      ],
      nodes: ["tableselectiondropdown", "filter", "removetables", "savechanges", "packedfiles"],
      rules: ["E8", "E1"],
    }),
  ];
};
