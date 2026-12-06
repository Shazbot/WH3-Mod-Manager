import appData from "./appData";
import type { DbCloneExecuteResult } from "./backend/bindings";
import { getVanillaLocCache } from "./packsDataLoader";
import { tablesToIgnore, getSchemaFilePath } from "./schema";
import { gameToPackWithDBTablesName } from "./supportedGames";
import { format } from "date-fns";
import * as nodePath from "path";
import { randomUUID } from "node:crypto";
import { isDBCloneTableIgnored } from "./utility/dbCloneTableRouting";
import type { VanillaPackIndexArg } from "./backend/bindings";
import { captureMainVanillaPackIndexRequest, resolveMainVanillaPackIndex } from "./vanillaPackIndex/main";
import { describeDBCloneSaveError } from "./utility/dbCloneSave";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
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

/**
 * Starts the lookup of the vanilla pack index for Rust, and answers what Rust is given: `null` only when no index can
 * exist, else the identity with the confirmed path (or no path when the file is not confirmed: Rust then routes to the
 * db pack). Rust checks that identity against the file. Call it synchronously while the call's game is still the current
 * one: the request is captured in that tick, so neither a game switch nor time spent queued changes the answer. It never
 * rejects, so an unused (shared) lookup cannot cause an unhandled rejection.
 */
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
  // Before the queue, so the cheap exits cost nothing and the index lookup starts for this game.
  if (shouldIgnoreDBCloneTable(currentDBTableSelection.dbName)) return Promise.resolve(undefined);
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder || null;
  if (!dataFolder) return Promise.resolve(undefined);
  const indexLookup = startVanillaPackIndexLookup();
  return dbReferenceTreeBuilds.run(key, async () => {
    const tree = await createMainCommands().dbCloneTree(
      buildDbCloneTreeArgs({
        packPath,
        game,
        schemaPath: getSchemaFilePath(game),
        dataFolder,
        dbPackName: gameToPackWithDBTablesName[game],
        vanillaPackIndex: await indexLookup,
        dbName: currentDBTableSelection.dbName,
        dbSubname: currentDBTableSelection.dbSubname,
        deepCloneTarget,
        existingRefs,
        selectedNodesByName,
        existingTree: flatExistingTree,
      }),
    );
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
  const vanillaPackIndex = await startVanillaPackIndexLookup();
  const nodes = await createMainCommands().dbCloneIndirectRefs(
    buildDbCloneIndirectArgs({
      packPath,
      game,
      schemaPath: getSchemaFilePath(game),
      dataFolder,
      dbPackName: gameToPackWithDBTablesName[game],
      vanillaPackIndex,
      selectedNode,
      existingRefs,
    }),
  );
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
    // Started now, while `game` is current, and run next to the loc cache build; awaited where it was before.
    const indexLookup = startVanillaPackIndexLookup();
    let vanillaLocCachePath: string | null = null;
    if (dataFolder) {
      const cache = await getVanillaLocCache([nodePath.join(dataFolder, "local_en.pack")]);
      vanillaLocCachePath = cache?.path ?? null;
      if (isCanceled()) return canceledBeforeStart();
    }
    const vanillaPackIndex = await indexLookup;
    if (isCanceled()) return canceledBeforeStart();

    const args = buildDbCloneExecuteArgs({
      packPath,
      game,
      schemaPath: getSchemaFilePath(game),
      dataFolder,
      dbPackName: gameToPackWithDBTablesName[game],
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
