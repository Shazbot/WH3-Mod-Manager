import { findParentOfNode } from "./components/viewer/viewerHelpers";
import appData from "./appData";
import type { DbCloneExecuteResult, DbCloneForwardRow, DbCloneForwardRows, DbCloneReverseRef } from "./backend/bindings";
import { getVanillaLocCache } from "./packsDataLoader";
import {
  DBNameToDBVersions as gameToDBNameToDBVersions,
  gameToDBFieldsReferencedBy,
  gameToReferences,
  getDBFieldsReferencedByForGame,
  getDBFieldsThatReferenceForGame,
  getSchemaForGame,
  getReferencesForGame,
  tablesToIgnore,
  getSchemaFilePath,
} from "./schema";
import Queue from "./utility/queue";
import { gameToPackWithDBTablesName } from "./supportedGames";
import { format } from "date-fns";
import * as nodePath from "path";
import * as fs from "fs";
import { randomUUID } from "node:crypto";
import { addUniqueDBCloneNode, getDBCloneNodeKey, getUniqueDBCloneNodes } from "./utility/dbCloneTree";
import { getVanillaPackNamesForDBTable, isDBCloneTableIgnored } from "./utility/dbCloneTableRouting";
import { getVanillaPackIndex, getVanillaPackIndexFilePath } from "./vanillaPackIndex/store";
import { describeDBCloneSaveError } from "./utility/dbCloneSave";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import {
  buildDbCloneExecuteArgs,
  createDbCloneProgressListener,
  rebuildGeneratedPackedFiles,
  terminalDbCloneProgress,
} from "./backend/dbClone";
import { createSerializedBuilds } from "./utility/serializedBuilds";

const shouldIgnoreDBCloneTable = (tableName: string) =>
  isDBCloneTableIgnored(tableName) || tablesToIgnore.includes(tableName);

/**
 * DB clone can be launched from the main window, before the viewer's schema-ready handshake has
 * happened. Make every schema-derived map used by the clone path ready before taking references to
 * them; DBNameToDBVersions is replaced during initialization, so capturing it too early leaves a
 * permanently stale empty object.
 */
const ensureDBCloneSchemaReady = async () => {
  const game = appData.currentGame;
  await Promise.all([
    getSchemaForGame(game),
    getReferencesForGame(game),
    getDBFieldsThatReferenceForGame(game),
    getDBFieldsReferencedByForGame(game),
  ]);
};

/**
 * A renderer can ask for the same tree more than once while its modal is mounting (React StrictMode
 * does this in development). Tree construction fills shared pack data across several awaits, so
 * identical requests must share one build and different requests must wait for it to finish.
 */
const dbReferenceTreeBuilds = createSerializedBuilds();

const getDBReferenceTreeBuildKey = (
  packPath: string,
  currentDBTableSelection: DBTableSelection,
  deepCloneTarget: { row: number; col: number },
  existingRefs: DBCell[],
  selectedNodesByName: IViewerTreeNodeWithData[],
  existingTree?: IViewerTreeNodeWithData,
) =>
  JSON.stringify({
    game: appData.currentGame,
    packPath,
    selection: {
      packPath: currentDBTableSelection.packPath,
      dbFolder: currentDBTableSelection.dbFolder ?? "",
      dbName: currentDBTableSelection.dbName,
      dbSubname: currentDBTableSelection.dbSubname,
    },
    target: deepCloneTarget,
    existingRefs,
    selectedNodesByName: selectedNodesByName.map((node) => ({
      name: node.name,
      tableName: node.tableName,
      columnName: node.columnName,
      value: node.value,
      isIndirectRef: node.isIndirectRef,
    })),
    existingTree,
  });

/**
 * Uses the global vanilla file index to find only the pack(s) whose winning files can satisfy a DB
 * table prefix. If the index is unavailable, preserve the old db.pack fallback.
 */
const getVanillaPackPathsForDBTable = async (tableName: string): Promise<string[]> => {
  const dataFolder = appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder;
  if (!dataFolder) return [];

  const fallbackPath = nodePath.join(dataFolder, gameToPackWithDBTablesName[appData.currentGame]);
  const vanillaIndex = await getVanillaPackIndex();
  if (!vanillaIndex) return [fallbackPath];

  return getVanillaPackNamesForDBTable(vanillaIndex, tableName).map((packName) => nodePath.join(dataFolder, packName));
};

type DBCloneReverseReferenceQuery = (
  tableName: string,
  reverseRefColumn: string,
  value: string,
) => Promise<DbCloneReverseRef[]>;

type DBCloneForwardReferenceQuery = (
  tableName: string,
  columnName: string,
  value: string,
  options?: { subname?: string; fileName?: string; packPaths?: string[]; firstRowOnly?: boolean },
) => Promise<DbCloneForwardRows | null>;

const createDBCloneForwardReferenceQuery = (selectedPackPath: string): DBCloneForwardReferenceQuery => {
  const packPathsByTable = new Map<string, Promise<string[]>>();
  const getPackPaths = async (tableName: string) => {
    let packPathsPromise = packPathsByTable.get(tableName);
    if (!packPathsPromise) {
      packPathsPromise = getVanillaPackPathsForDBTable(tableName).then((paths) => [
        selectedPackPath,
        ...paths.filter((path) => nodePath.relative(selectedPackPath, path) != ""),
      ]);
      packPathsByTable.set(tableName, packPathsPromise);
    }
    return packPathsPromise;
  };
  const query: DBCloneForwardReferenceQuery = async (tableName, columnName, value, options = {}) => {
    const packPaths = options.packPaths ?? (await getPackPaths(tableName));
    const game = appData.currentGame;
    return createMainCommands().dbCloneForwardRows({
      packPaths,
      game,
      schemaPath: getSchemaFilePath(game),
      tableName,
      subname: options.subname ?? null,
      fileName: options.fileName ?? null,
      query: { kind: "key", columns: [columnName], value, firstRowOnly: options.firstRowOnly },
    });
  };
  return query;
};

const createDBCloneReverseReferenceQuery = (selectedPackPath: string): DBCloneReverseReferenceQuery => {
  const packPathsByTable = new Map<string, Promise<string[]>>();
  return async (tableName, reverseRefColumn, value) => {
    let packPathsPromise = packPathsByTable.get(tableName);
    if (!packPathsPromise) {
      packPathsPromise = getVanillaPackPathsForDBTable(tableName).then((paths) => [
        ...new Set([selectedPackPath, ...paths]),
      ]);
      packPathsByTable.set(tableName, packPathsPromise);
    }
    const game = appData.currentGame;
    return createMainCommands().dbCloneReverseRefs({
      packPaths: await packPathsPromise,
      game,
      schemaPath: getSchemaFilePath(game),
      tableName,
      reverseRefColumn,
      targetColumns: gameToReferences[game][tableName] || [],
      value,
    });
  };
};

interface DBCloneExecutionContext {
  isCanceled?: () => boolean;
  report?: (progress: DBDuplicationProgress) => void;
}

const buildDBReferenceTreeInternal = async (
  packPath: string,
  currentDBTableSelection: DBTableSelection,
  deepCloneTarget: { row: number; col: number },
  existingRefs: DBCell[],
  selectedNodesByName: IViewerTreeNodeWithData[],
  existingTree?: IViewerTreeNodeWithData,
): Promise<IViewerTreeNodeWithData | undefined> => {
  if (shouldIgnoreDBCloneTable(currentDBTableSelection.dbName)) return;
  await ensureDBCloneSchemaReady();
  const game = appData.currentGame;
  if (!appData.gamesToGameFolderPaths[game]?.dataFolder) return;
  const DBFieldsReferencedBy = gameToDBFieldsReferencedBy[game];
  const tableToReferencedColumns = gameToReferences[game];
  if (!gameToDBNameToDBVersions[game]?.[currentDBTableSelection.dbName]) return;

  const commands = createMainCommands();
  const directRoot = deepCloneTarget.row >= 0 && deepCloneTarget.col >= 0;
  const rootQuery = directRoot
    ? { kind: "row" as const, row: deepCloneTarget.row, column: deepCloneTarget.col }
    : {
        kind: "key" as const,
        columns: tableToReferencedColumns[currentDBTableSelection.dbName] ?? [],
        value: selectedNodesByName[0]?.value ?? "",
        firstRowOnly: true,
      };
  const rootResult = await commands.dbCloneForwardRows({
    packPaths: [packPath],
    game,
    schemaPath: getSchemaFilePath(game),
    tableName: currentDBTableSelection.dbName,
    subname: currentDBTableSelection.dbSubname ?? "",
    fileName: null,
    query: rootQuery,
  });
  const rootRow = rootResult?.rows[0];
  if (!rootResult || !rootRow || rootRow.cells.length === 0) return;
  const rootCell = rootRow.cells[rootRow.matchColumnIndex];
  if (!rootCell) return;
  const rootColumnName = rootCell.columnName;
  const isStartingSearchIndirect = selectedNodesByName.length > 0;

  const rootNode = {
    name: `${currentDBTableSelection.dbName} ${rootColumnName} : ${rootCell.value}`,
    children: [],
    tableName: currentDBTableSelection.dbName,
    columnName: rootColumnName,
    value: rootCell.value,
  } as IViewerTreeNodeWithData;
  const tree: IViewerTreeNodeWithData = {
    name: rootColumnName,
    children: [rootNode],
    tableName: "",
    columnName: "",
    value: "",
  };
  const nodesByKey = new Map<string, IViewerTreeNodeWithData>([[getDBCloneNodeKey(rootNode), rootNode]]);
  const refsToUse: DBCell[] = [];

  type QueuedRow = [
    rows: DbCloneForwardRow[],
    dbCell: DBCell,
    treeParent: IViewerTreeNodeWithData,
    isIndirect: boolean,
  ];
  const refsQueue = new Queue<QueuedRow>();
  const queryForward = createDBCloneForwardReferenceQuery(packPath);

  const addNewChildNode = (
    rows: DbCloneForwardRow[],
    dbCell: DBCell,
    treeParent: IViewerTreeNodeWithData,
    isIndirect: boolean,
  ) => {
    const [tableName, columnName, value] = dbCell;
    const child = {
      name: `${tableName} ${columnName} : ${value}`,
      children: [],
      tableName,
      columnName,
      value,
    } as IViewerTreeNodeWithData;
    const added = addUniqueDBCloneNode(treeParent, child, nodesByKey).added;
    if (!added) return;
    if (!refsToUse.some((ref) => ref[0] == tableName && ref[1] == columnName && ref[2] == value)) {
      refsToUse.push(dbCell);
    }
    if (!isIndirect) refsQueue.enqueue([rows, dbCell, child, false]);
  };

  const addNewCellFromReference = async (
    treeParent: IViewerTreeNodeWithData,
    tableName: string,
    columnName: string,
    value: string,
    isIndirect: boolean,
  ) => {
    if (shouldIgnoreDBCloneTable(tableName)) return;
    const result = await queryForward(tableName, columnName, value);
    if (!result?.rows.length) return;

    if (!isIndirect) {
      addNewChildNode(result.rows, [tableName, columnName, value], treeParent, false);
      return;
    }

    // Indirect expansion starts from the first matching row in the winning file, matching the legacy row.find.
    const row = result.rows[0];
    const referencedColumns = tableToReferencedColumns[tableName] || [];
    if (referencedColumns.length === 0) {
      addNewChildNode([row], [tableName, columnName, value], treeParent, true);
      return;
    }
    for (const referencedColumn of referencedColumns) {
      const keyCell = row.cells.find((cell) => cell.columnName == referencedColumn);
      if (!keyCell?.value) return;
      const remappedValue = keyCell.value;
      if (refsToUse.some((ref) => ref[0] == tableName && ref[1] == referencedColumn && ref[2] == remappedValue))
        continue;
      refsToUse.push([tableName, referencedColumn, remappedValue]);

      // This legacy remap can point at other rows in the same winning physical file, so pin that file explicitly.
      const remappedRows = await queryForward(tableName, referencedColumn, remappedValue, {
        packPaths: [result.packPath],
        fileName: result.fileName,
      });
      if (remappedRows?.rows.length) {
        addNewChildNode(remappedRows.rows, [tableName, referencedColumn, remappedValue], treeParent, false);
      }
    }
  };

  const addRefsRecursively = async (
    rows: DbCloneForwardRow[],
    dbCell: DBCell,
    treeParent: IViewerTreeNodeWithData,
    isIndirect: boolean,
  ) => {
    const [tableName, columnName, value] = dbCell;
    if (shouldIgnoreDBCloneTable(tableName)) return;
    for (const row of rows) {
      if (isIndirect) {
        const references = DBFieldsReferencedBy[tableName]?.[columnName] || [];
        for (const [refTableName, refColumnName] of references) {
          if (shouldIgnoreDBCloneTable(refTableName)) continue;
          if (existingTree) {
            const parentOfParentNode = findParentOfNode(existingTree, treeParent.name) as
              IViewerTreeNodeWithData | undefined;
            if (parentOfParentNode?.tableName == refTableName) continue;
          }
          await addNewCellFromReference(treeParent, refTableName, refColumnName, value, true);
        }
        continue;
      }
      for (const cell of row.cells) {
        if (cell.columnName == columnName || !cell.reference || cell.reference.length < 2) continue;
        const [refTableName, refColumnName] = cell.reference;
        if (shouldIgnoreDBCloneTable(refTableName)) continue;
        await addNewCellFromReference(treeParent, refTableName, refColumnName, cell.value, false);
      }
    }
  };

  if (!isStartingSearchIndirect) {
    for (const cell of rootRow.cells) {
      if (!cell.reference || cell.reference.length < 2) continue;
      const [tableName, columnName] = cell.reference;
      if (shouldIgnoreDBCloneTable(tableName)) continue;
      await addNewCellFromReference(rootNode, tableName, columnName, cell.value, false);
    }
  } else {
    const selectedNode = selectedNodesByName[0];
    const selectedNodeRows = await queryForward(
      currentDBTableSelection.dbName,
      selectedNode.columnName,
      selectedNode.value,
      {
        packPaths: [packPath],
        fileName: rootResult.fileName,
        firstRowOnly: true,
      },
    );
    if (selectedNodeRows?.rows.length) {
      refsQueue.enqueue([
        selectedNodeRows.rows,
        [selectedNode.tableName, selectedNode.columnName, selectedNode.value],
        rootNode,
        true,
      ]);
    }
  }

  const rootRef: DBCell = [currentDBTableSelection.dbName, rootColumnName, rootCell.value];
  if (!refsToUse.some((ref) => ref[0] == rootRef[0] && ref[1] == rootRef[1] && ref[2] == rootRef[2])) {
    refsToUse.push(rootRef);
  }
  for (const existingRef of existingRefs) {
    if (!refsToUse.some((ref) => ref[0] == existingRef[0] && ref[1] == existingRef[1] && ref[2] == existingRef[2])) {
      refsToUse.push(existingRef);
    }
  }

  while (!refsQueue.isEmpty()) {
    await addRefsRecursively(...refsQueue.dequeue()!);
  }

  const queryReverseReferences = createDBCloneReverseReferenceQuery(packPath);
  const directNodes = getUniqueDBCloneNodes(rootNode).filter((node) => !node.isIndirectRef);
  for (const directNode of directNodes) {
    const indirectNodes = await buildDBIndirectReferences(packPath, directNode, refsToUse, queryReverseReferences);
    for (const indirectNode of indirectNodes) {
      const addResult = addUniqueDBCloneNode(directNode, indirectNode, nodesByKey);
      if (addResult.added) refsToUse.push([indirectNode.tableName, indirectNode.columnName, indirectNode.value]);
    }
  }
  return tree;
};

export const buildDBReferenceTree = (
  packPath: string,
  currentDBTableSelection: DBTableSelection,
  deepCloneTarget: { row: number; col: number },
  existingRefs: DBCell[],
  selectedNodesByName: IViewerTreeNodeWithData[],
  existingTree?: IViewerTreeNodeWithData,
): Promise<IViewerTreeNodeWithData | undefined> =>
  dbReferenceTreeBuilds.run(
    getDBReferenceTreeBuildKey(
      packPath,
      currentDBTableSelection,
      deepCloneTarget,
      existingRefs,
      selectedNodesByName,
      existingTree,
    ),
    () =>
      buildDBReferenceTreeInternal(
        packPath,
        currentDBTableSelection,
        deepCloneTarget,
        existingRefs,
        selectedNodesByName,
        existingTree,
      ),
  );

export const buildDBIndirectReferences = async (
  packPath: string,
  selectedNode: IViewerTreeNodeWithData,
  existingRefs: DBCell[],
  queryReverseReferences = createDBCloneReverseReferenceQuery(packPath),
): Promise<IViewerTreeNodeWithData[]> => {
  if (shouldIgnoreDBCloneTable(selectedNode.tableName)) return [];
  await ensureDBCloneSchemaReady();
  const DBFieldsReferencedBy = gameToDBFieldsReferencedBy[appData.currentGame];
  const references = DBFieldsReferencedBy[selectedNode.tableName]?.[selectedNode.columnName];
  if (!references || references.length == 0) return [];

  const gameFolderPaths = appData.gamesToGameFolderPaths[appData.currentGame];
  if (!gameFolderPaths?.dataFolder) return [];

  const getCellLookupKey = (tableName: string, columnName: string, value: string) => {
    return getDBCloneNodeKey({ tableName, columnName, value });
  };

  const seenRefs = new Set(
    existingRefs.map(([tableName, columnName, value]) => getCellLookupKey(tableName, columnName, value)),
  );
  const seenNodeNames = new Set<string>();
  const newNodes = [] as IViewerTreeNodeWithData[];

  const addNewNode = (tableName: string, columnName: string, value: string) => {
    const refKey = getCellLookupKey(tableName, columnName, value);
    if (seenRefs.has(refKey)) return;
    seenRefs.add(refKey);

    const nodeName = `${tableName} ${columnName} : ${value}`;
    if (seenNodeNames.has(nodeName)) return;
    seenNodeNames.add(nodeName);

    newNodes.push({
      name: nodeName,
      children: [],
      tableName,
      columnName,
      value,
      isIndirectRef: true,
    });
  };

  for (const [refTableName, refTableColumnName] of references) {
    if (shouldIgnoreDBCloneTable(refTableName)) continue;
    const targets = await queryReverseReferences(refTableName, refTableColumnName, selectedNode.value);
    for (const target of targets) {
      addNewNode(refTableName, target.targetColumn, target.value);
    }
  }

  return newNodes;
};

/** How often a pending cancel is forwarded; a cancel that lands before the backend registered the id is lost. */
const DB_CLONE_CANCEL_REPEAT_MS = 100;

export async function executeDBDuplication(
  packPath: string,
  nodesNamesToDuplicate: string[],
  nodeNameToRef: Record<string, IViewerTreeNodeWithData>,
  nodeNameToRenameValue: Record<string, string>,
  defaultNodeNameToRenameValue: Record<string, string>,
  treeData: IViewerTreeNodeWithData,
  DBCloneSaveOptions: DBCloneSaveOptions,
  executionContext?: DBCloneExecutionContext,
): Promise<DBCloneExecutionResult> {
  const isCanceled = () => executionContext?.isCanceled?.() ?? false;
  const report = (progress: DBDuplicationProgress) => executionContext?.report?.(progress);
  // The command reports "Preparing clone" itself; a run that is cancelled before it starts reports it here.
  const canceledBeforeStart = (): DBCloneExecutionResult => {
    report({ stage: "validating", message: "Preparing clone" });
    report({ stage: "canceled", message: "Canceled" });
    return { ok: false, error: "Canceled" };
  };

  let unsubscribe: (() => void) | undefined;
  let cancelTimer: ReturnType<typeof setInterval> | undefined;
  try {
    const game = appData.currentGame;
    if (isCanceled()) return canceledBeforeStart();

    const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder || null;
    let vanillaLocCachePath: string | null = null;
    if (dataFolder) {
      const cache = await getVanillaLocCache([nodePath.join(dataFolder, "local_en.pack")]);
      vanillaLocCachePath = cache?.path ?? null;
      if (isCanceled()) return canceledBeforeStart();
    }
    // Rust does not check the index's identity, so it only gets an index that is loaded and on disk.
    let vanillaPackIndexPath: string | null = null;
    if (await getVanillaPackIndex()) {
      const indexPath = getVanillaPackIndexFilePath(game);
      if (fs.existsSync(indexPath)) vanillaPackIndexPath = indexPath;
    }
    if (isCanceled()) return canceledBeforeStart();

    const args = buildDbCloneExecuteArgs({
      packPath,
      game,
      schemaPath: getSchemaFilePath(game),
      dataFolder,
      dbPackName: gameToPackWithDBTablesName[game],
      vanillaPackIndexPath,
      vanillaLocCachePath,
      nodesNamesToDuplicate,
      nodeNameToRef,
      nodeNameToRenameValue,
      defaultNodeNameToRenameValue,
      treeData,
      saveOptions: DBCloneSaveOptions,
      timestamp: format(new Date(), "ddMMyy_HHmmss"),
    });
    const requestId = `db-clone-${randomUUID()}`;
    const commands = createMainCommands();

    unsubscribe = subscribeBackendEvents(createDbCloneProgressListener(requestId, report));
    cancelTimer = setInterval(() => {
      if (isCanceled()) getMainBackend().cancel(requestId);
    }, DB_CLONE_CANCEL_REPEAT_MS);

    let result: DbCloneExecuteResult;
    try {
      const pending = commands.dbCloneExecute(args, requestId);
      if (isCanceled()) getMainBackend().cancel(requestId);
      result = await pending;
      // Native events and the command's promise travel through different queues; let events that were emitted
      // before the command returned arrive while the listener is still subscribed.
      await new Promise<void>((resolve) => setImmediate(resolve));
    } finally {
      clearInterval(cancelTimer);
      cancelTimer = undefined;
      unsubscribe();
      unsubscribe = undefined;
    }

    const terminal = terminalDbCloneProgress(result);
    if (terminal) report(terminal);
    if (result.status !== "done") return { ok: false, error: result.error ?? result.message ?? "Clone failed" };
    if (args.destination === "memory") {
      return { ok: true, generatedPackedFiles: rebuildGeneratedPackedFiles(result.generatedFiles ?? []) };
    }
    return { ok: true, outputPackPath: result.outputPackPath ?? undefined };
  } catch (e) {
    console.log(e);
    if (cancelTimer) clearInterval(cancelTimer);
    unsubscribe?.();
    report({ stage: "error", message: e instanceof Error ? e.message : String(e) });
    return { ok: false, error: describeDBCloneSaveError(e) };
  }
}
