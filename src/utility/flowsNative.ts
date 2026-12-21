// Electron's renderer-independent adapters for the Rust flow engine. There is no TypeScript execution fallback.
import { randomUUID } from "node:crypto";
import { app } from "electron";
import appData from "../appData";
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import type { FlowsExecuteGraphArgs } from "../backend/bindings";
import { getNativeBinding } from "../native/loader";
import { resolveOnnxRuntimeLibrary } from "./onnxRuntimePath";
import type { SerializedConnection, SerializedNode } from "../nodeGraph/types";
import { getSchemaFilePath } from "../schema";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import { captureMainVanillaPackIndexRequest, resolveMainVanillaPackIndex } from "../vanillaPackIndex/main";

export type FlowsCommands = Pick<
  Commands,
  | "flowsExecuteGraph"
  | "flowsCoveredNodeTypes"
  | "flowsInspectOnnxPack"
  | "flowsInvalidateLaunchCache"
>;

/** The packs a selected Native Patch template pack is looked up in: `appData.packsData`, then the live `appData.allMods`. */
export const nativePatchPacks = (): Array<{ name: string; path: string }> => [
  ...appData.packsData.map((pack) => ({ name: pack.name, path: pack.path })),
  ...appData.allMods.filter((mod) => !mod.isDeleted && !!mod.path).map((mod) => ({ name: mod.name, path: mod.path })),
];

export interface VanillaCaches {
  dbCachePath?: string;
  vanillaPackIndex?: FlowsExecuteGraphArgs["vanillaPackIndex"];
  /** The ONNX Runtime library of `onnxruntime-node`, for a graph with an ONNX node. */
  onnxRuntimePath?: string;
}

/** Tests replace `commands` to inject failures into the native path or to prove it ran. */
export const flowsNative: {
  commands: () => FlowsCommands | undefined;
  ensureVanillaCaches: (game?: typeof appData.currentGame) => Promise<VanillaCaches>;
  discardCorruptCache: (reason: string) => Promise<void>;
  openSavedFile: (open: SavedFileOpen) => Promise<void>;
  /** The absolute path of the `onnxruntime` library `onnxruntime-node` ships (the Rust ONNX node loads that file), if found. */
  onnxRuntimePath: () => string | undefined;
} = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
  onnxRuntimePath: () => resolveOnnxRuntimeLibrary(__dirname),
  ensureVanillaCaches: async (requestedGame = appData.currentGame) => {
    if (appData.currentGame !== requestedGame) throw new Error("The game changed before flow caches were prepared.");
    const indexRequest = captureMainVanillaPackIndexRequest();
    const { getMainVanillaDbCachePath } = await import("../vanillaDbCache/main");
    const dbCachePath = await getMainVanillaDbCachePath(requestedGame);
    const index = await resolveMainVanillaPackIndex(indexRequest);
    if (appData.currentGame !== requestedGame) throw new Error("The game changed while preparing vanilla flow caches.");
    return {
      dbCachePath,
      vanillaPackIndex: index.arg,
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
      const { openPathNative } = await import("../backend/shellOpen");
      const shellOutput = await openPathNative(filePath);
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
  game = appData.currentGame,
): FlowsExecuteGraphArgs => {
  const folders = appData.gamesToGameFolderPaths[game];
  const mods = (list: ReadonlyArray<{ name: string; path: string }>) =>
    list.map((mod) => ({ name: mod.name, path: mod.path }));
  return {
    context: "manual",
    schemaPath: getSchemaFilePath(game),
    userDataPath: app.getPath("userData"),
    includeDefaultTableVersions: graphPicksSchemaVersions(request),
    includeDeepCloneReferences: graphClones(request),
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
    modLoadOrder: modLoadOrderPaths(appData.enabledMods),
    ...(graphPatches(request) || graphUsesOnnx(request) ? { nativePatchPacks: nativePatchPacks() } : {}),
    utcOffsetMinutes: -new Date().getTimezoneOffset(),
    ...(caches.dbCachePath ? { vanillaDbCachePath: caches.dbCachePath } : {}),
    ...(caches.vanillaPackIndex !== undefined ? { vanillaPackIndex: caches.vanillaPackIndex } : {}),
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

/** Runs a manual graph on Rust. An unavailable addon is an error; this adapter has no TypeScript fallback. */
export const executeManualGraphNatively = async (
  request: ManualGraphRequest,
): Promise<ManualGraphResult> => {
  const commands = flowsNative.commands();
  if (!commands) throw new Error("The Rust flow engine is unavailable");
  const game = appData.currentGame;
  const caches: VanillaCaches = graphNeedsVanillaCaches(request) ? await flowsNative.ensureVanillaCaches(game) : {};
  if (appData.currentGame !== game) throw new Error("The game changed while preparing the manual flow request.");
  if (graphUsesOnnx(request)) caches.onnxRuntimePath = flowsNative.onnxRuntimePath();
  const response = await commands.flowsExecuteGraph(buildManualGraphArgs(request, caches, game), randomUUID());
  // Rust found a corrupt block: run TS's discard, so the next run behaves as it would have on TS.
  if (response.vanillaDbCacheCorrupt)
    await flowsNative.discardCorruptCache(response.vanillaDbCacheCorruptReason ?? "corrupt");
  const run = response.runs[0] as NativeRunResult;
  for (const open of run.opens ?? []) await flowsNative.openSavedFile(open);
  return toManualGraphResult(run);
};

type OnnxInspector = NonNullable<Window["api"]>["inspectOnnxFlowPack"];

export async function inspectOnnxPackNatively(request: Parameters<OnnxInspector>[0]) {
  if (!getNativeBinding()) return undefined;
  const json = await createMainCommands().appInspectManualFlowOnnx({
    requestJson: JSON.stringify(request),
    onnxRuntimePath: request.mode === "standalone" ? (flowsNative.onnxRuntimePath() ?? null) : null,
  });
  const result = JSON.parse(json) as Awaited<ReturnType<OnnxInspector>>;
  // Use the same Node ICU collation as the TypeScript inspector, including non-ASCII labels.
  const byLabel = (first: { label: string }, second: { label: string }) => first.label.localeCompare(second.label);
  result.bindingCandidates?.columns.sort(byLabel);
  result.bindingCandidates?.references.sort(byLabel);
  for (const input of result.inputs ?? []) {
    if (input.defaultBinding?.reason === "Set this input explicitly") input.options?.sort(byLabel);
  }
  return result;
}

/** Drops one game's launch cache entry through the addon. False when the addon is off: the caller's TypeScript cache handles it. */
export async function invalidateLaunchCache(userDataPath: string, game: string): Promise<boolean> {
  const commands = flowsNative.commands();
  if (!commands) return false;
  await commands.flowsInvalidateLaunchCache({ userDataPath, game });
  return true;
}
