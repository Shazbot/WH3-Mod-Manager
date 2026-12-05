/**
 * Accepted differences between today's TS flow engine and the Rust engine (user decisions, 2026-12-04).
 *
 * `normalize`: the comparison hides the difference, so TS and Rust results compare equal.
 * `expect-different`: Rust is expected to produce another result; every affected fixture records today's TS output as
 * its golden plus the expected Rust outcome in `graph.json` (`rustExpected`), which the Rust comparison applies to the
 * golden first.
 */
export interface AcceptedDifference {
  id: string;
  description: string;
  /** Fixtures whose `graph.json` lists this id (checked by the parity test). */
  fixtures: string[];
  comparison: "normalize" | "expect-different";
  /** How the comparison treats it, in words. */
  treatment: string;
}

export const acceptedDifferences: AcceptedDifference[] = [
  {
    id: "D-ATOMIC",
    description:
      "Output packs and the flow cache file are written atomically (temp file and rename), not by `open(path, 'w')` in place.",
    fixtures: [
      "add-column-extras",
      "alias-branches-same-table",
      "alias-later-mod",
      "alias-same-mod-later-flow",
      "custom-tables-and-tsv",
      "deep-clone",
      "deep-clone-core",
      "deep-clone-files",
      "deep-clone-localization",
      "deep-clone-plan",
      "edit-loc-extras",
      "edit-loc-remove-combine",
      "edit-xml-file-node",
      "edit-xml-file-scanner",
      "edit-xml-file-targets",
      "exec-branch-pruning",
      "exec-connection-ids-and-defaults",
      "exec-disabled-nodes",
      "exec-disabled-nodes-live-only",
      "exec-failures-and-graph-errors",
      "exec-last-edge-wins",
      "exec-node-configs",
      "exec-queue-order-diamond",
      "generate-add-columns-counter",
      "generate-rows-counters",
      "generate-rows-schema",
      "generate-types-and-chains",
      "launch-clear-failure",
      "launch-failed-flow",
      "launch-overwrite-substitutes",
      "launch-two-mods-merge",
      "launch-user-flow-options",
      "launch-withheld-replacements",
      "launch-withheld-setaside-failure",
      "merge-alias-downstream",
      "native-patch-flow",
      "native-patch-taint",
      "native-patch-templates",
      "numeric-adjustment",
      "onnx-standalone",
      "pack-file-operations",
      "pack-file-operations-hazards",
      "pack-file-operations-replacement-saves",
      "prepare-flow-options",
      "reference-lookups",
      "reference-lookups-base-in-sources",
      "save-changed-merge-launch",
      "save-manual-ignores-existing",
      "save-merge-two-mods",
      "save-options-and-defaults",
      "save-partial-covered",
      "save-partial-refusal",
      "save-synthetic-tables",
      "save-text-and-changed",
      "save-value-out-of-range",
      "smoke-select-save",
      "tables-columns-groups",
      "tables-filter",
      "tables-lookups",
      "text-files-lossy-and-overlap",
      "text-files-lossy-text",
      "text-files-lua-acceptance",
      "text-files-lua-and-text",
      "text-files-xml-formatter-edges",
      "text-files-xml-selectors",
      "text-files-xml-serialization",
      "text-nodes",
      "vanilla-index-narrowing-and-targets",
      "vanilla-index-text-targets",
    ],
    comparison: "normalize",
    treatment:
      "Only the final bytes and the decoded tables are compared (size, SHA-256, rows). How the file got there is not observable.",
  },
  {
    id: "D-CLEAR",
    description:
      "A failure to clear `whmm_flows` stops the launch with a launch error. Today it is only logged and the launch continues.",
    fixtures: ["launch-clear-failure"],
    comparison: "expect-different",
    treatment:
      "Launch-path fixture (step 2): TS golden records the log-only behaviour; Rust is expected to return a launch error.",
  },
  {
    id: "D-B2",
    description:
      "Manual runs show the non-required 'matched nothing' warnings. Today `isUnattendedRun = executionContext !== undefined` (nodeExecutor ~9305 and ~9748) hides them in manual graph runs.",
    fixtures: ["pack-file-operations", "pack-file-operations-hazards", "text-files-lua-and-text"],
    comparison: "expect-different",
    treatment: "Fixture runs a manual graph with a non-required rule that matches nothing; Rust adds the warning.",
  },
  {
    id: "D-B3",
    description:
      "A node downstream of a disabled node still runs when another live input reaches it, as FLOWS.md says. Today it never runs.",
    fixtures: ["exec-disabled-nodes"],
    comparison: "expect-different",
    treatment:
      "Fixture feeds a join from a disabled node and a live node; TS never runs the join, Rust is expected to.",
  },
  {
    id: "D-B12",
    description:
      "Dump to TSV rejects output paths that escape the game folder (`..\\` or absolute paths) with an error.",
    fixtures: ["save-dump-misc"],
    comparison: "expect-different",
    treatment:
      "Fixture dumps to `..\\escaped.tsv`; TS writes outside the game folder, Rust is expected to fail the node.",
  },
  {
    id: "D-B21",
    description:
      "Edit Text File skips files that are not valid UTF-8, with a warning and without tainting the node, instead of rewriting them lossily (a Save Changes behind it saves everything else). Overlapping XML matches are an error.",
    fixtures: ["text-files-lossy-and-overlap", "text-files-lossy-text"],
    comparison: "expect-different",
    treatment:
      "Fixtures with a non-UTF-8 file and with nested XML matches; TS rewrites lossily / corrupts, Rust is expected to skip / fail.",
  },
  {
    id: "D-LUA-EDGE",
    description:
      "Edit Text File's Lua function selector replays luaparse's Lua 5.1 acceptance on full_moon (5.1 first, 5.2 when 5.1 refuses). A script that uses `goto` as a name and also contains a hex float literal is accepted by luaparse but refused by both (5.1 refuses the float, 5.2 the name), so Rust reports `could not be parsed as Lua`. Approved by the user. Pinned by a Rust unit test in luafn.rs.",
    fixtures: [],
    comparison: "expect-different",
    treatment: "No fixture; a unit test pins the refusal.",
  },
  {
    id: "D-ENGINE-TEXT",
    description:
      "Error and warning wording that comes from the JS engine (V8 regex, SyntaxError, TypeError, BigInt, css-select, Node fs) cannot be reproduced by Rust. Also the text of a native patch payload that fails to decompress (`failed to decode packed payload <pack>:<entry> within <n> bytes: ...`: zstd, LZ4 and zlib wording; no fixture, packs the game loads do not hit it) in Edit XML File the V8 formula and regular-expression errors of an attribute edit, and in Edit Text File the V8 regular-expression errors and luaparse's messages (`could not be parsed as Lua: [line:col] ...`).",
    fixtures: [
      "edit-xml-file-scanner",
      "generate-rows-schema",
      "numeric-adjustment",
      "save-dump-misc",
      "text-files-lua-acceptance",
      "text-files-lua-and-text",
      "text-files-xml-selectors",
    ],
    comparison: "normalize",
    treatment:
      "The golden keeps today's text. A Rust run must fail or warn at the same place (node success is compared exactly) with a text that starts with the spot's stable prefix, or any non-empty text where the prefix is empty. Spots are listed in each fixture's graph.json `engineText`.",
  },
  {
    id: "D-NODEDATA-ALIAS",
    description:
      "Merge Changes pushes its inputs' column `data` entries into the merged selection by reference and later assigns to the `data` text of entries (`existingData.data = newData.data`, and the last entry of each column), so a TypeScript node result keeps changing after the node ran. The `data` text of every column entry of a ChangedColumnSelection is left out of the live node-data comparison. Nothing reads those entries: saves and dumps read the source table's cells, and fixture merge-alias-downstream (numeric, Math Max, Math Ceil, a second merge and saves downstream of a merge) matches the TypeScript golden on every save.",
    fixtures: ["merge-alias-downstream"],
    comparison: "normalize",
    treatment:
      "Only the corpus flows with several numeric branches merged (`pj_unitmultiplier_sem_hp`) show it; the Rust results are snapshots of what each node returned.",
  },
  {
    id: "D-POW-ULP",
    description:
      "`**` / `Math.pow` with an exponent other than 2 and 0.5 can differ in the last bit: V8 13.6 calls the platform's `std::pow` there (`--use-std-math-pow`, on by default) and Rust's `powf` is another libm build (user decision 2026-12-04, option a). Exponents 2 and 0.5, the NaN and infinity cases are V8's own and agree.",
    fixtures: [],
    comparison: "normalize",
    treatment:
      "No fixture depends on it (Node: 1483 of 1484 battery cases bit-identical; the miss is `1e21 ** 10`). `formula.rs` pins the battery and its one expected difference.",
  },
  {
    id: "D-SLIM",
    description:
      "The manual-run result drops `data`, `elseData`, `multiOutputs` and `activeOutputHandles` per node (the renderer reads only success, error, warnings and the totals).",
    fixtures: [
      "add-column-extras",
      "alias-branches-same-table",
      "alias-later-mod",
      "alias-same-mod-later-flow",
      "custom-tables-and-tsv",
      "deep-clone",
      "deep-clone-core",
      "deep-clone-files",
      "deep-clone-localization",
      "deep-clone-no-prefix",
      "deep-clone-plan",
      "edit-loc-extras",
      "edit-loc-remove-combine",
      "edit-xml-file-node",
      "edit-xml-file-scanner",
      "edit-xml-file-targets",
      "exec-branch-pruning",
      "exec-connection-ids-and-defaults",
      "exec-disabled-nodes",
      "exec-disabled-nodes-live-only",
      "exec-failures-and-graph-errors",
      "exec-last-edge-wins",
      "exec-node-configs",
      "exec-queue-order-diamond",
      "generate-add-columns-counter",
      "generate-rows-counters",
      "generate-rows-schema",
      "generate-types-and-chains",
      "launch-clear-failure",
      "launch-failed-flow",
      "launch-native-patch-failure",
      "launch-no-flow-mods",
      "launch-overwrite-substitutes",
      "launch-two-mods-merge",
      "launch-user-flow-options",
      "launch-withheld-replacements",
      "launch-withheld-setaside-failure",
      "merge-alias-downstream",
      "native-patch-flow",
      "native-patch-taint",
      "native-patch-templates",
      "numeric-adjustment",
      "onnx-standalone",
      "pack-file-operations",
      "pack-file-operations-hazards",
      "pack-file-operations-replacement-saves",
      "prepare-flow-options",
      "reference-lookups",
      "reference-lookups-base-in-sources",
      "save-changed-merge-launch",
      "save-dump-misc",
      "save-manual-ignores-existing",
      "save-merge-two-mods",
      "save-options-and-defaults",
      "save-partial-covered",
      "save-partial-refusal",
      "save-synthetic-tables",
      "save-text-and-changed",
      "save-value-out-of-range",
      "smoke-select-save",
      "sources-base-game",
      "sources-pack-inputs",
      "tableops-combine",
      "tableops-errors",
      "tableops-hazards",
      "tables-columns-groups",
      "tables-filter",
      "tables-lookups",
      "text-files-lossy-and-overlap",
      "text-files-lossy-text",
      "text-files-lua-acceptance",
      "text-files-lua-and-text",
      "text-files-xml-formatter-edges",
      "text-files-xml-selectors",
      "text-files-xml-serialization",
      "text-nodes",
      "vanilla-index-narrowing-and-targets",
      "vanilla-index-text-targets",
    ],
    comparison: "normalize",
    treatment:
      "Compared: per-node success/error/warnings, totals, skippedNodeIds, execution order. Node data is never part of a golden.",
  },
];
