// Where a manual flow run executes: the Rust flow engine (`flows_execute_graph`, S7) when the addon is loaded and every
// node type of the graph is covered, else the TypeScript executor. A native failure is rethrown and never falls back to
// TypeScript. Tests replace `flowsNative.commands`.
import { randomUUID } from "node:crypto";
import appData from "../appData";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import type { FlowsExecuteGraphArgs } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";
import { resolveOnnxRuntimeLibrary } from "./onnxRuntimePath";
import type { SerializedConnection, SerializedNode } from "../nodeGraph/types";
import {
  DBNameToDBVersions,
  gameToTablesWithNumericIds,
  getDBFieldsReferencedByForGame,
  getReferencesForGame,
  getSchemaForGame,
} from "../schema";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";

export type FlowsCommands = Pick<Commands, "flowsExecuteGraph" | "flowsCoveredNodeTypes" | "flowsInspectOnnxPack">;

/** The cache files the Rust engine reads, as TS ensured them (`undefined`: none, Rust reads the packs). */
export interface DeepCloneReferences {
  referencedColumnsByTable: Record<string, string[]>;
  reverseReferencesByTable: Record<string, Record<string, string[][]>>;
  numericIdFieldByTable: Record<string, string>;
}

/** The packs a selected Native Patch template pack is looked up in: `appData.packsData`, then the live `appData.allMods`. */
export const nativePatchPacks = (): Array<{ name: string; path: string }> => [
  ...appData.packsData.map((pack) => ({ name: pack.name, path: pack.path })),
  ...appData.allMods.filter((mod) => !mod.isDeleted && !!mod.path).map((mod) => ({ name: mod.name, path: mod.path })),
];

export interface VanillaCaches {
  dbCachePath?: string;
  packIndexPath?: string;
  /** `getDefaultTableVersions()`, for the nodes that pick a schema version (Generate Rows). */
  defaultTableVersions?: Record<string, number>;
  /** Deep Clone's reference data (`getReferencesForGame` and friends), for a graph with a Deep Clone node. */
  deepCloneReferences?: DeepCloneReferences;
  /** The ONNX Runtime library of `onnxruntime-node`, for a graph with an ONNX node. */
  onnxRuntimePath?: string;
}

/**
 * Tests replace `commands` to inject failures into the native path or to prove it ran. `ensureVanillaCaches` is where TS
 * builds a missing or stale vanilla DB cache and pack index (the build trigger and the rebuild policy stay in TS) and
 * hands Rust their paths; `discardCorruptCache` is TS's own discard (close, delete, count against the rebuild policy).
 */
export const flowsNative: {
  commands: () => FlowsCommands | undefined;
  ensureVanillaCaches: () => Promise<VanillaCaches>;
  defaultTableVersions: () => Promise<Record<string, number> | undefined>;
  deepCloneReferences: () => Promise<DeepCloneReferences>;
  discardCorruptCache: (reason: string) => Promise<void>;
  openSavedFile: (open: SavedFileOpen) => Promise<void>;
  /** The absolute path of the `onnxruntime` library `onnxruntime-node` ships (the Rust ONNX node loads that file), if found. */
  onnxRuntimePath: () => string | undefined;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  onnxRuntimePath: () => resolveOnnxRuntimeLibrary(__dirname),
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
  defaultTableVersions: async () => (await import("../packsDataLoader")).getDefaultTableVersions(),
  // What `executeDeepCloneNode` hands the engine: the reference graph is built lazily and cached per process in schema.ts.
  deepCloneReferences: async () => {
    const game = appData.currentGame;
    return {
      referencedColumnsByTable: await getReferencesForGame(game),
      reverseReferencesByTable: await getDBFieldsReferencedByForGame(game),
      numericIdFieldByTable: gameToTablesWithNumericIds[game] || {},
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
  "dumptotsv",
  "customschema",
  "customrowsinput",
  "readtsvfrompack",
  "editloctext",
  "generaterows",
  "generaterowsschema",
  "addnewcolumn",
  "getcountercolumn",
  "referencelookup",
  "reversereferencelookup",
  "packfileoperations",
  "deepclone",
  "nativepatch",
  "editxmlfile",
  "edittextfile",
  "onnx",
]);

/**
 * The covered node types that need the vanilla caches ensured first (a first build takes seconds, so a graph without one
 * of them never triggers it): the nodes that read vanilla tables (`get_table_files_for_pack_and_tables` in `whmm-flows`)
 * and the ones that look files up in the vanilla pack index (Edit XML File, Edit Text File).
 */
export const VANILLA_CACHE_NODE_TYPES: ReadonlySet<string> = new Set([
  "tableselection",
  "tableselectiondropdown",
  "deduplicate",
  "referencelookup",
  "reversereferencelookup",
  "deepclone",
  "editxmlfile",
  "edittextfile",
  "onnx",
]);

export const graphNeedsVanillaCaches = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => VANILLA_CACHE_NODE_TYPES.has(node.type));

/** The covered node types that choose a table's schema version by the game's default versions. */
export const graphPatches = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => node.type === "nativepatch");

export const graphClones = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => node.type === "deepclone");

export const SCHEMA_VERSION_NODE_TYPES: ReadonlySet<string> = new Set(["generaterows", "generaterowsschema", "onnx"]);

export const graphUsesOnnx = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => node.type === "onnx");

export const graphPicksSchemaVersions = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  graph.nodes.some((node) => SCHEMA_VERSION_NODE_TYPES.has(node.type));

/** The node types of `graph` the Rust engine does not run, de-duplicated and sorted like the engine's own list. */
export const uncoveredNodeTypes = (graph: { nodes: ReadonlyArray<{ type: string }> }): string[] =>
  [...new Set(graph.nodes.map((node) => node.type))].filter((type) => !RUST_FLOW_NODE_TYPES.has(type)).sort();

/** False when any node type is not covered: the caller then runs the graph on the TypeScript engine. */
export const canRunFlowNatively = (graph: { nodes: ReadonlyArray<{ type: string }> }): boolean =>
  uncoveredNodeTypes(graph).length === 0;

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

/** The enabled mods' paths in the order the game loads them, lowest priority first (`buildFlowPackPriority`'s mod half). */
export const modLoadOrderPaths = (mods: ReadonlyArray<{ name: string; path: string; loadOrder?: number }>): string[] =>
  sortByNameAndLoadOrder([...mods]).map((mod) => mod.path);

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
    modLoadOrder: modLoadOrderPaths(appData.enabledMods),
    ...(graphPatches(request) || graphUsesOnnx(request) ? { nativePatchPacks: nativePatchPacks() } : {}),
    utcOffsetMinutes: -new Date().getTimezoneOffset(),
    ...(caches.defaultTableVersions ? { defaultTableVersions: caches.defaultTableVersions } : {}),
    ...(caches.deepCloneReferences ? { deepCloneReferences: caches.deepCloneReferences } : {}),
    ...(caches.dbCachePath ? { vanillaDbCachePath: caches.dbCachePath } : {}),
    ...(caches.packIndexPath ? { vanillaPackIndexPath: caches.packIndexPath } : {}),
    ...(caches.onnxRuntimePath ? { onnxRuntimePath: caches.onnxRuntimePath } : {}),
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
  let onnxRuntimePath: string | undefined;
  if (graphUsesOnnx(request)) {
    onnxRuntimePath = flowsNative.onnxRuntimePath();
    if (!onnxRuntimePath) {
      console.log(
        `Flow ${request.flowExecution?.flowFileName ?? "manual-flow"} runs on the TS engine: no ONNX Runtime library`,
      );
      return undefined;
    }
  }
  const caches: VanillaCaches = graphNeedsVanillaCaches(request) ? await flowsNative.ensureVanillaCaches() : {};
  if (onnxRuntimePath) caches.onnxRuntimePath = onnxRuntimePath;
  if (graphPicksSchemaVersions(request)) caches.defaultTableVersions = await flowsNative.defaultTableVersions();
  if (graphClones(request)) caches.deepCloneReferences = await flowsNative.deepCloneReferences();
  const response = await commands.flowsExecuteGraph(buildManualGraphArgs(request, caches), randomUUID());
  // Rust found a corrupt block: run TS's discard, so the next run behaves as it would have on TS.
  if (response.vanillaDbCacheCorrupt)
    await flowsNative.discardCorruptCache(response.vanillaDbCacheCorruptReason ?? "corrupt");
  const run = response.runs[0] as NativeRunResult;
  for (const open of run.opens ?? []) await flowsNative.openSavedFile(open);
  return toManualGraphResult(run);
};

type OnnxInspector = NonNullable<Window["api"]>["inspectOnnxFlowPack"];

export async function inspectOnnxPackNatively(request: Parameters<OnnxInspector>[0]) {
  const commands = flowsNative.commands();
  if (!commands) return undefined;
  const game = appData.currentGame;
  const schemas = await getSchemaForGame(game);
  const defaultTableVersions = await flowsNative.defaultTableVersions();
  const result = (await commands.flowsInspectOnnxPack({
    ...request,
    game,
    schemas,
    defaultTableVersions,
    runtimePath: request.mode === "standalone" ? flowsNative.onnxRuntimePath() : undefined,
  })) as Awaited<ReturnType<OnnxInspector>>;
  // Use the same Node ICU collation as the TypeScript inspector, including non-ASCII labels.
  const byLabel = (first: { label: string }, second: { label: string }) => first.label.localeCompare(second.label);
  result.bindingCandidates?.columns.sort(byLabel);
  result.bindingCandidates?.references.sort(byLabel);
  for (const input of result.inputs ?? []) {
    if (input.defaultBinding?.reason === "Set this input explicitly") input.options?.sort(byLabel);
  }
  return result;
}
