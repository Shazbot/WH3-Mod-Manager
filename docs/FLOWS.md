# Flows

A **flow** is a node graph that reads DB tables and pack files, transforms them, and writes the result into a new pack. Modders build flows in the node editor and ship them inside their packs. When a player launches the game with such a mod enabled, WHMM runs those flows and loads the packs they produce.

This document covers the saved format, the node catalogue, how options work, both execution paths, the launch cache, and the link to native patches.

**Which engine runs a flow.** With the native addon loaded (the default) every flow, manual or launch, runs on the Rust flow engine (`native/crates/whmm-flows`, S7, see [`NATIVE.md`](NATIVE.md)). The TypeScript executor (`nodeGraphExecutor.ts`, `nodeExecutor.ts`, `launchFlows.ts`) is **deprecated** and runs only with `WHMM_NATIVE=off` or when the addon cannot load. The sections below describe the behaviour both engines share; where they differ, the difference is named and listed under "Differences between the engines".

## Where the code is

| Part                               | Files                                                                                                                                                                                                                                                                                                                                                                                                    |
| ---------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Editor UI (renderer)               | `src/components/NodeEditor.tsx` (mounted from `Main.tsx` and `viewer/ModsViewer.tsx`), `src/nodeGraph/nodes/renderers.tsx` (one component per node type), `nodeTypes.tsx`, `editorState.ts`, `FlowOptionsModal.tsx` (author defines options)                                                                                                                                                             |
| Node catalogue                     | `src/nodeGraph/nodeRegistry.ts` (defaults, labels, sidebar sections), `src/nodeGraph/nodes/types.ts` (per-node data types), `FlowNodeType` and `NodeEdgeTypes` in `src/index.d.ts`                                                                                                                                                                                                                       |
| Wiring rules                       | `src/nodeGraph/connectionRules.ts` (`isConnectionAllowed`, `applyConnection`)                                                                                                                                                                                                                                                                                                                            |
| Saved format                       | `src/nodeGraph/types.ts` (`SerializedNodeGraph`), `src/nodeGraph/graphSerialization.ts` (serialize, deserialize, and `prepareGraphForExecution` for manual runs)                                                                                                                                                                                                                                         |
| Packed flows                       | `src/nodeGraph/flowPackOperations.ts` (`whmmflows\` naming)                                                                                                                                                                                                                                                                                                                                              |
| Execution (Rust, default)          | `native/crates/whmm-flows/src/`: `executor.rs` (`execute_graph`: scheduling and branch pruning, rules E1 to E17), `nodes/*.rs` (one function per node type, dispatched in `lib.rs` `EngineNodes`), `request.rs` (`execute_request`, the unknown-node-type refusal), `taint.rs` (partial-table safety), `prepare.rs` (`prepareFlow`, node configs). Commands in `native/crates/whmm-backend/src/flows.rs` |
| Adapter (main process)             | `src/utility/flowsNative.ts`: `executeManualGraphNatively` (manual run), `runLaunchFlows`, `inspectOnnxPackNatively`, `invalidateLaunchCache`; returns `undefined` only when the addon is off                                                                                                                                                                                                            |
| Execution (TypeScript, deprecated) | `src/nodeGraphExecutor.ts` (`executeNodeGraph`: scheduling and branch pruning), `src/nodeExecutor.ts` (`executeNodeAction`: one `case` per node type, about 9k lines), `src/flowExecutionSupport.ts` (`FlowExecutionContext`, debug logging). The `WHMM_NATIVE=off` fallback; not refactored or fixed any more                                                                                           |
| Launch-time runs                   | Rust: `launch.rs` and `launch_cache.rs` in `whmm-flows` (command `flows_run_launch`), called through `runLaunchFlows` from the `startGame` handler in `src/ipcMainListeners.ts`. TypeScript fallback: `prepareFlow` and `executeFlowsForPack` in `src/launchFlows.ts`, `src/launchFlowOutputs.ts`                                                                                                        |
| End-user options                   | `src/components/UserFlowOptionsModal.tsx` (opened from `ModRows.tsx`), stored as `userFlowOptions` in the app config                                                                                                                                                                                                                                                                                     |
| Native patch node                  | `src/nativePatches/flowTemplate.ts`, `src/nodeGraph/nativePatchSchema.ts`; behaviour is specified in `docs/NATIVE_PATCHES.md`                                                                                                                                                                                                                                                                            |

## Saved format

A flow inside a pack lives at `whmmflows\<name>.json`. `normalizePackedFlowName` adds the prefix and the `.json` extension, and rejects names containing `..` or starting with `\`. The JSON is a `SerializedNodeGraph`:

```ts
{
  version: "1.0",
  timestamp: number,
  nodes: SerializedNode[],              // { id, type, position?, data: { label, type, isDisabled?, ...node fields } }
  connections: SerializedConnection[],  // { id, sourceId, targetId, sourceType?, targetType?, sourceHandle?, targetHandle? }
  options: FlowOption[],                // author-defined options, see below
  metadata: { nodeCount, connectionCount },
  isGraphEnabled: boolean,              // whether players get an on/off switch for this flow
  graphStartsEnabled: boolean,          // that switch's default
}
```

`deserializeNodeGraph` only checks that `nodes` and `connections` exist. The version string is not used for migration.

Node `data` is a flat bag of optional fields shared by all node types; see `SerializedNode` in `types.ts`. `serializeReactFlowNodes` copies an explicit list of those fields, so **a field missing from that function is silently dropped on save**.

Saving from the editor:

- `saveNodeFlow` stages the flow as an unsaved file in the pack that is open in the viewer. It is written when that pack is saved.
- `saveFlowToPack` writes the flow straight into a pack on disk. It refuses to overwrite an existing flow unless asked.

## Partial table safety

A DB or LOC file whose parser reports a `parseError` is read-only in the viewer and keeps the rows it read before the error. Flows may **read** such a file and use its complete rows (lookups, filters, joins, Deep Clone). Nothing **derived** from it may be **saved**.

**Tracking** (`src/nodeGraph/partialFlowTaint.ts`, main process only). Provenance lives beside the node results, never inside the payloads sent to the renderer:

- Each `executeNodeAction` call runs in an `AsyncLocalStorage` scope. Every use of a partial file is recorded there, cache hits included: `getTableFilesForPackAndTables`, `getRowsForPackedFile` (before its rows cache), the Deduplicate vanilla read and the Deep Clone LOC read. The reverse-lookup schema probe passes `schemaOnly`, because it reads column layouts and never a row.
- The result gets a record in a `WeakMap` keyed by the `NodeExecutionResult` object: taint for `data`, for each multi-output handle, and for `elseData`. A record can also hold a taint per table entry.
- `executeNodeGraph` builds each node's input taint from the live edges, with the same edge, handle and branch rules as the input data (`buildInputTaintForTarget`). A result with no record counts as unverified, never clean.
- **Default:** every output carries (input taint + everything the node read). A node that does nothing special therefore over-blocks. Only these narrow, and only where the remaining entries cannot depend on the partial data: Table Selection and Table Dropdown Input (per entry, see below), Filter (match and else outputs), Multi-Filter (per handle), Combine Same Tables (per group), Remove Tables (rebuilt from the remaining entries), Edit Loc Text, and the pure pass-throughs (Conditional Branch, and Filter, Remove Tables and Edit Loc Text when they have nothing to apply). Everything else, including Deduplicate, Generate Rows, Lookup, Deep Clone, ONNX and Merge Changes, stays conservative.
- **Effective rows.** `resolveEffectiveTableRows` picks winning rows across the files of one logical table. Rows missing from partial file P can change which rows of a complete file F win, so P taints F when F has key columns and P could win over it: a lower file name, or an equal name that comes earlier in the selection. This is worked out before tables with no rows are dropped. A partial table that vanished and left nothing of its logical table behind is kept as a ghost: an output with no entries left is still derived from it.
- **Counters.** `globalCounterTracking` spans flows, so each source column keeps a taint that is reset exactly when the counters are.

**Sinks.** Save Changes (table selection, changed columns, text), both Dump to TSV branches and Native Patch call `clearTableSelectionSink` or `clearWholeSink` before they create, merge or write anything, then write through `src/flowGuardedWrites.ts`, which accepts only a clearance. One tainted entry refuses the whole node; other save nodes in the graph continue. A raw-byte copy (`outputFileName` plus a buffer) ignores only the marker of its own file, not taint from elsewhere. A save that finds nothing to write because of partial data is refused instead of reported as "No changes to save". Native Patch refuses in the node, because terminal contributions never reach Save Changes. A refused save does not touch the in-memory output pack cache, so a later clean save to the same pack cannot contain the refused data. The refusal result is recognised in main code with `isPartialSaveRefusal(result)`; the error text names the file and its pack. `test/nodeGraph/partialFlowTaintSinks.node.test.ts` fails if `src/nodeExecutor.ts` writes to disk anywhere else.

**Single-node IPC.** The `executeNode` handler runs one node with no edges to vouch for its input, so it passes `UNTRUSTED_INPUT` and every sink refuses. Hand-chained calls in tests and tools that omit `inputTaint` claim no provenance and are treated as clean; graph runs always supply it.

When appending to an existing flow output pack, partial or otherwise undecodable DB entries and LOC entries are copied from their original payload bytes. If a required payload cannot be read, the append fails before the output pack is written.

**At game launch** a refused save no longer discards the flow's other outputs. If any flow fails (a refusal or any other failure), its replacements are withheld so no incomplete replacement loads beside or instead of its original, and a data overwrite of a partly read or undecodable table stops the launch. See "Launch run" below (steps 0 and 4).

## Edge data types

Every input and output socket carries one of the `NodeEdgeTypes` (`src/index.d.ts`):

| Type                                | Carries                                                |
| ----------------------------------- | ------------------------------------------------------ |
| `PackFiles`                         | A set of packs to read from                            |
| `TableSelection`                    | DB/LOC tables with their rows                          |
| `ColumnSelection`                   | Selected columns of tables                             |
| `ChangedColumnSelection`            | Edited column values, ready to save                    |
| `IndexedTable`                      | A table indexed by key columns, for lookups            |
| `NestedTableSelection`              | Rows with nested child rows, e.g. from a nested lookup |
| `DBData`                            | Raw DB data                                            |
| `Text`, `Text Lines`, `GroupedText` | Text output for the text nodes                         |

`connectionRules.ts` decides which handle may connect to which, and updates schema-dependent node data when a connection is made.

## Node catalogue

There are 47 node types, grouped as they appear in the editor sidebar (`nodeRegistry.ts`). The descriptions are the registry's own fallback strings.

| Section              | Type id                   | Label                       | What it does                                                                         |
| -------------------- | ------------------------- | --------------------------- | ------------------------------------------------------------------------------------ |
| Pack input           | `allenabledmods`          | All Enabled Mods            | Outputs all currently enabled mods as PackFiles                                      |
|                      | `packfilesdropdown`       | Pack Dropdown Input         | Picks a pack from a dropdown                                                         |
|                      | `packedfiles`             | Pack Textbox Input          | Outputs the PackFiles named in a textbox                                             |
|                      | `removepacksource`        | Remove Pack Source          | Removes one pack from incoming pack sources                                          |
| Packed Files         | `edittextfile`            | Edit Text File              | Edits lua and xml files by selector, literal text or regex; can chain earlier edits  |
|                      | `editxmlfile`             | Edit XML File               | Edits one exact XML element chosen by a structural locator                           |
|                      | `packfileoperations`      | Move Or Copy Files          | Copies, moves, renames or deletes files, writing a copy of the pack with the changes |
| Table Selection      | `referencelookup`         | Reference Lookup            | Finds rows in tables the input table references                                      |
|                      | `reversereferencelookup`  | Reverse Reference Lookup    | Finds rows in tables that reference the input table                                  |
|                      | `tableselectiondropdown`  | Table Dropdown Input        | Picks a table from a dropdown                                                        |
|                      | `tableselection`          | Table Textbox Input         | PackFiles → TableSelection                                                           |
| Table Rows Filtering | `deduplicate`             | Deduplicate Rows            | Removes duplicate rows                                                               |
|                      | `filter`                  | Filter                      | Filters rows with AND/OR conditions                                                  |
|                      | `multifilter`             | Multi-Filter                | Splits rows by column values into several outputs                                    |
|                      | `removetables`            | Remove Tables               | Passes its input through with the named tables dropped                               |
| Control Flow         | `conditionalbranch`       | Conditional Branch          | Sends rows down one branch, chosen by a checkbox or radio flow option                |
| Localisation         | `editloctext`             | Edit Loc Text               | Changes the text of loc rows whose key starts with a given prefix                    |
| Column Selection     | `columnselectiondropdown` | Column Dropdown Input       | Picks a column from a dropdown                                                       |
|                      | `columnselection`         | Column Textbox Input        | TableSelection → ColumnSelection                                                     |
| Processing           | `numericadjustment`       | Numeric Adjustment          | ColumnSelection → ChangedColumnSelection                                             |
|                      | `mathceil`                | Math Ceil                   | Rounds changed values up                                                             |
|                      | `mathmax`                 | Math Max                    | `Math.max(value, input)` on changed values                                           |
|                      | `mergechanges`            | Merge Changes               | Merges several ChangedColumnSelection inputs into one                                |
|                      | `onnx`                    | ONNX Prediction             | Runs packed bundle or standalone ONNX inference and writes enabled table outputs     |
|                      | `savechanges`             | Save Changes                | Writes the result to a pack (see Outputs below)                                      |
| Text                 | `appendtext`              | Append Text                 | Adds text before and after                                                           |
|                      | `groupbycolumns`          | Group By Columns (For Text) | TableSelection + two columns → GroupedText                                           |
|                      | `groupedcolumnstotext`    | Grouped Columns to Text     | Formats GroupedText using a pattern and join separator                               |
|                      | `textjoin`                | Text Join                   | Text Lines → Text                                                                    |
|                      | `textsurround`            | Text Surround               | Wraps Text or Text Lines in surrounding text                                         |
| Table Operations     | `addnewcolumn`            | Add Or Transform Columns    | Adds derived columns or transforms existing ones, optionally only on matching rows   |
|                      | `aggregatenested`         | Aggregate Nested            | min/max/sum/avg/count over nested arrays                                             |
|                      | `combinesametables`       | Combine Same Tables         | Merges entries for the same table into one, keeping every row                        |
|                      | `deepclone`               | Deep Clone                  | Clones rows and the tables they reference, optionally into several variants          |
|                      | `dumptotsv`               | Dump to TSV                 | Exports table data to a TSV file for inspection                                      |
|                      | `extracttable`            | Extract Table               | Keeps columns with a prefix and removes the prefix                                   |
|                      | `flattennested`           | Flatten Nested              | Expands nested selections into flat rows                                             |
|                      | `generaterows`            | Generate Rows               | Creates new rows with transformations and several outputs                            |
|                      | `getcountercolumn`        | Get Counter Column          | Collects numeric column values across tables                                         |
|                      | `groupby`                 | Group By                    | SQL-like GROUP BY with aggregations                                                  |
|                      | `indextable`              | Index Table                 | Indexes a table by key columns for fast lookups                                      |
|                      | `lookup`                  | Lookup (Join)               | Joins indexed tables (inner, left, anti, nested, cross)                              |
| Custom schema        | `customrowsinput`         | Custom Rows Input           | Rows typed in by hand against a custom schema                                        |
|                      | `customschema`            | Custom Schema               | Defines a table schema: column names and types                                       |
|                      | `generaterowsschema`      | Generate Rows (Schema)      | Generates rows from a custom schema over a counter range                             |
|                      | `readtsvfrompack`         | Read TSV From Pack          | Reads a TSV file from a pack using a custom schema                                   |
|                      | `nativepatch`             | Native Patch                | Builds a validated native patch contribution from a template and table inputs        |

## Options

An author declares options on the flow (`FlowOptionsModal.tsx`). Players set them per mod and per flow in `UserFlowOptionsModal`. The values are saved in the app config as `userFlowOptions[packName][flowFileName] = { optionValues: { [optionId]: value }, graphEnabled? }`.

| Option type | Value                         | Typical use                                                                                                |
| ----------- | ----------------------------- | ---------------------------------------------------------------------------------------------------------- |
| `textbox`   | string                        | Free text substituted into node fields                                                                     |
| `multiline` | newline-separated list        | The Filter node reads it as "any of these values"; native patch `ascii_key_list` inputs                    |
| `range`     | number (`min`, `max`, `step`) | Numeric parameters                                                                                         |
| `checkbox`  | boolean                       | Drives a Conditional Branch                                                                                |
| `radio`     | id of the chosen choice       | Drives a Conditional Branch. An unknown stored id falls back to the first choice (`resolveRadioChoiceId`). |

Options reach nodes in three ways:

1. **Placeholders.** Each `{{optionId}}` is replaced by the player's value (or the default) in:
   - the text fields listed in `flowOptionTextFields`: `textValue`, `pattern`, `beforeText`, `afterText`, `joinSeparator`, `packName`, `packedFileName`, `filePath`, `replacementXml`
   - each transformation's `transformationOptionFields`
   - nested rule fields of `filter`, `editloctext`, `edittextfile`, `editxmlfile` and `deepclone`
2. **Conditional Branch** binds to one checkbox or radio option with `selectedFlowOptionId`.
3. **Native Patch** binds template scalar inputs to options with `scalarOptionBindings`. A `multiline` value is split into a list.

If `isGraphEnabled` is set, players can switch the whole flow off (`graphEnabled: false`), and a launch then skips it.

## Two ways a flow runs

### Manual run (editor)

1. `NodeEditor.tsx` calls `prepareGraphForExecution` (`graphSerialization.ts`). This applies option values and other runtime fills in the renderer.
2. The editor invokes IPC `executeNodeGraph`.
3. With the addon loaded, `executeManualGraphNatively` (`src/utility/flowsNative.ts`) sends the current game, bundled schema path and cache paths with the graph and `appData`; Rust materializes the schema and reference maps. It computes default table versions only when a Generate Rows schema node is present and Deep Clone references only when a Deep Clone node is present. The WVPI argument carries both the identity captured by TypeScript and the confirmed file path. Rust uses the index only when its embedded identity matches. An absent argument, a null path, an unreadable file or a stale identity makes Rust use the actual vanilla pack names from the request and scan those packs. Launch runs pass the same argument through `flows_run_launch` for each graph. Main sends `game` and `schemaPath`, and Rust materializes the schema-derived inputs. Rust always materializes default versions for launch because they are part of the v17 cache key. The schema object, default-version map, and Deep Clone reference map are no longer request fields. Only with `WHMM_NATIVE=off` does the main process create a TypeScript `FlowExecutionContext` with `isManualRun: true` and call `executeNodeGraph`. A native error (including the refusal of an unknown node type, below) is returned to the editor as the failed result and never retried on TypeScript.
4. The result carries, per node, only `success`, `error` and `warnings`, plus the totals and skipped ids: the editor reads nothing else, so node data is not sent back (there are no data previews). Save Changes uses the manual-run flag to allow Open in Windows/Viewer even though manual runs also have a caching context. Automatic launch contexts leave the flag unset and suppress those actions; a save that asks to open its file comes back as `opens` and main opens it through `openPathNative` (Rust `shell_open`, S19).

The first Save Changes to a destination in a manual graph run regenerates that output pack instead of loading files left by previous runs. Later saves to the same destination within that run merge through the context's output-pack map (`FlowExecutionContext.outputPackByPath` in TypeScript). This prevents repeated runs from accumulating duplicate DB rows under newly randomized output subfile names. Context-free individual node saves (the unused `executeNode` IPC, tests) retain their existing append behavior.

**Where a manual Save Changes writes.** `prepareGraphForExecution` gives every Save Changes node a `flowExecutionId`. With it set (every graph run), a table-selection save, a text save and a changed-column save write to **`<game>/whmm_flows`**, never to `data`. Only a save with no `flowExecutionId` (a context-free node run) writes a table selection to `<game>/data`. A manual run does not clear `whmm_flows`: the outputs of earlier runs stay there, and each run's pack is named `node_graph_output_<UTC timestamp>` (changed-column saves `dbflow_...`, text saves `textflow_...`). The save can open the result in Explorer or the viewer.

When the flow being edited is a `whmmflows\` file of an open pack, that pack is the flow's "source pack", and nodes can leave it out of their inputs (`ignoreFlowSourcePack`).

### Launch run (`startGame`)

When the player starts the game, the `startGame` handler in `ipcMainListeners.ts` does the following:

On the Rust engine steps 1 to 4 below are one command, `flows_run_launch` (`runLaunchFlows` in `flowsNative.ts`): it checks the cache, clears `whmm_flows`, runs the mods' flows in load order, finalizes the outputs, stamps and stores the cache, and returns the created and replaced packs, the notices and the terminal Native Patch contributions. The `startGame` handler keeps everything around it (data overwrites, the toasts, the staging cleanup, the mod list lines, Native Patch planning). The TypeScript path below runs only with `WHMM_NATIVE=off`.

Addon-on manual flows and launch preparation capture the WVPI request before awaiting the DB cache reader, then ensure the index through the Rust command. The path is passed only after Rust confirms it; a missing or failed index stays unavailable and the flow uses its normal DB-pack fallback.

0. **Data overwrites** (`prepareLaunchOverwritePacks`). A pack data overwrite rebuilds its whole table from the parsed rows, so a table the app could not read in full would silently lose rows. Before creating `<game>/whmm_overwrites/` or any overwrite pack, every enabled mod with overwrites is read for its targeted tables only (`findUnreadableOverwriteTarget`). A target is refused if it was only partly read (`isPartialFile`) or was left unparsed because it is undecodable (`getUndecodableDBTableReason`, the reason behind `isUndecodableDBTable`): its schema version has an unsupported field type, or no schema version matches the file's version (older or newer than the schema's, or a file with no version marker and no version 0). The launch then stops with an error naming the table, its pack and the reason (`reportGameLaunchError`, then the usual staging cleanup) and writes no overwrite pack. The reason is accurate per kind: "only partly read (parse error)", "could not be read (its schema version N has the unsupported field type T)" or "could not be read (no schema version matches its file version N)". `createOverwritePack` repeats the check on the file it reads and throws `UnreadableOverwriteTargetError` before writing if the file changed since. The rebuilt table keeps its original header bytes (guid and version markers and the flag byte), followed by the new row count and rows, so every other file in the pack keeps its bytes and offsets. A genuinely empty readable table (row count 0) is still rebuilt. A table whose name has no schema at all is skipped and keeps its original bytes in the copy. A `.loc` target (name ends in `.loc`, any case) is skipped too, with the reason "localisation (.loc) tables cannot be overwritten": `createOverwritePack` never decodes a localisation table, so a rebuilt entry would be empty and the write corrupt; the launch warning toast names it like any other skipped table. Unreadable tables that no overwrite targets never block, and are copied byte for byte. A write failure (`writeCopyPack` rejects; the Rust writer publishes atomically so no partial file exists, the Node fallback removes the partial file it created; see `docs/NATIVE.md` "Launch overwrite packs (C6b)") also stops the launch with an error, after the packs already written by that call are removed. **A targeted table that is gone from the mod (an update removed or renamed it), or whose data or version can't be prepared, is skipped, not an error:** no overwrite for it and a warning toast naming the mod, the table and the reason (`prepareLaunchOverwritePacks` returns `{ packs, warnings }`; the handler shows each warning). The other targeted tables still apply. A mod left with none gets no overwrite pack (an old one from an earlier launch is deleted) and is not in `packs`, so the handler loads the original mod in its usual load-order slot.

1. Finds the enabled mods that contain `whmmflows\` files. A pack's index is read just to check this.
2. Checks the launch cache (below). On a hit, it reuses the earlier output and skips the remaining steps.
3. Clears `<game>/whmm_flows/` and resets the numbers already taken by Generate Rows `counter` transformations (`resetCounterTracking`). The reset happens once per launch, so generated numbers stay unique across all flows in all packs. A manual run resets them on every run. On the Rust engine a failure to clear `whmm_flows` stops the launch with a launch error naming the path (D-CLEAR); the TypeScript fallback only logs it and goes on.
4. Runs `executeFlowsForPack` for each mod, in load order:
   - It reads the mod's own packed copy of its flows, then skips flows the player switched off.
   - `prepareFlow` applies the player's option values, sets `useCurrentPack` inputs to the mod's own pack, gives every Save Changes a `flowExecutionId`, and fills in the current game's schema.
   - `executeNodeGraph` then runs the flow. **Each mod gets its own context** (one `FlowExecutionContext` per `executeFlowsForPack` call; the Rust engine builds one read context per mod), which caches pack reads, pack indexes and table rows for that mod's flows. What is shared across the mods of one launch is the counter state and the random stream, not the caches: a later mod that merges into an output an earlier mod wrote re-reads it from disk.
   - If the player gave the mod data overwrites, flows read the rewritten copy in `<game>/whmm_overwrites/` instead (`packPathSubstitutes`).
   - **Flow status.** Every executed flow is recorded with its Save Changes results and a status. `ok`: no failure. `refused`: every failed node is a partial-save refusal (`isPartialSaveRefusal`); nodes that never ran because their input was refused are not failures. `failed`: any other failure, a mix with refusals included (a node error, an unrecognised failed result, a graph-level error, a thrown error). After a graph-level error the node results collected before it are still used (`getRetainedExecutionResults` in `nodeGraphExecutor.ts`, main process only; the returned result, which the manual-run IPC handler sends to the renderer, is unchanged). `hadErrors` stays true for any failure, so the cache is not updated. A `refused` flow's non-replacement saves still load. A `failed` flow's saves never load and never drop an original. A flow with an active Native Patch node that fails for ANY reason aborts the launch with `nativePatchFlowError` and contributes nothing.
   - **Replacements are withheld after a failure** (`src/launchFlowOutputs.ts`, `resolveFlowOutputs`, used by `finalizeFlowLaunchOutputs`). A replacement save (non-empty `replacedPackPaths`) of a `refused` or `failed` flow may hold only part of the original, so it is not loaded and its original stays. Outputs and originals can be shared, so this spreads across ALL flows and mods of the launch until nothing changes: every save writing the same output path (case-insensitive, normalised) is withheld, and every save replacing an original that stays is withheld too, because its output may not load beside that original. Non-replacement saves of the failing flow withhold nothing; a `failed` flow's ordinary output that a successful flow also wrote still loads. A replacement save whose merge or write fails is still recorded (`failedReplacementSave.ts`, keyed by the result object, main process only), because the in-place write may have left a truncated file under the original's name; the flow is `failed`, so the normal rules withhold it and anything sharing its output. A failed ordinary write records nothing. Every withheld output is moved to `<name>.withheld` (never deleted, never over an existing `.withheld` file: the next free `.withheldN`), because a replacement keeps the original's file name and `whmm_flows` is a working directory. `applyFlowReplacements` then drops only the originals of loaded replacements, with their overwrite copies; a withheld replacement's source keeps its overwrite copy. Main process only; the renderer payload is unchanged.
   - **A withheld file that cannot be moved.** Only a missing file counts as nothing to move. If any other error stops a move and at least one flow pack would load, `finalizeFlowLaunchOutputs` returns `error` and the launch stops with `reportGameLaunchError` and the staging cleanup, before the cache update and the mod list. If no flow pack would load, `whmm_flows` is not a working directory and it is only a warning.
   - **Notice.** The launch shows one warning toast listing each refused save (`<mod> :: <flow file>: save refused: <error text>`) and each withheld replacement, worded by reason: a refused save in the flow, the flow failed, or shared with (or replacing the same original as) another withheld replacement ("The original pack is loaded instead."). A `failed` flow's ordinary outputs get no notice. It is not a launch error: `lastLaunchErrorMessage` is not set and the launch goes on.
5. (main process) Adds `add_working_directory "<game>/whmm_flows"` plus a `mod "<pack>";` line for each pack the flows created.
   - A **replacement** pack (Move Or Copy Files that copies a whole pack, wired into Save Changes) keeps the original's file name. The original is then dropped from the mod list.
   - Packs named after `node_graph_output_<flowExecutionId>` or the node's `packName` are added alongside the mods.

**Keep `prepareFlow` (main process) and `prepareGraphForExecution` (renderer) in sync.** They apply the same substitutions on the two paths. When they drift, a flow behaves differently at game start than it did in the editor; the code comments call out earlier fixes for exactly that.

## Execution semantics (`execute_graph` / `executeNodeGraph`)

The rules are the executor rules E1 to E17 of the S7 audit; `native/crates/whmm-flows/src/executor.rs` implements them and `executor_tests.rs` pins them. The TypeScript executor (deprecated fallback) follows the same rules except where "Differences between the engines" says otherwise.

- **Start.** The run starts from nodes with no incoming connections; a graph without any fails with "No starting nodes found in the graph".
- **Order.** Nodes run **one at a time**, in the order a FIFO work queue reaches them (a node is queued once per satisfied edge); nothing runs in parallel.
- **When a node runs.** A node is queued once every incoming connection is either from a node that succeeded or pruned by a branch.
- **Inputs.** The outputs of a node's live incoming connections are collected per input type (the last edge wins where one input takes a single value); then the node's body runs with its config serialized as `textValue` (`serializeNodeConfigForExecution`, or the node configs built by `prepareFlow`).
- **Failure.** A failed node records its error. Nodes downstream of it never run, the graph result is `success: false`, and other branches carry on.
- **Disabled nodes** (`isDisabled`) are skipped without producing a result. The edges leaving a disabled node count as pruned, so a node downstream of one runs when another live path feeds it (a join). The TypeScript fallback never runs such a join (accepted difference D-B3).
- **Control flow.** A node can return `activeOutputHandles`, as Conditional Branch does. Connections from its other handles are pruned, and a node whose every input was pruned is skipped, together with its whole branch. A node fed by both branches still runs; it is a join.
- **Native patch schema connections** (the purple Schema output into Custom Rows Input) are declarations, not dependencies. They are read ahead and do not count toward ordering, so rows can feed back into the same Native Patch node without a cycle.
- **Unknown node types.** See the next section.

A node result is `{ success, data?, error?, warnings?, activeOutputHandles? }` in the engine. The manual-run IPC result keeps only `success`, `error`, `warnings` per node (accepted difference D-SLIM). A Save Changes result has `data.type === "SaveResult"` with `savedTo` and `replacedPackPaths`; the launch collects these to build the mod list.

## Differences between the engines

Both engines are checked against each other by the parity harness (`test/helpers/flowParity/`, `test/flowParity.node.test.ts`, fixtures in `test/fixtures/flowParity/`); the accepted differences are registered in `test/helpers/flowParity/acceptedDifferences.ts` and listed in [`NATIVE.md`](NATIVE.md) (S7-7). The user-visible ones:

- **Unknown node types (D-UNKNOWN-NODE).** A flow file can hold a node type this app version does not know (it was saved by a newer version). A **manual** run on Rust refuses the whole graph before anything runs: the editor gets `success: false`, no node results and the error `The Rust flow engine does not run these node types: <t1>, <t2>` (sorted, de-duplicated; command error code `UNSUPPORTED_NODE_TYPES`). The TypeScript fallback fails only that node (`Unsupported node type: <t>`) and runs the rest. At **launch** both engines fail only that node (Rust: `Node type '<t>' is not implemented by the Rust flow engine`; TypeScript: `Unsupported node type: <t>`), the mod's flow is marked failed (`hadErrors`, the cache is not updated) and the launch continues. There is no routing to the other engine: with the addon on a graph always goes to Rust.
- **Clearing `whmm_flows` (D-CLEAR).** A failure to clear it stops the launch (Rust); TypeScript only logs it.
- **Disabled-node joins (D-B3)**, **non-required warnings in manual runs (D-B2)**, **Dump to TSV paths (D-B12)**, **Edit Text File and Edit XML File edge cases (D-B21)**, **`**`/`Math.pow` last-bit differences (D-POW-ULP)**, **JS-engine error wording (D-ENGINE-TEXT)**. Rust fixes the bugs the audit listed (B2, B3, B12, B21); TypeScript keeps them.
- **Where files are written.** Output packs and the cache file are written atomically (temp file and rename) on Rust (D-ATOMIC).

## Launch cache

`<userData>/flow-execution-cache.bin` is zstd-compressed JSON `{ version, byGame }`, one entry per game (see also [`CACHES.md`](CACHES.md)). The Rust engine reads and writes **version 17**, written atomically (`fs_safe`); the TypeScript fallback uses **version 16** (`FLOW_EXECUTION_CACHE_VERSION`). Each reads the other's file as a version mismatch, which is an empty cache: switching engines costs one miss, and the next write replaces the file with the writer's version. A corrupt or unreadable file also reads as empty. An entry is `{ signatureHash, createdAt, modsWithFlows: [{path, name}], createdFlowPackFiles: [{fileName, size, mtimeMs}], replacedPackPaths?, hasRuntimeNativePatchContributions? }`.

**v17 key** (`launch_cache.rs` `key`): the SHA-256 of canonical JSON (object keys sorted by code point, so it does not depend on ICU or insertion order) over:

- the cache version, the game, the game path and data folder;
- the launch list (`sortedMods`): every mod's path, name, load order, size and mtime (sorted by path), and its order; the UI's enabled-mods list and the load order the flows use (they can differ from the launch list when main substitutes a generated modding pack);
- **K1** the app version;
- **K2** the DB schema file (path, size, mtime) and a hash of the default table versions;
- **K3** every mod the flows can reach through `appData.allMods` or the Native Patch packs that is not in the launch list: path, name, size, mtime; plus which pack a source node's name resolves to;
- **K4** the vanilla packs: every pack name the app knows plus those in the data folder's `manifest.txt`, each with size and mtime, their order and a hash of the `manifest.txt` content;
- **K5** the launch list as passed in (above), and the player's `userFlowOptions`, `packDataOverwrites` and the overwrite pack substitutes;
- **K6** the modder's prefix and the ONNX Runtime library (path, size, mtime).

A failed `stat` of any of these means no key: the flows run without the cache.

A launch **reuses** the previous output when all of these hold:

- the key matches;
- the entry has no runtime native-patch contributions (those live only in memory, so they must be rebuilt every launch);
- every cached output pack is still a regular file in `whmm_flows` with exactly the cached size and mtime (Node's `mtimeMs`, computed the same way on Rust). A failed launch clears and rewrites `whmm_flows` but keeps the older entry, so a name match alone could load another launch's pack. An entry without stamps, a missing or changed file, a stat error, a malformed stamp or an unsafe file name is a miss and the flows run; the miss is logged with the file names (missing wins over changed). The stamps are taken after all flow writes and moves; if one output cannot be stamped, the game's old entry is deleted instead of replaced. An entry with no flow mods checks no files.

A launch where any flow failed does not update the cache. That includes a flow whose only failures were saves refused for partial data, although the launch still loads that flow's other outputs. A launch stopped because a withheld output could not be moved does not reach the cache update (see Launch run, step 4). A pack write or replace through the app deletes the current game's entry (`flows_invalidate_launch_cache`, or the TypeScript cache's own invalidation with the addon off).

**v16 key (TypeScript fallback)**: `object-hash` (SHA-1) over the cache version, the game and game path, every enabled mod (path, name, load order, size, mtime), the vanilla packs of `gameToVanillaPacksData` (for WH3 only `data.pack`, `db.pack` and `data_script.pack`, **not** the other vanilla packs), and `userFlowOptions` and `packDataOverwrites`. The cache version history is in comments next to `FLOW_EXECUTION_CACHE_VERSION` (16: older results may come from overwrite packs whose rebuilt tables lost their original header bytes; 15: from packs rebuilt from partly read tables; version 15 entries without stamps are a miss).

## Native patches from flows

The `nativepatch` node turns a template from `whmm_patch_templates/**/*.wh3patchtemplate.json`, plus option and table inputs, into a validated contribution. There are two ways out:

- **Wired into Save Changes:** the contribution is written as a file under `whmm_patch_contributions/v1/` in the output pack.
- **Output left unconnected ("terminal"):** a successful launch run hands it straight to the launch planner. Rust keeps the bytes in backend memory and gives the main process a one-use handle. The flow runs again on every launch.

If an enabled launch flow that contains a Native Patch node fails anywhere upstream of, at, or downstream of that node, **the launch is aborted** with "Native Patch flow failed: …".

The template format, limits, merge rules and examples are in [`NATIVE_PATCHES.md`](NATIVE_PATCHES.md#flow-driven-native-patches).

## Debugging

- In development, set `WHMM_VERBOSE_FLOW_EXECUTION=1` to log every node, every skipped branch, and per-node memory (`flowExecutionDebugLog`).
- The `startGame` handler logs which flows ran, their timings, created packs, and cache hits and misses to `main.log`.
- To force a rerun, change an option, touch a mod, or delete `flow-execution-cache.bin`.
- `WHMM_NATIVE=off` runs the deprecated TypeScript executor (and `WHMM_VERBOSE_FLOW_EXECUTION` only affects that executor).

## Adding a node type

1. Add the id to `FlowNodeType` in `src/index.d.ts` and a data type in `src/nodeGraph/nodes/types.ts`.
2. Register it in `nodeRegistry.ts`: a `createNodeDefinition` entry with default data, label and description keys, and a sidebar section. Add the strings to `locales/*/translation.json`.
3. Add its React component in `nodes/renderers.tsx` and map it in `nodeTypes.tsx`.
4. Teach `connectionRules.ts` which edge types it accepts and produces.
5. Add any new data fields to `SerializedNode["data"]` **and** to `serializeReactFlowNodes`. Otherwise they are dropped on save.
6. If the node needs more than `textValue` at run time, add a case to `prepareNodeConfig` (`launchFlows.ts`); the default passes only `textValue`. If it has text fields that should take `{{option}}` values, handle them in **both** `prepareFlow` and `prepareGraphForExecution`.
7. Add a `case` in `executeNodeAction` (`nodeExecutor.ts`). If it needs the DB schema, add it to `schemaAwareFlowNodeTypes`.
   Add the node to the Rust engine too, since that is what runs: a function in `native/crates/whmm-flows/src/nodes/`, its arm in `EngineNodes::execute` (`lib.rs`) and its id in `COVERED_NODE_TYPES` (otherwise a manual run refuses the graph, see "Differences between the engines"), the same id in `test/helpers/flowParity/coveredNodeTypes.ts` (a test compares the two lists), and a parity fixture (`test/fixtures/flowParity/`). If the node reads vanilla tables or pack files, add it to `VANILLA_CACHE_NODE_TYPES` in `flowsNative.ts`; if it picks a schema version, to `SCHEMA_VERSION_NODE_TYPES`.
8. Taint: do nothing and the node over-blocks, which is safe. Narrow only with `setNarrowedOutput` (`selectEntries` for per-entry results) when each output entry provably depends only on the input entries it keeps. A node that reads tables itself must go through `getTableFilesForPackAndTables` and `getRowsForPackedFile` so partial files are recorded. A node that writes to disk is a sink: call `clearTableSelectionSink` or `clearWholeSink` first, write only through `flowGuardedWrites.ts`, and add it to `test/nodeGraph/partialFlowTaintSinks.node.test.ts`. If `buildInputDataForTarget` gets a new input shape, mirror it in `buildInputTaintForTarget`.
9. Add targeted tests next to the existing ones in `test/nodeGraph/` (one file per node, e.g. `conditionalBranch.node.test.ts`, `connectionRules.node.test.ts`).

The ONNX node accepts `PackFiles` and emits `TableSelection`. Its root-table dropdown lists the current game's database tables and defaults to `main_units_tables`. It reads that table from the incoming packs using the same effective-row/load-order resolution as Table Dropdown Input, so a separate table-selection node is unnecessary. Older `TableSelection` connections remain supported, preserving upstream row filtering and edits. Changing the root table clears the draft mappings for fresh inference.

It reads a manifest bundle or one packed `.onnx` model from the selected model source pack (an empty selection uses the flow-owning pack). Its controls offer schema column/reference choices, constants, output enablement, destination columns and add/replace/delta modes; advanced JSON mappings remain available for custom paths. Ambiguous paths and unresolved `is_ranged` bindings must be assigned before execution. Shared linked output rows are cloned per root row while existing shared rows remain intact.

**Reuse existing keys for unshared rows** (`reuseExistingKeys`, default `true`) keeps a linked row's original key when only one selected root row reaches it through the enabled output paths. Multiple output columns on one row count as one owner. Shared rows still receive separate keys per root, including intermediate rows when references must be redirected. Roots whose predictions make no changes still count as owners. Disabling the option restores key generation for every changed linked path. When a legacy table input already carries a reused row, its updated output replaces the original rather than emitting duplicate keys. Root unit keys remain unchanged in both modes. Counts cover the selected roots, so filtered table inputs can update a key that other, unselected units also use.

The graph shows a compact ONNX summary. **Configure** opens a modal editor using a local draft; **Apply** commits the configuration, while **Cancel**, close, or Escape discard it. Pack inspection runs only while that configuration panel is open and active.

Input-binding and output-destination menus are searchable, constrained to the control/viewport width, and wrap long reference paths. All matching choices are available in the scrollable menu. Reasons for unresolved inputs are shown in the warning panel rather than repeated beneath the binding dropdown.

Unassigned input bindings and enabled outputs without a destination show warning counts on the compact node and inside the panel. The warning panel lists every unassigned input and output destination by name, with its reason, independently of the mapping-list search filters. Unassigned rows retain amber text, background and borders in the mapping lists, including when selected; a brighter amber ring indicates selection. Deliberately disabled outputs are excluded from these warnings.

Clicking an input name in the warning panel filters the input list to that exact feature row, selects its mapping controls, and scrolls the list into view. Editing or clearing the input search restores normal name filtering.

Opening the ONNX configuration panel inspects its binding choices. Schema searches share a name/reference index and memoized path results within that schema snapshot. Reverse reachability prunes unrelated branches before enumerating forward paths, so listing choices does not repeatedly traverse the whole branching schema in the main process.

Automatic input/output mapping prefers the reference path with the fewest jumps. A unique shortest path is selected even when longer routes exist; equally short alternatives remain ambiguous. Explicit saved mappings are preserved, including longer routes. Re-inspecting the configuration panel fills previously unresolved inputs when a unique shortest route becomes available; Apply saves those inferred bindings.

ONNX bindings can also test whether a column is populated, independently of whether its foreign key resolves. Numeric column bindings can opt into `missingAsNaN` so a packed preprocessor handles imputation; the default remains zero. Output bindings can opt into `roundPrediction` before delta strength and writeback. Model inspection and execution select installed default table versions rather than assuming the largest schema version belongs to the running game. The Radious example in `docs/examples/onnx-radious/` uses these settings to follow its companion predictor.
