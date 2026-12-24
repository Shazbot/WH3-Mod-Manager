import { ipcRenderer, webUtils } from "electron";
import type { WhmmApi } from "./platform/apiContract";
import type { VisualsUnitPartsInfo } from "./visuals/unitParts";
import { DBFieldName, DBFileName, DBVersion, PackCollisions, PackedFile } from "./packFileTypes";
import type { GameFolderPaths } from "./gameFolderPaths";
import { SupportedGames } from "./supportedGames";
import debounce from "just-debounce-it";
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "./utility/gameLogTypes";
import "electron-log/preload";
import type {
  UnitViewerAssetsPrewarmResponse,
  UnitViewerCatalogResponse,
  UnitViewerDetailsResponse,
} from "./unitViewer/types";
import type { VariantMeshCatalogResponse } from "./visuals/variantMesh";
import type { AppControlRequest, AppControlResponse } from "./appControl/protocol";
import type {
  BuildingsCaiRowsResponse,
  BuildingsCatalogResponse,
  BuildingsRegionQuery,
  BuildingsRegionViewResponse,
} from "./buildingsData/types";
import type { BuildingsEditState } from "./buildingsData/edits";
import type { AncillariesCatalogResponse, AncillariesDetailResponse } from "./ancillariesData/types";
import type { AncillariesEditState } from "./ancillariesData/edits";
import type {
  GlobalSearchProgress,
  GlobalSearchRequest,
  GlobalSearchResponse,
  GlobalSearchResultBatch,
} from "./globalSearch/types";
import type { EsfMapResponse } from "./esfMap/types";
import type { PackRowsForSave } from "./utility/packRowsForSave";
import type { PackFileRenameEntry } from "./utility/packFileRenamePlan";
import type {
  CompressionAnalysisProgress,
  CompressionAnalysisRequest,
  CompressionAnalysisStartResponse,
  CompressPackRequest,
  CompressPackResponse,
} from "./compressionAnalysis";
import type { Wh3AssetHostDecisionAction, Wh3AssetHostDecisionRequest } from "./wh3AssetHostDecision";

/** Backend results reach the renderer as JSON text (the main process never parses them); `undefined` stays so. */
const parseBackendJson = <T>(value: unknown): T | undefined =>
  typeof value === "string" ? (JSON.parse(value) as T) : (value as T | undefined);

const decodePackView = (value: PackViewData | string | undefined): PackViewData | undefined => {
  const view = parseBackendJson<PackViewData | null>(value);
  if (!view) return undefined;
  for (const file of Object.values(view.packedFiles)) {
    if (Array.isArray(file.dbPreamble)) file.dbPreamble = Buffer.from(file.dbPreamble);
  }
  return view;
};

const createWorkshopStagingRunId = (): string => {
  try {
    if (typeof globalThis.crypto?.randomUUID === "function") return globalThis.crypto.randomUUID();
  } catch {
    // Fall through to the local fallback for older Electron runtimes.
  }
  return `workshop-${Date.now()}-${Math.random().toString(36).slice(2)}-${Math.random().toString(36).slice(2)}`;
};

const api = {
  startGame: (mods: Mod[], areModsInOrder: boolean, startGameOptions: StartGameOptions, name?: string) => {
    const usesWorkshopStaging =
      startGameOptions.workshopModStagingMode === "copy" || startGameOptions.workshopModStagingMode === "symlink";
    const runId = usesWorkshopStaging ? createWorkshopStagingRunId() : undefined;
    if (runId) ipcRenderer.send("startGame", mods, areModsInOrder, startGameOptions, name, runId);
    else ipcRenderer.send("startGame", mods, areModsInOrder, startGameOptions, name);
    return runId;
  },
  exportModsToClipboard: (mods: Mod[], availableMods: Mod[]) =>
    ipcRenderer.send("exportModsToClipboard", mods, availableMods),
  exportModNamesToClipboard: (mods: Mod[]) => ipcRenderer.send("exportModNamesToClipboard", mods),
  createSteamCollection: (mods: Mod[]) => ipcRenderer.send("createSteamCollection", mods),
  importSteamCollection: (
    steamCollectionURL: string,
    isImmediateImport: boolean,
    doDisableOtherMods: boolean,
    isLoadOrdered: boolean,
    doCreatePreset: boolean,
    presetName: string,
    isPresetLoadOrdered: boolean,
  ) =>
    ipcRenderer.send(
      "importSteamCollection",
      steamCollectionURL,
      isImmediateImport,
      doDisableOtherMods,
      isLoadOrdered,
      doCreatePreset,
      presetName,
      isPresetLoadOrdered,
    ),
  subscribeToMods: (ids: string[]) => ipcRenderer.send("subscribeToMods", ids),
  openFolderInExplorer: (path: string) => ipcRenderer.send("openFolderInExplorer", path),
  openDirectoryInExplorer: (path: string) => ipcRenderer.send("openDirectoryInExplorer", path),
  openDiagnosticPath: (target: DiagnosticPathTarget, copyPath: boolean): Promise<DiagnosticPathResult> =>
    ipcRenderer.invoke("openDiagnosticPath", target, copyPath),
  openInSteam: (url: string) => ipcRenderer.send("openInSteam", url),
  openPack: (path: string) => ipcRenderer.send("openPack", path),
  getPacksInSave: (saveName: string) => ipcRenderer.send("getPacksInSave", saveName),
  requestSaves: () => ipcRenderer.send("requestSaves"),
  putPathInClipboard: (path: string) => ipcRenderer.send("putPathInClipboard", path),
  copyModToData: (path: string) => ipcRenderer.send("copyModToData", path),
  compareModsByteForByte: (
    modPath: string,
    workshopModPath: string,
  ): Promise<{ success: boolean; identical?: boolean; error?: string }> =>
    ipcRenderer.invoke("compareModsByteForByte", modPath, workshopModPath),
  updateMod: (mod: Mod, contentMod: Mod) => ipcRenderer.send("updateMod", mod, contentMod),
  uploadMod: (mod: Mod) => ipcRenderer.send("uploadMod", mod),
  fakeUpdatePack: (mod: Mod) => ipcRenderer.send("fakeUpdatePack", mod),
  makePackBackup: (mod: Mod) => ipcRenderer.send("makePackBackup", mod),
  forceModDownload: (mod: Mod) => ipcRenderer.send("forceModDownload", mod),
  unsubscribeToMod: (mod: Mod) => ipcRenderer.send("unsubscribeToMod", mod),
  deletePack: (mod: Mod) => ipcRenderer.send("deletePack", mod),
  forceDownloadMods: (modIds: string[]) => ipcRenderer.send("forceDownloadMods", modIds),
  repairOutdatedWorkshopMods: (requests: WorkshopModRepairRequest[]) =>
    ipcRenderer.send("repairOutdatedWorkshopMods", requests),
  cancelWorkshopRepairAndResubscribeMods: (mods: Mod[]) =>
    ipcRenderer.send("cancelWorkshopRepairAndResubscribeMods", mods),
  forceResubscribeMods: (mods: Mod[]) => ipcRenderer.send("forceResubscribeMods", mods),
  handleLog: (callback: (event: Electron.IpcRendererEvent, msg: string) => void) =>
    ipcRenderer.on("handleLog", callback),
  workshopUpdateCheck: (callback: (event: Electron.IpcRendererEvent, message: WorkshopUpdateCheckMessage) => void) =>
    ipcRenderer.on("workshopUpdateCheck", callback),
  subscribedToMods: (callback: (event: Electron.IpcRendererEvent, ids: string[]) => void) =>
    ipcRenderer.on("subscribedToMods", callback),
  importSteamCollectionResponse: (
    callback: (event: Electron.IpcRendererEvent, importSteamCollection: ImportSteamCollection) => void,
  ) => ipcRenderer.on("importSteamCollectionResponse", callback),
  setIsDev: (callback: (event: Electron.IpcRendererEvent, isDev: boolean) => void) =>
    ipcRenderer.on("setIsDev", callback),
  setIsAdmin: (callback: (event: Electron.IpcRendererEvent, isAdmin: boolean) => void) =>
    ipcRenderer.on("setIsAdmin", callback),
  setCanCreateSymbolicLinks: (callback: (event: Electron.IpcRendererEvent, canCreate: boolean) => void) =>
    ipcRenderer.on("setCanCreateSymbolicLinks", callback),
  setIsWH3Running: (callback: (event: Electron.IpcRendererEvent, isWH3Running: boolean) => void) =>
    ipcRenderer.on("setIsWH3Running", callback),
  setStartArgs: (callback: (event: Electron.IpcRendererEvent, startArgs: string[]) => void) =>
    ipcRenderer.on("setStartArgs", callback),
  packsInSave: (callback: (event: Electron.IpcRendererEvent, packNames: string[]) => void) =>
    ipcRenderer.on("packsInSave", callback),
  sendApiExists: () => ipcRenderer.send("sendApiExists"),
  rendererMainMounted: () => ipcRenderer.send("rendererMainMounted"),
  viewerIsReady: () => ipcRenderer.send("viewerIsReady"),
  skillsAreReady: () => ipcRenderer.send("skillsAreReady"),
  techTreesAreReady: () => ipcRenderer.send("techTreesAreReady"),
  requestOpenModInViewer: (modPath: string) => ipcRenderer.send("requestOpenModInViewer", modPath),
  getPathForFile: (file: File) => webUtils.getPathForFile(file),
  viewerClosedPack: (packPath: string) => ipcRenderer.send("viewerClosedPack", packPath),
  reloadPackForViewer: (packPath: string): Promise<ReloadPackForViewerResult> =>
    ipcRenderer
      .invoke("reloadPackForViewer", packPath)
      .then(
        ({
          packData,
          ...result
        }: Omit<ReloadPackForViewerResult, "packData"> & { packData?: PackViewData | string }) => {
          const view = decodePackView(packData);
          return view ? { ...result, packData: view } : result;
        },
      ),
  setViewerActivePack: (packPath: string) => ipcRenderer.send("setViewerActivePack", packPath),
  requestOpenSkillsWindow: (mods: Mod[]) => ipcRenderer.send("requestOpenSkillsWindow", mods),
  requestSkillsData: (mods: Mod[]) => ipcRenderer.send("requestSkillsData", mods),
  requestOpenTechTreesWindow: () => ipcRenderer.send("requestOpenTechTreesWindow"),
  setSkillsViewOptions: (skillsViewOptions: SkillsViewOptions) =>
    ipcRenderer.send("setSkillsViewOptions", skillsViewOptions),
  openModInViewer: (callback: (event: Electron.IpcRendererEvent, modPath: string) => void) =>
    ipcRenderer.on("openModInViewer", callback),
  viewerPackChangedOnDisk: (callback: (event: Electron.IpcRendererEvent, packPath: string) => void) =>
    ipcRenderer.on("viewerPackChangedOnDisk", callback),
  /** Only the Tauri shim sends this: reading a pack for the viewer failed (or, without `error`, is being read). */
  viewerPackLoadFailed: (
    callback: (event: Electron.IpcRendererEvent, failure: { packPath: string; error?: string }) => void,
  ) => ipcRenderer.on("viewerPackLoadFailed", callback),
  onSkillsViewOptions: (callback: (event: Electron.IpcRendererEvent, skillsViewOptions: SkillsViewOptions) => void) =>
    ipcRenderer.on("setSkillsViewOptions", callback),
  readAppConfig: () => ipcRenderer.send("readAppConfig"),
  copyToData: (modPathsToCopy?: string[]) => ipcRenderer.send("copyToData", modPathsToCopy),
  copyToDataAsSymbolicLink: (modPathsToCopy?: string[]) => ipcRenderer.send("copyToDataAsSymbolicLink", modPathsToCopy),
  cleanData: () => ipcRenderer.send("cleanData"),
  cleanSymbolicLinksInData: () => ipcRenderer.send("cleanSymbolicLinksInData"),
  getWorkshopModStagingInfo: (): Promise<{
    success: boolean;
    size?: number;
    hasContents?: boolean;
    error?: string;
  }> => ipcRenderer.invoke("getWorkshopModStagingInfo"),
  clearWorkshopModStaging: (): Promise<{
    success: boolean;
    removed?: boolean;
    code?: "GAME_RUNNING" | "CLEANUP_FAILED";
    error?: string;
  }> => ipcRenderer.invoke("clearWorkshopModStaging"),
  getPackData: (packPath: string, table?: DBTable) => ipcRenderer.send("getPackData", packPath, table),
  getPackDataWithLocs: (packPath: string, table?: DBTable) => ipcRenderer.send("getPackDataWithLocs", packPath, table),
  getVanillaPackFileTree: (
    packPath: string,
    prefix: string,
  ): Promise<{
    success: boolean;
    children?: { path: string; isBranch: boolean }[];
    error?: string;
  }> => ipcRenderer.invoke("getVanillaPackFileTree", packPath, prefix),
  searchVanillaPackFiles: (
    packPath: string,
    query: string,
  ): Promise<{
    success: boolean;
    filePaths?: string[];
    folderPaths?: string[];
    truncated?: boolean;
    error?: string;
  }> => ipcRenderer.invoke("searchVanillaPackFiles", packPath, query),
  saveConfig: (payload: ConfigSavePayload) => ipcRenderer.send("saveConfig", payload),
  readMods: debounce(
    (mods: Mod[], skipCollisionCheck = true, canUseCustomizableCache = true) =>
      ipcRenderer.send("readMods", mods, skipCollisionCheck, canUseCustomizableCache),
    100,
  ),
  getUpdateData: () => ipcRenderer.invoke("getUpdateData"),
  downloadAndInstallUpdate: (downloadURL: string) => ipcRenderer.invoke("downloadAndInstallUpdate", downloadURL),
  startCompressionAnalysis: (request: CompressionAnalysisRequest): Promise<CompressionAnalysisStartResponse> =>
    ipcRenderer.invoke("startCompressionAnalysis", request),
  compressPack: (request: CompressPackRequest): Promise<CompressPackResponse> =>
    ipcRenderer.invoke("compressPack", request),
  cancelCompressionAnalysis: () => ipcRenderer.send("cancelCompressionAnalysis"),
  cancelWorkshopModStaging: (runId?: string) => ipcRenderer.send("cancelWorkshopModStaging", runId),
  skipWorkshopModOptimization: (runId?: string) => ipcRenderer.send("skipWorkshopModOptimization", runId),
  getWorkshopOptimizerCacheInfo: (): Promise<{
    success: boolean;
    size?: number;
    hasContents?: boolean;
    /** The savings line of the latest launch that optimized mods. */
    lastRun?: string;
    error?: string;
  }> => ipcRenderer.invoke("getWorkshopOptimizerCacheInfo"),
  updateWorkshopOptimizerBackground: (
    enabledMods: Pick<
      Mod,
      | "name"
      | "path"
      | "modDirectory"
      | "isEnabled"
      | "isInModding"
      | "isInData"
      | "loadOrder"
      | "humanName"
      | "sourceKind"
      | "sourceId"
      | "workshopId"
      | "reqModIdToName"
      | "dependencyPacks"
    >[],
    settings: {
      optimize: boolean;
      workshopModStagingMode: string;
      optimizerOptions: WorkshopOptimizerOptions;
      compressRigidModels: boolean;
    },
  ) => ipcRenderer.send("updateWorkshopOptimizerBackground", enabledMods, settings),
  getWorkshopOptimizerBackgroundStatus: (): Promise<WorkshopOptimizerBackgroundStatus | undefined> =>
    ipcRenderer.invoke("getWorkshopOptimizerBackgroundStatus"),
  cancelWorkshopOptimizerBackground: () => ipcRenderer.send("cancelWorkshopOptimizerBackground"),
  runWorkshopOptimizerBackgroundNow: () => ipcRenderer.send("runWorkshopOptimizerBackgroundNow"),
  onWorkshopOptimizerBackgroundStatus: (
    callback: (event: Electron.IpcRendererEvent, status: WorkshopOptimizerBackgroundStatus) => void,
  ) => {
    ipcRenderer.on("workshopOptimizerBackgroundStatus", callback);
    return () => ipcRenderer.removeListener("workshopOptimizerBackgroundStatus", callback);
  },
  onWorkshopOptimizerLastRun: (callback: (event: Electron.IpcRendererEvent, text: string) => void) => {
    ipcRenderer.on("workshopOptimizerLastRun", callback);
    return () => ipcRenderer.removeListener("workshopOptimizerLastRun", callback);
  },
  /** `stopBackground`: stop background optimization first (used when leaving copy mode). */
  clearWorkshopOptimizerCache: (options?: {
    stopBackground?: boolean;
  }): Promise<{
    success: boolean;
    code?: "STAGING_ACTIVE" | "CLEAR_FAILED";
    error?: string;
  }> => ipcRenderer.invoke("clearWorkshopOptimizerCache", options),
  getWorkshopOptimizerRunReport: (): Promise<WorkshopOptimizerRunReport | undefined> =>
    ipcRenderer.invoke("getWorkshopOptimizerRunReport"),
  onWorkshopOptimizerRunReport: (
    callback: (event: Electron.IpcRendererEvent, report: WorkshopOptimizerRunReport) => void,
  ) => {
    ipcRenderer.on("workshopOptimizerRunReport", callback);
    return () => ipcRenderer.removeListener("workshopOptimizerRunReport", callback);
  },
  openWorkshopOptimizerReport: (modName: string): Promise<{ success: boolean; error?: string }> =>
    ipcRenderer.invoke("openWorkshopOptimizerReport", modName),
  startVisualAssetCheck: (
    mod: {
      name: string;
      path: string;
      workshopId?: string;
      reqModIdToName?: [string, string][];
      dependencyPacks?: string[];
    },
    enabledMods: {
      name: string;
      path: string;
      loadOrder?: number;
      workshopId?: string;
      reqModIdToName?: [string, string][];
      dependencyPacks?: string[];
    }[],
  ): Promise<{ success: boolean; code?: "BUSY" | "NOT_A_PACK" | "NO_GAME" | "HOST_MISSING" }> =>
    ipcRenderer.invoke("startVisualAssetCheck", mod, enabledMods),
  cancelVisualAssetCheck: () => ipcRenderer.send("cancelVisualAssetCheck"),
  getVisualAssetCheckState: (): Promise<VisualAssetCheckState> => ipcRenderer.invoke("getVisualAssetCheckState"),
  onVisualAssetCheckState: (callback: (event: Electron.IpcRendererEvent, state: VisualAssetCheckState) => void) => {
    ipcRenderer.on("visualAssetCheckState", callback);
    return () => ipcRenderer.removeListener("visualAssetCheckState", callback);
  },
  // Rust backend commands (docs/NATIVE.md "Backend commands (F1)"). Use createBackendCommands(windowTransport(window.api)).
  backendCommand: (name: string, argsJson: string, requestId?: string): Promise<string> =>
    ipcRenderer.invoke("backendCommand", name, argsJson, requestId),
  backendCancel: (requestId: string) => ipcRenderer.send("backendCancel", requestId),
  onBackendEvent: (callback: (name: string, payloadJson: string) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, name: string, payloadJson: string) =>
      callback(name, payloadJson);
    ipcRenderer.on("backendEvent", listener);
    return () => ipcRenderer.removeListener("backendEvent", listener);
  },
  gameLogList: (): Promise<GameLogListResult> => ipcRenderer.invoke("gameLogList"),
  gameLogOpen: (path: string): Promise<GameLogOpenResult> => ipcRenderer.invoke("gameLogOpen", path),
  gameLogClose: (): Promise<{ success: boolean }> => ipcRenderer.invoke("gameLogClose"),
  gameLogStopWatching: (): Promise<{ success: boolean }> => ipcRenderer.invoke("gameLogStopWatching"),
  gameLogSearch: (request: { query: string; isRegex: boolean; caseSensitive: boolean }): Promise<GameLogSearchResult> =>
    ipcRenderer.invoke("gameLogSearch", request),
  onGameLogAppend: (callback: (payload: { path: string; lines: string[]; isReset: boolean }) => void) => {
    const listener = (
      _event: Electron.IpcRendererEvent,
      payload: { path: string; lines: string[]; isReset: boolean },
    ) => callback(payload);
    ipcRenderer.on("gameLogAppend", listener);
    return () => ipcRenderer.removeListener("gameLogAppend", listener);
  },
  onGameLogErrorCounts: (callback: (counts: Record<string, number>) => void) => {
    const listener = (_event: Electron.IpcRendererEvent, counts: Record<string, number>) => callback(counts);
    ipcRenderer.on("gameLogErrorCounts", listener);
    return () => ipcRenderer.removeListener("gameLogErrorCounts", listener);
  },
  onGameLogListChanged: (callback: () => void) => {
    const listener = () => callback();
    ipcRenderer.on("gameLogListChanged", listener);
    return () => ipcRenderer.removeListener("gameLogListChanged", listener);
  },
  openVisualAssetCheckReport: (): Promise<{ success: boolean; error?: string }> =>
    ipcRenderer.invoke("openVisualAssetCheckReport"),
  showVisualAssetCheckReportInFolder: (): Promise<{ success: boolean; error?: string }> =>
    ipcRenderer.invoke("showVisualAssetCheckReportInFolder"),
  saveVisualAssetCheckReport: (): Promise<{
    success: boolean;
    canceled?: boolean;
    savedPath?: string;
    error?: string;
  }> => ipcRenderer.invoke("saveVisualAssetCheckReport"),
  onWorkshopModStagingProgress: (
    callback: (event: Electron.IpcRendererEvent, progress: WorkshopModStagingProgressEvent) => void,
  ) => {
    ipcRenderer.on("workshopModStagingProgress", callback);
    return () => ipcRenderer.removeListener("workshopModStagingProgress", callback);
  },
  onCompressionAnalysisProgress: (
    callback: (event: Electron.IpcRendererEvent, progress: CompressionAnalysisProgress) => void,
  ) => {
    ipcRenderer.on("compressionAnalysisProgress", callback);
    return () => ipcRenderer.removeListener("compressionAnalysisProgress", callback);
  },
  fromAppConfig: (callback: (event: Electron.IpcRendererEvent, config: ConfigForRenderer) => void) =>
    ipcRenderer.on("fromAppConfig", callback),
  failedReadingConfig: (callback: (event: Electron.IpcRendererEvent) => void) =>
    ipcRenderer.on("failedReadingConfig", callback),
  importModsFromUsedMods: (callback: (event: Electron.IpcRendererEvent, modNames: string[]) => void) =>
    ipcRenderer.on("importModsFromUsedMods", callback),
  modsPopulated: (callback: (event: Electron.IpcRendererEvent, mods: Mod[]) => void) =>
    ipcRenderer.on("modsPopulated", callback),
  // CLI/MCP control pipe (src/appControl): main forwards requests, the main window answers them.
  onAppControlRequest: (callback: (event: Electron.IpcRendererEvent, request: AppControlRequest) => void) =>
    ipcRenderer.on("appControlRequest", callback),
  sendAppControlResponse: (response: AppControlResponse) => ipcRenderer.send("appControlResponse", response),
  sendAppControlReady: () => ipcRenderer.send("appControlReady"),
  // Only the Tauri build listens: the Linux package needs it with or without a game folder.
  sendMainPageReady: () => ipcRenderer.send("mainPageReady"),
  addMod: (callback: (event: Electron.IpcRendererEvent, mod: Mod) => void) => ipcRenderer.on("addMod", callback),
  removeMod: (callback: (event: Electron.IpcRendererEvent, modPath: string) => void) =>
    ipcRenderer.on("removeMod", callback),
  setModData: (callback: (event: Electron.IpcRendererEvent, modDatas: ModData[]) => void) =>
    ipcRenderer.on("setModData", callback),
  setPackHeaderData: (callback: (event: Electron.IpcRendererEvent, packHeaderData: PackHeaderData[]) => void) =>
    ipcRenderer.on("setPackHeaderData", callback),
  setModLoadOrderRules: (
    callback: (event: Electron.IpcRendererEvent, modLoadOrderRules: Record<string, LoadOrderRule[]>) => void,
  ) => ipcRenderer.on("setModLoadOrderRules", callback),
  setPacksData: (callback: (event: Electron.IpcRendererEvent, packsData: PackViewData[]) => void) =>
    ipcRenderer.on("setPacksData", (event, packsData: (PackViewData | string | undefined)[]) =>
      callback(
        event,
        packsData.map(decodePackView).filter((view): view is PackViewData => view !== undefined),
      ),
    ),
  applySavedPackData: (callback: (event: Electron.IpcRendererEvent, payload: ApplySavedPackDataPayload) => void) =>
    ipcRenderer.on("applySavedPackData", callback),
  setUnsavedPacksData: (
    callback: (event: Electron.IpcRendererEvent, packPath: string, unsavedFileData: PackedFile[]) => void,
  ) => ipcRenderer.on("setUnsavedPacksData", callback),
  setDeletedPackFilePaths: (
    callback: (event: Electron.IpcRendererEvent, packPath: string, deletedFilePaths: string[]) => void,
  ) => ipcRenderer.on("setDeletedPackFilePaths", callback),
  // The main process sends the tree as the backend's JSON text (it never parses it); the listener gets the object.
  setSkillsData: (callback: (event: Electron.IpcRendererEvent, skillsData: SkillsData) => void) =>
    ipcRenderer.on("setSkillsData", (event, skillsData: unknown) =>
      callback(event, parseBackendJson<SkillsData>(skillsData) as SkillsData),
    ),
  setPackCollisionsCheckProgress: (
    callback: (event: Electron.IpcRendererEvent, progressData: PackCollisionsCheckProgressData) => void,
  ) => ipcRenderer.on("setPackCollisionsCheckProgress", callback),
  onVanillaDbCacheBuildProgress: (
    callback: (event: Electron.IpcRendererEvent, progress: VanillaDbCacheBuildProgress) => void,
  ) => {
    ipcRenderer.on("vanillaDbCacheBuildProgress", callback);
    return () => {
      ipcRenderer.removeListener("vanillaDbCacheBuildProgress", callback);
    };
  },
  setPacksDataRead: (callback: (event: Electron.IpcRendererEvent, packPaths: string[]) => void) =>
    ipcRenderer.on("setPacksDataRead", callback),
  setPackCollisions: (callback: (event: Electron.IpcRendererEvent, packCollisions: PackCollisions) => void) =>
    ipcRenderer.on("setPackCollisions", callback),
  addToast: (callback: (event: Electron.IpcRendererEvent, toast: Toast) => void) =>
    ipcRenderer.on("addToast", callback),
  setDBDuplicationProgress: (callback: (event: Electron.IpcRendererEvent, progress: DBDuplicationProgress) => void) =>
    ipcRenderer.on("setDBDuplicationProgress", callback),
  setAppFolderPaths: (callback: (event: Electron.IpcRendererEvent, appFolderPaths: GameFolderPaths) => void) =>
    ipcRenderer.on("setAppFolderPaths", callback),
  requestGameFolderPaths: (callback: (event: Electron.IpcRendererEvent, game: SupportedGames) => void) =>
    ipcRenderer.on("requestGameFolderPaths", callback),
  getAllModData: (ids: string[]) => ipcRenderer.send("getAllModData", ids),
  getCustomizableMods: debounce(
    (modPaths: string[], tables: string[]) => ipcRenderer.send("getCustomizableMods", modPaths, tables),
    100,
  ),
  setCustomizableMods: (
    callback: (event: Electron.IpcRendererEvent, customizableMods: Record<string, string[]>) => void,
  ) => ipcRenderer.on("setCustomizableMods", callback),
  getCompatData: (mods: Mod[]) => ipcRenderer.send("getCompatData", mods),
  selectContentFolder: (requestedGame: SupportedGames | undefined) =>
    ipcRenderer.send("selectContentFolder", requestedGame),
  selectWarhammer3Folder: (requestedGame: SupportedGames | undefined) =>
    ipcRenderer.send("selectWarhammer3Folder", requestedGame),
  savesPopulated: (callback: (event: Electron.IpcRendererEvent, saves: GameSave[]) => void) =>
    ipcRenderer.on("savesPopulated", callback),
  setContentFolder: (callback: (event: Electron.IpcRendererEvent, path: string) => void) =>
    ipcRenderer.on("setContentFolder", callback),
  setWarhammer3Folder: (callback: (event: Electron.IpcRendererEvent, path: string) => void) =>
    ipcRenderer.on("setWarhammer3Folder", callback),
  setOverwrittenDataPackedFiles: (
    callback: (event: Electron.IpcRendererEvent, overwrittenDataPackedFiles: Record<string, string[]>) => void,
  ) => ipcRenderer.on("setOverwrittenDataPackedFiles", callback),
  setOutdatedPackFiles: (
    callback: (event: Electron.IpcRendererEvent, outdatedPackFiles: Record<string, string[]>) => void,
  ) => ipcRenderer.on("setOutdatedPackFiles", callback),
  setDataModLastChangedLocal: (callback: (event: Electron.IpcRendererEvent, dataModLastChangedLocal: number) => void) =>
    ipcRenderer.on("setDataModLastChangedLocal", callback),

  setCurrentlyReadingMod: (callback: (event: Electron.IpcRendererEvent, modName: string) => void) =>
    ipcRenderer.on("setCurrentlyReadingMod", callback),
  setLastModThatWasRead: (callback: (event: Electron.IpcRendererEvent, modName: string) => void) =>
    ipcRenderer.on("setLastModThatWasRead", callback),

  getSteamCollectionName: (url: string): Promise<string> => ipcRenderer.invoke("getSteamCollectionName", url),
  requestLanguageChange: (language: string) => ipcRenderer.send("requestLanguageChange", language),
  requestGameChange: (game: string, payload: ConfigSavePayload) => ipcRenderer.send("requestGameChange", game, payload),
  setCurrentLanguage: (callback: (event: Electron.IpcRendererEvent, language: string) => void) =>
    ipcRenderer.on("setCurrentLanguage", callback),
  setCurrentGame: (callback: (event: Electron.IpcRendererEvent, payload: SetCurrentGamePayload) => void) =>
    ipcRenderer.on("setCurrentGame", callback),
  setCurrentGameNaive: (callback: (event: Electron.IpcRendererEvent, game: SupportedGames) => void) =>
    ipcRenderer.on("setCurrentGameNaive", callback),

  getSkillsForSubtype: (subtype: string, subtypeIndex: number, requestId?: string) =>
    ipcRenderer.send("getSkillsForSubtype", subtype, subtypeIndex, requestId),
  prefetchSkillsForSubtype: (subtype: string, subtypeIndex: number): Promise<SkillsData | undefined> =>
    ipcRenderer
      .invoke("prefetchSkillsForSubtype", subtype, subtypeIndex)
      .then((tree: unknown) => parseBackendJson<SkillsData>(tree)),
  setSkillsSelection: (subtype: string, subtypeIndex: number) =>
    ipcRenderer.send("setSkillsSelection", subtype, subtypeIndex),
  createNewSkillTree: (subtype: string) => ipcRenderer.send("createNewSkillTree", subtype),
  getSkillsEditorData: (): Promise<SkillsEditorData | undefined> =>
    ipcRenderer.invoke("getSkillsEditorData").then((data: unknown) => parseBackendJson<SkillsEditorData>(data)),
  saveSkillsPack: (data: any) => ipcRenderer.invoke("saveSkillsPack", data),
  saveSkillsChanges: (data: any) => ipcRenderer.invoke("saveSkillsChanges", data),
  getTechnologyNodeSets: (): Promise<TechnologyNodeSetSummary[]> =>
    ipcRenderer
      .invoke("getTechnologyNodeSets")
      .then((sets: unknown) => parseBackendJson<TechnologyNodeSetSummary[]>(sets) ?? []),
  getTechnologyTree: (setKey: string): Promise<TechnologyTreePayload | undefined> =>
    ipcRenderer
      .invoke("getTechnologyTree", setKey)
      .then((tree: unknown) => parseBackendJson<TechnologyTreePayload | null>(tree) ?? undefined),
  getTechnologyModelKey: (): Promise<string | undefined> => ipcRenderer.invoke("getTechnologyModelKey"),
  getTechnologyCatalog: (): Promise<TechnologyCatalog | undefined> =>
    ipcRenderer.invoke("getTechnologyCatalog").then((catalog: unknown) => parseBackendJson<TechnologyCatalog>(catalog)),
  saveTechnologyPack: (
    payload: SaveTechnologyPackPayload,
  ): Promise<{ success: boolean; packName?: string; packPath?: string; warning?: string; error?: string }> =>
    ipcRenderer.invoke("saveTechnologyPack", payload),
  saveTechnologyChanges: (
    payload: SaveTechnologyChangesPayload,
  ): Promise<{ success: boolean; packName?: string; packPath?: string; warning?: string; error?: string }> =>
    ipcRenderer.invoke("saveTechnologyChanges", payload),
  getBuildingsCatalog: (enabledMods: Mod[], pendingEdits?: BuildingsEditState): Promise<BuildingsCatalogResponse> =>
    // The main process answers with the backend's JSON text (the catalog is large); failures are plain objects.
    ipcRenderer
      .invoke("getBuildingsCatalog", enabledMods, pendingEdits)
      .then((response: unknown) => parseBackendJson<BuildingsCatalogResponse>(response)!),
  onBuildingsDataRebuild: (callback: (event: Electron.IpcRendererEvent, isRebuilding: boolean) => void) => {
    ipcRenderer.on("buildingsDataRebuild", callback);
    return () => {
      ipcRenderer.removeListener("buildingsDataRebuild", callback);
    };
  },
  getBuildingsRegionView: (
    enabledMods: Mod[],
    query: BuildingsRegionQuery,
    pendingEdits?: BuildingsEditState,
  ): Promise<BuildingsRegionViewResponse> =>
    ipcRenderer.invoke("getBuildingsRegionView", enabledMods, query, pendingEdits),
  getBuildingsCaiRows: (
    enabledMods: Mod[],
    chainKey: string,
    pendingEdits?: BuildingsEditState,
  ): Promise<BuildingsCaiRowsResponse> =>
    ipcRenderer.invoke("getBuildingsCaiRows", enabledMods, chainKey, pendingEdits),
  getAncillariesCatalog: (
    enabledMods: Mod[],
    pendingEdits?: AncillariesEditState,
  ): Promise<AncillariesCatalogResponse> =>
    // The main process answers with the backend's JSON text (the catalog is large); failures are plain objects.
    ipcRenderer
      .invoke("getAncillariesCatalog", enabledMods, pendingEdits)
      .then((response: unknown) => parseBackendJson<AncillariesCatalogResponse>(response)!),
  getAncillariesDetail: (
    enabledMods: Mod[],
    key: string,
    pendingEdits?: AncillariesEditState,
  ): Promise<AncillariesDetailResponse> => ipcRenderer.invoke("getAncillariesDetail", enabledMods, key, pendingEdits),
  getEsfMap: (enabledMods: Mod[], campaignName?: string): Promise<EsfMapResponse> =>
    // The main process answers with the backend's JSON text (the payload is large); failures are plain objects.
    ipcRenderer
      .invoke("getEsfMap", enabledMods, campaignName)
      .then((response: unknown) => parseBackendJson<EsfMapResponse>(response)!),
  searchInsidePacks: (searchTerm: string, mods: Mod[]) => ipcRenderer.send("searchInsidePacks", searchTerm, mods),
  setPackSearchResults: (callback: (event: Electron.IpcRendererEvent, packNames: string[]) => void) =>
    ipcRenderer.on("setPackSearchResults", callback),
  runGlobalSearch: (request: GlobalSearchRequest): Promise<GlobalSearchResponse> =>
    ipcRenderer.invoke("runGlobalSearch", request),
  cancelGlobalSearch: () => ipcRenderer.send("cancelGlobalSearch"),
  // The unsubscribe-returning shape, like onVanillaDbCacheBuildProgress: the panel mounts and
  // unmounts with the viewer's bottom dock, so a plain `on` would stack listeners.
  onGlobalSearchProgress: (callback: (event: Electron.IpcRendererEvent, progress: GlobalSearchProgress) => void) => {
    ipcRenderer.on("setGlobalSearchProgress", callback);
    return () => {
      ipcRenderer.removeListener("setGlobalSearchProgress", callback);
    };
  },
  onGlobalSearchResults: (callback: (event: Electron.IpcRendererEvent, batch: GlobalSearchResultBatch) => void) => {
    ipcRenderer.on("setGlobalSearchResults", callback);
    return () => {
      ipcRenderer.removeListener("setGlobalSearchResults", callback);
    };
  },
  terminateGame: () => ipcRenderer.send("terminateGame"),

  setDBNameToDBVersions: (
    callback: (
      event: Electron.IpcRendererEvent,
      DBNameToDBVersions: Record<string, DBVersion[]>,
      DBFieldsThatReference: Record<DBFileName, Record<DBFieldName, string[]>>,
      referencedColums: Record<string, string[]>,
    ) => void,
  ) => ipcRenderer.on("setDBNameToDBVersions", callback),
  executeDBDuplication: (
    packPath: string,
    nodesNamesToDuplicate: string[],
    nodeNameToRef: Record<string, IViewerTreeNodeWithData>,
    nodeNameToRenameValue: Record<string, string>,
    defaultNodeNameToRenameValue: Record<string, string>,
    treeData: IViewerTreeNodeWithData,
    DBCloneSaveOptions: DBCloneSaveOptions,
  ): Promise<DBCloneExecutionResult> =>
    ipcRenderer.invoke(
      "executeDBDuplication",
      packPath,
      nodesNamesToDuplicate,
      nodeNameToRef,
      nodeNameToRenameValue,
      defaultNodeNameToRenameValue,
      treeData,
      DBCloneSaveOptions,
    ),
  cancelDBDuplication: () => ipcRenderer.send("cancelDBDuplication"),
  buildDBIndirectReferences: (
    packPath: string,
    selectedNode: IViewerTreeNodeWithData,
    existingRefs: DBCell[],
  ): Promise<IViewerTreeNodeWithData[]> =>
    ipcRenderer.invoke("buildDBIndirectReferences", packPath, selectedNode, existingRefs),
  buildDBReferenceTree: (
    packPath: string,
    currentDBTableSelection: DBTableSelection,
    deepCloneTarget: { row: number; col: number },
    existingRefs: DBCell[],
    selectedNodesByName: IViewerTreeNodeWithData[],
    existingTree?: IViewerTreeNodeWithData,
  ): Promise<IViewerTreeNodeWithData | undefined> =>
    ipcRenderer.invoke(
      "buildDBReferenceTree",
      packPath,
      currentDBTableSelection,
      deepCloneTarget,
      existingRefs,
      selectedNodesByName,
      existingTree,
    ),

  getDBNameToDBVersions: (): Promise<Record<string, DBVersion[]>> => ipcRenderer.invoke("getDBNameToDBVersions"),

  getDefaultTableVersions: (): Promise<Record<string, number>> => ipcRenderer.invoke("getDefaultTableVersions"),

  getListOfPacksInSave: (saveName: string): Promise<string[]> => ipcRenderer.invoke("getListOfPacksInSave", saveName),

  getPackFilesList: (packPath: string): Promise<string[]> => ipcRenderer.invoke("getPackFilesList", packPath),
  getViewerPackCatalog: (): Promise<{
    success: boolean;
    packs?: Array<{
      path: string;
      name: string;
      humanName?: string;
      isEnabled: boolean;
      isInData: boolean;
      /** Lower values are the sources chosen first for same-named mods. */
      priority?: number;
    }>;
    error?: string;
  }> => ipcRenderer.invoke("getViewerPackCatalog"),
  copyPackedFileToPack: (
    sourcePackPath: string,
    filePath: string,
    targetPackPath: string,
    overwriteExisting?: boolean,
    destinationFilePath?: string,
  ): Promise<{
    success: boolean;
    targetPackPath?: string;
    filePath?: string;
    overwriteRequired?: boolean;
    tableNameRequired?: boolean;
    tableName?: string;
    error?: string;
  }> =>
    ipcRenderer.invoke(
      "copyPackedFileToPack",
      sourcePackPath,
      filePath,
      targetPackPath,
      overwriteExisting,
      destinationFilePath,
    ),
  getPackRowsForSave: (packPath: string, tableNames: string[], includeLocs: boolean): Promise<PackRowsForSave> =>
    ipcRenderer.invoke("getPackRowsForSave", packPath, tableNames, includeLocs),
  renamePackedFiles: (
    packPath: string,
    searchRegex: string,
    replaceText: string,
    useRegex: boolean,
    isDev?: boolean,
    pathFilter?: string,
  ): Promise<void> =>
    ipcRenderer.invoke("renamePackedFiles", packPath, searchRegex, replaceText, useRegex, isDev, pathFilter),
  deletePackedFiles: (
    packPath: string,
    filePaths: string[],
  ): Promise<{ success: boolean; removedPaths?: string[]; error?: string }> =>
    ipcRenderer.invoke("deletePackedFiles", packPath, filePaths),
  renamePackedFilesInPack: (
    packPath: string,
    entries: PackFileRenameEntry[],
  ): Promise<{ success: boolean; removedPaths?: string[]; error?: string }> =>
    ipcRenderer.invoke("renamePackedFilesInPack", packPath, entries),

  executeNodeGraph: (graphExecutionRequest: {
    nodes: Array<{
      id: string;
      type: string;
      data: {
        label: string;
        type: string;
        isDisabled?: boolean;
        textValue?: string;
        outputType?: string;
        inputType?: string;
      };
    }>;
    connections: Array<{
      id: string;
      sourceId: string;
      targetId: string;
      sourceType?: string;
      targetType?: string;
    }>;
    flowExecution?: {
      flowFileName?: string;
      flowSourcePackPath?: string;
      flowSourcePackName?: string;
    };
  }): Promise<{
    success: boolean;
    executionResults: Array<[string, { success: boolean; data?: any; error?: string; warnings?: string[] }]>;
    totalExecuted: number;
    successCount: number;
    failureCount: number;
    skippedNodeIds?: string[];
    error?: string;
  }> => ipcRenderer.invoke("executeNodeGraph", graphExecutionRequest),

  saveNodeFlow: (
    flowName: string,
    flowData: string,
    packPath: string,
  ): Promise<{
    success: boolean;
    filePath?: string;
    error?: string;
  }> => ipcRenderer.invoke("saveNodeFlow", flowName, flowData, packPath),

  saveDBTableEdits: (
    packPath: string,
    packedFile: PackedFile,
  ): Promise<{
    success: boolean;
    error?: string;
  }> => ipcRenderer.invoke("saveDBTableEdits", packPath, packedFile),

  saveTextPackedFileEdits: (
    packPath: string,
    filePath: string,
    text: string,
  ): Promise<{
    success: boolean;
    error?: string;
  }> => ipcRenderer.invoke("saveTextPackedFileEdits", packPath, filePath, text),

  savePackWithUnsavedFiles: (
    packPath: string,
  ): Promise<{
    success: boolean;
    savedPath?: string;
    replacedOriginal?: boolean;
    warning?: string;
    error?: string;
  }> => ipcRenderer.invoke("savePackWithUnsavedFiles", packPath),

  savePackAsWithUnsavedFiles: (
    packPath: string,
    newPackName: string,
    newPackDirectory: string,
    overwriteExisting?: boolean,
  ): Promise<{
    success: boolean;
    savedPath?: string;
    /** A pack is already at savedPath and overwriteExisting was not set. Nothing was written. */
    alreadyExists?: boolean;
    warning?: string;
    error?: string;
  }> => ipcRenderer.invoke("savePackAsWithUnsavedFiles", packPath, newPackName, newPackDirectory, overwriteExisting),

  getVisualsUnitsData: (
    enabledMods: Mod[],
  ): Promise<{
    success: boolean;
    sessionId?: string;
    units?: {
      unitKey: string;
      faction: string;
      localizedName: string;
      variantName?: string;
      variantMeshPath?: string;
      originPackPath: string;
      originLabel: string;
      cultureKey?: string;
      cultureName?: string;
      cultures?: { key: string; name: string }[];
      caste?: string;
    }[];
    error?: string;
  }> =>
    // The main process answers with the JSON text of the response (the unit list is not parsed there).
    ipcRenderer
      .invoke("getVisualsUnitsData", enabledMods)
      .then((response: unknown) => (typeof response === "string" ? JSON.parse(response) : response)),

  getVisualsUnitParts: (
    enabledMods: Mod[],
  ): Promise<{ success: boolean; units?: Record<string, VisualsUnitPartsInfo>; error?: string }> =>
    // The main process answers with the backend's JSON text; failures are plain objects.
    ipcRenderer
      .invoke("getVisualsUnitParts", enabledMods)
      .then((response: unknown) =>
        parseBackendJson<{ success: boolean; units?: Record<string, VisualsUnitPartsInfo>; error?: string }>(response)!,
      ),

  getUnitViewerCatalog: (enabledMods: Mod[]): Promise<UnitViewerCatalogResponse> =>
    ipcRenderer
      .invoke("getUnitViewerCatalog", enabledMods)
      .then((response: unknown) => parseBackendJson<UnitViewerCatalogResponse>(response)!),

  getUnitViewerDetails: (sessionId: string, unitKey: string): Promise<UnitViewerDetailsResponse> =>
    ipcRenderer.invoke("getUnitViewerDetails", sessionId, unitKey),

  getUnitViewerAnimationBinClips: (
    sessionId: string,
    tableName: string,
    profile: "ground" | "rider" | "flying" | "riderFlying" = "ground",
  ): Promise<{
    success: boolean;
    clips?: string[];
    standingClip?: string;
    standingClipMetadataPath?: string;
    fragmentPath?: string;
    error?: string;
  }> => ipcRenderer.invoke("getUnitViewerAnimationBinClips", sessionId, tableName, profile),

  getUnitViewerSkeletonAnim: (
    sessionId: string,
    assetPath: string,
  ): Promise<{
    success: boolean;
    resolvedPath?: string;
    bones?: Array<{
      name: string;
      parent: number;
      translation: [number, number, number];
      rotation: [number, number, number, number];
    }>;
    error?: string;
  }> => ipcRenderer.invoke("getUnitViewerSkeletonAnim", sessionId, assetPath),

  getUnitViewerVariantMeshCatalog: (sessionId: string, assetPath: string): Promise<VariantMeshCatalogResponse> =>
    // A success is the backend's JSON text; failures are plain objects.
    ipcRenderer
      .invoke("getUnitViewerVariantMeshCatalog", sessionId, assetPath)
      .then((response: unknown) => (typeof response === "string" ? JSON.parse(response) : response)),

  getVisualsVariantMeshCatalog: (sessionId: string, assetPath: string): Promise<VariantMeshCatalogResponse> =>
    // The main process answers a success as the backend's JSON text; failures are plain objects.
    ipcRenderer
      .invoke("getVisualsVariantMeshCatalog", sessionId, assetPath)
      .then((response: unknown) => (typeof response === "string" ? JSON.parse(response) : response)),

  onWh3AssetHostDecisionRequest: (
    callback: (event: Electron.IpcRendererEvent, request: Wh3AssetHostDecisionRequest) => void,
  ) => {
    ipcRenderer.on("wh3AssetHostDecisionRequest", callback);
    return () => ipcRenderer.removeListener("wh3AssetHostDecisionRequest", callback);
  },
  onWh3AssetHostDecisionCancelled: (callback: (event: Electron.IpcRendererEvent, value: { requestId: string }) => void) => {
    ipcRenderer.on("wh3AssetHostDecisionCancelled", callback);
    return () => ipcRenderer.removeListener("wh3AssetHostDecisionCancelled", callback);
  },

  respondWh3AssetHostDecision: (
    requestId: string,
    action: Wh3AssetHostDecisionAction,
  ): Promise<{ success: boolean; error?: string }> =>
    ipcRenderer.invoke("respondWh3AssetHostDecision", requestId, action),

  startWh3AssetHost: (): Promise<{ success: boolean; error?: string }> => ipcRenderer.invoke("startWh3AssetHost"),
  stopWh3AssetHost: (): Promise<{ success: boolean }> => ipcRenderer.invoke("stopWh3AssetHost"),
  onWh3AssetHostReset: (callback: () => void) => {
    const listener = () => callback();
    ipcRenderer.on("wh3AssetHostReset", listener);
    return () => ipcRenderer.removeListener("wh3AssetHostReset", listener);
  },

  // The renderer side is `visuals/modelPreviewApi.ts`, which shapes and types these.
  exportVisualsModel: (assetPath: string, mods: unknown[], animationPaths: unknown[], variantSelections: unknown[], ddsTextures: boolean) =>
    ipcRenderer.invoke("exportVisualsModel", assetPath, mods, animationPaths, variantSelections, ddsTextures),
  exportVisualsModelAnimations: (assetPath: string, mods: unknown[], animationSelections: unknown[], variantSelections: unknown[]) =>
    ipcRenderer.invoke("exportVisualsModelAnimations", assetPath, mods, animationSelections, variantSelections),
  exportVisualsModelBatch: (assetPath: string, mods: unknown[], animationPaths: unknown[], items: unknown[], ddsTextures: boolean) =>
    ipcRenderer.invoke("exportVisualsModelBatch", assetPath, mods, animationPaths, items, ddsTextures),
  getVisualsModelAnimationCatalog: (assetPath: string, mods: unknown[]) =>
    ipcRenderer.invoke("getVisualsModelAnimationCatalog", assetPath, mods),
  reportVisualsModelPreviewTiming: (report: unknown) => ipcRenderer.invoke("reportVisualsModelPreviewTiming", report),
  releaseVisualsModelPreview: (previewId: string) => ipcRenderer.invoke("releaseVisualsModelPreview", previewId),
  getUnitPainterFactionMaskBindings: (sessionId: string, assetPath: string) =>
    ipcRenderer.invoke("getUnitPainterFactionMaskBindings", sessionId, assetPath),
  exportUnitPainterTextures: (
    assetPath: string,
    mods: unknown[],
    variantSelections: unknown[],
    textures: unknown[],
    projectState: unknown,
    targetPackPath?: string,
  ) => ipcRenderer.invoke("exportUnitPainterTextures", assetPath, mods, variantSelections, textures, projectState, targetPackPath),
  openUnitPainterProject: (packPath?: string) => ipcRenderer.invoke("openUnitPainterProject", packPath),

  prewarmUnitViewerAssets: (sessionId: string, assetPaths: string[]): Promise<UnitViewerAssetsPrewarmResponse> =>
    ipcRenderer.invoke("prewarmUnitViewerAssets", sessionId, assetPaths),

  readVariantMeshDefinition: (
    sessionId: string,
    fileName: string,
  ): Promise<{
    success: boolean;
    text?: string;
    resolved?: { packPath: string; fileName: string };
    error?: string;
  }> => ipcRenderer.invoke("readVariantMeshDefinition", sessionId, fileName),

  searchVisualsFiles: (
    sessionId: string,
    query: string,
    offset?: number,
    limit?: number,
  ): Promise<{
    success: boolean;
    total?: number;
    results?: {
      path: string;
      ext: "variantmeshdefinition" | "wsmodel" | "rigid_model_v2" | "xml.material" | "dds";
    }[];
    error?: string;
  }> =>
    // The main process answers a success as the backend's JSON text; failures are plain objects.
    ipcRenderer
      .invoke("searchVisualsFiles", sessionId, query, offset, limit)
      .then((response: unknown) => (typeof response === "string" ? JSON.parse(response) : response)),

  openInAssetEditor: (
    sessionId: string,
    packInternalPath: string,
    mode: "new" | "existing",
    preferredPackPath?: string,
  ): Promise<{
    success: boolean;
    resolved?: { packPath: string; fileName: string };
    response?: { ok?: boolean; error?: string; normalizedPath?: string };
    error?: string;
  }> => ipcRenderer.invoke("openInAssetEditor", sessionId, packInternalPath, mode, preferredPackPath),

  readFileFromPack: (
    packPath: string,
    fileName: string,
  ): Promise<{
    success: boolean;
    text?: string;
    base64?: string;
    mimeType?: string;
    error?: string;
  }> => ipcRenderer.invoke("readFileFromPack", packPath, fileName),

  listNativePatchFlowTemplates: (
    packPath: string,
  ): Promise<{
    success: boolean;
    templates?: Array<{
      path: string;
      id: string;
      version: string;
      name: string;
      fingerprint: string;
      scalars: Array<{
        id: string;
        parameter: string;
        type: "bool" | "u32" | "i32" | "f32" | "ascii_key_list";
        default?: unknown;
        min?: number;
        max?: number;
        capacity?: number;
        max_key_bytes?: number;
      }>;
      tables: Array<{
        id: string;
        table_name: string;
        parameter: string;
        max_rows: number;
        group_by: string;
        value_column: string;
        provider_merge: "identical_by_group";
        columns: Array<{ name: string; type: "ascii" | "bool" | "u32" | "i32" | "f32"; max_bytes?: number }>;
      }>;
    }>;
    errors?: Array<{ path: string; error: string }>;
    error?: string;
  }> => ipcRenderer.invoke("listNativePatchFlowTemplates", packPath),

  inspectOnnxFlowPack: (request: {
    packPath: string;
    mode: "bundle" | "standalone";
    rootTableName: string;
    modelsDirectory?: string;
    modelsManifestPath?: string;
    preprocessorManifestPath?: string;
    preprocessorModelPath?: string;
    standaloneModelPath?: string;
  }): Promise<{
    success: boolean;
    mode?: "bundle" | "standalone";
    inputs?: Array<{
      name: string;
      type: "float32" | "string";
      width?: number;
      defaultBinding?: Record<string, unknown>;
      options?: Array<{ id: string; tableName: string; column: string; path: unknown[]; label: string }>;
    }>;
    models?: Array<{
      key: string;
      file?: string;
      constant?: number;
      defaultTableName: string;
      defaultColumn: string;
      defaultBinding?: Record<string, unknown>;
      paths?: unknown[][];
    }>;
    outputs?: Array<{ name: string; type: string; shape: Array<number | string> }>;
    bindingCandidates?: {
      columns: Array<{
        id: string;
        tableName: string;
        column: string;
        path: unknown[];
        label: string;
        fieldType?: string;
      }>;
      references: Array<{
        id: string;
        tableName: string;
        column: string;
        path: unknown[];
        label: string;
        fieldType?: string;
      }>;
    };
    defaultOutput?: { tableName: string; column: string; paths: unknown[][] };
    warnings?: string[];
    errors?: string[];
    error?: string;
  }> => ipcRenderer.invoke("inspectOnnxFlowPack", request),

  getFlowFilesFromPack: (
    packPath: string,
  ): Promise<{
    success: boolean;
    flowFiles?: { name: string; content: string }[];
    error?: string;
  }> => ipcRenderer.invoke("getFlowFilesFromPack", packPath),

  getFlowPackCatalog: (): Promise<{
    success: boolean;
    packs?: Array<{
      path: string;
      name: string;
      humanName?: string;
      isEnabled: boolean;
      hasFlows: boolean;
    }>;
    error?: string;
  }> => ipcRenderer.invoke("getFlowPackCatalog"),

  selectFlowPackFile: (): Promise<string | undefined> => ipcRenderer.invoke("selectFlowPackFile"),

  selectFlowPackSavePath: (suggestedName?: string): Promise<string | undefined> =>
    ipcRenderer.invoke("selectFlowPackSavePath", suggestedName),

  saveFlowToPack: (
    packPath: string,
    flowName: string,
    flowData: string,
    overwriteExisting?: boolean,
  ): Promise<{
    success: boolean;
    alreadyExists?: boolean;
    packPath?: string;
    flowName?: string;
    error?: string;
  }> => ipcRenderer.invoke("saveFlowToPack", packPath, flowName, flowData, overwriteExisting),

  writeTextFilesToDirectory: (
    baseDirectory: string,
    files: { relativePath: string; content: string }[],
  ): Promise<{
    success: boolean;
    writtenFiles?: string[];
    error?: string;
  }> => ipcRenderer.invoke("writeTextFilesToDirectory", baseDirectory, files),

  selectDirectory: (defaultPath?: string): Promise<string | undefined> =>
    ipcRenderer.invoke("selectDirectory", defaultPath),

  selectImportFiles: (): Promise<string[]> => ipcRenderer.invoke("selectImportFiles"),

  selectImportFolders: (): Promise<string[]> => ipcRenderer.invoke("selectImportFolders"),

  planPackImportFromDisk: (
    packPath: string,
    sources: PackImportSource[],
    targetFolder: string,
  ): Promise<PackImportPlan> => ipcRenderer.invoke("planPackImportFromDisk", packPath, sources, targetFolder),

  applyPackImportFromDisk: (packPath: string, items: PackImportItem[]): Promise<PackImportApplyResult> =>
    ipcRenderer.invoke("applyPackImportFromDisk", packPath, items),

  exportPackedFilesToDirectory: (
    packPath: string,
    outputDirectory: string,
    filePaths: string[] | "all",
  ): Promise<PackExportResult> =>
    ipcRenderer.invoke("exportPackedFilesToDirectory", packPath, outputDirectory, filePaths),

  extractVisualsFilesToDirectory: (
    sessionId: string,
    outputDirectory: string,
    filePaths: string[],
    preserveFolders: boolean,
    preferredPackPath?: string,
    excludeCommonTextures?: boolean,
    recursive?: boolean,
  ): Promise<PackExportResult> =>
    ipcRenderer.invoke(
      "extractVisualsFilesToDirectory",
      sessionId,
      outputDirectory,
      filePaths,
      preserveFolders,
      preferredPackPath,
      excludeCommonTextures,
      recursive,
    ),

  getDataFolder: (): Promise<string | undefined> => ipcRenderer.invoke("getDataFolder"),

  exportCompatReport: (
    reportText: string,
    suggestedName: string,
  ): Promise<{ success: boolean; savedPath?: string; canceled?: boolean; error?: string }> =>
    ipcRenderer.invoke("exportCompatReport", reportText, suggestedName),

  exportRegionOwnership: (
    json: string,
    suggestedName: string,
  ): Promise<{ success: boolean; savedPath?: string; canceled?: boolean; error?: string }> =>
    ipcRenderer.invoke("exportRegionOwnership", json, suggestedName),

  /** With `saveName` (a file in the game saves folder) the save is read directly, without the open dialog. */
  importRegionOwnership: (
    saveName?: string,
  ): Promise<{
    success: boolean;
    text?: string;
    filePath?: string;
    /** Set for `.save`/`.esf` imports: the save's campaign key (may be null) and undecoded-field notes. */
    campaignKey?: string | null;
    warnings?: string[];
    canceled?: boolean;
    error?: string;
  }> => ipcRenderer.invoke("importRegionOwnership", saveName),

  /** Writes the map edits into a copy of the save `sourcePath` (save dialog; never overwrites the source). */
  exportCampaignSave: (
    sourcePath: string,
    edits: { ownership?: Record<string, string | null>; actions: unknown[] },
  ): Promise<{
    success: boolean;
    savedPath?: string;
    applied?: string[];
    skipped?: string[];
    canceled?: boolean;
    error?: string;
  }> => ipcRenderer.invoke("exportCampaignSave", sourcePath, edits),

  updateCustomModSources: (data: {
    game: SupportedGames;
    customModFolders: CustomModFolder[];
    modSourceOrder: string[];
  }): Promise<{ success: boolean; folderPaths?: GameFolderPaths; error?: string }> =>
    ipcRenderer.invoke("updateCustomModSources", data),

  getCustomModFolderStatuses: (folderPaths: string[]): Promise<Record<string, boolean>> =>
    ipcRenderer.invoke("getCustomModFolderStatuses", folderPaths),

  copyModsToNewCustomFolder: (data: {
    destinationPath: string;
    modPaths: string[];
    overwrite: boolean;
  }): Promise<{
    success: boolean;
    copied?: string[];
    failed?: Array<{ path: string; error: string }>;
    conflicts?: string[];
    requiresConfirmation?: boolean;
    folderPaths?: GameFolderPaths;
    error?: string;
  }> => ipcRenderer.invoke("copyModsToNewCustomFolder", data),

  syncWorkshopModsToCustomFolder: (data: {
    customSourceId: string;
    enabledWorkshopModNames: string[];
  }): Promise<{
    success: boolean;
    updated?: string[];
    added?: string[];
    failed?: Array<{ path: string; error: string }>;
    error?: string;
  }> => ipcRenderer.invoke("syncWorkshopModsToCustomFolder", data),

  createNewPack: (
    packName: string,
    packDirectory: string,
  ): Promise<{
    success: boolean;
    packPath?: string;
    error?: string;
  }> => ipcRenderer.invoke("createNewPack", packName, packDirectory),

  syncIsFeaturesForModdersEnabled: (isFeaturesForModdersEnabled: boolean) =>
    ipcRenderer.send("syncIsFeaturesForModdersEnabled", isFeaturesForModdersEnabled),
  syncModdersPrefix: (moddersPrefix: string) => ipcRenderer.send("syncModdersPrefix", moddersPrefix),
  syncTreeDisplayModes: (treeDisplayModes: {
    skillTreesDisplayMode: TreeDisplayMode;
    technologyTreesDisplayMode: TreeDisplayMode;
  }) => ipcRenderer.send("syncTreeDisplayModes", treeDisplayModes),

  setIsFeaturesForModdersEnabled: (callback: (event: any, isFeaturesForModdersEnabled: boolean) => void) =>
    ipcRenderer.on("setIsFeaturesForModdersEnabled", callback),
  setModdersPrefix: (callback: (event: any, moddersPrefix: string) => void) =>
    ipcRenderer.on("setModdersPrefix", callback),
  setRecentPackPaths: (callback: (event: Electron.IpcRendererEvent, packPaths: string[]) => void) =>
    ipcRenderer.on("setRecentPackPaths", callback),
};

// The renderer's contract is `WhmmApi`: a missing or mistyped member fails the assignment below, an extra one the assert.
type Assert<T extends true> = T;
export type _NoMemberOutsideTheContract = Assert<
  Exclude<keyof typeof api, keyof WhmmApi> extends never ? true : false
>;

window.api = api;
// contextBridge.exposeInMainWorld("api", api);
