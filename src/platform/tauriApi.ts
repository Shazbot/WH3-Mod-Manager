/**
 * The Tauri build's `window.api`. Pure logic (no `@tauri-apps` imports) so Vitest can drive it; `tauriShim.ts`
 * supplies the real Tauri calls.
 *
 * Every member listed in `apiMembers.ts` gets a placeholder by kind. Ported members are listed in `implemented`
 * and win over the table. Callbacks that Electron calls with an `IpcRendererEvent` first must receive
 * `placeholderIpcEvent` there, so the renderer code stays unchanged.
 */
import { API_MEMBER_KINDS, type ApiMemberKind } from "./apiMembers";
import type { WhmmApi, WhmmApiMember } from "./apiContract";
import debounce from "just-debounce-it";
import { serializeModNames, serializeSharedModList } from "../sharedModList";
import { toSortedModArgs } from "../featureModArgs";
import { toBuildingsPendingRows, toAncillariesPendingRows } from "../featurePendingRows";
import type { BuildingsLandmarksQuery, BuildingsRegionQuery } from "../buildingsData/types";
import type { BuildingsEditState } from "../buildingsData/edits";
import type { AncillariesEditState } from "../ancillariesData/edits";
import { campaignEditsToJson } from "../esfMap/campaignEdits";
import { createTauriAssetHostMembers, type TauriAssetHostCommands } from "./tauriAssetHost";
import type { CampaignSaveEdits } from "../esfMap/campaignSaveTypes";
import type { commands as generatedCommands, ViewerTarget } from "./tauriBindings";
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "../utility/gameLogTypes";
import type { SupportedGames } from "../supportedGames";
import { hasParentSegment, normalizePackFilePath, normalizePackFilePathKey } from "../utility/packFilePathUtils";
import { getPackedFileMimeType, getPackedFileViewerKind } from "../utility/packFileViewing";
import { describeDBCloneSaveError } from "../utility/dbCloneSave";
import { DEFAULT_DB_TABLE_ROOT, parseDBTablePath, UNUSED_DB_TABLE_ROOT } from "../utility/packFileHelpers";
import { steamCollectionId } from "../utility/steamCollectionId";
import steamCollectionScript from "../utility/steamCollectionScript";
import type { SteamCollectionLookupResult } from "../backend/bindings";
import {
  buildDbCloneIndirectArgs,
  buildDbCloneExecuteArgs,
  buildDbCloneTreeArgs,
  flattenExistingDBCloneTree,
  rebuildDBCloneIndirectNodes,
  rebuildDBCloneTree,
  rebuildDbCloneGeneratedFiles,
} from "../dbCloneTreeWire";
import type { DbTableTools, RunDbTableTool } from "../dbTableTools/types";
import type {
  DbCloneExecuteResult,
  DbCloneProgress,
  DbCloneTreeArgs,
  DbCloneIndirectRefsArgs,
  DbCloneTreeWireNode,
} from "../backend/bindings";
import { createCompressionAnalysisEventListener } from "../backend/compressionAnalysis";
import type {
  CompressionAnalysisProgress,
  CompressionAnalysisResult,
  CompressionAnalysisStartResponse,
  CompressPackRequest,
  CompressPackResponse,
} from "../compressionAnalysis/types";
import { orderFlowPackCatalog } from "../nodeGraph/flowPackOperations";
import { resolveLoadOrderRules } from "../loadOrderRules";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import { dependencyRelatedMods } from "../workshopModOptimizer/dependencyPacks";

/** Stands in for the `IpcRendererEvent` first argument of Electron callbacks (renderers never read it). */
export const placeholderIpcEvent = Object.freeze({}) as never;

export const unavailableMessage = (name: string): string => `${name} is not available in the Tauri build yet`;

export interface TauriApiDeps {
  /** Subscribes to every `backend_event`; returns the unsubscribe function. */
  subscribeBackendEvents: (callback: (name: string, payloadJson: string) => void) => () => void;
  /**
   * Subscribes to one legacy window channel (`setIsDev`...) Rust sends with `emit_to`; the callback gets the payload.
   * Returns the unsubscribe function. Registration is asynchronous in Tauri: `listenersReady` settles it.
   */
  listenChannel?: (channel: string, callback: (payload: unknown) => void) => () => void;
  /** Resolves once every `listenChannel` registration made so far (and any made while waiting) has completed. */
  listenersReady?: () => Promise<void>;
  /** Registers a one-shot cancellation hook when the requesting webview closes. */
  onWindowCloseRequested?: (callback: () => void) => () => void;
  /** Keeps the window open when it is asked to close, and calls back instead. */
  guardWindowClose?: (onCloseAttempt: () => void) => () => void;
  /** Closes the window without asking the guard. */
  closeWindow?: () => void;
  /** The ported shell commands. */
  commands?: TauriAppCommands;
  /** Reports a failure of a fire-and-forget call. */
  onError?: (message: string) => void;
  /** Called the first time a member that is not ported is used (also for `invoke`s, every time they reject). */
  onUnavailable?: (name: string, kind: ApiMemberKind) => void;
  warn?: (message: string) => void;
}

type ReadModPayload = NonNullable<Parameters<WhmmApi["readMods"]>[0]>;

/** Members the Tauri build really implements (the rest stay placeholders). */
export type ImplementedMembers = Partial<{ [K in WhmmApiMember]: WhmmApi[K] }>;

/**
 * Event members (`ipcRenderer.on` in Electron) the Tauri build delivers from Rust through `emit_to`, with the channel each
 * listens on (the preload names a few differently: `onSkillsViewOptions` listens on `setSkillsViewOptions`).
 */
export const WINDOW_CHANNEL_MEMBERS = {
  openModInViewer: "openModInViewer",
  viewerPackChangedOnDisk: "viewerPackChangedOnDisk",
  viewerPackLoadFailed: "viewerPackLoadFailed",
  setPackSearchResults: "setPackSearchResults",
  setPackCollisions: "setPackCollisions",
  setPackCollisionsCheckProgress: "setPackCollisionsCheckProgress",
  setUnsavedPacksData: "setUnsavedPacksData",
  applySavedPackData: "applySavedPackData",
  setDeletedPackFilePaths: "setDeletedPackFilePaths",
  handleLog: "handleLog",
  setIsDev: "setIsDev",
  setIsAdmin: "setIsAdmin",
  setCanCreateSymbolicLinks: "setCanCreateSymbolicLinks",
  setIsWH3Running: "setIsWH3Running",
  setStartArgs: "setStartArgs",
  onSkillsViewOptions: "setSkillsViewOptions",
  onViewerTableOptions: "setViewerTableOptions",
  fromAppConfig: "fromAppConfig",
  failedReadingConfig: "failedReadingConfig",
  modsPopulated: "modsPopulated",
  addMod: "addMod",
  setModThumbnails: "setModThumbnails",
  removeMod: "removeMod",
  setPackHeaderData: "setPackHeaderData",
  setModLoadOrderRules: "setModLoadOrderRules",
  setModData: "setModData",
  subscribedToMods: "subscribedToMods",
  workshopUpdateCheck: "workshopUpdateCheck",
  importSteamCollectionResponse: "importSteamCollectionResponse",
  setDataModLastChangedLocal: "setDataModLastChangedLocal",
  importModsFromUsedMods: "importModsFromUsedMods",
  addToast: "addToast",
  setAppFolderPaths: "setAppFolderPaths",
  requestGameFolderPaths: "requestGameFolderPaths",
  requestShortcutGame: "requestShortcutGame",
  setContentFolder: "setContentFolder",
  setWarhammer3Folder: "setWarhammer3Folder",
  setCurrentLanguage: "setCurrentLanguage",
  setCurrentGame: "setCurrentGame",
  setIsFeaturesForModdersEnabled: "setIsFeaturesForModdersEnabled",
  setModdersPrefix: "setModdersPrefix",
  setRecentPackPaths: "setRecentPackPaths",
  setCurrentGameNaive: "setCurrentGameNaive",
  setDBNameToDBVersions: "setDBNameToDBVersions",
  savesPopulated: "savesPopulated",
  packsInSave: "packsInSave",
  setCustomizableMods: "setCustomizableMods",
  setPacksDataRead: "setPacksDataRead",
  setOverwrittenDataPackedFiles: "setOverwrittenDataPackedFiles",
  setOutdatedPackFiles: "setOutdatedPackFiles",
  setCurrentlyReadingMod: "setCurrentlyReadingMod",
  setLastModThatWasRead: "setLastModThatWasRead",
  // The CLI/MCP control pipe forwards its mod and launch requests here (T2c).
  onAppControlRequest: "appControlRequest",
} as const satisfies Partial<Record<WhmmApiMember, string>>;

/**
 * The Rust commands the Tauri build calls for the ported members (`tauriBindings.ts` has them all). The ones that answer a
 * member's JSON text are generated as `Promise<unknown>`: the body is the parsed answer, which `parseMember` casts.
 */
export interface TauriAppCommands extends Pick<
  typeof generatedCommands,
  | "appGetUpdateData"
  | "appDownloadAndInstallUpdate"
  | "appGetVisualsUnitsData"
  | "appGetVisualsUnitParts"
  | "appGetUnitViewerCatalog"
  | "appGetUnitViewerDetails"
  | "appGetUnitViewerModVariants"
  | "appGetUnitViewerLookChanges"
  | "appGetUnitViewerLookSides"
  | "appGetUnitViewerAnimationBinClips"
  | "appGetUnitViewerSkeletonAnim"
  | "appGetUnitViewerVariantMeshCatalog"
  | "appGetVisualsVariantMeshCatalog"
  | "appPrewarmUnitViewerAssets"
  | "appReadVariantMeshDefinition"
  | "appSearchVisualsFiles"
  | "appOpenInAssetEditor"
  | "appExtractVisualsFilesToDirectory"
  | "appDbCloneTree"
  | "appDbCloneIndirectRefs"
  | "appDbCloneExecute"
  | "appDbCloneCancel"
  | "appDbTableTool"
  | "appCompressionAnalysis"
  | "appCompressPack"
  | "appCancelCompressionAnalysis"
  | "appGetBuildingsCatalog"
  | "appGetBuildingsRegionView"
  | "appGetBuildingsLandmarks"
  | "appGetBuildingsCaiRows"
  | "appGetAncillariesCatalog"
  | "appGetAncillariesDetail"
  | "appGetEsfMap"
  | "appExportRegionOwnership"
  | "appImportRegionOwnership"
  | "appExportCampaignSave"
  | "appViewerReady"
  | "appViewerOpenPack"
  | "appViewerClosePack"
  | "appViewerWindowClosed"
  | "appRequestOpenViewer"
  | "appViewerReloadPack"
  | "appViewerReadFile"
  | "appViewerRowsForSave"
  | "appViewerPackStage"
  | "appViewerPackStaging"
  | "appViewerStagedView"
  | "appViewerPackSave"
  | "appViewerCreateEmptyPack"
  | "appViewerPackSaveAs"
  | "appViewerExportFiles"
  | "appViewerImportPlan"
  | "appViewerApplyImport"
  | "appViewerPackCatalog"
  | "appViewerBulkRename"
  | "appViewerVanillaFileTree"
  | "appViewerSearchVanillaPackFiles"
  | "appSearchInsidePacks"
  | "appFetchModData"
  | "appWorkshopSubscribe"
  | "appWorkshopUnsubscribe"
  | "appWorkshopDownload"
  | "appWorkshopForceResubscribe"
  | "appWorkshopRepair"
  | "appWorkshopCancelRepair"
  | "appWorkshopPublish"
  | "appCopyToData"
  | "appCopyToDataAsSymbolicLink"
  | "appCopyModToData"
  | "appCleanData"
  | "appCleanSymbolicLinksInData"
  | "appDeletePack"
  | "appFakeUpdatePack"
  | "appMakePackBackup"
  | "appCopyModsToNewCustomFolder"
  | "appSyncWorkshopModsToCustomFolder"
  | "appSteamCollectionLookup"
  | "appCheckCompatibility"
  | "appRunDesktopSearch"
  | "appCancelDesktopSearch"
  | "appExecuteManualFlow"
  | "appManualFlowPack"
  | "appInspectManualFlowOnnx"
  | "appGetDefaultTableVersions"
  | "appGetSchemaDbVersions"
  | "appWriteTextFiles"
  | "appStartGame"
  | "appTerminateGame"
  | "appCancelLaunch"
  | "appCancelWorkshopStaging"
  | "appSkipWorkshopOptimization"
  | "appGetWorkshopStagingInfo"
  | "appClearWorkshopStaging"
  | "appSetEnabledMods"
  | "appWorkshopOptimizerUpdate"
  | "appWorkshopOptimizerStatus"
  | "appWorkshopOptimizerCancel"
  | "appWorkshopOptimizerRunNow"
  | "appWorkshopOptimizerStop"
  | "appWorkshopOptimizerCacheInfo"
  | "appWorkshopOptimizerReport"
  | "appOpenWorkshopOptimizerReport"
  | "appWorkshopOptimizerClearCache"
  | "appVisualCheckStart"
  | "appVisualCheckCancel"
  | "appVisualCheckState"
  | "appVisualCheckReportText"
  | "appRequestOpenSkillsWindow"
  | "appRequestOpenTechTreesWindow"
  | "appTreeWindowReady"
  | "appSkillsRequestData"
  | "appSkillsForSubtype"
  | "appSkillsPrefetch"
  | "appSkillsSetSelection"
  | "appSkillsCreateTree"
  | "appSkillsEditorData"
  | "appSaveSkillsPack"
  | "appSaveSkillsChanges"
  | "appTechNodeSets"
  | "appTechTree"
  | "appTechModelKey"
  | "appTechCatalog"
  | "appSaveTechnologyPack"
  | "appSaveTechnologyChanges"
> {
  appSendApiExists(): Promise<unknown>;
  appOpenPath(path: string, reveal: boolean): Promise<unknown>;
  appCopyText(text: string): Promise<unknown>;
  appSelectDirectory(defaultPath: string | null): Promise<string | null>;
  appSelectImportFiles(): Promise<string[]>;
  appSelectImportFolders(): Promise<string[]>;
  appSelectFlowPackFile(): Promise<string | null>;
  appSelectFlowPackSavePath(suggestedName: string | null): Promise<string | null>;
  appExportCompatReport(
    reportText: string,
    suggestedName: string,
  ): Promise<{ success: boolean; savedPath?: string; canceled?: boolean; error?: string }>;
  appOpenDiagnosticPath(target: string, copyPath: boolean): Promise<DiagnosticPathResult>;
  appOpenInSteam(url: string): Promise<unknown>;
  appCompareFiles(first: string, second: string): Promise<{ success: boolean; identical?: boolean; error?: string }>;
  appReadConfig(): Promise<unknown>;
  appSaveConfig(payloadJson: string): Promise<unknown>;
  appRequestGameChange(game: string, payloadJson: string): Promise<unknown>;
  appGetInstalledGames(): Promise<string[]>;
  appCreateGameShortcut(game: string, location: string): Promise<string>;
  appRequestLanguageChange(language: string): Promise<unknown>;
  appSyncFeaturesForModders(enabled: boolean): Promise<unknown>;
  appSyncModdersPrefix(prefix: string): Promise<unknown>;
  appSyncTreeDisplayModes(skills: string, technology: string): Promise<unknown>;
  appSetSkillsViewOptions(json: string): Promise<unknown>;
  appSetViewerTableOptions(json: string): Promise<unknown>;
  appGetDataFolder(): Promise<string | null>;
  appViewerPackFiles(path: string): Promise<string[]>;
  appViewerBulkRename(
    path: string,
    searchPattern: string,
    replaceTarget: string,
    useRegex: boolean,
    isDev: boolean,
    pathFilter: string | null,
  ): Promise<string>;
  appViewerPackView(path: string, selectorJson: string | null, getLocs: boolean): Promise<unknown>;
  appReadMods(mods: ReadModPayload, skipCollisionCheck: boolean, canUseCustomizableCache: boolean): Promise<string[]>;
  appGetCustomizableMods(paths: string[], tables: string[]): Promise<unknown>;
  appRequestSaves(): Promise<unknown>;
  appGetPacksInSave(saveName: string): Promise<unknown>;
  appGetListOfPacksInSave(saveName: string): Promise<string[]>;
  appCustomModFolderStatuses(paths: string[]): Promise<string>;
  appUpdateCustomModSources(json: string): Promise<string>;
  appSelectContentFolder(game: string | null): Promise<unknown>;
  appSelectGameFolder(game: string | null): Promise<unknown>;
  // Their answers are the `Game Log*Result` shapes; the generated types read the u64 sizes as `number | null`.
  appGameLogList(): Promise<unknown>;
  appGameLogOpen(path: string | null): Promise<unknown>;
  appGameLogClose(): Promise<unknown>;
  appGameLogStopWatching(): Promise<unknown>;
  appGameLogSearch(request: {
    query?: string | null;
    isRegex?: boolean | null;
    caseSensitive?: boolean | null;
  }): Promise<unknown>;
  appGameLogScriptMods(scripts: string[]): Promise<unknown>;
  appControlReady(): Promise<unknown>;
  appMainPageReady(): Promise<unknown>;
  appControlResponse(responseJson: string): Promise<unknown>;
  appAssetHostOrdinal: TauriAssetHostCommands["appAssetHostOrdinal"];
  appAssetHostRequest: TauriAssetHostCommands["appAssetHostRequest"];
  appAssetHostPainterExport: TauriAssetHostCommands["appAssetHostPainterExport"];
  appAssetHostPainterOpen: TauriAssetHostCommands["appAssetHostPainterOpen"];
}

/** What the event members answer: the contract has no subscription object to hand back. */
const ipcRendererStub: void = undefined;

interface StagedEntry {
  name: string;
  size: number;
  revision: number;
}
interface StagedState {
  upserts: StagedEntry[];
  deleted: string[];
}
interface SavedStaging {
  files: StagedEntry[];
  deleted: string[];
  replacedOriginal: boolean;
}
const isTableFile = (name: string) => /^(db|unusedtables)[\\/]|\.loc$/i.test(name);

export function createTauriApi(deps: TauriApiDeps, extra: ImplementedMembers = {}): WhmmApi {
  const warned = new Set<string>();
  const warn = deps.warn ?? ((message: string) => console.warn(message));
  const noteUnavailable = (name: string, kind: ApiMemberKind) => deps.onUnavailable?.(name, kind);

  const placeholder = (name: string, kind: ApiMemberKind): unknown => {
    switch (kind) {
      case "invoke":
        return () => {
          noteUnavailable(name, kind);
          return Promise.reject(new Error(unavailableMessage(name)));
        };
      case "send":
      case "custom":
        return () => {
          noteUnavailable(name, kind);
          if (!warned.has(name)) {
            warned.add(name);
            warn(unavailableMessage(name));
          }
          return kind === "custom" ? "" : undefined;
        };
      case "on":
        return () => {
          noteUnavailable(name, kind);
          return ipcRendererStub;
        };
      case "subscribe":
        return () => {
          noteUnavailable(name, kind);
          return () => {};
        };
    }
  };

  const api: Record<string, unknown> = {};
  const localViewerDataListeners = new Set<(payload: unknown) => void>();
  const localWindowListeners = new Map<string, Set<(payload: unknown) => void>>();
  const localStagingListeners = new Map<string, Set<(...payload: unknown[]) => void>>();
  const deletedFilesByPack = new Map<string, string[]>();
  const unsavedFilesByPack = new Map<string, Array<Record<string, unknown>>>();
  const emitStaging = (channel: string, ...payload: unknown[]) => {
    for (const listener of [...(localStagingListeners.get(channel) ?? [])]) listener(...payload);
  };
  // The staged edits live in Rust. Each page holds a copy of them for its readers, brought up to date here for its
  // own changes and for the ones Rust reports (`packStagingChanged`), one change of a pack after the other.
  const stagingQueues = new Map<string, Promise<unknown>>();
  const inStagingOrder = <T>(path: string, task: () => Promise<T>): Promise<T> => {
    const run = (stagingQueues.get(path) ?? Promise.resolve()).then(task);
    const settled: Promise<unknown> = run
      .catch(() => {})
      .then(() => {
        if (stagingQueues.get(path) === settled) stagingQueues.delete(path);
      });
    stagingQueues.set(path, settled);
    return run;
  };
  const stagedKey = (file: { name?: unknown }) => normalizePackFilePathKey(String(file.name ?? ""));
  /**
   * Makes this page's copy match `state`. A file this page already holds at that revision is kept, `known` are the
   * ones it has just staged itself, staged DB and LOC files it does not have are read from the staging, and the
   * others are listed by name and size only (their readers ask for the content with `readFileFromPack`).
   */
  const applyStaging = async (
    path: string,
    state: StagedState,
    known: Array<Record<string, unknown>> = [],
    saved?: SavedStaging,
  ) => {
    let cached = new Map((unsavedFilesByPack.get(path) ?? []).map((file) => [stagedKey(file), file]));
    let deletedBefore = deletedFilesByPack.get(path) ?? [];
    let wroteOut = false;
    const asListed = (file: StagedEntry) => ({
      name: file.name,
      file_size: file.size,
      start_pos: -1,
      revision: file.revision,
    });
    if (saved?.replacedOriginal && (cached.size || deletedBefore.length)) {
      emitWindowChannel("applySavedPackData", {
        packPath: path,
        savedFileData: saved.files.map((file) => cached.get(stagedKey(file)) ?? asListed(file)),
        deletedFilePaths: saved.deleted,
      });
      cached = new Map();
      deletedBefore = [];
      wroteOut = true;
    }
    const knownByKey = new Map(known.map((file) => [stagedKey(file), file]));
    const held = (file: StagedEntry) =>
      knownByKey.get(stagedKey(file)) ??
      (cached.get(stagedKey(file))?.revision === file.revision ? cached.get(stagedKey(file)) : undefined);
    const tables = state.upserts.filter((file) => !held(file) && isTableFile(file.name)).map((file) => file.name);
    let fetched = new Map<string, Record<string, unknown>>();
    if (tables.length && deps.commands) {
      try {
        const view = (await deps.commands.appViewerStagedView(path, JSON.stringify(tables))) as {
          packedFiles?: Record<string, Record<string, unknown>>;
        };
        fetched = new Map(Object.values(view?.packedFiles ?? {}).map((file) => [stagedKey(file), file]));
      } catch (error) {
        deps.onError?.(`staged files of ${path}: ${String(error)}`);
      }
    }
    const next = state.upserts.map((file) => ({
      ...asListed(file),
      // The position tells the table view's cache one revision from the next when the size is the same.
      ...(held(file) ??
        (fetched.has(stagedKey(file)) ? { ...fetched.get(stagedKey(file)), start_pos: -file.revision } : undefined)),
      name: file.name,
      file_size: file.size,
      // A table that could not be read is asked for again with the next change.
      revision: isTableFile(file.name) && !held(file) && !fetched.has(stagedKey(file)) ? undefined : file.revision,
    }));
    if (next.length) unsavedFilesByPack.set(path, next);
    else unsavedFilesByPack.delete(path);
    if (state.deleted.length) deletedFilesByPack.set(path, state.deleted);
    else deletedFilesByPack.delete(path);
    if (wroteOut || JSON.stringify(deletedBefore) !== JSON.stringify(state.deleted))
      emitStaging("setDeletedPackFilePaths", path, state.deleted);
    if (
      wroteOut ||
      next.length !== cached.size ||
      next.some((file) => cached.get(stagedKey(file))?.revision !== file.revision)
    ) {
      emitStaging("setUnsavedPacksData", path, next);
    }
  };
  const stageOperations = async (
    commands: TauriAppCommands,
    path: string,
    operations: unknown[],
    known: Array<Record<string, unknown>> = [],
  ) => {
    const state = (await commands.appViewerPackStage(path, JSON.stringify(operations), false)) as StagedState;
    await applyStaging(path, state, known);
  };
  const readStaging = async (commands: TauriAppCommands, path: string) =>
    (await commands.appViewerPackStaging(path)) as StagedState;
  let followsStaging = false;
  const followStaging = () => {
    if (followsStaging || !deps.listenChannel) return;
    followsStaging = true;
    deps.listenChannel("packStagingChanged", (payload) => {
      const { path, files, deleted, saved } = payload as {
        path: string;
        files: StagedEntry[];
        deleted: string[];
        saved?: SavedStaging;
      };
      inStagingOrder(path, () => applyStaging(path, { upserts: files, deleted }, [], saved)).catch((error) =>
        deps.onError?.(`staged files of ${path}: ${String(error)}`),
      );
    });
  };
  const packViewGeneration = new Map<string, number>();
  const emitPackData = (payload: unknown) => {
    for (const listener of [...localViewerDataListeners]) listener(payload);
  };
  const emitWindowChannel = (channel: string, payload: unknown) => {
    for (const listener of [...(localWindowListeners.get(channel) ?? [])]) listener(payload);
  };
  for (const [name, kind] of Object.entries(API_MEMBER_KINDS) as [WhmmApiMember, ApiMemberKind][]) {
    api[name] = placeholder(name, kind);
  }

  // These callbacks take several arguments, which arrive as one array.
  const spreadMembers = new Set(["setUnsavedPacksData", "setDeletedPackFilePaths", "setDBNameToDBVersions"]);
  const channelMembers: Record<string, unknown> = {};
  for (const [member, channel] of Object.entries(WINDOW_CHANNEL_MEMBERS)) {
    channelMembers[member] = (callback: (event: never, ...payload: unknown[]) => void) => {
      const localListeners = localWindowListeners.get(channel) ?? new Set<(payload: unknown) => void>();
      localListeners.add((payload) => {
        if (spreadMembers.has(member) && Array.isArray(payload)) callback(placeholderIpcEvent, ...payload);
        else callback(placeholderIpcEvent, payload);
      });
      localWindowListeners.set(channel, localListeners);
      if (member === "setUnsavedPacksData" || member === "setDeletedPackFilePaths") {
        const listeners = localStagingListeners.get(channel) ?? new Set<(...payload: unknown[]) => void>();
        listeners.add((...payload) => callback(placeholderIpcEvent, ...payload));
        localStagingListeners.set(channel, listeners);
      }
      if (member === "setUnsavedPacksData") followStaging();
      if (deps.listenChannel)
        deps.listenChannel(channel, (payload) => {
          if (spreadMembers.has(member) && Array.isArray(payload)) callback(placeholderIpcEvent, ...payload);
          else callback(placeholderIpcEvent, payload);
        });
      else noteUnavailable(member, "on");
      return ipcRendererStub;
    };
  }
  // Rust sends a skill tree as its JSON text; the Electron preload parses it the same way.
  channelMembers.setSkillsData = (callback: (event: never, payload: unknown) => void) => {
    if (deps.listenChannel)
      deps.listenChannel("setSkillsData", (payload) =>
        callback(placeholderIpcEvent, typeof payload === "string" ? JSON.parse(payload) : payload),
      );
    else noteUnavailable("setSkillsData", "on");
    return ipcRendererStub;
  };
  channelMembers.setPacksData = (callback: (event: never, payload: unknown) => void) => {
    const listener = (payload: unknown) => callback(placeholderIpcEvent, payload);
    localViewerDataListeners.add(listener);
    return ipcRendererStub;
  };

  // Tauri registers listeners asynchronously, but the renderer registered its own synchronously: nothing may be sent
  // to Rust before every registration finished, or the first events would be lost. The two start-up sends also run in
  // order (`sendApiExists` makes Rust start sending to the main window; `readAppConfig` answers through it).
  let startup: Promise<unknown> = Promise.resolve();
  const afterListeners = (name: string, call: (commands: TauriAppCommands) => Promise<unknown>) => {
    const { commands, listenersReady } = deps;
    if (!commands) {
      noteUnavailable(name, "send");
      return;
    }
    startup = startup
      .then(() => listenersReady?.())
      .then(() => call(commands))
      .catch((error) => deps.onError?.(`${name}: ${String(error)}`));
  };
  /** Fire and forget, like `ipcRenderer.send`. */
  const send =
    <A extends unknown[]>(name: string, call: (commands: TauriAppCommands, ...args: A) => Promise<unknown>) =>
    (...args: A) => {
      const { commands } = deps;
      if (!commands) {
        noteUnavailable(name, "send");
        return;
      }
      call(commands, ...args).catch((error) => deps.onError?.(`${name}: ${String(error)}`));
    };
  const invoke =
    <A extends unknown[], R>(name: string, call: (commands: TauriAppCommands, ...args: A) => Promise<R>) =>
    (...args: A): Promise<R> => {
      const { commands } = deps;
      if (!commands) {
        noteUnavailable(name, "invoke");
        return Promise.reject(new Error(unavailableMessage(name)));
      }
      return call(commands, ...args);
    };
  const requestPackView = async (path: string, table: Parameters<WhmmApi["getPackData"]>[1], getLocs: boolean) => {
    const { commands } = deps;
    if (!commands) {
      noteUnavailable(getLocs ? "getPackDataWithLocs" : "getPackData", "send");
      return;
    }
    const selector = table
      ? JSON.stringify({
          kind: "table",
          dbName: table.dbName,
          dbSubname: table.dbSubname,
          ...(table.dbFolder !== undefined ? { dbFolder: table.dbFolder } : {}),
        })
      : null;
    const key = JSON.stringify([path, selector, getLocs]);
    const generation = (packViewGeneration.get(key) ?? 0) + 1;
    packViewGeneration.set(key, generation);
    try {
      await deps.listenersReady?.();
      emitWindowChannel("viewerPackLoadFailed", { packPath: path });
      const result = await commands.appViewerPackView(path, selector, getLocs);
      // The staged files come first, so no reader shows the disk file in their place. Asked for here too, because a
      // page can open a pack whose edits it was never told about (a viewer window opened again).
      await inStagingOrder(path, async () => applyStaging(path, await readStaging(commands, path))).catch((error) =>
        deps.onError?.(`staged files of ${path}: ${String(error)}`),
      );
      if (packViewGeneration.get(key) === generation && result !== null) emitPackData([result]);
    } catch (error) {
      deps.onError?.(`${getLocs ? "getPackDataWithLocs" : "getPackData"}: ${String(error)}`);
      if (packViewGeneration.get(key) !== generation) return;
      // Not held after all: opening it again reads it again.
      if (!table) openViewerPacks.delete(path);
      emitWindowChannel("viewerPackLoadFailed", {
        packPath: path,
        error: error instanceof Error ? error.message : String(error),
      });
    }
  };
  // Rust only names the pack the viewer is to open; Electron's main process also pushes its data, so ask for it here. Once
  // per pack this page holds open: a reselected pack is not read again, a new or reloaded page reads all of them.
  const openViewerPacks = new Set<string>();
  const subscribeOpenModInViewer = channelMembers.openModInViewer as (
    callback: (event: never, path: string) => void,
  ) => unknown;
  channelMembers.openModInViewer = (callback: (event: never, path: string) => void) =>
    subscribeOpenModInViewer((event, path) => {
      callback(event, path);
      if (openViewerPacks.has(path)) return;
      openViewerPacks.add(path);
      void requestPackView(path, undefined, false);
    });
  /**
   * The answer of a member: Rust sends its JSON text as the response body unchanged, so `invoke` already resolves to the parsed
   * value. A command that rejects answers `{ success: false, error }` as the Electron handlers do.
   */
  const parseMember = async (call: () => Promise<unknown>): Promise<never> => {
    try {
      return (await call()) as never;
    } catch (error) {
      return logFailure(error) as never;
    }
  };
  const logFailure = (error: unknown) => ({
    success: false,
    error: error instanceof Error ? error.message : String(error),
  });
  /** A subscription member over a legacy window channel; the remover is the one `ipcRenderer.removeListener` gave. */
  const subscribeChannel = (member: string, channel: string, callback: (payload: unknown) => void) => {
    if (!deps.listenChannel) {
      noteUnavailable(member, "subscribe");
      return () => ipcRendererStub;
    }
    const off = deps.listenChannel(channel, callback);
    return () => {
      off();
      return ipcRendererStub;
    };
  };
  const subscribeBackendEvent = (member: string, eventName: string, callback: (payload: string) => void) => {
    const off = deps.subscribeBackendEvents((name, payload) => {
      if (name === eventName) callback(payload);
    });
    return () => {
      off();
      return ipcRendererStub;
    };
  };
  /** What the renderer's `ConfigSavePayload` sends Rust: the settings and the mod lists it keeps as `allMods`/`enabledMods`. */
  const settingsJson = (payload: ConfigSavePayload) =>
    JSON.stringify({ currentGame: payload.currentGame, config: payload.config, mods: payload.mods });

  let activeDbCloneRequestId: string | undefined;
  let dbCloneCancelRequested = false;
  const dbCloneProgressCallbacks = new Set<(progress: DBDuplicationProgress) => void>();
  let activeCompressionRequestId: string | undefined;
  let compressionCanceled = false;
  const compressionProgressCallbacks = new Set<(progress: CompressionAnalysisProgress) => void>();
  const compressionErrorResult = (message: string, requestedPackCount: number): CompressionAnalysisResult => {
    const methods = { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 };
    const bytes = { NONE: 0, LZ4: 0, ZSTD: 0, UNKNOWN: 0 };
    return {
      status: "error",
      packs: [],
      requestedPackCount,
      error: message,
      overall: {
        currentSize: 0,
        projectedSize: 0,
        bytesSaved: 0,
        wholePackPercentSaved: 0,
        projectedSizeIncludingRigidModelV2: 0,
        wholePackPercentSavedIncludingRigidModelV2: 0,
        packCount: requestedPackCount,
        analyzedPackCount: 0,
        testedCount: 0,
        skippedCount: 0,
        errorCount: 1,
        acceptedCount: 0,
        sampledRejectedCount: 0,
        existing: {
          NONE: { count: 0, storedBytes: 0 },
          LZ4: { count: 0, storedBytes: 0 },
          ZSTD: { count: 0, storedBytes: 0 },
          UNKNOWN: { count: 0, storedBytes: 0 },
        },
        existingCounts: methods,
        existingStoredBytes: bytes,
      },
    };
  };
  const dbCloneProgressListener =
    (requestId: string, report: (progress: DBDuplicationProgress) => void) => (name: string, payloadJson: string) => {
      if (name !== "db_clone_progress") return;
      let progress: DbCloneProgress;
      try {
        progress = JSON.parse(payloadJson) as DbCloneProgress;
      } catch {
        return;
      }
      if (progress.requestId !== requestId) return;
      report({
        stage: progress.stage as DBDuplicationStage,
        message: progress.message ?? undefined,
        current: progress.current ?? undefined,
        total: progress.total ?? undefined,
      });
    };
  const dbCloneTimestamp = () => {
    const now = new Date();
    const two = (value: number) => String(value).padStart(2, "0");
    return `${two(now.getDate())}${two(now.getMonth() + 1)}${two(now.getFullYear() % 100)}_${two(now.getHours())}${two(now.getMinutes())}${two(now.getSeconds())}`;
  };

  /** A save: the payload as JSON text and the shell's clock; a command that fails answers `{success:false, error}`. */
  const saveMember = async (call: (dataJson: string, nowMs: number) => Promise<unknown>, data: unknown) =>
    (await parseMember(() => call(JSON.stringify(data), Date.now()))) as never;
  /** Enabled mods go to the app state first: the Skills and Technology reads without a mod list use them. */
  const enabledSorted = async (commands: TauriAppCommands, mods: Mod[]) => {
    const enabled = mods.filter((mod) => mod.isEnabled);
    await commands.appSetEnabledMods(JSON.stringify(enabled));
    return toSortedModArgs(enabled);
  };
  const ready = (name: string) => () => afterListeners(name, (commands) => commands.appTreeWindowReady());

  type AssetHostMember = keyof ReturnType<typeof createTauriAssetHostMembers>;
  const assetHost = <K extends AssetHostMember>(name: K) =>
    invoke(name, (commands, ...args: unknown[]) => {
      const members = createTauriAssetHostMembers({ commands, listenersReady: deps.listenersReady });
      return (members[name] as (...values: unknown[]) => Promise<unknown>)(...args);
    }) as unknown as WhmmApi[K];

  const implemented: ImplementedMembers = {
    startWh3AssetHost: assetHost("startWh3AssetHost"),
    stopWh3AssetHost: assetHost("stopWh3AssetHost"),
    respondWh3AssetHostDecision: assetHost("respondWh3AssetHostDecision"),
    exportVisualsModel: assetHost("exportVisualsModel"),
    exportVisualsModelAnimations: assetHost("exportVisualsModelAnimations"),
    exportVisualsModelBatch: assetHost("exportVisualsModelBatch"),
    getVisualsModelAnimationCatalog: assetHost("getVisualsModelAnimationCatalog"),
    reportVisualsModelPreviewTiming: assetHost("reportVisualsModelPreviewTiming"),
    releaseVisualsModelPreview: assetHost("releaseVisualsModelPreview"),
    getUnitPainterFactionMaskBindings: assetHost("getUnitPainterFactionMaskBindings"),
    exportUnitPainterTextures: assetHost("exportUnitPainterTextures"),
    openUnitPainterProject: assetHost("openUnitPainterProject"),
    onWh3AssetHostDecisionRequest: (callback: (event: never, request: never) => void) =>
      subscribeChannel("onWh3AssetHostDecisionRequest", "wh3AssetHostDecisionRequest", (request) =>
        callback(placeholderIpcEvent, request as never),
      ),
    onWh3AssetHostDecisionCancelled: (callback: (event: never, value: never) => void) =>
      subscribeChannel("onWh3AssetHostDecisionCancelled", "wh3AssetHostDecisionCancelled", (value) =>
        callback(placeholderIpcEvent, value as never),
      ),
    onWh3AssetHostReset: (callback: () => void) =>
      subscribeChannel("onWh3AssetHostReset", "wh3AssetHostReset", () => callback()),
    ...(channelMembers as ImplementedMembers),
    skillsAreReady: ready("skillsAreReady"),
    techTreesAreReady: ready("techTreesAreReady"),
    requestOpenSkillsWindow: send("requestOpenSkillsWindow", async (commands, mods: Mod[]) =>
      commands.appRequestOpenSkillsWindow(await enabledSorted(commands, mods)),
    ),
    requestSkillsData: send("requestSkillsData", async (commands, mods: Mod[]) =>
      commands.appSkillsRequestData(await enabledSorted(commands, mods)),
    ),
    requestOpenTechTreesWindow: send("requestOpenTechTreesWindow", (commands) =>
      commands.appRequestOpenTechTreesWindow(),
    ),
    getSkillsForSubtype: send(
      "getSkillsForSubtype",
      (commands, subtype: string, subtypeIndex: number, requestId?: string) =>
        commands.appSkillsForSubtype({ subtype, subtypeIndex, requestId }),
    ),
    prefetchSkillsForSubtype: invoke(
      "prefetchSkillsForSubtype",
      async (commands, subtype: string, subtypeIndex: number) => {
        try {
          return ((await commands.appSkillsPrefetch({ subtype, subtypeIndex })) ?? undefined) as never;
        } catch {
          return undefined;
        }
      },
    ),
    setSkillsSelection: send("setSkillsSelection", (commands, subtype: string, subtypeIndex: number) =>
      commands.appSkillsSetSelection({ subtype, subtypeIndex }),
    ),
    createNewSkillTree: send("createNewSkillTree", (commands, subtype: string) =>
      commands.appSkillsCreateTree({ subtype }),
    ),
    getSkillsEditorData: invoke(
      "getSkillsEditorData",
      async (commands) => ((await commands.appSkillsEditorData()) ?? undefined) as never,
    ),
    saveSkillsPack: invoke("saveSkillsPack", (commands, data: unknown) => saveMember(commands.appSaveSkillsPack, data)),
    saveSkillsChanges: invoke("saveSkillsChanges", (commands, data: unknown) =>
      saveMember(commands.appSaveSkillsChanges, data),
    ),
    getTechnologyNodeSets: invoke(
      "getTechnologyNodeSets",
      async (commands) => ((await commands.appTechNodeSets({})) ?? []) as never,
    ),
    getTechnologyTree: invoke(
      "getTechnologyTree",
      async (commands, setKey: string) => ((await commands.appTechTree({ setKey })) ?? undefined) as never,
    ),
    getTechnologyModelKey: invoke(
      "getTechnologyModelKey",
      async (commands) => (await commands.appTechModelKey({})) ?? undefined,
    ),
    getTechnologyCatalog: invoke(
      "getTechnologyCatalog",
      async (commands) => ((await commands.appTechCatalog({})) ?? undefined) as never,
    ),
    saveTechnologyPack: invoke("saveTechnologyPack", (commands, data: unknown) =>
      saveMember((dataJson, nowMs) => commands.appSaveTechnologyPack(dataJson, nowMs, null), data),
    ),
    saveTechnologyChanges: invoke("saveTechnologyChanges", (commands, data: unknown) =>
      saveMember((dataJson, nowMs) => commands.appSaveTechnologyChanges(dataJson, nowMs, null), data),
    ),
    startGame: (...args: Parameters<WhmmApi["startGame"]>) => {
      const [mods, _areModsInOrder, options, saveName] = args;
      const staged = options?.workshopModStagingMode === "copy" || options?.workshopModStagingMode === "symlink";
      const runId = staged
        ? (globalThis.crypto?.randomUUID?.() ?? `tauri-${Date.now()}-${Math.random().toString(16).slice(2)}`)
        : undefined;
      afterListeners("startGame", (commands) =>
        commands.appStartGame(
          JSON.stringify({
            mods,
            options,
            saveName,
            runId,
            senderId: "tauri-main",
            externalStagingRun: false,
            utcOffsetMinutes: -new Date().getTimezoneOffset(),
          }),
        ),
      );
      return runId;
    },
    terminateGame: send("terminateGame", (commands) => commands.appTerminateGame()),
    getWorkshopModStagingInfo: invoke(
      "getWorkshopModStagingInfo",
      async (commands) =>
        (await parseMember(() => commands.appGetWorkshopStagingInfo())) as Awaited<
          ReturnType<WhmmApi["getWorkshopModStagingInfo"]>
        >,
    ),
    clearWorkshopModStaging: invoke(
      "clearWorkshopModStaging",
      async (commands) =>
        (await parseMember(() => commands.appClearWorkshopStaging())) as Awaited<
          ReturnType<WhmmApi["clearWorkshopModStaging"]>
        >,
    ),
    cancelWorkshopModStaging: send("cancelWorkshopModStaging", (commands, runId?: string) =>
      commands.appCancelWorkshopStaging(JSON.stringify({ runId, senderId: "tauri-main" })),
    ),
    skipWorkshopModOptimization: send("skipWorkshopModOptimization", (commands, runId?: string) =>
      commands.appSkipWorkshopOptimization(JSON.stringify({ runId, senderId: "tauri-main" })),
    ),
    getWorkshopOptimizerCacheInfo: invoke(
      "getWorkshopOptimizerCacheInfo",
      async (commands) =>
        (await parseMember(() => commands.appWorkshopOptimizerCacheInfo())) as Awaited<
          ReturnType<WhmmApi["getWorkshopOptimizerCacheInfo"]>
        >,
    ),
    updateWorkshopOptimizerBackground: send(
      "updateWorkshopOptimizerBackground",
      async (commands, enabledMods, settings) => {
        await commands.appSetEnabledMods(JSON.stringify(enabledMods));
        return commands.appWorkshopOptimizerUpdate(
          JSON.stringify(settings.optimizerOptions),
          settings.compressRigidModels,
          settings.optimize,
          settings.workshopModStagingMode,
        );
      },
    ),
    getWorkshopOptimizerBackgroundStatus: invoke("getWorkshopOptimizerBackgroundStatus", async (commands) => {
      const result = (await commands.appWorkshopOptimizerStatus()) as {
        status?: Awaited<ReturnType<WhmmApi["getWorkshopOptimizerBackgroundStatus"]>>;
      };
      return result.status;
    }),
    cancelWorkshopOptimizerBackground: send("cancelWorkshopOptimizerBackground", (commands) =>
      commands.appWorkshopOptimizerCancel(),
    ),
    runWorkshopOptimizerBackgroundNow: send("runWorkshopOptimizerBackgroundNow", (commands) =>
      commands.appWorkshopOptimizerRunNow(),
    ),
    onWorkshopOptimizerBackgroundStatus: (callback) =>
      subscribeBackendEvent(
        "onWorkshopOptimizerBackgroundStatus",
        "workshop_optimizer_background_status",
        (payload) => {
          callback(placeholderIpcEvent, JSON.parse(payload));
        },
      ),
    onWorkshopOptimizerLastRun: (callback) =>
      subscribeChannel("onWorkshopOptimizerLastRun", "workshopOptimizerLastRun", (payload) =>
        callback(placeholderIpcEvent, String(payload)),
      ),
    clearWorkshopOptimizerCache: invoke(
      "clearWorkshopOptimizerCache",
      async (commands, options?: { stopBackground?: boolean }) =>
        (await parseMember(() => commands.appWorkshopOptimizerClearCache(Boolean(options?.stopBackground)))) as Awaited<
          ReturnType<WhmmApi["clearWorkshopOptimizerCache"]>
        >,
    ),
    getWorkshopOptimizerRunReport: invoke("getWorkshopOptimizerRunReport", async (commands) => {
      const report = await commands.appWorkshopOptimizerReport();
      return report ? (JSON.parse(report) as Awaited<ReturnType<WhmmApi["getWorkshopOptimizerRunReport"]>>) : undefined;
    }),
    onWorkshopOptimizerRunReport: (callback) =>
      subscribeBackendEvent("onWorkshopOptimizerRunReport", "workshop_optimizer_run_report", (event) => {
        const payload = JSON.parse(event) as { reportJson?: string };
        if (payload.reportJson) callback(placeholderIpcEvent, JSON.parse(payload.reportJson));
      }),
    startVisualAssetCheck: invoke("startVisualAssetCheck", async (commands, mod, enabledMods) => {
      const ordered = sortByNameAndLoadOrder((enabledMods ?? []).filter((item) => /\.pack$/i.test(item.path)));
      const dependencyPaths = dependencyRelatedMods(mod, ordered).map((item) => item.path);
      const result = await commands.appVisualCheckStart(mod.name, mod.path, JSON.stringify(dependencyPaths));
      const validCodes = new Set(["BUSY", "NOT_A_PACK", "NO_GAME", "HOST_MISSING"]);
      return {
        success: result.success,
        ...(result.code && validCodes.has(result.code)
          ? { code: result.code as "BUSY" | "NOT_A_PACK" | "NO_GAME" | "HOST_MISSING" }
          : {}),
      };
    }),
    cancelVisualAssetCheck: send("cancelVisualAssetCheck", (commands) => commands.appVisualCheckCancel()),
    getVisualAssetCheckState: invoke(
      "getVisualAssetCheckState",
      async (commands) =>
        (await commands.appVisualCheckState()).state as Awaited<ReturnType<WhmmApi["getVisualAssetCheckState"]>>,
    ),
    onVisualAssetCheckState: (callback) =>
      subscribeBackendEvent("onVisualAssetCheckState", "visual_asset_check_state", (event) => {
        const payload = JSON.parse(event) as { state: Awaited<ReturnType<WhmmApi["getVisualAssetCheckState"]>> };
        callback(placeholderIpcEvent, payload.state);
      }),
    onWorkshopModStagingProgress: (callback) =>
      subscribeChannel("onWorkshopModStagingProgress", "workshopModStagingProgress", (payload) =>
        callback(placeholderIpcEvent, payload as Parameters<Parameters<WhmmApi["onWorkshopModStagingProgress"]>[0]>[1]),
      ),
    openWorkshopOptimizerReport: invoke(
      "openWorkshopOptimizerReport",
      async (commands, modName: string) =>
        (await parseMember(() => commands.appOpenWorkshopOptimizerReport(modName))) as Awaited<
          ReturnType<WhmmApi["openWorkshopOptimizerReport"]>
        >,
    ),
    openVisualAssetCheckReport: invoke("openVisualAssetCheckReport", async (commands) => {
      try {
        const state = (await commands.appVisualCheckState()).state as {
          state: string;
          report?: { reportPath?: string };
        };
        if (state.state !== "done" || !state.report?.reportPath)
          return { success: false, error: "The report file no longer exists." };
        await commands.appOpenPath(state.report.reportPath, false);
        return { success: true };
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    showVisualAssetCheckReportInFolder: invoke("showVisualAssetCheckReportInFolder", async (commands) => {
      try {
        const state = (await commands.appVisualCheckState()).state as {
          state: string;
          report?: { reportPath?: string };
        };
        if (state.state !== "done" || !state.report?.reportPath)
          return { success: false, error: "The report file no longer exists." };
        await commands.appOpenPath(state.report.reportPath, true);
        return { success: true };
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    saveVisualAssetCheckReport: invoke("saveVisualAssetCheckReport", async (commands) => {
      try {
        const reportText = await commands.appVisualCheckReportText();
        if (!reportText) return { success: false, error: "The report file no longer exists." };
        // Offered under the report's own name, as Electron does.
        const state = (await commands.appVisualCheckState()).state as { report?: { reportPath?: string } };
        const fileName = state.report?.reportPath?.split(/[\\/]/).pop() || "visual-asset-check.txt";
        const result = await commands.appExportCompatReport(reportText, fileName);
        return result;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    viewerIsReady: send("viewerIsReady", async (commands) => {
      // The schema and the game follow as events; the listeners must be there first.
      await deps.listenersReady?.();
      return commands.appViewerReady();
    }),
    copyToData: send("copyToData", (commands, paths?: string[]) => commands.appCopyToData(paths ?? null)),
    copyToDataAsSymbolicLink: send("copyToDataAsSymbolicLink", (commands, paths?: string[]) =>
      commands.appCopyToDataAsSymbolicLink(paths ?? null),
    ),
    copyModToData: send("copyModToData", (commands, path: string) => commands.appCopyModToData(path)),
    cleanData: send("cleanData", (commands) => commands.appCleanData()),
    cleanSymbolicLinksInData: send("cleanSymbolicLinksInData", (commands) => commands.appCleanSymbolicLinksInData()),
    deletePack: send("deletePack", (commands, mod: Mod) => commands.appDeletePack(mod.path)),
    fakeUpdatePack: send("fakeUpdatePack", (commands, mod: Mod) => commands.appFakeUpdatePack(mod.path, mod.name)),
    makePackBackup: send("makePackBackup", (commands, mod: Mod) => commands.appMakePackBackup(mod.path, mod.name)),
    copyModsToNewCustomFolder: invoke(
      "copyModsToNewCustomFolder",
      async (commands, data: Parameters<WhmmApi["copyModsToNewCustomFolder"]>[0]) =>
        (await commands.appCopyModsToNewCustomFolder(data.destinationPath, data.modPaths, data.overwrite)) as Awaited<
          ReturnType<WhmmApi["copyModsToNewCustomFolder"]>
        >,
    ),
    syncWorkshopModsToCustomFolder: invoke(
      "syncWorkshopModsToCustomFolder",
      async (commands, data: Parameters<WhmmApi["syncWorkshopModsToCustomFolder"]>[0]) =>
        (await commands.appSyncWorkshopModsToCustomFolder(
          data.customSourceId,
          data.enabledWorkshopModNames,
        )) as Awaited<ReturnType<WhmmApi["syncWorkshopModsToCustomFolder"]>>,
    ),
    requestOpenModInViewer: send("requestOpenModInViewer", (commands, path: string, target: ViewerTarget = "shared") =>
      commands.appRequestOpenViewer(path, target),
    ),
    viewerClosedPack: send("viewerClosedPack", (commands, path: string) => {
      openViewerPacks.delete(path);
      return commands.appViewerClosePack(path);
    }),
    setViewerActivePack: send("setViewerActivePack", (commands, path: string) => commands.appViewerOpenPack(path)),
    getPackData: (path: string, table?: Parameters<WhmmApi["getPackData"]>[1]) => requestPackView(path, table, false),
    getPackDataWithLocs: (path: string, table?: Parameters<WhmmApi["getPackDataWithLocs"]>[1]) =>
      requestPackView(path, table, true),
    reloadPackForViewer: invoke("reloadPackForViewer", async (commands, path: string) => {
      try {
        return (await commands.appViewerReloadPack(path)) as Awaited<ReturnType<WhmmApi["reloadPackForViewer"]>>;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    readFileFromPack: invoke("readFileFromPack", async (commands, path: string, fileName: string) => {
      try {
        const viewerKind = getPackedFileViewerKind(fileName);
        if (!viewerKind) return { success: false, error: "Unsupported file type" };
        const result = (await commands.appViewerReadFile(
          path,
          fileName,
          viewerKind === "image",
          viewerKind === "image",
        )) as { found?: boolean; text?: string; base64?: string; mimeType?: string };
        if (!result.found) return { success: false, error: `File "${fileName}" not found in pack` };
        if (viewerKind === "image") {
          if (!result.base64) return { success: false, error: "Image data is unavailable" };
          return { success: true, base64: result.base64, mimeType: result.mimeType || getPackedFileMimeType(fileName) };
        }
        if (result.text === undefined) return { success: false, error: "File has no readable content" };
        return { success: true, text: result.text };
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    getPackRowsForSave: invoke(
      "getPackRowsForSave",
      async (commands, path: string, tables: string[], includeLocs: boolean) =>
        (await commands.appViewerRowsForSave(path, tables, includeLocs)) as Awaited<
          ReturnType<WhmmApi["getPackRowsForSave"]>
        >,
    ),
    saveDBTableEdits: invoke(
      "saveDBTableEdits",
      async (commands, path: string, packedFile: Parameters<WhmmApi["saveDBTableEdits"]>[1]) => {
        try {
          if (packedFile.readOnly || packedFile.parseError || !packedFile.schemaFields || !packedFile.tableSchema) {
            return { success: false, error: `Cannot save unreadable DB table "${packedFile.name}"` };
          }
          const isLoc = packedFile.name.toLowerCase().endsWith(".loc");
          const operation = {
            kind: isLoc ? "upsertLoc" : "upsertDb",
            name: packedFile.name,
            schemaFields: packedFile.schemaFields,
            tableSchema: packedFile.tableSchema,
            ...(!isLoc
              ? { version: packedFile.version ?? null, dbPreamble: Array.from(packedFile.dbPreamble ?? []) }
              : {}),
          };
          await inStagingOrder(path, () =>
            stageOperations(commands, path, [operation], [packedFile as unknown as Record<string, unknown>]),
          );
          return { success: true };
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
    saveTextPackedFileEdits: invoke(
      "saveTextPackedFileEdits",
      async (commands, path: string, filePath: string, text: string) => {
        try {
          await inStagingOrder(path, () =>
            stageOperations(
              commands,
              path,
              [{ kind: "upsertText", name: filePath, text }],
              [{ name: filePath, start_pos: -1, text }],
            ),
          );
          return { success: true };
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
    deletePackedFiles: invoke("deletePackedFiles", async (commands, path: string, filePaths: string[]) =>
      inStagingOrder(path, async () => {
        try {
          if (!path || !Array.isArray(filePaths))
            return { success: false, error: "A pack and file path list are required" };
          const names = [...new Set(filePaths.map(normalizePackFilePath).filter(Boolean))];
          // The answer names what the pack and the staging call these files, so the tree drops the right entries.
          const existing = await commands.appViewerPackFiles(path).catch(() => [] as string[]);
          const staged = (await readStaging(commands, path)).upserts.map((file) => file.name);
          const known = new Map([...staged, ...existing].map((name) => [normalizePackFilePathKey(name), name]));
          const removedPaths = [...new Set(names.map(normalizePackFilePathKey))]
            .map((key) => known.get(key))
            .filter((name): name is string => name !== undefined);
          await stageOperations(
            commands,
            path,
            names.map((name) => ({ kind: "delete", name })),
          );
          return { success: true, removedPaths };
        } catch (error) {
          return { success: false, error: String(error) };
        }
      }),
    ),
    renamePackedFilesInPack: invoke(
      "renamePackedFilesInPack",
      async (commands, path: string, entries: Parameters<WhmmApi["renamePackedFilesInPack"]>[1]) =>
        inStagingOrder(path, async () => {
          try {
            if (!path || !Array.isArray(entries) || entries.length === 0) {
              return { success: false, error: "A pack and at least one rename entry are required" };
            }
            const existing = await commands.appViewerPackFiles(path);
            const staging = await readStaging(commands, path);
            const stagedFiles = staging.upserts;
            const deletedKeys = new Set(staging.deleted.map(normalizePackFilePathKey));
            const packNames = new Map(
              existing
                .filter((name) => !deletedKeys.has(normalizePackFilePathKey(name)))
                .map((name) => [normalizePackFilePathKey(name), name]),
            );
            const stagedNames = new Map(stagedFiles.map((file) => [normalizePackFilePathKey(file.name), file.name]));
            const sourceKeys = new Set<string>();
            const destinationKeys = new Set<string>();
            for (const entry of entries) {
              const originalPath = normalizePackFilePath(entry.originalPath);
              const newPath = normalizePackFilePath(entry.newPath);
              const originalKey = normalizePackFilePathKey(originalPath);
              const destinationKey = normalizePackFilePathKey(newPath);
              if (!originalPath || !newPath || hasParentSegment(newPath)) {
                return { success: false, error: `Invalid rename path: ${entry.originalPath} → ${entry.newPath}` };
              }
              if (sourceKeys.has(originalKey))
                return { success: false, error: `The source file is listed more than once: ${originalPath}` };
              if (destinationKeys.has(destinationKey))
                return { success: false, error: `Multiple files would be written to ${newPath}` };
              if (!stagedNames.has(originalKey) && !packNames.has(originalKey)) {
                return { success: false, error: `Could not find "${originalPath}" in the pack` };
              }
              // A destination occupied by another selected source is allowed: that source is removed in the same operation.
              if (
                (packNames.has(destinationKey) || stagedNames.has(destinationKey)) &&
                !entries.some((candidate) => normalizePackFilePathKey(candidate.originalPath) === destinationKey)
              ) {
                return { success: false, error: `The destination already exists: ${newPath}` };
              }
              sourceKeys.add(originalKey);
              destinationKeys.add(destinationKey);
            }
            const storedName = (key: string) => stagedNames.get(key) ?? packNames.get(key) ?? key;
            const sources = entries.map((entry) => storedName(normalizePackFilePathKey(entry.originalPath)));
            const destinations = entries.map((entry) => normalizePackFilePath(entry.newPath));
            // The content is read from the staging (or the pack), so it is the current one whatever this page holds.
            const operationsForDestinations: Array<Record<string, unknown>> = [];
            const outputSnapshots: Array<Record<string, unknown>> = [];
            const heldFiles = new Map((unsavedFilesByPack.get(path) ?? []).map((file) => [stagedKey(file), file]));
            for (let i = 0; i < sources.length; i++) {
              const result = (await commands.appViewerReadFile(path, sources[i], true, false)) as {
                found?: boolean;
                bytesBase64?: string;
              };
              if (!result.found || result.bytesBase64 == null)
                return { success: false, error: `Could not read "${sources[i]}" for rename` };
              operationsForDestinations.push({
                kind: "upsertBytes",
                name: destinations[i],
                bytesBase64: result.bytesBase64,
              });
              const held = heldFiles.get(normalizePackFilePathKey(sources[i]));
              const listed = stagedFiles.find((file) => stagedKey(file) === normalizePackFilePathKey(sources[i]));
              if (held && held.revision === listed?.revision) outputSnapshots.push({ ...held, name: destinations[i] });
            }
            // Delete every source first, then upsert every destination. This preserves swaps and
            // case-only renames under Rust's sequential overlay operations.
            const operations = [...sources.map((name) => ({ kind: "delete", name })), ...operationsForDestinations];
            await stageOperations(commands, path, operations, outputSnapshots);
            return { success: true, removedPaths: sources };
          } catch (error) {
            return { success: false, error: String(error) };
          }
        }),
    ),
    copyPackedFileToPack: invoke(
      "copyPackedFileToPack",
      async (
        commands,
        sourcePackPath: string,
        filePath: string,
        targetPackPath: string,
        overwriteExisting = false,
        destinationFilePath?: string,
      ) => {
        try {
          if (!sourcePackPath || !filePath || !targetPackPath)
            return { success: false, error: "A source pack, file, and target pack are required" };
          if (sourcePackPath.replaceAll("/", "\\").toLowerCase() === targetPackPath.replaceAll("/", "\\").toLowerCase())
            return { success: false, error: "The destination must be a different pack" };
          const sourceName = normalizePackFilePath(filePath);
          const targetName = normalizePackFilePath(destinationFilePath || sourceName);
          if (!sourceName || !targetName || hasParentSegment(targetName))
            return { success: false, error: "Invalid packed-file path" };
          const names = await commands.appViewerPackFiles(targetPackPath);
          const targetStaging = await readStaging(commands, targetPackPath);
          const targetDeletedKeys = new Set(targetStaging.deleted.map(normalizePackFilePathKey));
          const visibleNames = [...names, ...targetStaging.upserts.map((file) => file.name)].filter(
            (name) => !targetDeletedKeys.has(normalizePackFilePathKey(name)),
          );
          const targetExists = visibleNames.some(
            (name) => normalizePackFilePathKey(name) === normalizePackFilePathKey(targetName),
          );
          const sourceTable = parseDBTablePath(sourceName);
          if (
            sourceTable &&
            !overwriteExisting &&
            (sourceTable.dbFolder === DEFAULT_DB_TABLE_ROOT || sourceTable.dbFolder === UNUSED_DB_TABLE_ROOT)
          ) {
            // The table the copy would sit beside: the chosen destination's, else the source's own.
            const tableName = destinationFilePath ? parseDBTablePath(targetName)?.dbName : sourceTable.dbName;
            if (
              tableName &&
              visibleNames.some((name) => parseDBTablePath(name)?.dbName.toLowerCase() === tableName.toLowerCase())
            ) {
              return destinationFilePath
                ? {
                    success: false,
                    targetPackPath,
                    filePath: targetName,
                    error: `The destination already contains a table named "${tableName}"`,
                  }
                : { success: false, tableNameRequired: true, targetPackPath, filePath: sourceName, tableName };
            }
          }
          if (targetExists && !overwriteExisting)
            return { success: false, overwriteRequired: true, targetPackPath, filePath: targetName };
          const read = (await commands.appViewerReadFile(sourcePackPath, sourceName, true, false)) as {
            found?: boolean;
            bytesBase64?: string;
          };
          if (!read.found || read.bytesBase64 == null)
            return { success: false, error: `File "${sourceName}" not found in pack` };
          await inStagingOrder(targetPackPath, () =>
            stageOperations(commands, targetPackPath, [
              { kind: "upsertBytes", name: targetName, bytesBase64: read.bytesBase64 },
            ]),
          );
          return { success: true, targetPackPath, filePath: targetName };
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
    savePackWithUnsavedFiles: invoke("savePackWithUnsavedFiles", async (commands, path: string) =>
      inStagingOrder(path, async () => {
        try {
          const { upserts, deleted } = await readStaging(commands, path);
          const result = (await commands.appViewerPackSave(path)) as Awaited<
            ReturnType<WhmmApi["savePackWithUnsavedFiles"]>
          >;
          if (result.success) {
            await applyStaging(path, { upserts: [], deleted: [] }, [], {
              files: upserts,
              deleted,
              replacedOriginal: !!result.replacedOriginal,
            });
          }
          return result;
        } catch (error) {
          return { success: false, error: String(error) };
        }
      }),
    ),
    savePackAsWithUnsavedFiles: invoke(
      "savePackAsWithUnsavedFiles",
      async (commands, path: string, newPackName: string, newPackDirectory: string, overwriteExisting = false) =>
        inStagingOrder(path, async () => {
          try {
            const result = (await commands.appViewerPackSaveAs(
              path,
              newPackName,
              newPackDirectory,
              overwriteExisting,
            )) as Awaited<ReturnType<WhmmApi["savePackAsWithUnsavedFiles"]>>;
            // A same-pack copy of an unchanged pack leaves the staging as it was, so ask.
            if (result.success) await applyStaging(path, await readStaging(commands, path));
            return result;
          } catch (error) {
            return { success: false, error: String(error) };
          }
        }),
    ),
    createNewPack: invoke(
      "createNewPack",
      async (commands, packName: string, packDirectory: string) =>
        (await commands.appViewerCreateEmptyPack(packName, packDirectory)) as Awaited<
          ReturnType<WhmmApi["createNewPack"]>
        >,
    ),
    exportPackedFilesToDirectory: invoke(
      "exportPackedFilesToDirectory",
      async (commands, path: string, directory: string, files: string[] | "all") =>
        (await commands.appViewerExportFiles(path, directory, JSON.stringify(files))) as Awaited<
          ReturnType<WhmmApi["exportPackedFilesToDirectory"]>
        >,
    ),
    planPackImportFromDisk: invoke(
      "planPackImportFromDisk",
      async (
        commands,
        path: string,
        sources: Parameters<WhmmApi["planPackImportFromDisk"]>[1],
        targetFolder: string,
      ) => {
        try {
          const unsaved = (await readStaging(commands, path)).upserts.map((file) => file.name);
          return (await commands.appViewerImportPlan(
            path,
            JSON.stringify(sources),
            targetFolder,
            JSON.stringify(unsaved),
          )) as Awaited<ReturnType<WhmmApi["planPackImportFromDisk"]>>;
        } catch (error) {
          return { items: [], errors: [{ diskPath: "", message: String(error) }] };
        }
      },
    ),
    applyPackImportFromDisk: invoke(
      "applyPackImportFromDisk",
      async (commands, path: string, items: Parameters<WhmmApi["applyPackImportFromDisk"]>[1]) =>
        inStagingOrder(path, async () => {
          try {
            const result = (await commands.appViewerApplyImport(path, JSON.stringify(items))) as Awaited<
              ReturnType<WhmmApi["applyPackImportFromDisk"]>
            >;
            await applyStaging(path, await readStaging(commands, path));
            return result;
          } catch (error) {
            return { success: false, importedCount: 0, errors: [{ diskPath: "", message: String(error) }] };
          }
        }),
    ),
    getViewerPackCatalog: invoke("getViewerPackCatalog", async (commands) => {
      try {
        return (await commands.appViewerPackCatalog()) as Awaited<ReturnType<WhmmApi["getViewerPackCatalog"]>>;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    sendApiExists: () => afterListeners("sendApiExists", (commands) => commands.appSendApiExists()),
    readAppConfig: () => afterListeners("readAppConfig", (commands) => commands.appReadConfig()),
    saveConfig: send("saveConfig", (commands, payload: ConfigSavePayload) =>
      commands.appSaveConfig(settingsJson(payload)),
    ),
    getInstalledGames: invoke(
      "getInstalledGames",
      async (commands) => (await commands.appGetInstalledGames()) as SupportedGames[],
    ),
    createGameShortcut: invoke("createGameShortcut", (commands, game: SupportedGames, location: ShortcutLocation) =>
      commands.appCreateGameShortcut(game, location),
    ),
    requestGameChange: send("requestGameChange", (commands, game: string, payload: ConfigSavePayload) =>
      commands.appRequestGameChange(game, settingsJson(payload)),
    ),
    requestLanguageChange: send("requestLanguageChange", (commands, language: string) =>
      commands.appRequestLanguageChange(language),
    ),
    selectContentFolder: send("selectContentFolder", (commands, game: string | undefined) =>
      commands.appSelectContentFolder(game ?? null),
    ),
    selectWarhammer3Folder: send("selectWarhammer3Folder", (commands, game: string | undefined) =>
      commands.appSelectGameFolder(game ?? null),
    ),
    syncIsFeaturesForModdersEnabled: send("syncIsFeaturesForModdersEnabled", (commands, enabled: boolean) =>
      commands.appSyncFeaturesForModders(enabled),
    ),
    syncModdersPrefix: send("syncModdersPrefix", (commands, prefix: string) => commands.appSyncModdersPrefix(prefix)),
    syncTreeDisplayModes: send(
      "syncTreeDisplayModes",
      (commands, modes: { skillTreesDisplayMode: string; technologyTreesDisplayMode: string }) =>
        commands.appSyncTreeDisplayModes(modes.skillTreesDisplayMode, modes.technologyTreesDisplayMode),
    ),
    setSkillsViewOptions: send("setSkillsViewOptions", (commands, options: SkillsViewOptions) =>
      commands.appSetSkillsViewOptions(JSON.stringify(options)),
    ),
    setViewerTableOptions: send("setViewerTableOptions", (commands, options: ViewerTableOptions) =>
      commands.appSetViewerTableOptions(JSON.stringify(options)),
    ),
    openFolderInExplorer: send("openFolderInExplorer", (commands, path: string) => commands.appOpenPath(path, true)),
    openDirectoryInExplorer: send("openDirectoryInExplorer", (commands, path: string) =>
      commands.appOpenPath(path, false),
    ),
    openPack: send("openPack", (commands, path: string) => commands.appOpenPath(path, false)),
    putPathInClipboard: send("putPathInClipboard", (commands, path: string) => commands.appCopyText(path)),
    exportModsToClipboard: send("exportModsToClipboard", (commands, mods: Mod[], availableMods: Mod[]) =>
      commands.appCopyText(serializeSharedModList(mods, availableMods)),
    ),
    exportModNamesToClipboard: send("exportModNamesToClipboard", (commands, mods: Mod[]) =>
      commands.appCopyText(serializeModNames(mods)),
    ),
    subscribeToMods: send("subscribeToMods", (commands, ids: string[]) => commands.appWorkshopSubscribe(ids)),
    unsubscribeToMod: send("unsubscribeToMod", (commands, mod: Mod) =>
      commands.appWorkshopUnsubscribe(String(mod?.workshopId ?? ""), String(mod?.name ?? "")),
    ),
    forceModDownload: send("forceModDownload", (commands, mod: Mod) =>
      commands.appWorkshopDownload([String(mod?.workshopId ?? "")], false),
    ),
    forceDownloadMods: send("forceDownloadMods", (commands, modIds: string[]) =>
      commands.appWorkshopDownload(modIds, true),
    ),
    forceResubscribeMods: send("forceResubscribeMods", (commands, mods: Mod[]) =>
      commands.appWorkshopForceResubscribe(mods.map((mod) => mod.workshopId)),
    ),
    repairOutdatedWorkshopMods: send("repairOutdatedWorkshopMods", (commands, requests: WorkshopModRepairRequest[]) =>
      commands.appWorkshopRepair(requests.map(({ mod, remoteTimestampMs }) => [mod.workshopId, remoteTimestampMs])),
    ),
    cancelWorkshopRepairAndResubscribeMods: send("cancelWorkshopRepairAndResubscribeMods", (commands, mods: Mod[]) =>
      commands.appWorkshopCancelRepair(mods.map((mod) => mod.workshopId)),
    ),
    createSteamCollection: send("createSteamCollection", (commands, mods: Mod[]) =>
      commands.appCopyText(
        steamCollectionScript.replace(
          "var workshopIds = []",
          "var workshopIds = [" + mods.map((mod) => `"${mod.workshopId}"`).join(",") + "]",
        ),
      ),
    ),
    uploadMod: send("uploadMod", (commands, mod: Mod) =>
      commands.appWorkshopPublish({
        path: mod.path,
        name: mod.name,
        imgPath: mod.imgPath,
        tags: mod.tags,
        workshopId: null,
      }),
    ),
    updateMod: send("updateMod", (commands, mod: Mod, contentMod: Mod) =>
      commands.appWorkshopPublish({
        path: mod.path,
        name: mod.name,
        imgPath: mod.imgPath,
        tags: contentMod.tags,
        workshopId: contentMod.workshopId,
      }),
    ),
    openInSteam: send("openInSteam", (commands, url: string) => commands.appOpenInSteam(url)),
    getSteamCollectionName: invoke("getSteamCollectionName", async (commands, url: string) => {
      try {
        const result = (await commands.appSteamCollectionLookup(
          steamCollectionId(url),
          false,
        )) as SteamCollectionLookupResult;
        return result.title;
      } catch {
        return "";
      }
    }),
    importSteamCollection: send(
      "importSteamCollection",
      async (
        commands,
        url: string,
        isImmediateImport: boolean,
        doDisableOtherMods: boolean,
        isLoadOrdered: boolean,
        doCreatePreset: boolean,
        presetName: string,
        isPresetLoadOrdered: boolean,
      ) => {
        const result = (await commands.appSteamCollectionLookup(
          steamCollectionId(url),
          true,
        )) as SteamCollectionLookupResult;
        if (!result.title) return;
        emitWindowChannel("importSteamCollectionResponse", {
          name: result.title,
          modIds: result.modIds,
          isImmediateImport,
          doDisableOtherMods,
          isLoadOrdered,
          doCreatePreset,
          presetName,
          isPresetLoadOrdered,
        } satisfies ImportSteamCollection);
      },
    ),
    getAllModData: (ids: string[]) => afterListeners("getAllModData", (commands) => commands.appFetchModData(ids)),
    openDiagnosticPath: invoke("openDiagnosticPath", (commands, target: DiagnosticPathTarget, copyPath: boolean) =>
      commands.appOpenDiagnosticPath(target, copyPath),
    ),
    getUpdateData: invoke("getUpdateData", (commands) => commands.appGetUpdateData()),
    downloadAndInstallUpdate: invoke("downloadAndInstallUpdate", (commands, downloadURL: string) =>
      commands.appDownloadAndInstallUpdate(downloadURL),
    ),
    compareModsByteForByte: invoke("compareModsByteForByte", (commands, first: string, second: string) =>
      commands.appCompareFiles(first, second),
    ),
    selectDirectory: invoke(
      "selectDirectory",
      async (commands, defaultPath?: string) => (await commands.appSelectDirectory(defaultPath ?? null)) ?? undefined,
    ),
    selectImportFiles: invoke("selectImportFiles", (commands) => commands.appSelectImportFiles()),
    selectImportFolders: invoke("selectImportFolders", (commands) => commands.appSelectImportFolders()),
    selectFlowPackFile: invoke(
      "selectFlowPackFile",
      async (commands) => (await commands.appSelectFlowPackFile()) ?? undefined,
    ),
    selectFlowPackSavePath: invoke(
      "selectFlowPackSavePath",
      async (commands, suggestedName?: string) =>
        (await commands.appSelectFlowPackSavePath(suggestedName ?? null)) ?? undefined,
    ),
    exportCompatReport: invoke("exportCompatReport", (commands, reportText: string, suggestedName: string) =>
      commands.appExportCompatReport(reportText, suggestedName),
    ),
    getPathForFile: () => "",
    getPackFilesList: invoke("getPackFilesList", (commands, path: string) => commands.appViewerPackFiles(path)),
    renamePackedFiles: invoke(
      "renamePackedFiles",
      async (
        commands,
        path: string,
        searchPattern: string,
        replaceTarget: string,
        useRegex: boolean,
        isDev = false,
        pathFilter?: string,
      ) => {
        const raw = await commands.appViewerBulkRename(
          path,
          searchPattern,
          replaceTarget,
          useRegex,
          isDev,
          pathFilter ?? null,
        );
        const result = JSON.parse(raw) as { renamedCount?: number };
        if ((result.renamedCount ?? 0) > 0) emitWindowChannel("viewerPackChangedOnDisk", path);
      },
    ),
    getVanillaPackFileTree: invoke("getVanillaPackFileTree", async (commands, path: string, prefix: string) => {
      try {
        return (await commands.appViewerVanillaFileTree(path, prefix)) as Awaited<
          ReturnType<WhmmApi["getVanillaPackFileTree"]>
        >;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    searchVanillaPackFiles: invoke("searchVanillaPackFiles", async (commands, path: string, query: string) => {
      try {
        return (await commands.appViewerSearchVanillaPackFiles(path, query)) as Awaited<
          ReturnType<WhmmApi["searchVanillaPackFiles"]>
        >;
      } catch (error) {
        return { success: false, error: String(error) };
      }
    }),
    searchInsidePacks: send("searchInsidePacks", async (commands, searchTerm: string, mods: Mod[]) => {
      try {
        const result = await commands.appSearchInsidePacks(searchTerm, JSON.stringify(mods.map((mod) => mod.path)));
        emitWindowChannel("setPackSearchResults", result);
      } catch (error) {
        deps.onError?.(`searchInsidePacks: ${String(error)}`);
        emitWindowChannel("setPackSearchResults", []);
      }
    }),
    getCompatData: send("getCompatData", async (commands, mods: Mod[]) => {
      await deps.listenersReady?.();
      return commands.appCheckCompatibility(mods.map(({ path, name, loadOrder }) => ({ path, name, loadOrder })));
    }),
    runGlobalSearch: invoke("runGlobalSearch", async (commands, request: Parameters<WhmmApi["runGlobalSearch"]>[0]) => {
      await deps.listenersReady?.();
      return (await commands.appRunDesktopSearch(JSON.stringify(request))) as Awaited<
        ReturnType<WhmmApi["runGlobalSearch"]>
      >;
    }),
    cancelGlobalSearch: send("cancelGlobalSearch", (commands) => commands.appCancelDesktopSearch()),
    onGlobalSearchProgress: (callback) =>
      subscribeChannel("onGlobalSearchProgress", "setGlobalSearchProgress", (payload) =>
        callback(placeholderIpcEvent, payload as Parameters<typeof callback>[1]),
      ),
    onGlobalSearchResults: (callback) =>
      subscribeChannel("onGlobalSearchResults", "setGlobalSearchResults", (payload) =>
        callback(placeholderIpcEvent, payload as Parameters<typeof callback>[1]),
      ),
    getDataFolder: invoke("getDataFolder", async (commands) => (await commands.appGetDataFolder()) ?? undefined),
    getFlowFilesFromPack: invoke("getFlowFilesFromPack", (commands, path: string) =>
      parseMember(() => commands.appManualFlowPack(JSON.stringify({ action: "list", path }))),
    ),
    getFlowPackCatalog: invoke("getFlowPackCatalog", async (commands) => {
      const result = (await parseMember(() =>
        commands.appManualFlowPack(JSON.stringify({ action: "catalog" })),
      )) as Awaited<ReturnType<WhmmApi["getFlowPackCatalog"]>>;
      if (result.packs) result.packs = orderFlowPackCatalog(result.packs);
      return result;
    }),
    listNativePatchFlowTemplates: invoke("listNativePatchFlowTemplates", (commands, path: string) =>
      parseMember(() => commands.appManualFlowPack(JSON.stringify({ action: "templates", path }))),
    ),
    saveNodeFlow: invoke("saveNodeFlow", async (commands, name: string, content: string, path: string) => {
      const bytes = new TextEncoder().encode(content);
      const text = new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes);
      const { staging: _, ...result } = (await parseMember(() =>
        commands.appManualFlowPack(JSON.stringify({ action: "stage", path, name, text })),
      )) as Awaited<ReturnType<WhmmApi["saveNodeFlow"]>> & { staging?: unknown };
      if (result.success && result.filePath) {
        emitStaging("setUnsavedPacksData", path, [
          { name: result.filePath, file_size: bytes.length, start_pos: -1, text },
        ]);
      }
      return result;
    }),
    saveFlowToPack: invoke(
      "saveFlowToPack",
      async (commands, path: string, name: string, content: string, overwrite = false) => {
        const bytes = new TextEncoder().encode(content);
        const text = new TextDecoder("utf-8", { ignoreBOM: true }).decode(bytes);
        const { staging: _, ...result } = (await parseMember(() =>
          commands.appManualFlowPack(JSON.stringify({ action: "write", path, name, text, overwrite })),
        )) as Awaited<ReturnType<WhmmApi["saveFlowToPack"]>> & { staging?: unknown };
        if (result.success && result.packPath && result.flowName) {
          emitStaging("setUnsavedPacksData", result.packPath, [
            { name: result.flowName, file_size: bytes.length, start_pos: -1, text },
          ]);
        }
        return result;
      },
    ),
    executeNodeGraph: invoke(
      "executeNodeGraph",
      async (commands, request: Parameters<WhmmApi["executeNodeGraph"]>[0]) => {
        try {
          const order = (await commands.appManualFlowPack(JSON.stringify({ action: "order" }))) as {
            enabledMods: Array<Pick<Mod, "name" | "path" | "loadOrder">>;
            loadOrderRules: Parameters<typeof resolveLoadOrderRules>[0]["userRules"];
            modLoadOrderRules: Parameters<typeof resolveLoadOrderRules>[0]["modRules"];
            disabledModLoadOrderRules: string[];
            loadOrderRuleDisabledPacks: string[];
            presentPackNames: string[];
          };
          const { edges } = resolveLoadOrderRules({
            userRules: order.loadOrderRules,
            modRules: order.modLoadOrderRules,
            disabledRuleKeys: order.disabledModLoadOrderRules,
            disabledPackNames: order.loadOrderRuleDisabledPacks,
            presentPackNames: order.presentPackNames,
          });
          const modLoadOrder = sortByNameAndLoadOrder(order.enabledMods, edges).map((mod) => mod.path);
          const answer = (await commands.appExecuteManualFlow(
            JSON.stringify({ ...request, modLoadOrder }),
            -new Date().getTimezoneOffset(),
          )) as {
            result: Awaited<ReturnType<WhmmApi["executeNodeGraph"]>>;
            opens: Array<{ path: string; inViewer: boolean; inWindows: boolean }>;
          };
          for (const open of answer.opens) {
            if (open.inViewer)
              await commands.appRequestOpenViewer(open.path, "shared").catch((error) => deps.onError?.(String(error)));
            if (open.inWindows)
              await commands.appOpenPath(open.path, false).catch((error) => deps.onError?.(String(error)));
          }
          return answer.result;
        } catch (error) {
          return {
            success: false,
            executionResults: [],
            totalExecuted: 0,
            successCount: 0,
            failureCount: 0,
            error: String(error),
          };
        }
      },
    ),
    inspectOnnxFlowPack: invoke(
      "inspectOnnxFlowPack",
      async (commands, request: Parameters<WhmmApi["inspectOnnxFlowPack"]>[0]) => {
        try {
          const result = (await commands.appInspectManualFlowOnnx(JSON.stringify(request))) as Awaited<
            ReturnType<WhmmApi["inspectOnnxFlowPack"]>
          >;
          const byLabel = (first: { label: string }, second: { label: string }) =>
            first.label.localeCompare(second.label);
          result.bindingCandidates?.columns.sort(byLabel);
          result.bindingCandidates?.references.sort(byLabel);
          for (const input of result.inputs ?? []) {
            if (input.defaultBinding?.reason === "Set this input explicitly") input.options?.sort(byLabel);
          }
          return result;
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
    getDefaultTableVersions: invoke("getDefaultTableVersions", async (commands) => {
      try {
        return (await commands.appGetDefaultTableVersions()) as Record<string, number>;
      } catch {
        return {};
      }
    }),
    getDBNameToDBVersions: invoke("getDBNameToDBVersions", async (commands) => {
      try {
        return (await commands.appGetSchemaDbVersions()) as Awaited<ReturnType<WhmmApi["getDBNameToDBVersions"]>>;
      } catch {
        return {};
      }
    }),
    writeTextFilesToDirectory: invoke(
      "writeTextFilesToDirectory",
      async (commands, baseDirectory: string, files: { relativePath: string; content: string }[]) => {
        try {
          return (await commands.appWriteTextFiles(baseDirectory, JSON.stringify(files))) as Awaited<
            ReturnType<WhmmApi["writeTextFilesToDirectory"]>
          >;
        } catch (error) {
          return { success: false, error: String(error) };
        }
      },
    ),
    readMods: debounce(
      send(
        "readMods",
        (commands, mods: ReadModPayload, skipCollisionCheck: boolean = true, canUseCustomizableCache: boolean = true) =>
          commands.appReadMods(mods, skipCollisionCheck, canUseCustomizableCache),
      ),
      100,
    ),
    getCustomizableMods: debounce(
      send("getCustomizableMods", (commands, paths: string[], tables: string[]) =>
        commands.appGetCustomizableMods(paths, tables),
      ),
      100,
    ),
    requestSaves: send("requestSaves", (commands) => commands.appRequestSaves()),
    getPacksInSave: send("getPacksInSave", (commands, saveName: string) => commands.appGetPacksInSave(saveName)),
    getListOfPacksInSave: invoke("getListOfPacksInSave", (commands, saveName: string) =>
      commands.appGetListOfPacksInSave(saveName),
    ),
    getCustomModFolderStatuses: invoke("getCustomModFolderStatuses", async (commands, paths: string[]) =>
      JSON.parse(await commands.appCustomModFolderStatuses(paths)),
    ),
    updateCustomModSources: invoke("updateCustomModSources", async (commands, data: unknown) =>
      JSON.parse(await commands.appUpdateCustomModSources(JSON.stringify(data))),
    ),
    // The game logs (T2b). Like the Electron adapter, a failing call answers `{ success: false, error }`.
    gameLogList: invoke(
      "gameLogList",
      (commands) => commands.appGameLogList().catch(logFailure) as Promise<GameLogListResult>,
    ),
    gameLogOpen: invoke(
      "gameLogOpen",
      (commands, path: string) =>
        commands.appGameLogOpen(typeof path === "string" ? path : null).catch(logFailure) as Promise<GameLogOpenResult>,
    ),
    gameLogClose: invoke(
      "gameLogClose",
      (commands) => commands.appGameLogClose().catch(logFailure) as Promise<{ success: boolean }>,
    ),
    gameLogStopWatching: invoke(
      "gameLogStopWatching",
      (commands) => commands.appGameLogStopWatching().catch(logFailure) as Promise<{ success: boolean }>,
    ),
    gameLogSearch: invoke(
      "gameLogSearch",
      (commands, request: { query: string; isRegex: boolean; caseSensitive: boolean }) =>
        commands
          .appGameLogSearch(request && typeof request === "object" ? request : {})
          .catch(logFailure) as Promise<GameLogSearchResult>,
    ),
    gameLogScriptMods: invoke(
      "gameLogScriptMods",
      (commands, scripts: string[]) =>
        // No answer is no labels.
        commands.appGameLogScriptMods(scripts).catch(() => ({})) as Promise<Record<string, string[]>>,
    ),
    // The vanilla cache build card (T3a): Rust sends the same `vanillaDbCacheBuildProgress` object Electron's main did.
    onVanillaDbCacheBuildProgress: (callback: Parameters<WhmmApi["onVanillaDbCacheBuildProgress"]>[0]) =>
      subscribeChannel("onVanillaDbCacheBuildProgress", "vanillaDbCacheBuildProgress", (payload) =>
        callback(placeholderIpcEvent, payload as VanillaDbCacheBuildProgress),
      ),
    onGameLogAppend: (callback: (payload: { path: string; lines: string[]; isReset: boolean }) => void) =>
      subscribeChannel("onGameLogAppend", "gameLogAppend", (payload) =>
        callback(payload as { path: string; lines: string[]; isReset: boolean }),
      ),
    onGameLogErrorCounts: (callback: (counts: Record<string, number>) => void) =>
      subscribeChannel("onGameLogErrorCounts", "gameLogErrorCounts", (payload) =>
        callback(payload as Record<string, number>),
      ),
    onGameLogListChanged: (callback: () => void) =>
      subscribeChannel("onGameLogListChanged", "gameLogListChanged", () => callback()),
    // The app control pipe (T2c): requests arrive on `appControlRequest`, the answer goes back as the JSON text the
    // renderer built (Rust matches it by id and keeps the member order).
    sendAppControlResponse: send("sendAppControlResponse", (commands, response: unknown) =>
      commands.appControlResponse(JSON.stringify(response ?? null)),
    ),
    sendAppControlReady: send("sendAppControlReady", (commands) => commands.appControlReady()),
    sendMainPageReady: send("sendMainPageReady", (commands) => commands.appMainPageReady()),
    // The Unit Viewer and Visuals (T3c). Mods are sorted here (the load order rules are TypeScript's until T6); every answer is
    // the member's JSON text, parsed here; a command that rejects answers the failure shape the Electron adapters do.
    getVisualsUnitsData: invoke("getVisualsUnitsData", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetVisualsUnitsData(toSortedModArgs(mods))),
    ),
    getVisualsUnitParts: invoke("getVisualsUnitParts", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetVisualsUnitParts(toSortedModArgs(mods))),
    ),
    getUnitViewerCatalog: invoke("getUnitViewerCatalog", (commands, mods: Mod[]) =>
      parseMember(() => commands.appGetUnitViewerCatalog(toSortedModArgs(mods))),
    ),
    getUnitViewerModVariants: invoke("getUnitViewerModVariants", (commands, sessionId: string, unitKey: string) =>
      parseMember(() => commands.appGetUnitViewerModVariants(sessionId, unitKey)),
    ),
    getUnitViewerLookChanges: invoke("getUnitViewerLookChanges", (commands, sessionId: string) =>
      parseMember(() => commands.appGetUnitViewerLookChanges(sessionId)),
    ),
    getUnitViewerLookSides: invoke(
      "getUnitViewerLookSides",
      (commands, sessionId: string, unitKey: string, modPaths: string[]) =>
        parseMember(() => commands.appGetUnitViewerLookSides(sessionId, unitKey, modPaths)),
    ),
    getUnitViewerDetails: invoke("getUnitViewerDetails", (commands, sessionId: string, unitKey: string) =>
      parseMember(() => commands.appGetUnitViewerDetails(sessionId, unitKey)),
    ),
    getUnitViewerAnimationBinClips: invoke(
      "getUnitViewerAnimationBinClips",
      (commands, sessionId: string, tableName: string, profile: string = "ground") =>
        parseMember(() => commands.appGetUnitViewerAnimationBinClips(sessionId, tableName, profile)),
    ),
    getUnitViewerSkeletonAnim: invoke("getUnitViewerSkeletonAnim", (commands, sessionId: string, assetPath: string) =>
      parseMember(() => commands.appGetUnitViewerSkeletonAnim(sessionId, assetPath)),
    ),
    getUnitViewerVariantMeshCatalog: invoke(
      "getUnitViewerVariantMeshCatalog",
      (commands, sessionId: string, assetPath: string) =>
        parseMember(() => commands.appGetUnitViewerVariantMeshCatalog(sessionId, assetPath)),
    ),
    getVisualsVariantMeshCatalog: invoke(
      "getVisualsVariantMeshCatalog",
      (commands, sessionId: string, assetPath: string) =>
        parseMember(() => commands.appGetVisualsVariantMeshCatalog(sessionId, assetPath)),
    ),
    prewarmUnitViewerAssets: invoke("prewarmUnitViewerAssets", (commands, sessionId: string, assetPaths: string[]) =>
      parseMember(() => commands.appPrewarmUnitViewerAssets(sessionId, Array.isArray(assetPaths) ? assetPaths : [])),
    ),
    readVariantMeshDefinition: invoke("readVariantMeshDefinition", (commands, sessionId: string, fileName: string) =>
      parseMember(() => commands.appReadVariantMeshDefinition(sessionId, fileName)),
    ),
    searchVisualsFiles: invoke(
      "searchVisualsFiles",
      (commands, sessionId: string, query: string, offset: number = 0, limit: number = 1000) =>
        parseMember(() =>
          commands.appSearchVisualsFiles(
            sessionId,
            query,
            Number.isFinite(offset) ? offset : null,
            Number.isFinite(limit) ? limit : null,
          ),
        ),
    ),
    openInAssetEditor: invoke(
      "openInAssetEditor",
      (commands, sessionId: string, packInternalPath: string, mode: "new" | "existing", preferredPackPath?: string) =>
        parseMember(() => commands.appOpenInAssetEditor(sessionId, packInternalPath, mode, preferredPackPath ?? null)),
    ),
    extractVisualsFilesToDirectory: invoke(
      "extractVisualsFilesToDirectory",
      async (
        commands,
        sessionId: string,
        outputDirectory: string,
        filePaths: string[],
        preserveFolders: boolean = true,
        preferredPackPath?: string,
        excludeCommonTextures: boolean = false,
        recursive: boolean = false,
      ) => {
        try {
          return (await commands.appExtractVisualsFilesToDirectory({
            sessionId,
            outputDirectory,
            filePaths,
            preserveFolders,
            preferredPackPath: preferredPackPath ?? null,
            excludeCommonTextures,
            recursive,
          })) as PackExportResult;
        } catch (error) {
          return { ...logFailure(error), writtenCount: 0, skipped: [] } as PackExportResult;
        }
      },
    ),
    getBuildingsCatalog: invoke("getBuildingsCatalog", (commands, mods: Mod[], pendingEdits?: BuildingsEditState) =>
      parseMember(() =>
        commands.appGetBuildingsCatalog({
          mods: toSortedModArgs(mods),
          pendingRows: toBuildingsPendingRows(pendingEdits) ?? null,
        }),
      ),
    ),

    onCompressionAnalysisProgress: (callback: (event: never, progress: CompressionAnalysisProgress) => void) => {
      const listener = (progress: CompressionAnalysisProgress) => callback(placeholderIpcEvent, progress);
      compressionProgressCallbacks.add(listener);
      return () => {
        compressionProgressCallbacks.delete(listener);
        return ipcRendererStub;
      };
    },
    cancelCompressionAnalysis: () => {
      compressionCanceled = true;
      const requestId = activeCompressionRequestId;
      if (requestId)
        void deps.commands
          ?.appCancelCompressionAnalysis(requestId)
          .catch((error) => deps.onError?.(`cancelCompressionAnalysis: ${String(error)}`));
    },
    startCompressionAnalysis: invoke(
      "startCompressionAnalysis",
      async (commands, request: { packPaths: string[] }): Promise<CompressionAnalysisStartResponse> => {
        if (!Array.isArray(request?.packPaths) || !request.packPaths.length)
          return { accepted: false, reason: "noEnabledMods" };
        if (activeCompressionRequestId) return { accepted: false, busy: true, reason: "alreadyRunning" };
        const requestId = crypto.randomUUID();
        activeCompressionRequestId = requestId;
        compressionCanceled = false;
        const events = createCompressionAnalysisEventListener(requestId, (progress) => {
          for (const listener of [...compressionProgressCallbacks]) listener(progress);
        });
        const unsubscribe = deps.subscribeBackendEvents(events.listener);
        const unsubscribeClose = deps.onWindowCloseRequested?.(() => {
          compressionCanceled = true;
          void commands.appCancelCompressionAnalysis(requestId).catch(() => undefined);
        });
        const watchdog = setInterval(() => {
          if (compressionCanceled) void commands.appCancelCompressionAnalysis(requestId).catch(() => undefined);
        }, 100);
        let nativeStarted = false;
        try {
          let response: CompressionAnalysisStartResponse;
          try {
            nativeStarted = true;
            response = JSON.parse(
              await commands.appCompressionAnalysis(JSON.stringify({ packPaths: request.packPaths, requestId })),
            ) as CompressionAnalysisStartResponse;
          } catch (error) {
            response = {
              accepted: true,
              result: compressionErrorResult(
                error instanceof Error ? error.message : String(error),
                request.packPaths.length,
              ),
            };
          }
          if (!response.accepted || !response.result) return response;
          const result = response.result;
          if (nativeStarted && result.status !== "error") {
            await events.waitForTerminal(40);
            events.ensureTerminal({
              phase: result.status === "canceled" ? "canceled" : "complete",
              packIndex: result.packs.length,
              packCount: result.requestedPackCount ?? request.packPaths.length,
              errorCount: result.overall.errorCount,
              testedCount: result.overall.testedCount,
              skippedCount: result.overall.skippedCount,
              acceptedCount: result.overall.acceptedCount,
              ...(result.error ? { message: result.error } : {}),
            });
          }
          return response;
        } finally {
          clearInterval(watchdog);
          unsubscribe();
          unsubscribeClose?.();
          activeCompressionRequestId = undefined;
          compressionCanceled = false;
        }
      },
    ),
    compressPack: invoke(
      "compressPack",
      async (commands, request: CompressPackRequest): Promise<CompressPackResponse> => {
        if (!request || typeof request.packPath !== "string" || !request.packPath.trim())
          return { success: false, error: "No pack was selected." };
        try {
          return JSON.parse(
            await commands.appCompressPack(
              JSON.stringify({
                packPath: request.packPath,
                includeRigidModelV2: request.includeRigidModelV2 === true,
                copyToDataFolder: request.copyToDataFolder === true,
              }),
            ),
          ) as CompressPackResponse;
        } catch (error) {
          return { success: false, error: error instanceof Error ? error.message : String(error) };
        }
      },
    ),

    buildDBReferenceTree: invoke(
      "buildDBReferenceTree",
      async (
        commands,
        packPath: string,
        selection: DBTableSelection,
        target: { row: number; col: number },
        refs: DBCell[],
        selected: IViewerTreeNodeWithData[],
        existingTree?: IViewerTreeNodeWithData,
      ) => {
        const game = "wh3";
        const args: DbCloneTreeArgs = buildDbCloneTreeArgs({
          packPath,
          game,
          schemaPath: "",
          dataFolder: null,
          dbPackName: "",
          vanillaPackIndex: null,
          dbName: selection.dbName,
          dbSubname: selection.dbSubname,
          deepCloneTarget: target,
          existingRefs: refs,
          selectedNodesByName: selected,
          existingTree: flattenExistingDBCloneTree(existingTree),
        });
        const wire = JSON.parse(await commands.appDbCloneTree(JSON.stringify(args))) as DbCloneTreeWireNode[] | null;
        return wire ? rebuildDBCloneTree(wire) : undefined;
      },
    ),
    runDbTableTool: invoke(
      "runDbTableTool",
      async (commands, tool: keyof DbTableTools, packPath: string, args: DbTableTools[keyof DbTableTools]["args"]) => {
        // The table's latest edits may still be on their way to the backend. Later ones do not wait for the tool.
        await stagingQueues.get(packPath);
        return JSON.parse(await commands.appDbTableTool(JSON.stringify({ packPath, request: { tool, args } })));
      },
    ) as RunDbTableTool,
    buildDBIndirectReferences: invoke(
      "buildDBIndirectReferences",
      async (commands, packPath: string, selectedNode: IViewerTreeNodeWithData, refs: DBCell[]) => {
        const game = "wh3";
        const args: DbCloneIndirectRefsArgs = buildDbCloneIndirectArgs({
          packPath,
          game,
          schemaPath: "",
          dataFolder: null,
          dbPackName: "",
          vanillaPackIndex: null,
          selectedNode,
          existingRefs: refs,
        });
        return rebuildDBCloneIndirectNodes(
          JSON.parse(await commands.appDbCloneIndirectRefs(JSON.stringify(args))) as DbCloneTreeWireNode[],
        );
      },
    ),
    setDBDuplicationProgress: (callback: (event: never, progress: DBDuplicationProgress) => void) => {
      const listener = (progress: DBDuplicationProgress) => callback(placeholderIpcEvent, progress);
      dbCloneProgressCallbacks.add(listener);
      return ipcRendererStub;
    },
    cancelDBDuplication: () => {
      dbCloneCancelRequested = true;
      const requestId = activeDbCloneRequestId;
      if (requestId)
        void deps.commands
          ?.appDbCloneCancel(requestId)
          .catch((error) => deps.onError?.(`cancelDBDuplication: ${String(error)}`));
    },
    executeDBDuplication: invoke(
      "executeDBDuplication",
      async (
        commands,
        packPath: string,
        names: string[],
        nodeNameToRef: Record<string, IViewerTreeNodeWithData>,
        renameValues: Record<string, string>,
        defaultRenameValues: Record<string, string>,
        treeData: IViewerTreeNodeWithData,
        saveOptions: DBCloneSaveOptions,
      ) => {
        const requestId = `db-clone-${crypto.randomUUID()}`;
        activeDbCloneRequestId = requestId;
        dbCloneCancelRequested = false;
        const report = (progress: DBDuplicationProgress) => {
          for (const callback of [...dbCloneProgressCallbacks]) callback(progress);
        };
        const args = buildDbCloneExecuteArgs({
          packPath,
          game: "wh3",
          schemaPath: "",
          dataFolder: null,
          dbPackName: "",
          vanillaPackIndex: null,
          nodesNamesToDuplicate: names,
          nodeNameToRef,
          nodeNameToRenameValue: renameValues,
          defaultNodeNameToRenameValue: defaultRenameValues,
          treeData,
          saveOptions,
          timestamp: dbCloneTimestamp(),
        });
        if (dbCloneCancelRequested) {
          report({ stage: "validating", message: "Preparing clone" });
          report({ stage: "canceled", message: "Canceled" });
          activeDbCloneRequestId = undefined;
          return { ok: false, error: "Canceled" };
        }
        let timer: ReturnType<typeof setInterval> | undefined;
        let unsubscribe: (() => void) | undefined;
        const unsubscribeClose = deps.onWindowCloseRequested?.(() => {
          dbCloneCancelRequested = true;
          void commands.appDbCloneCancel(requestId).catch(() => undefined);
        });
        try {
          unsubscribe = deps.subscribeBackendEvents(dbCloneProgressListener(requestId, report));
          timer = setInterval(() => {
            if (dbCloneCancelRequested) void commands.appDbCloneCancel(requestId).catch(() => undefined);
          }, 100);
          if (dbCloneCancelRequested) void commands.appDbCloneCancel(requestId).catch(() => undefined);
          const result = JSON.parse(
            await commands.appDbCloneExecute(JSON.stringify(args), requestId),
          ) as DbCloneExecuteResult;
          await new Promise<void>((resolve) => setTimeout(resolve, 0));
          if (result.message) report({ stage: result.status, message: result.message });
          if (result.status !== "done") return { ok: false, error: result.error ?? result.message ?? "Clone failed" };
          if (args.destination === "memory")
            return { ok: true, generatedPackedFiles: rebuildDbCloneGeneratedFiles(result.generatedFiles ?? []) };
          return { ok: true, outputPackPath: result.outputPackPath ?? undefined };
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          report({ stage: "error", message });
          return { ok: false, error: describeDBCloneSaveError(error) };
        } finally {
          if (timer) clearInterval(timer);
          unsubscribe?.();
          unsubscribeClose?.();
          if (activeDbCloneRequestId === requestId) {
            activeDbCloneRequestId = undefined;
            dbCloneCancelRequested = false;
          }
        }
      },
    ),
    getBuildingsRegionView: invoke(
      "getBuildingsRegionView",
      (commands, mods: Mod[], query: BuildingsRegionQuery, pendingEdits?: BuildingsEditState) =>
        parseMember(() =>
          commands.appGetBuildingsRegionView({
            mods: toSortedModArgs(mods),
            query,
            pendingRows: toBuildingsPendingRows(pendingEdits) ?? null,
          }),
        ),
    ),
    getBuildingsLandmarks: invoke("getBuildingsLandmarks", (commands, mods: Mod[], query: BuildingsLandmarksQuery) =>
      parseMember(() => commands.appGetBuildingsLandmarks({ mods: toSortedModArgs(mods), query })),
    ),
    getBuildingsCaiRows: invoke(
      "getBuildingsCaiRows",
      (commands, mods: Mod[], chainKey: string, pendingEdits?: BuildingsEditState) =>
        parseMember(() =>
          commands.appGetBuildingsCaiRows({
            mods: toSortedModArgs(mods),
            chainKey,
            pendingRows: toBuildingsPendingRows(pendingEdits) ?? null,
          }),
        ),
    ),
    getAncillariesCatalog: invoke(
      "getAncillariesCatalog",
      (commands, mods: Mod[], pendingEdits?: AncillariesEditState) =>
        parseMember(() =>
          commands.appGetAncillariesCatalog({
            mods: toSortedModArgs(mods),
            pendingRows: toAncillariesPendingRows(pendingEdits) ?? null,
          }),
        ),
    ),
    getAncillariesDetail: invoke(
      "getAncillariesDetail",
      (commands, mods: Mod[], key: string, pendingEdits?: AncillariesEditState) =>
        parseMember(() =>
          commands.appGetAncillariesDetail({
            mods: toSortedModArgs(mods),
            key,
            pendingRows: toAncillariesPendingRows(pendingEdits) ?? null,
          }),
        ),
    ),
    getEsfMap: invoke("getEsfMap", (commands, mods: Mod[], campaign?: string) =>
      parseMember(() => commands.appGetEsfMap(toSortedModArgs(mods), campaign ?? null)),
    ),
    onBuildingsDataRebuild: (callback: Parameters<WhmmApi["onBuildingsDataRebuild"]>[0]) =>
      subscribeChannel("onBuildingsDataRebuild", "buildingsDataRebuild", (payload) =>
        callback(placeholderIpcEvent, payload as boolean),
      ),
    exportRegionOwnership: invoke("exportRegionOwnership", (commands, json: string, suggestedName: string) =>
      parseMember(() => commands.appExportRegionOwnership(json, suggestedName)),
    ),
    importRegionOwnership: invoke("importRegionOwnership", (commands, saveName?: string) =>
      parseMember(() => commands.appImportRegionOwnership(saveName ?? null)),
    ),
    exportCampaignSave: invoke(
      "exportCampaignSave",
      (commands, sourcePath: string, edits: Parameters<WhmmApi["exportCampaignSave"]>[1]) =>
        parseMember(() => commands.appExportCampaignSave(sourcePath, campaignEditsToJson(edits as CampaignSaveEdits))),
    ),
    guardWindowClose: (onCloseAttempt: () => void) => deps.guardWindowClose?.(onCloseAttempt) ?? (() => {}),
    closeWindow: () => deps.closeWindow?.(),
    onBackendEvent: (callback: (name: string, payloadJson: string) => void) => {
      const off = deps.subscribeBackendEvents(callback);
      // Electron's remover returns the ipcRenderer (`removeListener`); nobody uses it.
      return () => {
        off();
        return ipcRendererStub;
      };
    },
    ...extra,
  };
  Object.assign(api, implemented);
  return api as unknown as WhmmApi;
}
