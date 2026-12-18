import appData from "./appData";
import type { DbCloneExecuteResult } from "./backend/bindings";
import { getVanillaLocCache } from "./packsDataLoader";
import { tablesToIgnore, getSchemaFilePath } from "./schema";
import { gameToPackWithDBTablesName } from "./supportedGames";
import { format } from "date-fns";
import { randomUUID } from "node:crypto";
import * as nodePath from "path";
import { isDBCloneTableIgnored } from "./utility/dbCloneTableRouting";
import { describeDBCloneSaveError } from "./utility/dbCloneSave";
import { getMainBackend, subscribeBackendEvents } from "./backend/main";
import { toBackendCommandError } from "./backend/client";
import { requireNativeBinding } from "./native/loader";
import type { VanillaPackIndexArg } from "./backend/bindings";
import { captureMainVanillaPackIndexRequest, resolveMainVanillaPackIndex } from "./vanillaPackIndex/main";
import {
  buildDbCloneExecuteArgs,
  buildDbCloneIndirectArgs,
  buildDbCloneTreeArgs,
  createDbCloneProgressListener,
  flattenExistingDBCloneTree,
  rebuildDBCloneIndirectNodes,
  rebuildDBCloneTree,
  rebuildGeneratedPackedFiles,
  terminalDbCloneProgress,
} from "./backend/dbClone";
import { createSerializedBuilds } from "./utility/serializedBuilds";

const shouldIgnoreDBCloneTable = (tableName: string) =>
  isDBCloneTableIgnored(tableName) || tablesToIgnore.includes(tableName);

interface DBCloneExecutionContext {
  isCanceled?: () => boolean;
  report?: (progress: DBDuplicationProgress) => void;
}

const callDbCloneBackend = async (name: string, argsJson: string, requestId: string | null): Promise<string> => {
  try {
    return await getMainBackend().command(name, argsJson, requestId);
  } catch (error) {
    throw toBackendCommandError(error);
  }
};

/** Capture one typed AppState snapshot before any tree-build queue or preparation await. */
const startDbCloneHostCapture = (): Promise<string> | undefined => {
  requireNativeBinding("DB Clone");
  const backend = getMainBackend();
  const names = new Set(backend.commandNames());
  if (!names.has("app_db_clone_capture")) return undefined;
  return callDbCloneBackend("app_db_clone_capture", JSON.stringify({}), null).then(
    (responseJson) => JSON.parse(responseJson) as string,
  );
};

/** Legacy native add-ons still accept the original fully populated engine arguments. */
const startVanillaPackIndexLookup = (): Promise<VanillaPackIndexArg | null> =>
  resolveMainVanillaPackIndex(captureMainVanillaPackIndexRequest()).then((resolved) => resolved.arg);

/**
 * A renderer can ask for the same tree more than once while its modal is mounting (React StrictMode
 * does this in development). Identical requests share one build and different requests wait for it to finish,
 * so the work and the pack caches it fills are not duplicated.
 */
const dbReferenceTreeBuilds = createSerializedBuilds();

export const buildDBReferenceTree = (
  packPath: string,
  currentDBTableSelection: DBTableSelection,
  deepCloneTarget: { row: number; col: number },
  existingRefs: DBCell[],
  selectedNodesByName: IViewerTreeNodeWithData[],
  existingTree?: IViewerTreeNodeWithData,
): Promise<IViewerTreeNodeWithData | undefined> => {
  // Read once, before the first await: the whole call, its key and its paths use this game.
  const game = appData.currentGame;
  const flatExistingTree = flattenExistingDBCloneTree(existingTree);
  // The tree goes into the key flat, so a tree thousands of levels deep needs no recursion to compare.
  const key = JSON.stringify({
    game,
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
    existingTree: flatExistingTree,
  });
  // Before the queue, so the cheap exits cost nothing.
  if (shouldIgnoreDBCloneTable(currentDBTableSelection.dbName)) return Promise.resolve(undefined);
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder || null;
  if (!dataFolder) return Promise.resolve(undefined);
  const captureJsonPromise = startDbCloneHostCapture();
  const indexLookup = captureJsonPromise ? undefined : startVanillaPackIndexLookup();
  return dbReferenceTreeBuilds.run(key, async () => {
    const vanillaPackIndex = indexLookup ? await indexLookup : null;
    const args = buildDbCloneTreeArgs({
      packPath,
      game,
      schemaPath: captureJsonPromise ? "" : getSchemaFilePath(game),
      dataFolder,
      dbPackName: captureJsonPromise ? "" : gameToPackWithDBTablesName[game],
      vanillaPackIndex,
      dbName: currentDBTableSelection.dbName,
      dbSubname: currentDBTableSelection.dbSubname,
      deepCloneTarget,
      existingRefs,
      selectedNodesByName,
      existingTree: flatExistingTree,
    });
    const backend = getMainBackend();
    let response: string;
    if (captureJsonPromise) {
      const captureJson = await captureJsonPromise;
      const responseJson = await callDbCloneBackend(
        "app_db_clone_tree",
        JSON.stringify({ argsJson: JSON.stringify(args), captureJson }),
        null,
      );
      response = JSON.parse(responseJson) as string;
    } else {
      response = await callDbCloneBackend("db_clone_tree", JSON.stringify(args), null);
    }
    const tree = JSON.parse(response) as import("./backend/bindings").DbCloneTreeWireNode[] | null;
    return tree ? rebuildDBCloneTree(tree) : undefined;
  });
};

export const buildDBIndirectReferences = async (
  packPath: string,
  selectedNode: IViewerTreeNodeWithData,
  existingRefs: DBCell[],
): Promise<IViewerTreeNodeWithData[]> => {
  const game = appData.currentGame;
  if (shouldIgnoreDBCloneTable(selectedNode.tableName)) return [];
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder || null;
  if (!dataFolder) return [];
  const captureJsonPromise = startDbCloneHostCapture();
  const vanillaPackIndex = captureJsonPromise ? null : await startVanillaPackIndexLookup();
  const args = buildDbCloneIndirectArgs({
    packPath,
    game,
    schemaPath: captureJsonPromise ? "" : getSchemaFilePath(game),
    dataFolder,
    dbPackName: captureJsonPromise ? "" : gameToPackWithDBTablesName[game],
    vanillaPackIndex,
    selectedNode,
    existingRefs,
  });
  const backend = getMainBackend();
  let response: string;
  if (captureJsonPromise) {
    const captureJson = await captureJsonPromise;
    const responseJson = await callDbCloneBackend(
      "app_db_clone_indirect_refs",
      JSON.stringify({ argsJson: JSON.stringify(args), captureJson }),
      null,
    );
    response = JSON.parse(responseJson) as string;
  } else {
    response = await callDbCloneBackend("db_clone_indirect_refs", JSON.stringify(args), null);
  }
  const nodes = JSON.parse(response) as import("./backend/bindings").DbCloneTreeWireNode[];
  return rebuildDBCloneIndirectNodes(nodes);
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
    const backend = getMainBackend();
    // Both shell paths capture before the first await. The app host snapshot carries schema/catalogue as well as the
    // index request; older native add-ons keep the original parallel index and English-cache preparation path.
    const captureJsonPromise = startDbCloneHostCapture();
    const indexLookup = captureJsonPromise ? undefined : startVanillaPackIndexLookup();
    const locCacheLookup =
      !captureJsonPromise && dataFolder ? getVanillaLocCache([nodePath.join(dataFolder, "local_en.pack")]) : undefined;
    let captureJson: string | undefined;
    let vanillaPackIndex: VanillaPackIndexArg | null = null;
    let vanillaLocCachePath: string | null = null;
    if (captureJsonPromise) {
      captureJson = await captureJsonPromise;
      if (isCanceled()) return canceledBeforeStart();
    } else {
      const locCache = await (locCacheLookup ?? Promise.resolve(undefined));
      vanillaLocCachePath = locCache?.path ?? null;
      if (isCanceled()) return canceledBeforeStart();
      vanillaPackIndex = await indexLookup!;
      if (isCanceled()) return canceledBeforeStart();
    }
    const args = buildDbCloneExecuteArgs({
      packPath,
      game,
      schemaPath: captureJsonPromise ? "" : getSchemaFilePath(game),
      dataFolder,
      dbPackName: captureJsonPromise ? "" : gameToPackWithDBTablesName[game],
      vanillaPackIndex,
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
    unsubscribe = subscribeBackendEvents(createDbCloneProgressListener(requestId, report));
    cancelTimer = setInterval(() => {
      if (isCanceled()) getMainBackend().cancel(requestId);
    }, DB_CLONE_CANCEL_REPEAT_MS);

    let result: DbCloneExecuteResult;
    try {
      const pending = captureJsonPromise
        ? callDbCloneBackend(
            "app_db_clone_execute",
            JSON.stringify({ argsJson: JSON.stringify(args), captureJson: captureJson! }),
            requestId,
          )
        : callDbCloneBackend("db_clone_execute", JSON.stringify(args), requestId);
      if (isCanceled()) getMainBackend().cancel(requestId);
      const responseJson = await pending;
      result = (
        captureJsonPromise ? JSON.parse(JSON.parse(responseJson) as string) : JSON.parse(responseJson)
      ) as DbCloneExecuteResult;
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
    const error = toBackendCommandError(e);
    report({ stage: "error", message: error.message });
    return { ok: false, error: describeDBCloneSaveError(error) };
  }
}
