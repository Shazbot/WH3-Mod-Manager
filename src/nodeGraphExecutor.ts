import type { SerializedConnection, SerializedNode } from "./nodeGraph/types";
import { FlowExecutionContext, flowExecutionDebugLog } from "./flowExecutionSupport";
import { executeNodeAction, readNativePatchFlowTableSchema, resetCounterTracking } from "./nodeExecutor";
import { isNativePatchSchemaConnection, NATIVE_PATCH_SCHEMA_HANDLE_PREFIX } from "./nodeGraph/nativePatchSchema";
import {
  CLEAN_DATA,
  concatEntries,
  getResultTaint,
  type DataTaint,
  type InputTaint,
} from "./nodeGraph/partialFlowTaint";

interface NodeGraphExecutionRequest {
  nodes: SerializedNode[];
  connections: SerializedConnection[];
  nodeConfigs?: Record<string, unknown>;
  executionContext?: FlowExecutionContext;
  resetCounters?: boolean;
}
interface NodeGraphExecutionResult {
  success: boolean;
  executionResults: Map<string, NodeExecutionResult>;
  totalExecuted: number;
  successCount: number;
  failureCount: number;
  skippedNodeIds?: string[];
  error?: string;
}
interface NodeExecutionResult {
  success: boolean;
  data?: any;
  elseData?: any;
  multiOutputs?: Record<string, any>;
  activeOutputHandles?: string[];
  error?: string;
  warnings?: string[];
}
/**
 * Node results collected before a graph-level error, keyed by the returned result. Main process only:
 * the returned object stays as it was (empty `executionResults`), because the manual-run IPC handler
 * spreads it to the renderer. A launch reads this to know which saves already happened.
 */
const retainedExecutionResults = new WeakMap<object, Map<string, NodeExecutionResult>>();
export const getRetainedExecutionResults = (result: object): ReadonlyMap<string, NodeExecutionResult> | undefined =>
  retainedExecutionResults.get(result);

/** Connections are not guaranteed to carry an id, so identity falls back to their endpoints. */
const getConnectionKey = (connection: SerializedConnection): string =>
  connection.id ||
  `${connection.sourceId}|${connection.sourceHandle ?? ""}|${connection.targetId}|${connection.targetHandle ?? ""}`;

const isMultiOutputNodeType = (nodeType?: string): boolean =>
  nodeType === "generaterows" || nodeType === "generaterowsschema" || nodeType === "multifilter";

const memorySnapshot = () => {
  const memory = process.memoryUsage();
  return {
    rss: memory.rss,
    heapUsed: memory.heapUsed,
    heapTotal: memory.heapTotal,
    external: memory.external,
    arrayBuffers: memory.arrayBuffers,
  };
};

const formatMemoryMb = (bytes: number): string => `${(bytes / 1048576).toFixed(1)}MB`;
/** Exported for tests: every save-node option has to survive this hop on a manual run. */
export const serializeNodeConfigForExecution = (node: SerializedNode): string => {
  if (node.type === "nativepatch") {
    return JSON.stringify({
      selectedPackName: node.data.selectedPackName || "",
      templatePath: node.data.templatePath || "",
      scalarValues: node.data.scalarValues || {},
      scalarOptionBindings: node.data.scalarOptionBindings || {},
      tableBindings: node.data.tableBindings || [],
    });
  }
  if (node.type === "packfilesdropdown") {
    return JSON.stringify({
      selectedPack: node.data.selectedPack || "",
      includeBaseGame: node.data.includeBaseGame ?? false,
    });
  }
  if (node.type === "removepacksource") {
    return JSON.stringify({ selectedPack: node.data.selectedPack || "" });
  }
  if (node.type === "tableselectiondropdown") {
    return node.data.selectedTable || "";
  }
  if (node.type === "columnselectiondropdown") {
    return node.data.selectedColumn || "";
  }
  if (node.type === "groupbycolumns") {
    return JSON.stringify({
      column1: node.data.selectedColumn1 || "",
      column2: node.data.selectedColumn2 || "",
      onlyForMultiple: node.data.onlyForMultiple || false,
    });
  }
  if (node.type === "filter") {
    return JSON.stringify({
      filters: (node.data as any).filters || [],
    });
  }
  if (node.type === "multifilter") {
    return JSON.stringify({
      selectedColumn: (node.data as any).selectedColumn || "",
      splitValues: (node.data as any).splitValues || [],
    });
  }
  if (node.type === "referencelookup") {
    return JSON.stringify({
      selectedReferenceTable: (node.data as any).selectedReferenceTable || "",
      includeBaseGame: (node.data as any).includeBaseGame !== false,
    });
  }
  if (node.type === "reversereferencelookup") {
    return JSON.stringify({
      selectedReverseTable: (node.data as any).selectedReverseTable || "",
      includeBaseGame: (node.data as any).includeBaseGame !== false,
      connectedTableName: (node.data as any).connectedTableName || "",
    });
  }
  if (node.type === "groupedcolumnstotext") {
    return JSON.stringify({
      pattern: (node.data as any).pattern || "{0}: {1}",
      joinSeparator: (node.data as any).joinSeparator || "\\n",
    });
  }
  if (node.type === "savechanges") {
    return JSON.stringify({
      packName: (node.data as any).packName || "",
      packedFileName: (node.data as any).packedFileName || "",
      additionalConfig: node.data.textValue || "",
      flowExecutionId: (node.data as any).flowExecutionId || "",
      openInWindows: (node.data as any).openInWindows ?? false,
      openInViewer: (node.data as any).openInViewer ?? false,
      saveAsMoviePack: (node.data as any).saveAsMoviePack ?? false,
    });
  }
  if (node.type === "textsurround") {
    return JSON.stringify({
      surroundText: node.data.textValue || "",
      groupedTextSelection: (node.data as any).groupedTextSelection || "Text",
    });
  }
  if (node.type === "appendtext") {
    return JSON.stringify({
      beforeText: (node.data as any).beforeText || "",
      afterText: (node.data as any).afterText || "",
      groupedTextSelection: (node.data as any).groupedTextSelection || "Text",
    });
  }
  if (node.type === "allenabledmods") {
    return JSON.stringify({
      includeBaseGame: (node.data as any).includeBaseGame !== false,
    });
  }
  if (node.type === "indextable") {
    return JSON.stringify({
      indexColumns: (node.data as any).indexColumns || [],
    });
  }
  if (node.type === "lookup") {
    return JSON.stringify({
      lookupColumn: (node.data as any).lookupColumn || "",
      joinType: (node.data as any).joinType || "inner",
      indexColumns: (node.data as any).indexColumns || [],
      indexJoinColumn: (node.data as any).indexJoinColumn || "",
    });
  }
  if (node.type === "extracttable") {
    return JSON.stringify({
      tablePrefix: (node.data as any).tablePrefix || "",
    });
  }
  if (node.type === "aggregatenested") {
    return JSON.stringify({
      aggregateColumn: (node.data as any).aggregateColumn || "",
      aggregateType: (node.data as any).aggregateType || "min",
      filterColumn: (node.data as any).filterColumn || "",
      filterOperator: (node.data as any).filterOperator || "equals",
      filterValue: (node.data as any).filterValue || "",
    });
  }
  if (node.type === "generaterows" || node.type === "generaterowsschema") {
    return JSON.stringify({
      transformations: (node.data as any).transformations || [],
      outputTables: (node.data as any).outputTables || [],
      DBNameToDBVersions: (node.data as any).DBNameToDBVersions || {},
      customSchemaData: (node.data as any).customSchemaData || null,
    });
  }
  if (node.type === "addnewcolumn") {
    return JSON.stringify({
      transformations: (node.data as any).transformations || [],
      DBNameToDBVersions: (node.data as any).DBNameToDBVersions || {},
    });
  }
  if (node.type === "groupby") {
    return JSON.stringify({
      groupByColumns: (node.data as any).groupByColumns || [],
      aggregations: (node.data as any).aggregations || [],
    });
  }
  if (node.type === "deduplicate") {
    return JSON.stringify({
      dedupeByColumns: (node.data as any).dedupeByColumns || [],
      dedupeAgainstVanilla: (node.data as any).dedupeAgainstVanilla || false,
    });
  }
  if (node.type === "dumptotsv") {
    return JSON.stringify({
      filename: (node.data as any).filename || "",
      openInWindows: (node.data as any).openInWindows ?? false,
      openInViewer: (node.data as any).openInViewer ?? false,
    });
  }
  if (node.type === "getcountercolumn") {
    return JSON.stringify({
      selectedTable: (node.data as any).selectedTable || "",
      selectedColumn: (node.data as any).selectedColumn || "",
      newColumnName: (node.data as any).newColumnName || "",
    });
  }
  if (node.type === "customschema") {
    return JSON.stringify({
      schemaColumns: (node.data as any).schemaColumns || [],
    });
  }
  if (node.type === "readtsvfrompack") {
    return JSON.stringify({
      tsvFileName: (node.data as any).tsvFileName || "",
    });
  }
  if (node.type === "customrowsinput") {
    return JSON.stringify({
      customRows: (node.data as any).customRows || [],
      tableName: (node.data as any).tableName || "",
    });
  }
  if (node.type === "packfileoperations") {
    return JSON.stringify({
      fileOperations: (node.data as any).fileOperations || [],
    });
  }
  if (node.type === "edittextfile") {
    return JSON.stringify({
      textFileRules: (node.data as any).textFileRules || [],
      textFileFormatter: (node.data as any).textFileFormatter || "none",
      ignoreFlowSourcePack: (node.data as any).ignoreFlowSourcePack === true,
      flowSourcePack: (node.data as any).flowSourcePack || "",
    });
  }
  if (node.type === "editxmlfile") {
    return JSON.stringify({
      targetMode: (node.data as any).targetMode || "path",
      filePath: (node.data as any).filePath || "",
      ignoreHierarchy: (node.data as any).ignoreHierarchy !== false,
      locatorSteps: (node.data as any).locatorSteps || [],
      action: (node.data as any).action || "setAttributes",
      attributeEdits: (node.data as any).attributeEdits || [],
      replacementXml: (node.data as any).replacementXml || "",
    });
  }
  if (node.type === "editloctext") {
    return JSON.stringify({ locRules: (node.data as any).locRules || [] });
  }
  if (node.type === "removetables") {
    return JSON.stringify({
      tablesToRemove: (node.data as any).tablesToRemove || [],
    });
  }
  if (node.type === "conditionalbranch") {
    return JSON.stringify({
      selectedFlowOptionId: (node.data as any).selectedFlowOptionId || "",
      flowOptionChecked: (node.data as any).flowOptionChecked === true,
      flowOptionKind: (node.data as any).flowOptionKind || "checkbox",
      flowOptionChoiceId: (node.data as any).flowOptionChoiceId || "",
    });
  }
  if (node.type === "deepclone") {
    return JSON.stringify({
      cloneTree: (node.data as any).cloneTree,
      nameTemplate: (node.data as any).nameTemplate || "{original}{variant}",
      useModdersPrefix: (node.data as any).useModdersPrefix !== false,
      moddersPrefix: (node.data as any).moddersPrefix || "",
      variantAxes: (node.data as any).variantAxes || [],
      columnOverrides: (node.data as any).columnOverrides || [],
      generateLoc: (node.data as any).generateLoc !== false,
      autoFollowReferences: (node.data as any).autoFollowReferences !== false,
    });
  }
  if (node.type === "onnx") {
    return JSON.stringify({
      mode: (node.data as any).mode === "standalone" ? "standalone" : "bundle",
      selectedPackName: (node.data as any).selectedPackName || "",
      rootTableName: (node.data as any).rootTableName || "main_units_tables",
      reuseExistingKeys: node.data.reuseExistingKeys !== false,
      modelsDirectory: (node.data as any).modelsDirectory || "onnx_models",
      modelsManifestPath: (node.data as any).modelsManifestPath || "onnx_models/models.json",
      preprocessorManifestPath: (node.data as any).preprocessorManifestPath || "onnx_models/preprocessor.json",
      preprocessorModelPath: (node.data as any).preprocessorModelPath || "onnx_models/preprocessor.onnx",
      standaloneModelPath: (node.data as any).standaloneModelPath || "",
      standaloneInputBindings: (node.data as any).standaloneInputBindings || {},
      standaloneOutputName: (node.data as any).standaloneOutputName || "",
      inputBindings: (node.data as any).inputBindings || {},
      outputBindings: (node.data as any).outputBindings || {},
      strength: (node.data as any).strength ?? 1,
      strengthOptionId: (node.data as any).strengthOptionId || "",
    });
  }
  return node.data.textValue || "";
};
type SchemaOutputs = Map<string, Awaited<ReturnType<typeof readNativePatchFlowTableSchema>>>;
const schemaOutputKey = (connection: SerializedConnection) => `${connection.sourceId}\0${connection.sourceHandle}`;

const extractConnectionData = (
  connection: SerializedConnection,
  executionResults: Map<string, NodeExecutionResult>,
  nodeMap: Map<string, SerializedNode>,
  schemaOutputs: SchemaOutputs,
) => {
  if (isNativePatchSchemaConnection(nodeMap.get(connection.sourceId), connection.sourceHandle)) {
    return schemaOutputs.get(schemaOutputKey(connection)) ?? null;
  }
  const sourceResult = executionResults.get(connection.sourceId);
  if (!sourceResult) return null;
  if (connection.sourceHandle === "else" && sourceResult.elseData) {
    return sourceResult.elseData;
  }
  const sourceNode = nodeMap.get(connection.sourceId);
  if (
    isMultiOutputNodeType(sourceNode?.type) &&
    connection.sourceHandle &&
    sourceResult.data &&
    typeof sourceResult.data === "object" &&
    !Array.isArray(sourceResult.data)
  ) {
    return (sourceResult.data as Record<string, any>)[connection.sourceHandle] ?? null;
  }
  return sourceResult.data ?? null;
};
const mergeTableSelectionInputs = (
  targetIncomingConnections: SerializedConnection[],
  executionResults: Map<string, NodeExecutionResult>,
  nodeMap: Map<string, SerializedNode>,
  schemaOutputs: SchemaOutputs,
) => {
  const mergedSourceFilesByPath = new Map<string, any>();
  const allTables: any[] = [];
  for (const connection of targetIncomingConnections) {
    const sourceData = extractConnectionData(connection, executionResults, nodeMap, schemaOutputs);
    if (sourceData?.type !== "TableSelection") continue;
    if (sourceData.tables) {
      allTables.push(...sourceData.tables);
    }
    if (sourceData.sourceFiles) {
      for (const sourceFile of sourceData.sourceFiles) {
        if (!mergedSourceFilesByPath.has(sourceFile.path)) {
          mergedSourceFilesByPath.set(sourceFile.path, sourceFile);
        }
      }
    }
  }
  if (allTables.length === 0) {
    return null;
  }
  return {
    type: "TableSelection",
    tables: allTables,
    sourceFiles: [...mergedSourceFilesByPath.values()],
    tableCount: allTables.length,
  };
};
const buildInputDataForTarget = (
  targetNode: SerializedNode,
  targetIncomingConnections: SerializedConnection[],
  executionResults: Map<string, NodeExecutionResult>,
  nodeMap: Map<string, SerializedNode>,
  schemaOutputs: SchemaOutputs,
) => {
  if (
    targetNode.type === "mergechanges" ||
    targetNode.type === "numericadjustment" ||
    targetNode.type === "mathmax" ||
    targetNode.type === "mathceil"
  ) {
    const allInputs = targetIncomingConnections
      .map((connection) => extractConnectionData(connection, executionResults, nodeMap, schemaOutputs))
      .filter((data) => data !== null && data !== undefined);
    return allInputs.length > 0 ? allInputs : null;
  }
  if (targetNode.type === "savechanges") {
    const allTables: any[] = [];
    const allSourceFiles: any[] = [];
    const changedColumnSelectionInputs: any[] = [];
    let sawTableSelection = false;
    let textData = null;
    for (const connection of targetIncomingConnections) {
      const inputData = extractConnectionData(connection, executionResults, nodeMap, schemaOutputs);
      if (inputData?.type === "Text" && !textData) {
        textData = inputData;
      } else if (inputData?.type === "TableSelection") {
        sawTableSelection = true;
        if (inputData.tables) {
          allTables.push(...inputData.tables);
        }
        if (inputData.sourceFiles) {
          allSourceFiles.push(...inputData.sourceFiles);
        }
      } else if (inputData?.type === "ChangedColumnSelection") {
        changedColumnSelectionInputs.push(inputData);
      }
    }
    if (textData) return textData;
    if (changedColumnSelectionInputs.length === 1) return changedColumnSelectionInputs[0];
    if (changedColumnSelectionInputs.length > 1) return changedColumnSelectionInputs;
    // An empty selection is meaningful: an upstream edit may have deliberately skipped every file
    // because its guard text was already present. Preserve the selection so Save Changes can treat
    // that outcome as a successful no-op instead of receiving null and reporting invalid input.
    if (sawTableSelection) {
      return {
        type: "TableSelection",
        tables: allTables,
        sourceFiles: allSourceFiles,
        tableCount: allTables.length,
      };
    }
    return null;
  }
  if (targetNode.type === "lookup") {
    const sourceConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-source");
    const indexConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-index");
    if (!sourceConnection || !indexConnection) {
      return null;
    }
    return [
      extractConnectionData(sourceConnection, executionResults, nodeMap, schemaOutputs),
      extractConnectionData(indexConnection, executionResults, nodeMap, schemaOutputs),
    ];
  }
  if (targetNode.type === "readtsvfrompack") {
    const schemaConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-schema");
    const packsConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-packs");
    if (!schemaConnection) {
      return null;
    }
    return [
      extractConnectionData(schemaConnection, executionResults, nodeMap, schemaOutputs),
      packsConnection ? extractConnectionData(packsConnection, executionResults, nodeMap, schemaOutputs) : null,
    ];
  }
  if (targetNode.type === "nativepatch") {
    const tables: Record<string, any> = {};
    const seenHandles = new Set<string>();
    for (const connection of targetIncomingConnections) {
      const handle = connection.targetHandle ?? "";
      if (!handle.startsWith("input-table:")) continue;
      if (seenHandles.has(handle))
        throw new Error(`Native Patch input socket '${handle}' has more than one incoming connection`);
      seenHandles.add(handle);
      tables[handle.slice("input-table:".length)] = extractConnectionData(
        connection,
        executionResults,
        nodeMap,
        schemaOutputs,
      );
    }
    return { type: "NativePatchFlowInputs", tables };
  }
  if (
    (targetNode.type === "generaterows" ||
      targetNode.type === "generaterowsschema" ||
      targetNode.type === "dumptotsv" ||
      targetNode.type === "combinesametables") &&
    targetIncomingConnections.length > 1
  ) {
    return mergeTableSelectionInputs(targetIncomingConnections, executionResults, nodeMap, schemaOutputs);
  }
  if (targetIncomingConnections.length === 0) {
    return null;
  }
  return extractConnectionData(
    targetIncomingConnections[targetIncomingConnections.length - 1],
    executionResults,
    nodeMap,
    schemaOutputs,
  );
};
/**
 * Taint of the payload extractConnectionData would return for this edge. Same selection rules, so the
 * taint always describes the data the target actually receives. A result with no taint record counts
 * as unverified, never as clean.
 */
const extractConnectionTaint = (
  connection: SerializedConnection,
  executionResults: Map<string, NodeExecutionResult>,
  nodeMap: Map<string, SerializedNode>,
): DataTaint => {
  // Template schemas are declarations built from the template alone.
  if (isNativePatchSchemaConnection(nodeMap.get(connection.sourceId), connection.sourceHandle)) return CLEAN_DATA;
  const sourceResult = executionResults.get(connection.sourceId);
  if (!sourceResult) return CLEAN_DATA;
  const resultTaint = getResultTaint(sourceResult);
  if (connection.sourceHandle === "else" && sourceResult.elseData) {
    return resultTaint.else ?? resultTaint.data;
  }
  const sourceNode = nodeMap.get(connection.sourceId);
  if (
    isMultiOutputNodeType(sourceNode?.type) &&
    connection.sourceHandle &&
    sourceResult.data &&
    typeof sourceResult.data === "object" &&
    !Array.isArray(sourceResult.data)
  ) {
    return resultTaint.byHandle?.[connection.sourceHandle] ?? resultTaint.data;
  }
  return resultTaint.data;
};

/**
 * Mirror of buildInputDataForTarget: the same edges, in the same order, with the same filtering, so
 * the taint is aligned with the input the node receives. A node never runs with its input taint
 * omitted.
 */
const buildInputTaintForTarget = (
  targetNode: SerializedNode,
  targetIncomingConnections: SerializedConnection[],
  executionResults: Map<string, NodeExecutionResult>,
  nodeMap: Map<string, SerializedNode>,
  schemaOutputs: SchemaOutputs,
): InputTaint => {
  const dataOf = (connection: SerializedConnection) =>
    extractConnectionData(connection, executionResults, nodeMap, schemaOutputs);
  const taintOf = (connection: SerializedConnection) => extractConnectionTaint(connection, executionResults, nodeMap);
  if (
    targetNode.type === "mergechanges" ||
    targetNode.type === "numericadjustment" ||
    targetNode.type === "mathmax" ||
    targetNode.type === "mathceil"
  ) {
    const present = targetIncomingConnections.filter((connection) => {
      const data = dataOf(connection);
      return data !== null && data !== undefined;
    });
    return { list: present.map(taintOf) };
  }
  if (targetNode.type === "savechanges") {
    const tableParts: Array<{ taint: DataTaint; count: number }> = [];
    const changed: DataTaint[] = [];
    let textTaint: DataTaint | undefined;
    for (const connection of targetIncomingConnections) {
      const data = dataOf(connection);
      if (data?.type === "Text" && !textTaint) {
        textTaint = taintOf(connection);
      } else if (data?.type === "TableSelection") {
        tableParts.push({ taint: taintOf(connection), count: data.tables?.length ?? 0 });
      } else if (data?.type === "ChangedColumnSelection") {
        changed.push(taintOf(connection));
      }
    }
    if (textTaint) return { single: textTaint };
    if (changed.length === 1) return { single: changed[0] };
    if (changed.length > 1) return { list: changed };
    if (tableParts.length > 0) return { single: concatEntries(tableParts) };
    return { single: CLEAN_DATA };
  }
  if (targetNode.type === "lookup") {
    const sourceConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-source");
    const indexConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-index");
    if (!sourceConnection || !indexConnection) return { single: CLEAN_DATA };
    return { list: [taintOf(sourceConnection), taintOf(indexConnection)] };
  }
  if (targetNode.type === "readtsvfrompack") {
    const schemaConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-schema");
    const packsConnection = targetIncomingConnections.find((connection) => connection.targetHandle === "input-packs");
    if (!schemaConnection) return { single: CLEAN_DATA };
    return { list: [taintOf(schemaConnection), ...(packsConnection ? [taintOf(packsConnection)] : [])] };
  }
  if (targetNode.type === "nativepatch") {
    const handles: Record<string, DataTaint> = {};
    for (const connection of targetIncomingConnections) {
      const handle = connection.targetHandle ?? "";
      if (!handle.startsWith("input-table:")) continue;
      handles[handle.slice("input-table:".length)] = taintOf(connection);
    }
    return { handles };
  }
  if (
    (targetNode.type === "generaterows" ||
      targetNode.type === "generaterowsschema" ||
      targetNode.type === "dumptotsv" ||
      targetNode.type === "combinesametables") &&
    targetIncomingConnections.length > 1
  ) {
    const parts: Array<{ taint: DataTaint; count: number }> = [];
    for (const connection of targetIncomingConnections) {
      const data = dataOf(connection);
      if (data?.type !== "TableSelection") continue;
      parts.push({ taint: taintOf(connection), count: data.tables?.length ?? 0 });
    }
    return { single: concatEntries(parts) };
  }
  if (targetIncomingConnections.length === 0) return { single: CLEAN_DATA };
  return { single: taintOf(targetIncomingConnections[targetIncomingConnections.length - 1]) };
};
export const executeNodeGraph = async (request: NodeGraphExecutionRequest): Promise<NodeGraphExecutionResult> => {
  const { nodes, connections, nodeConfigs, executionContext, resetCounters = true } = request;
  const startTime = performance.now();
  let peakMemory = executionContext?.isDebug ? memorySnapshot() : undefined;
  console.log(`Starting node graph execution: ${nodes.length} nodes, ${connections.length} connections`);
  if (resetCounters) {
    resetCounterTracking();
  }
  const executionResults = new Map<string, NodeExecutionResult>();
  try {
    const nodeMap = new Map(nodes.map((node) => [node.id, node]));
    const outgoingConnectionsBySource = new Map<string, SerializedConnection[]>();
    const incomingConnectionsByTarget = new Map<string, SerializedConnection[]>();
    const incomingEdges = new Set<string>();
    const schemaConnections = connections.filter((connection) =>
      isNativePatchSchemaConnection(nodeMap.get(connection.sourceId), connection.sourceHandle),
    );
    const schemaConnectionKeys = new Set(schemaConnections.map(getConnectionKey));
    const schemaOutputs: SchemaOutputs = new Map();
    for (const connection of connections) {
      // Template schemas are declarations, not runtime dependencies: rows can feed the same patch back.
      if (schemaConnectionKeys.has(getConnectionKey(connection))) continue;
      const outgoingConnections = outgoingConnectionsBySource.get(connection.sourceId);
      if (outgoingConnections) {
        outgoingConnections.push(connection);
      } else {
        outgoingConnectionsBySource.set(connection.sourceId, [connection]);
      }
      const incomingConnections = incomingConnectionsByTarget.get(connection.targetId);
      if (incomingConnections) {
        incomingConnections.push(connection);
      } else {
        incomingConnectionsByTarget.set(connection.targetId, [connection]);
      }
      incomingEdges.add(connection.targetId);
    }
    const startingNodes = nodes.filter((node) => !incomingEdges.has(node.id));
    if (startingNodes.length === 0) {
      return {
        success: false,
        executionResults: new Map(),
        totalExecuted: 0,
        successCount: 0,
        failureCount: 0,
        error: "No starting nodes found in the graph",
      };
    }
    flowExecutionDebugLog(
      executionContext,
      `Graph starting nodes: ${startingNodes.map((node) => `${node.id}(${node.type})`).join(", ")}`,
    );
    const executed = new Set<string>();
    /** Edges pruned by a control-flow node, plus every edge leaving a node they made unreachable. */
    const deadConnectionKeys = new Set<string>();
    /** Nodes that can never run because every path into them was pruned. */
    const skippedNodes = new Set<string>();

    /**
     * Marks an edge dead and, when that leaves its target with no live way in, marks the target
     * skipped and kills its own outgoing edges too. That is what prunes a whole branch.
     *
     * A node fed by both branches keeps a live edge, so it still runs once that edge's source
     * completes - a join must not be blocked forever by the branch that was not taken.
     */
    const markConnectionDead = (connection: SerializedConnection) => {
      const connectionKey = getConnectionKey(connection);
      if (deadConnectionKeys.has(connectionKey)) return;
      deadConnectionKeys.add(connectionKey);

      const targetId = connection.targetId;
      if (skippedNodes.has(targetId) || executed.has(targetId)) return;

      const targetIncoming = incomingConnectionsByTarget.get(targetId) || [];
      const hasLiveWayIn = targetIncoming.some(
        (incomingConnection) => !deadConnectionKeys.has(getConnectionKey(incomingConnection)),
      );
      if (hasLiveWayIn) return;

      skippedNodes.add(targetId);
      flowExecutionDebugLog(executionContext, `Skipping unreachable node ${targetId}`);
      for (const outgoing of outgoingConnectionsBySource.get(targetId) || []) {
        markConnectionDead(outgoing);
      }
    };

    /** A dependency is satisfied when it succeeded, or when its edge was pruned and carries nothing. */
    const isDependencySatisfied = (incomingConnection: SerializedConnection) =>
      deadConnectionKeys.has(getConnectionKey(incomingConnection)) ||
      (executed.has(incomingConnection.sourceId) &&
        executionResults.get(incomingConnection.sourceId)?.success === true);
    const executionQueue = startingNodes.map((node) => ({ node }));
    let queueIndex = 0;
    while (queueIndex < executionQueue.length) {
      const { node } = executionQueue[queueIndex++];
      if (executed.has(node.id)) {
        continue;
      }
      if (node.data.isDisabled === true) {
        flowExecutionDebugLog(executionContext, `Skipping disabled node ${node.id} (${node.type})`);
        skippedNodes.add(node.id);
        executed.add(node.id);
        continue;
      }
      try {
        flowExecutionDebugLog(executionContext, `Executing node ${node.id} (${node.type})`);
        const nodeStartedAt = performance.now();
        const config = nodeConfigs?.[node.id];
        const textValue =
          config === undefined ? serializeNodeConfigForExecution(node) : typeof config === "string" ? config : "";
        const schemaIncoming = schemaConnections.filter((connection) => connection.targetId === node.id);
        for (const connection of schemaIncoming) {
          const key = schemaOutputKey(connection);
          if (schemaOutputs.has(key)) continue;
          const source = nodeMap.get(connection.sourceId)!;
          const sourceConfig = nodeConfigs?.[source.id];
          const sourceText =
            sourceConfig === undefined
              ? serializeNodeConfigForExecution(source)
              : typeof sourceConfig === "string"
                ? sourceConfig
                : "";
          schemaOutputs.set(
            key,
            await readNativePatchFlowTableSchema(
              connection.sourceHandle!.slice(NATIVE_PATCH_SCHEMA_HANDLE_PREFIX.length),
              sourceConfig,
              sourceText,
              executionContext,
            ),
          );
        }
        const incoming = (incomingConnectionsByTarget.get(node.id) ?? []).filter(
          (connection) => !deadConnectionKeys.has(getConnectionKey(connection)),
        );
        const inputData = buildInputDataForTarget(
          node,
          [...incoming, ...schemaIncoming],
          executionResults,
          nodeMap,
          schemaOutputs,
        );
        const inputTaint = buildInputTaintForTarget(
          node,
          [...incoming, ...schemaIncoming],
          executionResults,
          nodeMap,
          schemaOutputs,
        );
        const result = await executeNodeAction({
          nodeId: node.id,
          nodeType: node.type,
          textValue,
          inputData,
          config,
          executionContext,
          inputTaint,
        });
        if (executionContext?.isDebug) {
          const memory = memorySnapshot();
          peakMemory = peakMemory
            ? {
                rss: Math.max(peakMemory.rss, memory.rss),
                heapUsed: Math.max(peakMemory.heapUsed, memory.heapUsed),
                heapTotal: Math.max(peakMemory.heapTotal, memory.heapTotal),
                external: Math.max(peakMemory.external, memory.external),
                arrayBuffers: Math.max(peakMemory.arrayBuffers, memory.arrayBuffers),
              }
            : memory;
          flowExecutionDebugLog(
            executionContext,
            `[flow memory] ${node.id}(${node.type}) ${(performance.now() - nodeStartedAt).toFixed(1)}ms` +
              ` rss=${formatMemoryMb(memory.rss)} heap=${formatMemoryMb(memory.heapUsed)}` +
              ` external=${formatMemoryMb(memory.external)} arrayBuffers=${formatMemoryMb(memory.arrayBuffers)}` +
              ` indexes=${executionContext.packIndexCache.size}` +
              ` tables=${executionContext.tableFilesByPackAndTable.size}` +
              ` retainedResults=${executionResults.size + 1}`,
          );
        }
        executionResults.set(node.id, result);
        executed.add(node.id);
        if (!result.success) {
          console.error(`Node ${node.id} (${node.type}) execution failed:`, result.error);
          continue;
        }
        const outgoingConnections = outgoingConnectionsBySource.get(node.id) || [];

        // A control-flow node reports which of its handles the run continues through. Prune the
        // other handles first, so the dependency check below already knows those edges are dead.
        if (result.activeOutputHandles) {
          for (const connection of outgoingConnections) {
            if (result.activeOutputHandles.includes(connection.sourceHandle ?? "")) continue;
            flowExecutionDebugLog(
              executionContext,
              `Skipping branch ${node.id}:${connection.sourceHandle} -> ${connection.targetId}`,
            );
            markConnectionDead(connection);
          }
        }

        for (const connection of outgoingConnections) {
          if (deadConnectionKeys.has(getConnectionKey(connection))) {
            continue;
          }
          const targetNode = nodeMap.get(connection.targetId);
          if (!targetNode || executed.has(targetNode.id) || skippedNodes.has(targetNode.id)) {
            continue;
          }
          const targetIncomingConnections = incomingConnectionsByTarget.get(targetNode.id) || [];
          const allDependenciesCompleted = targetIncomingConnections.every(isDependencySatisfied);
          if (!allDependenciesCompleted) {
            continue;
          }
          executionQueue.push({ node: targetNode });
        }
      } catch (error) {
        console.error(`Error executing node ${node.id}:`, error);
        executionResults.set(node.id, {
          success: false,
          error: error instanceof Error ? error.message : "Unknown error",
        });
        executed.add(node.id);
      }
    }
    const successCount = Array.from(executionResults.values()).filter((result) => result.success).length;
    const failureCount = executionResults.size - successCount;
    const elapsedTime = performance.now() - startTime;
    console.log(
      `Node graph execution finished in ${elapsedTime.toFixed(2)}ms: ${successCount}/${executionResults.size} nodes succeeded`,
    );
    if (executionContext?.isDebug && peakMemory) {
      flowExecutionDebugLog(
        executionContext,
        `[flow memory] peak rss=${formatMemoryMb(peakMemory.rss)}` +
          ` heap=${formatMemoryMb(peakMemory.heapUsed)}` +
          ` heapTotal=${formatMemoryMb(peakMemory.heapTotal)}` +
          ` external=${formatMemoryMb(peakMemory.external)}` +
          ` arrayBuffers=${formatMemoryMb(peakMemory.arrayBuffers)}`,
      );
    }
    return {
      success: failureCount === 0,
      executionResults,
      totalExecuted: executionResults.size,
      successCount,
      failureCount,
      skippedNodeIds: [...skippedNodes],
    };
  } catch (error) {
    const elapsedTime = performance.now() - startTime;
    console.error(`Graph execution failed after ${elapsedTime.toFixed(2)}ms:`, error);
    const failed = {
      success: false,
      executionResults: new Map<string, NodeExecutionResult>(),
      totalExecuted: 0,
      successCount: 0,
      failureCount: 0,
      error: error instanceof Error ? error.message : "Unknown execution error",
    };
    if (executionResults.size > 0) retainedExecutionResults.set(failed, executionResults);
    return failed;
  }
};
