import { cp, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import { createFlowExecutionContext } from "../../../src/flowExecutionSupport";
import { prepareFlow } from "../../../src/nodeGraph/flowPreparation";
import { resetCounterTracking } from "../../../src/nodeExecutor";
import { executeNodeGraph } from "../../../src/nodeGraphExecutor";
import { getFailedReplacementSave } from "../../../src/nodeGraph/failedReplacementSave";
import { getResultTaint, isPartialSaveRefusal } from "../../../src/nodeGraph/partialFlowTaint";
import type { SerializedConnection, SerializedNode } from "../../../src/nodeGraph/types";
import { flowsNative, modLoadOrderPaths, nativePatchPacks } from "../../../src/utility/flowsNative";
import { RUST_FLOW_NODE_TYPES } from "./coveredNodeTypes";
import { DEFAULT_DETERMINISM, installDeterminism } from "./determinism";
import { createFlowRoots } from "./env";
import { createPathNormalizer, sha256Hex } from "./normalize";
import { writeRustSchemaFixture } from "./rustSchema";
import type {
  FlowDeterminism,
  FlowParityEnvironment,
  FlowParityFixture,
  FlowPrepareOptions,
  RustExecuteGraphRequest,
} from "./types";

/**
 * Live node-data comparison (S7-1 step 2): the same graph, pruned to the node types Rust covers, runs through today's
 * TS `executeNodeGraph` and through the Rust command (`includeNodeData: true`) in two temp roots, and every node's
 * normalized `data`, `elseData`, `multiOutputs`, `activeOutputHandles`, `success`, `error`, `warnings` and taint are
 * compared. Test only: nothing is stored, TS runs live.
 *
 * Normalization of TS values that do not map 1:1 to JSON (each is a mapping, listed here so a reader knows what the
 * comparison hides): `Map` becomes `{ $map: [[key, value], ...] }` in insertion order; `Set` becomes `{ $set: [...] }`;
 * a `Buffer`/`Uint8Array` becomes `{ $bytes: <length>, $sha256: <digest> }`; a `bigint` becomes `{ $bigint: "<decimal>" }`;
 * `undefined` object members are dropped (JSON drops them); `NaN` and `Infinity` become `null` (JSON.stringify); an
 * empty `warnings` list is dropped (the engines only report a non-empty one). Paths of the two temp roots become
 * `<GAME>` / `<TMP>`.
 */
export interface LiveGraph {
  nodes: SerializedNode[];
  connections: SerializedConnection[];
  nodeConfigs?: Record<string, unknown>;
  prepare?: FlowPrepareOptions;
  flowFileName?: string;
  flowSourcePackName?: string;
}

export interface PrunedGraph extends LiveGraph {
  /** Ids of the nodes dropped: uncovered ones and everything downstream of them. */
  dropped: string[];
}

/** Keeps the nodes Rust covers that no uncovered node feeds (directly or through other nodes). */
export const pruneToCovered = (graph: LiveGraph, covered: ReadonlySet<string> = RUST_FLOW_NODE_TYPES): PrunedGraph => {
  const dropped = new Set(graph.nodes.filter((node) => !covered.has(node.type)).map((node) => node.id));
  let changed = true;
  while (changed) {
    changed = false;
    for (const connection of graph.connections) {
      if (dropped.has(connection.sourceId) && !dropped.has(connection.targetId)) {
        dropped.add(connection.targetId);
        changed = true;
      }
    }
  }
  return {
    ...graph,
    nodes: graph.nodes.filter((node) => !dropped.has(node.id)),
    connections: graph.connections.filter(
      (connection) => !dropped.has(connection.sourceId) && !dropped.has(connection.targetId),
    ),
    dropped: graph.nodes.filter((node) => dropped.has(node.id)).map((node) => node.id),
  };
};

export const normalizeValue = (value: unknown): unknown => {
  if (value === undefined || value === null) return null;
  if (typeof value === "bigint") return { $bigint: value.toString() };
  if (typeof value === "number") return Number.isFinite(value) ? value : null;
  if (value instanceof Map)
    return { $map: [...value.entries()].map(([key, item]) => [normalizeValue(key), normalizeValue(item)]) };
  if (value instanceof Set) return { $set: [...value].map(normalizeValue) };
  if (value instanceof Uint8Array) return { $bytes: value.length, $sha256: sha256Hex(value) };
  if (Array.isArray(value)) return value.map(normalizeValue);
  if (typeof value === "object") {
    const out: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(value as Record<string, unknown>)) {
      if (item !== undefined) out[key] = normalizeValue(item);
    }
    return out;
  }
  return value;
};

export interface LiveNode {
  success: boolean;
  error?: string;
  warnings?: unknown[];
  data?: unknown;
  elseData?: unknown;
  multiOutputs?: unknown;
  activeOutputHandles?: unknown;
  taint: unknown;
  partialSaveRefusal?: boolean;
  failedReplacementSave?: unknown;
}

export interface LiveObservation {
  success: boolean;
  error?: string;
  totalExecuted: number;
  successCount: number;
  failureCount: number;
  skippedNodeIds: string[];
  executionOrder: string[];
  nodes: Record<string, LiveNode>;
}

/** Rust writes bytes as `{ $bytesHex }`; the TS side normalizes a Buffer to `{ $bytes, $sha256 }`: bring Rust to that form. */
const normalizeRustBytes = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(normalizeRustBytes);
  if (value && typeof value === "object") {
    const record = value as Record<string, unknown>;
    if (typeof record.$bytesHex === "string") {
      const bytes = Buffer.from(record.$bytesHex, "hex");
      return { $bytes: bytes.length, $sha256: sha256Hex(bytes) };
    }
    return Object.fromEntries(Object.entries(record).map(([key, item]) => [key, normalizeRustBytes(item)]));
  }
  return value;
};

const optional = (value: unknown) => (value === undefined || value === null ? undefined : normalizeValue(value));

/** The TS engine on the pruned graph, in the environment `createFlowRoots` set up. */
export const runTsLive = async (
  graph: PrunedGraph,
  context: "manual" | "launch",
  normalizeText: (text: string) => string,
  roots: { modPath: (name: string) => string },
): Promise<LiveObservation> => {
  const executionContext = createFlowExecutionContext();
  if (context === "manual") executionContext.isManualRun = true;
  executionContext.flowFileName = graph.flowFileName ?? (context === "manual" ? "manual-flow" : "flow");
  executionContext.flowSourcePackName = graph.flowSourcePackName;
  executionContext.flowSourcePackPath = graph.flowSourcePackName ? roots.modPath(graph.flowSourcePackName) : undefined;
  let nodes = structuredClone(graph.nodes);
  let connections = structuredClone(graph.connections);
  let nodeConfigs = graph.nodeConfigs ? structuredClone(graph.nodeConfigs) : undefined;
  if (graph.prepare) {
    const prepared = prepareFlow(
      executionContext.flowFileName,
      { nodes, connections, options: graph.prepare.options } as never,
      graph.prepare.packName,
      { optionValues: graph.prepare.optionValues } as never,
      false,
    );
    ({ nodes, connections, nodeConfigs } = prepared as never);
  }
  resetCounterTracking();
  const result = await executeNodeGraph({
    nodes,
    connections,
    nodeConfigs,
    executionContext,
    resetCounters: context === "manual",
  });
  const observed: Record<string, LiveNode> = {};
  for (const [id, node] of result.executionResults) {
    observed[id] = JSON.parse(
      normalizeText(
        JSON.stringify({
          success: node.success === true,
          error: node.error,
          warnings: node.warnings?.length ? node.warnings : undefined,
          data: optional(node.data),
          elseData: optional(node.elseData),
          multiOutputs: optional(node.multiOutputs),
          activeOutputHandles: node.activeOutputHandles,
          taint: normalizeValue(getResultTaint(node)),
          partialSaveRefusal: isPartialSaveRefusal(node) ? true : undefined,
          failedReplacementSave: getFailedReplacementSave(node),
        }),
      ),
    );
  }
  return {
    success: result.success,
    ...(result.error !== undefined ? { error: result.error } : {}),
    totalExecuted: result.totalExecuted,
    successCount: result.successCount,
    failureCount: result.failureCount,
    skippedNodeIds: [...(result.skippedNodeIds ?? [])].sort(),
    executionOrder: [...result.executionResults.keys()],
    nodes: observed,
  };
};

export const runRustLive = async (
  graph: PrunedGraph,
  context: "manual" | "launch",
  environment: FlowParityEnvironment,
  roots: { gamePath: string; dataFolder: string; modsFolder: string; modPath: (name: string) => string },
  determinism: FlowDeterminism,
  normalizeText: (text: string) => string,
  caches: {
    dbCachePath?: string;
    vanillaPackIndex?: import("../../../src/backend/bindings").FlowsExecuteGraphArgs["vanillaPackIndex"];
  } = {},
): Promise<LiveObservation> => {
  const commands = flowsNative.commands();
  if (!commands) throw new Error("The Rust flow engine needs the WHMM native addon");
  const all = [...environment.modPacks, ...(environment.dataModPacks ?? [])];
  const template = await mkdtemp(path.join(tmpdir(), "whmm-flowdata-template-"));
  await cp(roots.gamePath, template, { recursive: true });
  const schemaPath = path.join(template, "schema.json.zst");
  await writeRustSchemaFixture(schemaPath, environment.schemas);
  const buildRequest = (gamePath: string, nodeDataIds: string[]): RustExecuteGraphRequest => {
    // A scratch copy of the game folder takes its data folder and the packs inside it with it, so a save that would
    // overwrite a pack in `data` still meets that pack (the copy is what the engine reads and writes).
    const rebase = (location: string) =>
      gamePath !== roots.gamePath && location.startsWith(roots.gamePath)
        ? gamePath + location.slice(roots.gamePath.length)
        : location;
    const modsOf = (names: string[]) => names.map((name) => ({ name, path: rebase(roots.modPath(name)) }));
    return {
      context,
      gamePath,
      dataFolder: rebase(roots.dataFolder),
      modsFolder: rebase(roots.modsFolder),
      appData: {
        currentGame: "wh3",
        enabledMods: modsOf(environment.enabledMods ?? all),
        allMods: modsOf(environment.allMods ?? all),
        allVanillaPackNames: environment.vanillaPackNames ?? [],
        moddersPrefix: environment.moddersPrefix ?? "",
      },
      schemaPath,
      userDataPath: template,
      includeDefaultTableVersions: graph.nodes.some((graphNode) =>
        ["generaterows", "generaterowsschema", "onnx"].includes(graphNode.type),
      ),
      includeDeepCloneReferences: graph.nodes.some((graphNode) => graphNode.type === "deepclone"),
      modLoadOrder: modLoadOrderPaths(modsOf(environment.enabledMods ?? all)),
      deterministic: determinism,
      utcOffsetMinutes: -new Date(determinism.nowIso).getTimezoneOffset(),
      includeNodeData: true,
      nodeDataIds,
      ...(graph.nodes.some((graphNode) => graphNode.type === "onnx")
        ? { onnxRuntimePath: flowsNative.onnxRuntimePath() }
        : {}),
      ...(graph.nodes.some((graphNode) => graphNode.type === "nativepatch" || graphNode.type === "onnx")
        ? { nativePatchPacks: nativePatchPacks() }
        : {}),
      ...(caches.dbCachePath ? { vanillaDbCachePath: caches.dbCachePath } : {}),
      ...(caches.vanillaPackIndex !== undefined ? { vanillaPackIndex: caches.vanillaPackIndex } : {}),
      runs: [
        {
          nodes: structuredClone(graph.nodes),
          connections: structuredClone(graph.connections),
          nodeConfigs: graph.nodeConfigs ? structuredClone(graph.nodeConfigs) : undefined,
          resetCounters: context === "manual",
          freshContext: true,
          ...(graph.prepare ? { prepare: structuredClone(graph.prepare) } : {}),
          flowFileName: graph.flowFileName ?? (context === "manual" ? "manual-flow" : "flow"),
          flowSourcePackPath: graph.flowSourcePackName ? rebase(roots.modPath(graph.flowSourcePackName)) : undefined,
          flowSourcePackName: graph.flowSourcePackName,
        },
      ],
    };
  };
  // The run that does the work (and writes its files into the real temp folder) returns no node data: a real corpus flow
  // holds more table data than one response string can carry. The data is then collected by running the same graph again
  // in throwaway game folders, for as many nodes at a time as one response holds.
  const response = await commands.flowsExecuteGraph(buildRequest(roots.gamePath, []));
  const run = JSON.parse(normalizeText(JSON.stringify(response.runs[0]))) as LiveObservation & {
    nodes: Record<string, LiveNode>;
  };
  const collect = async (ids: string[]): Promise<Record<string, LiveNode>> => {
    const scratch = await mkdtemp(path.join(tmpdir(), "whmm-flowdata-"));
    await cp(template, scratch, { recursive: true });
    try {
      const retarget = (text: string) =>
        [scratch, scratch.replace(/\\/g, "/"), scratch.replace(/\\/g, "\\\\")].reduce(
          (current, variant, index) =>
            current
              .split(variant)
              .join([roots.gamePath, roots.gamePath.replace(/\\/g, "/"), roots.gamePath.replace(/\\/g, "\\\\")][index]),
          text,
        );
      const part = await commands.flowsExecuteGraph(buildRequest(scratch, ids));
      const nodes = (
        JSON.parse(normalizeText(retarget(JSON.stringify(part.runs[0])))) as { nodes: Record<string, LiveNode> }
      ).nodes;
      // Only the nodes asked for carry data: the others must not overwrite them when the chunks are put together.
      return Object.fromEntries(ids.filter((id) => nodes[id]).map((id) => [id, nodes[id]]));
    } catch (error) {
      if (ids.length > 1 && /Failed to convert rust/.test(String((error as Error).message))) {
        const half = Math.ceil(ids.length / 2);
        return { ...(await collect(ids.slice(0, half))), ...(await collect(ids.slice(half))) };
      }
      throw error;
    } finally {
      await rm(scratch, { recursive: true, force: true });
    }
  };
  let withData: Record<string, LiveNode>;
  try {
    withData = await collect(Object.keys(run.nodes));
  } finally {
    await rm(template, { recursive: true, force: true });
  }
  for (const [id, node] of Object.entries(run.nodes)) {
    const full = withData[id];
    if (full)
      Object.assign(node, {
        data: full.data,
        elseData: full.elseData,
        multiOutputs: full.multiOutputs,
        activeOutputHandles: full.activeOutputHandles,
      });
  }
  const nodes: Record<string, LiveNode> = {};
  for (const [id, node] of Object.entries(run.nodes)) {
    nodes[id] = JSON.parse(
      JSON.stringify({
        success: node.success,
        error: node.error,
        warnings: node.warnings?.length ? node.warnings : undefined,
        data: normalizeRustBytes(node.data),
        elseData: normalizeRustBytes(node.elseData),
        multiOutputs: normalizeRustBytes(node.multiOutputs),
        activeOutputHandles: node.activeOutputHandles,
        taint: node.taint,
        partialSaveRefusal: node.partialSaveRefusal,
        failedReplacementSave: node.failedReplacementSave,
      }),
    );
  }
  return {
    success: run.success,
    ...(run.error !== undefined ? { error: run.error } : {}),
    totalExecuted: run.totalExecuted,
    successCount: run.successCount,
    failureCount: run.failureCount,
    skippedNodeIds: run.skippedNodeIds,
    executionOrder: run.executionOrder,
    nodes,
  };
};

/**
 * Accepted difference D-ENGINE-TEXT: the wording after the stable prefix of a formula error comes from the JS engine
 * (V8's SyntaxError text), which Rust cannot reproduce. Both engines are compared on the prefix only.
 */
/** The same for the warnings of Edit Text File: V8's regular-expression text and luaparse's `[line:col] message`. */
const ENGINE_TEXT_WARNING_PREFIX =
  /^(.* invalid regular expression '.*?': Invalid regular expression: \/.*?\/g: ).*$|^(\S.* could not be parsed as Lua: ).*$/s;

const ENGINE_TEXT_PREFIX =
  /^((?:Could not edit XML attribute '[^']*': )?(?:Invalid formula: )?Formula evaluation failed: ).*$|^(Invalid XML attribute regular expression '.*?': Invalid regular expression: \/.*?\/g: ).*$/s;

/**
 * Accepted difference D-NODEDATA-ALIAS: Merge Changes pushes the data entries of its inputs into the merged selection by
 * reference and later assigns to the `data` text of entries (`existingData.data = newData.data`, and the last entry of a
 * column), so in TypeScript the `data` entries of a column of an earlier node's recorded result change after that node
 * ran. Nothing reads these entries (saves and dumps read the source table; fixture merge-alias-downstream proves it),
 * Rust results are snapshots, so the text of every `data` entry of a column is left out of the comparison.
 */
const relaxChangedData = (data: unknown): unknown => {
  if (!data || typeof data !== "object" || (data as { type?: unknown }).type !== "ChangedColumnSelection") return data;
  const relaxSelection = (selection: any) =>
    selection && Array.isArray(selection.columns)
      ? {
          ...selection,
          columns: selection.columns.map((column: any) =>
            Array.isArray(column.data) && column.data.length > 0
              ? {
                  ...column,
                  data: column.data.map((entry: any) => ({ ...entry, data: undefined })),
                }
              : column,
          ),
        }
      : selection;
  const changed = data as { adjustedInputData?: unknown; originalData?: unknown };
  return {
    ...changed,
    adjustedInputData: relaxSelection(changed.adjustedInputData),
    originalData: relaxSelection(changed.originalData),
  };
};

export const relaxEngineText = (observation: LiveObservation, relaxAlias = true): LiveObservation => ({
  ...observation,
  nodes: Object.fromEntries(
    Object.entries(observation.nodes).map(([id, node]) => [
      id,
      {
        ...node,
        ...(node.error === undefined ? {} : { error: node.error.replace(ENGINE_TEXT_PREFIX, "$1$2") }),
        ...(node.warnings === undefined
          ? {}
          : { warnings: node.warnings.map((warning) => String(warning).replace(ENGINE_TEXT_WARNING_PREFIX, "$1$2")) }),
        ...(node.data === undefined || !relaxAlias ? {} : { data: relaxChangedData(node.data) }),
      },
    ]),
  ),
});

export interface LiveComparison {
  pruned: PrunedGraph;
  ts: LiveObservation;
  rust: LiveObservation;
  /** The same two observations with only the engine texts relaxed (D-NODEDATA-ALIAS not applied). */
  unrelaxed: { ts: LiveObservation; rust: LiveObservation };
}

/** Runs one pruned graph on both engines, each in its own temp root. */
export const compareGraphLive = async (
  graph: LiveGraph,
  context: "manual" | "launch",
  environment: FlowParityEnvironment,
  files: Record<string, Buffer>,
  determinism: FlowDeterminism = DEFAULT_DETERMINISM,
): Promise<LiveComparison> => {
  const pruned = pruneToCovered(graph);
  const restore = installDeterminism(determinism);
  try {
    const tsRoots = await createFlowRoots(environment, files);
    let ts: LiveObservation;
    try {
      const normalizer = createPathNormalizer(tsRoots);
      ts = await runTsLive(pruned, context, normalizer.normalizeText, tsRoots);
    } finally {
      await tsRoots.dispose();
    }
    const rustRoots = await createFlowRoots(environment, files);
    let rust: LiveObservation;
    try {
      const normalizer = createPathNormalizer(rustRoots);
      rust = await runRustLive(pruned, context, environment, rustRoots, determinism, normalizer.normalizeText);
    } finally {
      await rustRoots.dispose();
    }
    return {
      pruned,
      ts: relaxEngineText(ts),
      rust: relaxEngineText(rust),
      unrelaxed: { ts: relaxEngineText(ts, false), rust: relaxEngineText(rust, false) },
    };
  } finally {
    restore();
  }
};

/** The fixture's first run (the others carry state across runs and are compared by the result goldens). */
export const compareNodeDataLive = async (fixture: FlowParityFixture): Promise<LiveComparison[]> => {
  const comparisons: LiveComparison[] = [];
  for (const run of fixture.input.runs) {
    comparisons.push(
      await compareGraphLive(
        {
          nodes: run.nodes,
          connections: run.connections,
          nodeConfigs: run.nodeConfigs,
          prepare: run.prepare,
          flowFileName: run.flowFileName,
          flowSourcePackName: run.flowSourcePackName,
        },
        fixture.input.context,
        fixture.input.environment,
        fixture.files,
      ),
    );
  }
  return comparisons;
};
