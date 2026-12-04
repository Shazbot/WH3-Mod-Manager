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

/** Tests replace `commands` to inject failures into the native path or to prove it ran. */
export const flowsNative: { commands: () => FlowsCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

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
]);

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

/** The request `flows_execute_graph` takes for one manual run. Exported for tests. */
export const buildManualGraphArgs = (request: ManualGraphRequest): FlowsExecuteGraphArgs => {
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
  const response = await commands.flowsExecuteGraph(buildManualGraphArgs(request), randomUUID());
  return toManualGraphResult(response.runs[0] as NativeRunResult);
};
