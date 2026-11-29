import { findNodeInTree, findParentOfNode } from "./components/viewer/viewerHelpers";
import appData from "./appData";
import type { DbCloneForwardRow, DbCloneForwardRows, DbCloneReverseRef } from "./backend/bindings";
import { getLocsTrie, getVanillaLocLookup, readModsByPath } from "./packsDataLoader";
import { chunkSchemaIntoRows, getPacksTableData, serializePackFileDataToBuffer } from "./packFileSerializer";
import { AmendedSchemaField, DBVersion, LocVersion, PackedFile, LocFields, FIELD_TYPE, Pack } from "./packFileTypes";
import {
  DBNameToDBVersions as gameToDBNameToDBVersions,
  gameToDBFieldsReferencedBy,
  gameToReferences,
  getDBFieldsReferencedByForGame,
  getDBFieldsThatReferenceForGame,
  getSchemaForGame,
  getReferencesForGame,
  gameToDBFieldsThatReference,
  tablesToIgnore,
  gameToTablesWithNumericIds,
  getSchemaFilePath,
} from "./schema";
import { getDBNameFromString, getDBVersion } from "./utility/packFileHelpers";
import Queue from "./utility/queue";
import { gameToPackWithDBTablesName } from "./supportedGames";
import { format } from "date-fns";
import * as nodePath from "path";
import { createLocLookup } from "./unitViewer/data";
import {
  addUniqueDBCloneNode,
  buildDBCloneDirectRenameMap,
  getDBCloneNodeKey,
  getDBCloneSourceRowKey,
  getUniqueDBCloneNodes,
  isDBCloneSourceRowSelected,
} from "./utility/dbCloneTree";
import { getVanillaPackNamesForDBTable, isDBCloneTableIgnored, toDBTablePrefix } from "./utility/dbCloneTableRouting";
import { canUseVanillaDbCacheForPack, fillVanillaTablesFromCache } from "./vanillaDbCache/store";
import { getVanillaPackIndex } from "./vanillaPackIndex/store";
import { describeDBCloneSaveError } from "./utility/dbCloneSave";
import { createMainCommands } from "./backend/main";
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

/** True when the pack index proves the table absent, or every matching packed file already has rows. */
const isPackTableResolved = (newPackPath: string, tableToRead: string) => {
  const packData = appData.packsData.find((pack) => pack.path == newPackPath);
  if (!packData) return false;

  const tablePrefix = toDBTablePrefix(tableToRead);
  const matchingFiles = packData.packedFiles.filter((packedFile) => packedFile.name.startsWith(tablePrefix));
  return matchingFiles.every(
    (packedFile) => packedFile.schemaFields != undefined && packedFile.tableSchema != undefined,
  );
};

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

/**
 * Makes requested DB tables available in appData. Vanilla db.pack gets its rows from the DB cache;
 * only prefixes the cache cannot serve fall back to parsing the pack itself.
 */
const loadDBTablesForClone = async (packPath: string, tableNamesOrPrefixes: string[]): Promise<Pack | undefined> => {
  const tablePrefixes = [...new Set(tableNamesOrPrefixes.map(toDBTablePrefix))];
  let pack = appData.packsData.find((candidate) => candidate.path == packPath);

  if (!pack) {
    await readModsByPath([packPath], { skipParsingTables: true }, true);
    pack = appData.packsData.find((candidate) => candidate.path == packPath);
    if (!pack) return undefined;
  }

  let prefixesToParse = tablePrefixes.filter((prefix) => !isPackTableResolved(packPath, prefix));
  if (prefixesToParse.length === 0) return pack;

  if (canUseVanillaDbCacheForPack(packPath)) {
    const DBNameToDBVersions = gameToDBNameToDBVersions[appData.currentGame];
    const cacheResult = await fillVanillaTablesFromCache(pack, prefixesToParse, (packedFile) =>
      getDBVersion(packedFile, DBNameToDBVersions),
    );
    const unserved = new Set(cacheResult.unservedPrefixes);
    const servedPrefixes = prefixesToParse.filter((prefix) => !unserved.has(prefix));
    if (servedPrefixes.length > 0) {
      console.log(`DBClone: vanilla DB cache served ${servedPrefixes.length} table prefix(es)`);
      getPacksTableData([pack], servedPrefixes);
    }
    prefixesToParse = cacheResult.unservedPrefixes;
  }

  if (prefixesToParse.length > 0) {
    if (canUseVanillaDbCacheForPack(packPath)) {
      console.log("DBClone: vanilla DB cache missed table prefix(es), reading pack", prefixesToParse);
    }
    await readModsByPath([packPath], { tablesToRead: prefixesToParse, readLocs: false }, true);
    pack = appData.packsData.find((candidate) => candidate.path == packPath);
    if (!pack) return undefined;
    getPacksTableData([pack], prefixesToParse);
  }

  return pack;
};

interface DBCloneExecutionContext {
  isCanceled?: () => boolean;
  report?: (progress: DBDuplicationProgress) => void;
}

const invalidFileNameChars = new Set(["<", ">", ":", '"', "/", "\\", "|", "?", "*"]);

const hasInvalidFileNameChar = (value: string) => {
  for (const char of value) {
    if (invalidFileNameChars.has(char)) return true;
    if (char.charCodeAt(0) <= 31) return true;
  }
  return false;
};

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
  try {
    await ensureDBCloneSchemaReady();
    const isCanceled = () => executionContext?.isCanceled?.() ?? false;
    const report = (stage: DBDuplicationProgress["stage"], message?: string, current?: number, total?: number) => {
      executionContext?.report?.({ stage, message, current, total });
    };

    report("validating", "Preparing clone");
    if (isCanceled()) {
      report("canceled", "Canceled");
      return { ok: false, error: "Canceled" };
    }

    const timestamp = format(new Date(), "ddMMyy_HHmmss");
    const packedFileBaseName =
      DBCloneSaveOptions.savePackedFileName != "" ? DBCloneSaveOptions.savePackedFileName : `dbclone_${timestamp}_`;

    let pack = appData.packsData.find((pack) => pack.path == packPath);
    if (!pack) {
      console.log("executeDBDuplication: pack not found, trying to read it");
      await readModsByPath([packPath], { skipParsingTables: true }, true);
      pack = appData.packsData.find((pack) => pack.path == packPath);
      if (!pack) {
        console.log("executeDBDuplication: pack not found");
        return { ok: false, error: `Could not read selected pack: ${packPath}` };
      }
    }

    const gameFolderPaths = appData.gamesToGameFolderPaths[appData.currentGame];
    if (!gameFolderPaths || !gameFolderPaths.dataFolder) {
      return { ok: false, error: "No data folder configured for current game" };
    }
    const dataPackPath = nodePath.join(gameFolderPaths.dataFolder, gameToPackWithDBTablesName[appData.currentGame]);
    const isCurrentPackDataPack = nodePath.relative(packPath, dataPackPath) == "";

    const validateOptionalFileName = (value: string, label: string) => {
      if (value == "") return undefined;
      if (value.trim() != value) return `${label} cannot start or end with whitespace`;
      if (value.includes("..")) return `${label} cannot include '..'`;
      if (hasInvalidFileNameChar(value)) {
        return `${label} contains invalid characters (< > : " / \\ | ? * or control characters)`;
      }
      return undefined;
    };

    const invalidPackedFileName = validateOptionalFileName(DBCloneSaveOptions.savePackedFileName, "Table base name");
    if (invalidPackedFileName) {
      report("error", invalidPackedFileName);
      return { ok: false, error: invalidPackedFileName };
    }
    const invalidPackFileName = validateOptionalFileName(DBCloneSaveOptions.savePackFileName, "Pack file name");
    if (invalidPackFileName) {
      report("error", invalidPackFileName);
      return { ok: false, error: invalidPackFileName };
    }

    const getOrReadPackByPath = async (targetPackPath: string) => {
      let targetPack = appData.packsData.find((iterPack) => iterPack.path == targetPackPath);
      if (!targetPack) {
        await readModsByPath([targetPackPath], { skipParsingTables: true }, true);
        targetPack = appData.packsData.find((iterPack) => iterPack.path == targetPackPath);
      }
      return targetPack;
    };

    const getCellLookupKey = (tableName: string, columnName: string, value: string) => {
      return getDBCloneNodeKey({ tableName, columnName, value });
    };

    const packByPathCache = new Map<string, Pack>();
    packByPathCache.set(packPath, pack);

    const tableFilesByPackAndTable = new Map<string, PackedFile[]>();
    const rowsByPackedFile = new WeakMap<PackedFile, AmendedSchemaField[][]>();
    const columnIndexesByPackedFile = new WeakMap<PackedFile, Map<string, number>>();

    const getPackFromCacheOrRead = async (targetPackPath: string) => {
      const cachedPack = packByPathCache.get(targetPackPath);
      if (cachedPack) return cachedPack;
      const readPack = await getOrReadPackByPath(targetPackPath);
      if (readPack) {
        packByPathCache.set(targetPackPath, readPack);
      }
      return readPack;
    };

    const getTableFilesForPackAndTable = async (targetPackPath: string, tableName: string) => {
      const cacheKey = `${targetPackPath}|${tableName}`;
      const existingCache = tableFilesByPackAndTable.get(cacheKey);
      if (existingCache) return existingCache;

      const tableToRead = `db\\${tableName}`;
      const targetPack = await getPackFromCacheOrRead(targetPackPath);
      if (!targetPack) {
        tableFilesByPackAndTable.set(cacheKey, []);
        return [];
      }

      const refreshedPack = await loadDBTablesForClone(targetPackPath, [tableToRead]);
      if (!refreshedPack) {
        tableFilesByPackAndTable.set(cacheKey, []);
        return [];
      }

      getPacksTableData([refreshedPack], [tableToRead]);
      packByPathCache.set(targetPackPath, refreshedPack);
      if (targetPackPath == packPath) {
        pack = refreshedPack;
      }

      const tableFiles = refreshedPack.packedFiles.filter(
        (packedFile) =>
          packedFile.name.startsWith(`db\\${tableName}\\`) && packedFile.schemaFields && packedFile.tableSchema,
      );
      tableFilesByPackAndTable.set(cacheKey, tableFiles);
      return tableFiles;
    };

    const getTableFilesAcrossSearchPacks = async (tableName: string) => {
      const tableFiles = [] as PackedFile[];
      const packPathsToSearch = [...new Set([packPath, ...(await getVanillaPackPathsForDBTable(tableName))])];
      for (const targetPackPath of packPathsToSearch) {
        const files = await getTableFilesForPackAndTable(targetPackPath, tableName);
        tableFiles.push(...files);
      }
      return tableFiles;
    };

    const getRowsForPackedFile = (packedFile: PackedFile) => {
      const rowsCache = rowsByPackedFile.get(packedFile);
      if (rowsCache) return rowsCache;
      if (!packedFile.schemaFields || !packedFile.tableSchema) return [] as AmendedSchemaField[][];

      const rows = chunkSchemaIntoRows(packedFile.schemaFields, packedFile.tableSchema) as AmendedSchemaField[][];
      rowsByPackedFile.set(packedFile, rows);
      return rows;
    };

    const getColumnIndexForPackedFile = (packedFile: PackedFile, columnName: string) => {
      let columnIndexLookup = columnIndexesByPackedFile.get(packedFile);
      if (!columnIndexLookup) {
        columnIndexLookup = new Map<string, number>();
        if (packedFile.tableSchema) {
          packedFile.tableSchema.fields.forEach((field, index) => {
            columnIndexLookup?.set(field.name, index);
          });
        }
        columnIndexesByPackedFile.set(packedFile, columnIndexLookup);
      }
      return columnIndexLookup.get(columnName) ?? -1;
    };

    const tableColumnValuesCache = new Map<string, Set<string>>();
    const getExistingValuesForTableColumn = async (tableName: string, columnName: string) => {
      const cacheKey = `${tableName}|${columnName}`;
      const existingCache = tableColumnValuesCache.get(cacheKey);
      if (existingCache) return existingCache;

      const existingValues = new Set<string>();
      const packPathsForCollisionChecks = [...new Set([packPath, ...(await getVanillaPackPathsForDBTable(tableName))])];
      for (const targetPackPath of packPathsForCollisionChecks) {
        if (isCanceled()) {
          report("canceled", "Canceled");
          return existingValues;
        }

        const tableFiles = await getTableFilesForPackAndTable(targetPackPath, tableName);
        for (const tableFile of tableFiles) {
          const columnIndex = getColumnIndexForPackedFile(tableFile, columnName);
          if (columnIndex < 0) continue;

          const rows = getRowsForPackedFile(tableFile);
          for (const row of rows) {
            const cell = row[columnIndex];
            if (!cell) continue;
            existingValues.add(cell.resolvedKeyValue);
          }
        }
      }

      tableColumnValuesCache.set(cacheKey, existingValues);
      return existingValues;
    };

    interface SavePackedFileDataWithSchema {
      name: string;
      schemaFields: AmendedSchemaField[];
      file_size: number;
      version?: number;
      tableSchema: DBVersion;
    }

    const toSaveWithSchema = [] as SavePackedFileDataWithSchema[];
    const toSaveWithSchemaByName = new Map<string, SavePackedFileDataWithSchema>();

    const numericIdTables = gameToTablesWithNumericIds[appData.currentGame];

    const getIndirectChildrenNodes = (node: IViewerTreeNodeWithData) => {
      const getIndirectChildrenNodesIter = (acc: IViewerTreeNodeWithData[], node: IViewerTreeNodeWithData) => {
        for (const child of node.children as IViewerTreeNodeWithData[]) {
          if (child.isIndirectRef && !acc.includes(child)) {
            acc.push(child);
            acc.push(...getIndirectChildrenNodesIter(acc, child));
          }
        }

        return acc;
      };

      return getIndirectChildrenNodesIter([], node);
    };

    const nodeRefsToHandle = [] as IViewerTreeNodeWithData[];
    const nodeRefSet = new Set<string>();
    const addNodeRefToHandle = (node: IViewerTreeNodeWithData) => {
      if (shouldIgnoreDBCloneTable(node.tableName)) return false;
      const key = getCellLookupKey(node.tableName, node.columnName, node.value);
      if (nodeRefSet.has(key)) return false;
      nodeRefSet.add(key);
      nodeRefsToHandle.push(node);
      return true;
    };

    const nodesToDuplicate = [] as IViewerTreeNodeWithData[];
    for (const nodeName of nodesNamesToDuplicate) {
      const node = nodeNameToRef[nodeName];
      if (!node || shouldIgnoreDBCloneTable(node.tableName)) continue;
      nodesToDuplicate.push(node);
    }
    if (nodesToDuplicate.length == 0) {
      const errorMessage = "No cloneable tables selected";
      report("error", errorMessage);
      return { ok: false, error: errorMessage };
    }
    const selectedNodeLookupKeys = new Set(
      nodesToDuplicate.map((node) => getCellLookupKey(node.tableName, node.columnName, node.value)),
    );
    for (const nodeNameToDupe of nodesNamesToDuplicate) {
      const nodeToDupe = findNodeInTree(treeData, nodeNameToDupe) as IViewerTreeNodeWithData;
      if (!nodeToDupe) {
        console.log("CANNOT FIND NODE", nodeNameToDupe);
        continue;
      }
      addNodeRefToHandle(nodeToDupe);
    }

    const renamedValueGroups = new Map<string, Set<string>>();
    for (const nodeToDuplicate of nodesToDuplicate) {
      if (nodeToDuplicate.isIndirectRef) continue;

      const newValue =
        nodeNameToRenameValue[nodeToDuplicate.name] != null
          ? nodeNameToRenameValue[nodeToDuplicate.name]
          : defaultNodeNameToRenameValue[nodeToDuplicate.name];

      if (!newValue || newValue.trim() == "") {
        const errorMessage = `Missing rename value for ${nodeToDuplicate.name}`;
        report("error", errorMessage);
        return { ok: false, error: errorMessage };
      }
      if (newValue == nodeToDuplicate.value) {
        const errorMessage = `Rename value for ${nodeToDuplicate.name} must differ from original key`;
        report("error", errorMessage);
        return { ok: false, error: errorMessage };
      }

      const groupKey = `${nodeToDuplicate.tableName}|${nodeToDuplicate.columnName}`;
      const valuesInGroup = renamedValueGroups.get(groupKey) ?? new Set<string>();
      if (valuesInGroup.has(newValue)) {
        const errorMessage = `Duplicate rename value '${newValue}' for ${nodeToDuplicate.tableName}.${nodeToDuplicate.columnName}`;
        report("error", errorMessage);
        return { ok: false, error: errorMessage };
      }
      valuesInGroup.add(newValue);
      renamedValueGroups.set(groupKey, valuesInGroup);
    }

    report("validating", "Checking key collisions", 0, renamedValueGroups.size);
    let collisionGroupIndex = 0;
    for (const [groupKey, valuesToCheck] of renamedValueGroups.entries()) {
      if (isCanceled()) {
        report("canceled", "Canceled");
        return { ok: false, error: "Canceled" };
      }

      collisionGroupIndex += 1;
      const [tableName, columnName] = groupKey.split("|");
      report("validating", `Checking ${tableName}.${columnName}`, collisionGroupIndex, renamedValueGroups.size);

      const existingValues = await getExistingValuesForTableColumn(tableName, columnName);
      if (isCanceled()) {
        report("canceled", "Canceled");
        return { ok: false, error: "Canceled" };
      }
      for (const valueToCheck of valuesToCheck) {
        if (existingValues.has(valueToCheck)) {
          const errorMessage = `Key collision: ${tableName}.${columnName} already contains '${valueToCheck}'`;
          report("error", errorMessage);
          return { ok: false, error: errorMessage };
        }
      }
    }

    const DBFieldsReferencedBy = gameToDBFieldsReferencedBy[appData.currentGame];
    const tableToreferencedColumns = gameToReferences[appData.currentGame];
    const queryReverseReferences = createDBCloneReverseReferenceQuery(packPath);

    report("discovering_indirect", "Discovering indirect references", 0, nodeRefsToHandle.length);
    const indirectSearchQueue = [...nodeRefsToHandle];
    const processedIndirectNodes = new Set<string>();
    while (indirectSearchQueue.length > 0) {
      const currentNode = indirectSearchQueue.shift();
      if (!currentNode) continue;
      if (isCanceled()) {
        report("canceled", "Canceled");
        return { ok: false, error: "Canceled" };
      }

      const nodeKey = getCellLookupKey(currentNode.tableName, currentNode.columnName, currentNode.value);
      if (processedIndirectNodes.has(nodeKey)) continue;
      processedIndirectNodes.add(nodeKey);
      report(
        "discovering_indirect",
        `Processing ${currentNode.tableName}.${currentNode.columnName}`,
        processedIndirectNodes.size,
        Math.max(processedIndirectNodes.size, processedIndirectNodes.size + indirectSearchQueue.length),
      );

      const references = DBFieldsReferencedBy[currentNode.tableName]?.[currentNode.columnName];
      if (!references || references.length == 0) continue;

      for (const [refTableName, refTableColumnName] of references) {
        if (shouldIgnoreDBCloneTable(refTableName)) continue;
        const indirectTargets = await queryReverseReferences(refTableName, refTableColumnName, currentNode.value);

        for (const { targetColumn: columnName, value } of indirectTargets) {
          const newIndirectNode = {
            name: `${refTableName} ${columnName} : ${value}`,
            children: [],
            tableName: refTableName,
            columnName,
            value,
            isIndirectRef: true,
          } as IViewerTreeNodeWithData;
          const newIndirectNodeKey = getCellLookupKey(
            newIndirectNode.tableName,
            newIndirectNode.columnName,
            newIndirectNode.value,
          );
          if (!selectedNodeLookupKeys.has(newIndirectNodeKey)) continue;
          if (addNodeRefToHandle(newIndirectNode)) {
            indirectSearchQueue.push(newIndirectNode);
          }
        }
      }
    }

    const { typeToBuffer, getFieldSize } = await import("./packFileSerializer");
    const DBFieldsThatReference = gameToDBFieldsThatReference[appData.currentGame];
    const originalValueLookup = {} as Record<string, Record<string, Record<string, string>>>;

    const newNodesToDuplicate = [] as IViewerTreeNodeWithData[];
    const newNodesToDuplicateSet = new Set<string>();
    const generatedNumericIdsByTableField = new Map<string, Set<string>>();
    const emittedSourceRows = new Set<string>();

    const createUniqueNumericId = async (tableName: string, fieldType: string, fieldName: string) => {
      const cacheKey = `${tableName}|${fieldName}`;
      let usedNumericIds = generatedNumericIdsByTableField.get(cacheKey);
      if (!usedNumericIds) {
        usedNumericIds = new Set(await getExistingValuesForTableColumn(tableName, fieldName));
        generatedNumericIdsByTableField.set(cacheKey, usedNumericIds);
      }

      for (let attempt = 0; attempt < 1000; attempt++) {
        let newNumericId = Math.random() * (2 ** 15 - 1);
        if (fieldType == "I32" || fieldType == "F32") {
          newNumericId = Math.random() * (2 ** 31 - 1);
        }
        if (fieldType == "I64" || fieldType == "F64") {
          newNumericId = Math.random() * (2 ** 63 - 1);
        }

        const newNumericIdAsString = Math.floor(newNumericId).toString();
        if (!usedNumericIds.has(newNumericIdAsString)) {
          usedNumericIds.add(newNumericIdAsString);
          return newNumericIdAsString;
        }
      }

      return undefined;
    };

    const mergeRowsIntoSaveOutput = (
      tableName: string,
      packedFile: PackedFile,
      clonedRows: AmendedSchemaField[][],
      rowsSize: number,
    ) => {
      if (!packedFile.tableSchema || rowsSize == 0 || clonedRows.length == 0) return;

      const newPFName = `db\\${tableName}\\${packedFileBaseName}`;
      const existingOutput = toSaveWithSchemaByName.get(newPFName);
      const flattenedRows = clonedRows.flat();
      if (!existingOutput) {
        let fileSize = rowsSize;
        if (packedFile.version) fileSize += 8;
        fileSize += 5;

        const newOutput = {
          name: newPFName,
          schemaFields: flattenedRows,
          file_size: fileSize,
          version: packedFile.version,
          tableSchema: packedFile.tableSchema,
        } as SavePackedFileDataWithSchema;
        toSaveWithSchema.push(newOutput);
        toSaveWithSchemaByName.set(newPFName, newOutput);
        return;
      }

      existingOutput.schemaFields.push(...flattenedRows);
      existingOutput.file_size += rowsSize;
    };

    const handleRefs = async (
      nodeRefsToHandle: IViewerTreeNodeWithData[],
      nodesToDuplicate: IViewerTreeNodeWithData[],
    ) => {
      const renameValueByCellKey = buildDBCloneDirectRenameMap(
        nodesToDuplicate,
        nodeNameToRenameValue,
        defaultNodeNameToRenameValue,
      );

      const tableNamesToHandle = Array.from(
        new Set(
          nodeRefsToHandle.map((node) => node.tableName).filter((tableName) => !shouldIgnoreDBCloneTable(tableName)),
        ),
      );

      for (let tableIndex = 0; tableIndex < tableNamesToHandle.length; tableIndex++) {
        if (isCanceled()) {
          report("canceled", "Canceled");
          return { canceled: true as const };
        }

        const tableName = tableNamesToHandle[tableIndex];
        report("cloning", `Cloning ${tableName}`, tableIndex + 1, tableNamesToHandle.length);
        const referencesForCurrentTable = DBFieldsThatReference[tableName];
        const packedFiles = await getTableFilesAcrossSearchPacks(tableName);

        for (const packedFile of packedFiles) {
          if (!packedFile.schemaFields || !packedFile.tableSchema) continue;

          const rows = getRowsForPackedFile(packedFile);
          const rowsToSave = [] as AmendedSchemaField[][];

          const numericIdFieldName = numericIdTables[tableName];
          const numericIdFieldIndex =
            numericIdFieldName != null ? getColumnIndexForPackedFile(packedFile, numericIdFieldName) : -1;
          const numericIdField =
            numericIdFieldIndex >= 0 && packedFile.tableSchema.fields[numericIdFieldIndex]
              ? packedFile.tableSchema.fields[numericIdFieldIndex]
              : undefined;
          const identityColumns = new Set(tableToreferencedColumns[tableName] || []);
          for (const field of packedFile.tableSchema.fields) {
            if (field.is_key) identityColumns.add(field.name);
          }

          for (const row of rows) {
            if (!isDBCloneSourceRowSelected(tableName, row, nodeRefsToHandle)) continue;

            let clonedRow = null as AmendedSchemaField[] | null;

            for (let i = 0; i < row.length; i++) {
              const cell = row[i];
              if (!referencesForCurrentTable) continue;

              const reference = referencesForCurrentTable[cell.name];
              if (!reference) continue;

              const replacementKey = getCellLookupKey(reference[0], reference[1], cell.resolvedKeyValue);
              const newValue = renameValueByCellKey.get(replacementKey);
              if (newValue == null) continue;

              originalValueLookup[tableName] = originalValueLookup[tableName] ?? {};
              originalValueLookup[tableName][cell.name] = originalValueLookup[tableName][cell.name] ?? {};
              originalValueLookup[tableName][cell.name][cell.resolvedKeyValue] = newValue;

              const newNodeLookupKey = getCellLookupKey(tableName, cell.name, cell.resolvedKeyValue);
              if (!newNodesToDuplicateSet.has(newNodeLookupKey)) {
                const newNode = {
                  name: `${tableName} ${cell.name} : ${cell.resolvedKeyValue}`,
                  children: [],
                  isIndirectRef: false,
                  tableName,
                  columnName: cell.name,
                  value: cell.resolvedKeyValue,
                } as IViewerTreeNodeWithData;
                newNodesToDuplicateSet.add(newNodeLookupKey);
                newNodesToDuplicate.push(newNode);
                if (!nodeNameToRenameValue[newNode.name]) nodeNameToRenameValue[newNode.name] = newValue;
              }

              clonedRow = clonedRow || structuredClone(row);
              const cellToReplaceValue = clonedRow[i];
              const field = packedFile.tableSchema.fields[i];
              if (!field) continue;

              cellToReplaceValue.fields = [{ type: "Buffer", val: await typeToBuffer(field.field_type, newValue) }];
              cellToReplaceValue.resolvedKeyValue = newValue;
            }

            for (let i = 0; i < row.length; i++) {
              const cell = row[i];
              const newValue = renameValueByCellKey.get(getCellLookupKey(tableName, cell.name, cell.resolvedKeyValue));
              if (newValue == null) continue;

              clonedRow = clonedRow || structuredClone(row);
              const cellToReplaceValue = clonedRow[i];
              const field = packedFile.tableSchema.fields[i];
              if (!field) continue;

              originalValueLookup[tableName] = originalValueLookup[tableName] ?? {};
              originalValueLookup[tableName][cell.name] = originalValueLookup[tableName][cell.name] ?? {};
              originalValueLookup[tableName][cell.name][cell.resolvedKeyValue] = newValue;

              cellToReplaceValue.fields = [{ type: "Buffer", val: await typeToBuffer(field.field_type, newValue) }];
              cellToReplaceValue.resolvedKeyValue = newValue;
            }

            if (!clonedRow) continue;

            // A row can be reached by several selected keys and can also exist in both the mod and
            // base-game packs. Match the deep-clone node's seen-row behavior: materialize that source
            // identity once, after applying every key/reference rewrite to the one clone.
            const sourceRowKey = getDBCloneSourceRowKey(tableName, row, identityColumns);
            if (emittedSourceRows.has(sourceRowKey)) continue;
            emittedSourceRows.add(sourceRowKey);

            if (numericIdField && numericIdFieldIndex >= 0) {
              const field = clonedRow[numericIdFieldIndex];
              const newNumericIdAsString = await createUniqueNumericId(
                tableName,
                numericIdField.field_type,
                numericIdField.name,
              );
              if (!newNumericIdAsString) {
                throw new Error(`Could not generate unique numeric id for ${tableName}.${numericIdField.name}`);
              }

              field.fields = [
                {
                  type: "Buffer",
                  val: await typeToBuffer(numericIdField.field_type, newNumericIdAsString),
                },
              ];
              field.resolvedKeyValue = newNumericIdAsString;
            }

            rowsToSave.push(clonedRow);
          }

          let rowsSize = 0;
          for (const clonedRow of rowsToSave) {
            for (let i = 0; i < clonedRow.length; i++) {
              const field = packedFile.tableSchema.fields[i];
              rowsSize += getFieldSize(clonedRow[i].resolvedKeyValue, field.field_type);
            }
          }

          mergeRowsIntoSaveOutput(tableName, packedFile, rowsToSave, rowsSize);
        }
      }

      return { canceled: false as const };
    };

    const firstPassResult = await handleRefs(nodeRefsToHandle, nodesToDuplicate);
    if (firstPassResult.canceled) return { ok: false, error: "Canceled" };

    const indirectRefsToHandle = [] as IViewerTreeNodeWithData[];
    const indirectRefsToHandleSet = new Set<string>();
    for (const node of nodeRefsToHandle.filter((node) => node.isIndirectRef)) {
      const indirectChildren = getIndirectChildrenNodes(node);
      for (const indirectChild of indirectChildren) {
        const indirectChildNode = indirectChild as IViewerTreeNodeWithData;
        if (shouldIgnoreDBCloneTable(indirectChildNode.tableName)) continue;
        const key = getCellLookupKey(
          indirectChildNode.tableName,
          indirectChildNode.columnName,
          indirectChildNode.value,
        );
        if (!selectedNodeLookupKeys.has(key)) continue;
        if (indirectRefsToHandleSet.has(key)) continue;
        indirectRefsToHandleSet.add(key);
        indirectRefsToHandle.push(indirectChildNode);
      }
    }

    if (indirectRefsToHandle.length > 0) {
      const secondPassResult = await handleRefs(indirectRefsToHandle, newNodesToDuplicate);
      if (secondPassResult.canceled) return { ok: false, error: "Canceled" };
    }

    const locs = [] as string[];
    const origLocToNewLoc = {} as Record<string, string>;
    report("localizing", "Generating localization keys", 0, toSaveWithSchema.length);

    for (let tableIndex = 0; tableIndex < toSaveWithSchema.length; tableIndex++) {
      if (isCanceled()) {
        report("canceled", "Canceled");
        return { ok: false, error: "Canceled" };
      }
      report("localizing", "Generating localization keys", tableIndex + 1, toSaveWithSchema.length);
      const pf = toSaveWithSchema[tableIndex];
      const tableName = getDBNameFromString(pf.name);
      if (!tableName) {
        console.log("ERROR: no tableName");
        continue;
      }
      console.log(tableName, pf.tableSchema.localised_fields, pf.tableSchema.localised_key_order);

      if (!pf.tableSchema.localised_fields || pf.tableSchema.localised_fields.length < 1) continue;

      const tableToreferencedColumns = gameToReferences[appData.currentGame];
      const referencedColumns = tableToreferencedColumns[tableName] || [];

      let keyColumn = undefined as undefined | string;

      if (referencedColumns && referencedColumns.length == 1) {
        keyColumn = referencedColumns[0];
      }

      if (!keyColumn) {
        keyColumn = pf.tableSchema.fields.find((field) => field.is_key)?.name;
      }

      if (!keyColumn) {
        console.log("CANNOT FIND keyColumn for", tableName);
      }

      let tableNameNoSuffix = tableName;
      const indexOfTableSuffix = tableName.lastIndexOf("_tables");
      if (indexOfTableSuffix > -1) tableNameNoSuffix = tableName.substring(0, indexOfTableSuffix);

      let keyColumns = [] as number[];

      if (pf.tableSchema.localised_key_order && pf.tableSchema.localised_key_order.length > 0) {
        keyColumns = pf.tableSchema.localised_key_order;
      } else {
        const keyField = pf.tableSchema.fields.findIndex((field) => field.name == keyColumn);
        if (keyField > -1) keyColumns = [keyField];
      }

      for (const locFieldName of pf.tableSchema.localised_fields) {
        const newLocNoValue = `${tableNameNoSuffix}_${locFieldName.name}_`;

        const rows = chunkSchemaIntoRows(pf.schemaFields, pf.tableSchema) as AmendedSchemaField[][];
        for (const row of rows) {
          let newLoc = newLocNoValue;
          let newLocLookup = newLocNoValue;
          for (const keyOrder of keyColumns) {
            newLoc = newLoc + row[keyOrder].resolvedKeyValue;
            // console.log("keyOrder is", keyOrder, row[keyOrder].name);

            if (originalValueLookup[tableName][row[keyOrder].name]) {
              for (const [origValue, newValue] of Object.entries(originalValueLookup[tableName][row[keyOrder].name])) {
                if (newValue == row[keyOrder].resolvedKeyValue) {
                  newLocLookup += origValue;
                  break;
                }
              }
            } else {
              newLocLookup += row[keyOrder].resolvedKeyValue;
            }
            // newLocLookup.push(newLocLookup);
          }
          console.log("newLoc:", newLoc);
          origLocToNewLoc[newLoc] = newLocLookup;
          locs.push(newLoc);
        }
      }
    }

    // const schema = await getSchemaForGame(appData.currentGame);
    // for (const [tableName, dbversions] of Object.entries(schema)) {
    //   if (dbversions.length < 1) continue;
    //   const version = dbversions[0];

    //   if (!version.localised_fields || version.localised_fields.length < 1) continue;

    //   if (!version.localised_key_order || version.localised_key_order.length < 1) {
    //     console.log("missing localised_key_order:", tableName);
    //   }

    //   if (version.localised_key_order && version.localised_key_order.length > 1) {
    //     console.log("localised_key_order length >1:", tableName);
    //   }
    // }

    const dataPath = appData.gamesToGameFolderPaths[appData.currentGame].dataFolder;
    if (!dataPath) return { ok: false, error: "No data folder configured for current game" };

    const localePath = nodePath.join(dataPath, "local_en.pack");

    const vanillaLocLookups = Object.values(await getVanillaLocLookup([localePath]));
    if (vanillaLocLookups.length < 1) {
      console.log("ERROR: couldn't read local_en.pack");
      return { ok: false, error: "Could not read locale packs for localization keys" };
    }

    const selectedPackLocLookups = isCurrentPackDataPack
      ? []
      : (await readModsByPath([packPath], { skipParsingTables: true, readLocs: true }, true)).map((selectedPack) =>
          getLocsTrie(selectedPack),
        );
    const getLoc = createLocLookup([...vanillaLocLookups, ...selectedPackLocLookups]);

    console.log("originalValueLookup:", originalValueLookup);
    console.log("origLocToNewLoc:", origLocToNewLoc);
    console.log("DBClone localization sources:", {
      vanillaCacheLookups: vanillaLocLookups.length,
      selectedPackLookups: selectedPackLocLookups.filter(Boolean).length,
    });

    const locFields = [] as AmendedSchemaField[];
    let locFileSize = 0;

    report("localizing", "Building localization rows", 0, locs.length);
    for (let locIndex = 0; locIndex < locs.length; locIndex++) {
      if (isCanceled()) {
        report("canceled", "Canceled");
        return { ok: false, error: "Canceled" };
      }
      report("localizing", "Building localization rows", locIndex + 1, locs.length);
      const loc = locs[locIndex];
      console.log(
        "LOC for",
        loc,
        origLocToNewLoc[loc],
        origLocToNewLoc[loc] ? (getLoc(origLocToNewLoc[loc]) ?? "") : "",
      );

      const origLoc = origLocToNewLoc[loc] ? (getLoc(origLocToNewLoc[loc]) ?? "") : "";

      const fields = [
        { type: "Buffer" as FIELD_TYPE, val: await typeToBuffer("StringU16", loc) },
        {
          type: "Buffer" as FIELD_TYPE,
          val: await typeToBuffer("StringU16", origLoc),
        },
        { type: "Buffer" as FIELD_TYPE, val: await typeToBuffer("Boolean", "0") },
      ];
      const resolvedValues = [loc, origLoc, "false"];

      const currentLocSize =
        getFieldSize(loc, "StringU16") + getFieldSize(origLoc, "StringU16") + getFieldSize("0", "Boolean");

      locFileSize += currentLocSize;

      console.log("currentLocSize:", loc, currentLocSize);

      for (let i = 0; i < LocFields.length; i++) {
        const locField = LocFields[i];

        locFields.push({
          name: locField.name,
          resolvedKeyValue: resolvedValues[i],
          type: "Buffer",
          fields: [fields[i]],
          isKey: locField.is_key,
        });
      }
    }

    toSaveWithSchema.push({
      name: `text\\db\\${packedFileBaseName}.loc`,
      schemaFields: locFields,
      file_size: locFileSize + 14,
      version: 1,
      tableSchema: LocVersion,
    });

    console.log("DONE BEFORE toSave");

    const packFileBaseName =
      DBCloneSaveOptions.savePackFileName != "" ? DBCloneSaveOptions.savePackFileName : `dbclone_${timestamp}`;

    if (DBCloneSaveOptions.destination == "memory") {
      report("writing", "Preparing generated rows for the Buildings tab");
      const generatedPackedFiles = toSaveWithSchema.map(
        (packedFile) =>
          ({
            ...packedFile,
            start_pos: -1,
          }) as PackedFile,
      );
      report("done", "Generated rows are ready in the Buildings tab");
      return { ok: true, generatedPackedFiles };
    }

    const newPackPath = nodePath.join(dataPath, `${packFileBaseName}.pack`);
    if (isCanceled()) {
      report("canceled", "Canceled");
      return { ok: false, error: "Canceled" };
    }
    report("writing", "Writing pack file");
    await createMainCommands().dbCloneWrite({
      path: newPackPath,
      game: appData.currentGame,
      append: DBCloneSaveOptions.isAppendSave,
      files: toSaveWithSchema.map((file) => ({
        name: file.name,
        bytesBase64: serializePackFileDataToBuffer(file).toString("base64"),
      })),
    });
    if (isCanceled()) {
      report("canceled", "Canceled after write started");
      return { ok: false, error: "Canceled (too late to stop writing)" };
    }
    report("done", "Clone completed");
    return { ok: true, outputPackPath: newPackPath };
  } catch (e) {
    console.log(e);
    executionContext?.report?.({
      stage: "error",
      message: e instanceof Error ? e.message : String(e),
    });
    return { ok: false, error: describeDBCloneSaveError(e) };
  }
}
