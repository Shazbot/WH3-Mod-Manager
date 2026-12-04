// Where a manual flow run executes: the Rust flow engine (`flows_execute_graph`, S7) when the addon is loaded and every
// node type of the graph is covered, else the TypeScript executor. A native failure is rethrown and never falls back to
// TypeScript. Tests replace `flowsNative.commands`.
import { randomUUID } from "node:crypto";
import appData from "../appData";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import type { FlowsExecuteGraphArgs } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";
import type { SerializedConnection, SerializedNode } from "../nodeGraph/types";
import { DBNameToDBVersions } from "../schema";

export type FlowsCommands = Pick<Commands, "flowsExecuteGraph" | "flowsCoveredNodeTypes">;

/** The cache files the Rust engine reads, as TS ensured them (`undefined`: none, Rust reads the packs). */
export interface VanillaCaches {
  dbCachePath?: string;
  packIndexPath?: string;
}

/**
 * Tests replace `commands` to inject failures into the native path or to prove it ran. `ensureVanillaCaches` is where TS
 * builds a missing or stale vanilla DB cache and pack index (the build trigger and the rebuild policy stay in TS) and
 * hands Rust their paths; `discardCorruptCache` is TS's own discard (close, delete, count against the rebuild policy).
 */
export const flowsNative: {
  commands: () => FlowsCommands | undefined;
  ensureVanillaCaches: () => Promise<VanillaCaches>;
  discardCorruptCache: (reason: string) => Promise<void>;
  openSavedFile: (open: SavedFileOpen) => Promise<void>;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  ensureVanillaCaches: async () => {
    const dbCache = await import("../vanillaDbCache/store");
    const packIndex = await import("../vanillaPackIndex/store");
    const game = appData.currentGame;
    const reader = await dbCache.getVanillaDbCacheReader();
    const index = await packIndex.getVanillaPackIndex();
    return {
      dbCachePath: reader ? dbCache.getVanillaDbCacheFilePath(game) : undefined,
      packIndexPath: index ? packIndex.getVanillaPackIndexFilePath(game) : undefined,
    };
  },
  discardCorruptCache: async (reason) => {
    const dbCache = await import("../vanillaDbCache/store");
    await dbCache.discardVanillaDbCacheAfterNativeCorruption(reason);
  },
  // What `openSavedFileForManualRun` does after a manual save: the viewer first, then the shell.
  openSavedFile: async ({ path: filePath, inViewer, inWindows }) => {
    if (inViewer) {
      try {
        const { openModInViewer } = await import("../mainWindows");
        openModInViewer(filePath);
      } catch (error) {
        console.warn(`Failed to open saved file ${filePath} in the viewer:`, error);
      }
    }
    if (!inWindows) return;
    try {
      const { shell } = await import("electron");
      const shellOutput = await shell.openPath(filePath);
      if (shellOutput) {
        console.warn(`Failed to open saved file ${filePath}: ${shellOutput}`);
      }
    } catch (error) {
      console.warn(`Failed to open saved file ${filePath}:`, error);
    }
  },
};

/** A file the Rust engine saved in a manual run that the main process opens (`openSavedFileForManualRun`). */
export interface SavedFileOpen {
  path: string;
  inViewer: boolean;
  inWindows: boolean;
}

/**
 * The node types the Rust engine runs. Keep equal to `COVERED_NODE_TYPES` in `native/crates/whmm-flows/src/lib.rs`
 * (`test/flowsNative.node.test.ts` compares it with `flows_covered_node_types`).
 */
export const RUST_FLOW_NODE_TYPES: ReadonlySet<string> = new Set<string>([
  "packedfiles",
  "packfilesdropdown",
  "removepacksource",
  "allenabledmods",
  "conditionalbranch",
  "tableselection",
  "tableselectiondropdown",
  "columnselection",
  "columnselectiondropdown",
  "groupbycolumns",
  "textsurround",
  "appendtext",
  "textjoin",
  "groupedcolumnstotext",
  "removetables",
  "filter",
  "multifilter",
  "deduplicate",
  "numericadjustment",
  "mathmax",
  "mathceil",
  "mergechanges",
  "indextable",
  "lookup",
  "flattennested",
  "extracttable",
  "aggregatenested",
  "groupby",
  "combinesametables",
  "savechanges",
]);

/**
 * Node types that produce a Text or a ChangedColumnSelection. A Save Changes with one of them upstream is not run by the
 * engine yet (S7-2 step 2). Keep equal to `SAVE_STEP_TWO_UPSTREAM` in `native/crates/whmm-flows/src/request.rs`.
 */
const SAVE_STEP_TWO_UPSTREAM: ReadonlySet<string> = new Set([
  "numericadjustment",
  "mathmax",
  "mathceil",
  "mergechanges",
  "textsurround",
  "appendtext",
  "textjoin",
  "groupedcolumnstotext",
]);

/** The name the engine gives such a Save Changes in its refusal. */
export const SAVE_STEP_TWO_NAME = "savechanges (Text or ChangedColumnSelection input)";

interface GraphLike {
  nodes: ReadonlyArray<{ id?: string; type: string }>;
  connections?: ReadonlyArray<{ sourceId: string; targetId: string }>;
}

/** The Save Changes nodes of the graph that have a Text or ChangedColumnSelection producer anywhere upstream. */
export const saveChangesNeedingStepTwo = (graph: GraphLike): string[] => {
  const typeOf = new Map(graph.nodes.map((node) => [node.id, node.type]));
  const needing: string[] = [];
  for (const save of graph.nodes.filter((node) => node.type === "savechanges")) {
    const seen = new Set<string | undefined>([save.id]);
    const queue = [save.id];
    let found = false;
    while (queue.length > 0 && !found) {
      const current = queue.pop();
      for (const connection of graph.connections ?? []) {
        if (connection.targetId !== current || seen.has(connection.sourceId)) continue;
        seen.add(connection.sourceId);
        if (SAVE_STEP_TWO_UPSTREAM.has(typeOf.get(connection.sourceId) ?? "")) found = true;
        queue.push(connection.sourceId);
      }
    }
    if (found && save.id !== undefined) needing.push(save.id);
  }
  return needing;
};

export const saveChangesNeedsStepTwo = (graph: GraphLike): boolean => saveChangesNeedingStepTwo(graph).length > 0;

/**
 * The covered node types that read tables from packs, and so need the vanilla caches ensured first (a first build takes
 * seconds, so a graph without one of them never triggers it). Keep in step with the nodes that call
 * `get_table_files_for_pack_and_tables` in `whmm-flows`.
 */
export const TABLE_READING_NODE_TYPES: ReadonlySet<string> = new Set([
  "tableselection",
  "tableselectiondropdown",
  "deduplicate",
]);

export const graphReadsTables = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => TABLE_READING_NODE_TYPES.has(node.type));

/** The node types of `graph` the Rust engine does not run, de-duplicated and sorted like the engine's own list. */
export const uncoveredNodeTypes = (graph: GraphLike): string[] => {
  const types = [...new Set(graph.nodes.map((node) => node.type))].filter((type) => !RUST_FLOW_NODE_TYPES.has(type));
  if (saveChangesNeedsStepTwo(graph)) types.push(SAVE_STEP_TWO_NAME);
  return types.sort();
};

/** False when any node type is not covered: the caller then runs the graph on the TypeScript engine. */
export const canRunFlowNatively = (graph: GraphLike): boolean => uncoveredNodeTypes(graph).length === 0;

export interface ManualGraphRequest {
  nodes: SerializedNode[];
  connections: SerializedConnection[];
  flowExecution?: { flowFileName?: string; flowSourcePackPath?: string; flowSourcePackName?: string };
}

/** What the `executeNodeGraph` handler sends the renderer (the manual-run result without node data: accepted difference D-SLIM). */
export interface ManualGraphResult {
  success: boolean;
  executionResults: Array<[string, { success: boolean; error?: string; warnings?: string[] }]>;
  totalExecuted: number;
  successCount: number;
  failureCount: number;
  skippedNodeIds?: string[];
  error?: string;
}

/** The request `flows_execute_graph` takes for one manual run. Exported for tests. */
export const buildManualGraphArgs = (
  request: ManualGraphRequest,
  caches: VanillaCaches = {},
): FlowsExecuteGraphArgs => {
  const game = appData.currentGame;
  const folders = appData.gamesToGameFolderPaths[game];
  const mods = (list: ReadonlyArray<{ name: string; path: string }>) =>
    list.map((mod) => ({ name: mod.name, path: mod.path }));
  return {
    context: "manual",
    gamePath: folders?.gamePath ?? "",
    dataFolder: folders?.dataFolder ?? "",
    modsFolder: folders?.contentFolder ?? "",
    appData: {
      currentGame: game,
      enabledMods: mods(appData.enabledMods),
      allMods: mods(appData.allMods),
      allVanillaPackNames: [...appData.allVanillaPackNames],
      moddersPrefix: appData.moddersPrefix,
    },
    schemas: DBNameToDBVersions[game] ?? {},
    utcOffsetMinutes: -new Date().getTimezoneOffset(),
    ...(caches.dbCachePath ? { vanillaDbCachePath: caches.dbCachePath } : {}),
    ...(caches.packIndexPath ? { vanillaPackIndexPath: caches.packIndexPath } : {}),
    runs: [
      {
        nodes: request.nodes,
        connections: request.connections,
        resetCounters: true,
        freshContext: true,
        flowFileName: request.flowExecution?.flowFileName,
        flowSourcePackPath: request.flowExecution?.flowSourcePackPath,
        flowSourcePackName: request.flowExecution?.flowSourcePackName,
      },
    ],
  };
};

interface NativeRunResult {
  success: boolean;
  error?: string;
  totalExecuted: number;
  successCount: number;
  failureCount: number;
  skippedNodeIds: string[];
  executionOrder: string[];
  nodes: Record<string, { success: boolean; error?: string; warnings?: string[] }>;
  opens?: SavedFileOpen[];
}

/** The Rust run result as the renderer gets it from `executeNodeGraph`: node results in execution order. */
export const toManualGraphResult = (run: NativeRunResult): ManualGraphResult => ({
  success: run.success,
  executionResults: run.executionOrder.map(
    (id): [string, { success: boolean; error?: string; warnings?: string[] }] => {
      const node = run.nodes[id];
      return [id, { success: node.success, error: node.error, warnings: node.warnings }];
    },
  ),
  totalExecuted: run.totalExecuted,
  successCount: run.successCount,
  failureCount: run.failureCount,
  skippedNodeIds: run.skippedNodeIds,
  ...(run.error !== undefined ? { error: run.error } : {}),
});

/**
 * Runs a manual graph on the Rust engine. Returns `undefined` when the TypeScript executor has to run it: the addon is
 * off or unavailable, or a node type is not covered (the main log says which). A native error is thrown.
 */
export const executeManualGraphNatively = async (
  request: ManualGraphRequest,
): Promise<ManualGraphResult | undefined> => {
  const commands = flowsNative.commands();
  if (!commands) return undefined;
  const uncovered = uncoveredNodeTypes(request);
  if (uncovered.length > 0) {
    const flowName = request.flowExecution?.flowFileName ?? "manual-flow";
    console.log(`Flow ${flowName} runs on the TS engine: uncovered node types ${uncovered.join(", ")}`);
    return undefined;
  }
  const caches = graphReadsTables(request) ? await flowsNative.ensureVanillaCaches() : {};
  const response = await commands.flowsExecuteGraph(buildManualGraphArgs(request, caches), randomUUID());
  // Rust found a corrupt block: run TS's discard, so the next run behaves as it would have on TS.
  if (response.vanillaDbCacheCorrupt)
    await flowsNative.discardCorruptCache(response.vanillaDbCacheCorruptReason ?? "corrupt");
  const run = response.runs[0] as NativeRunResult;
  for (const open of run.opens ?? []) await flowsNative.openSavedFile(open);
  return toManualGraphResult(run);
};
