/**
 * The `window.api` type, declared apart so that neither the renderer nor its types need the shim. The Tauri shim
 * (`tauriApi.ts`) returns exactly this type and `apiMembers.ts` must list exactly its keys.
 */
import type { BinAnimationEntry } from "../visuals/animationCategories";
import type { VisualsUnitPartsInfo } from "../visuals/unitParts";
import type { DBFieldName, DBFileName, DBVersion, PackCollisions, PackedFile } from "../packFileTypes";
import type { GameFolderPaths, GameFolderPathsRequest } from "../gameFolderPaths";
import type { SupportedGames } from "../supportedGames";
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "../utility/gameLogTypes";
import type {
  UnitViewerAssetsPrewarmResponse,
  UnitViewerCatalogResponse,
  UnitViewerDetailsResponse,
  UnitViewerLookChangesResponse,
  UnitViewerLookSidesResponse,
  UnitViewerModVariantsResponse,
} from "../unitViewer/types";
import type { VariantMeshCatalogResponse } from "../visuals/variantMesh";
import type { AppControlRequest, AppControlResponse } from "../appControl/protocol";
import type {
  BuildingsCaiRowsResponse,
  BuildingsCatalogResponse,
  BuildingsLandmarksQuery,
  BuildingsLandmarksResponse,
  BuildingsRegionQuery,
  BuildingsRegionViewResponse,
} from "../buildingsData/types";
import type { BuildingsEditState } from "../buildingsData/edits";
import type { AncillariesCatalogResponse, AncillariesDetailResponse } from "../ancillariesData/types";
import type { AncillariesEditState } from "../ancillariesData/edits";
import type {
  GlobalSearchProgress,
  GlobalSearchRequest,
  GlobalSearchResponse,
  GlobalSearchResultBatch,
} from "../globalSearch/types";
import type { RunDbTableTool } from "../dbTableTools/types";
import type { EsfMapResponse } from "../esfMap/types";
import type { PackRowsForSave } from "../utility/packRowsForSave";
import type { PackFileRenameEntry } from "../utility/packFileRenamePlan";
import type { ViewerTarget } from "./tauriBindings";
import type {
  CompressionAnalysisProgress,
  CompressionAnalysisRequest,
  CompressionAnalysisStartResponse,
  CompressPackRequest,
  CompressPackResponse,
} from "../compressionAnalysis";
import type { Wh3AssetHostDecisionAction, Wh3AssetHostDecisionRequest } from "../wh3AssetHostDecision";

/** The first argument of an event callback; the renderer does not read it. */
export type RendererEvent = unknown;

export interface WhmmApi {
  startGame: (
    mods: Mod[],
    areModsInOrder: boolean,
    startGameOptions: StartGameOptions,
    name?: string,
  ) => string | undefined;
  exportModsToClipboard: (mods: Mod[], availableMods: Mod[]) => void;
  exportModNamesToClipboard: (mods: Mod[]) => void;
  createSteamCollection: (mods: Mod[]) => void;
  importSteamCollection: (
    steamCollectionURL: string,
    isImmediateImport: boolean,
    doDisableOtherMods: boolean,
    isLoadOrdered: boolean,
    doCreatePreset: boolean,
    presetName: string,
    isPresetLoadOrdered: boolean,
  ) => void;
  subscribeToMods: (ids: string[]) => void;
  openFolderInExplorer: (path: string) => void;
  openDirectoryInExplorer: (path: string) => void;
  openDiagnosticPath: (target: DiagnosticPathTarget, copyPath: boolean) => Promise<DiagnosticPathResult>;
  openInSteam: (url: string) => void;
  openPack: (path: string) => void;
  getPacksInSave: (saveName: string) => void;
  requestSaves: () => void;
  putPathInClipboard: (path: string) => void;
  copyModToData: (path: string) => void;
  compareModsByteForByte: (
    modPath: string,
    workshopModPath: string,
  ) => Promise<{
    success: boolean;
    identical?: boolean;
    error?: string;
  }>;
  updateMod: (mod: Mod, contentMod: Mod) => void;
  uploadMod: (mod: Mod) => void;
  fakeUpdatePack: (mod: Mod) => void;
  makePackBackup: (mod: Mod) => void;
  forceModDownload: (mod: Mod) => void;
  unsubscribeToMod: (mod: Mod) => void;
  deletePack: (mod: Mod) => void;
  forceDownloadMods: (modIds: string[]) => void;
  repairOutdatedWorkshopMods: (requests: WorkshopModRepairRequest[]) => void;
  cancelWorkshopRepairAndResubscribeMods: (mods: Mod[]) => void;
  forceResubscribeMods: (mods: Mod[]) => void;
  handleLog: (callback: (event: RendererEvent, msg: string) => void) => void;
  workshopUpdateCheck: (callback: (event: RendererEvent, message: WorkshopUpdateCheckMessage) => void) => void;
  subscribedToMods: (callback: (event: RendererEvent, ids: string[]) => void) => void;
  importSteamCollectionResponse: (
    callback: (event: RendererEvent, importSteamCollection: ImportSteamCollection) => void,
  ) => void;
  setIsDev: (callback: (event: RendererEvent, isDev: boolean) => void) => void;
  setIsAdmin: (callback: (event: RendererEvent, isAdmin: boolean) => void) => void;
  setCanCreateSymbolicLinks: (callback: (event: RendererEvent, canCreate: boolean) => void) => void;
  setIsWH3Running: (callback: (event: RendererEvent, isWH3Running: boolean) => void) => void;
  setStartArgs: (callback: (event: RendererEvent, startArgs: string[]) => void) => void;
  packsInSave: (callback: (event: RendererEvent, packNames: string[]) => void) => void;
  sendApiExists: () => void;
  rendererMainMounted: () => void;
  viewerIsReady: () => void;
  skillsAreReady: () => void;
  techTreesAreReady: () => void;
  /** `target` is the shared window unless given. */
  requestOpenModInViewer: (modPath: string, target?: ViewerTarget) => void;
  getPathForFile: (file: File) => string;
  viewerClosedPack: (packPath: string) => void;
  /** Keeps this window open when it is asked to close, and calls back instead. One guard per window. */
  guardWindowClose: (onCloseAttempt: () => void) => () => void;
  /** Closes this window without asking the guard. */
  closeWindow: () => void;
  reloadPackForViewer: (packPath: string) => Promise<ReloadPackForViewerResult>;
  setViewerActivePack: (packPath: string) => void;
  requestOpenSkillsWindow: (mods: Mod[]) => void;
  requestSkillsData: (mods: Mod[]) => void;
  requestOpenTechTreesWindow: () => void;
  setSkillsViewOptions: (skillsViewOptions: SkillsViewOptions) => void;
  setViewerTableOptions: (viewerTableOptions: ViewerTableOptions) => void;
  openModInViewer: (callback: (event: RendererEvent, modPath: string) => void) => void;
  viewerPackChangedOnDisk: (callback: (event: RendererEvent, packPath: string) => void) => void;
  /** Only the Tauri shim sends this: reading a pack for the viewer failed (or, without `error`, is being read). */
  viewerPackLoadFailed: (
    callback: (
      event: RendererEvent,
      failure: {
        packPath: string;
        error?: string;
      },
    ) => void,
  ) => void;
  onSkillsViewOptions: (callback: (event: RendererEvent, skillsViewOptions: SkillsViewOptions) => void) => void;
  onViewerTableOptions: (callback: (event: RendererEvent, viewerTableOptions: ViewerTableOptions) => void) => void;
  readAppConfig: () => void;
  copyToData: (modPathsToCopy?: string[]) => void;
  copyToDataAsSymbolicLink: (modPathsToCopy?: string[]) => void;
  cleanData: () => void;
  cleanSymbolicLinksInData: () => void;
  getWorkshopModStagingInfo: () => Promise<{
    success: boolean;
    size?: number;
    hasContents?: boolean;
    error?: string;
  }>;
  clearWorkshopModStaging: () => Promise<{
    success: boolean;
    removed?: boolean;
    code?: "GAME_RUNNING" | "CLEANUP_FAILED";
    error?: string;
  }>;
  getPackData: (packPath: string, table?: DBTable) => void;
  getPackDataWithLocs: (packPath: string, table?: DBTable) => void;
  getVanillaPackFileTree: (
    packPath: string,
    prefix: string,
  ) => Promise<{
    success: boolean;
    children?: {
      path: string;
      isBranch: boolean;
    }[];
    error?: string;
  }>;
  searchVanillaPackFiles: (
    packPath: string,
    query: string,
  ) => Promise<{
    success: boolean;
    filePaths?: string[];
    folderPaths?: string[];
    truncated?: boolean;
    error?: string;
  }>;
  saveConfig: (payload: ConfigSavePayload) => void;
  readMods: ((
    mods: Mod[],
    skipCollisionCheck?: boolean | undefined,
    canUseCustomizableCache?: boolean | undefined,
  ) => void) & {
    cancel: () => void;
    flush: () => void;
  };
  getUpdateData: () => Promise<any>;
  downloadAndInstallUpdate: (downloadURL: string) => Promise<any>;
  startCompressionAnalysis: (request: CompressionAnalysisRequest) => Promise<CompressionAnalysisStartResponse>;
  compressPack: (request: CompressPackRequest) => Promise<CompressPackResponse>;
  cancelCompressionAnalysis: () => void;
  cancelWorkshopModStaging: (runId?: string) => void;
  skipWorkshopModOptimization: (runId?: string) => void;
  getWorkshopOptimizerCacheInfo: () => Promise<{
    success: boolean;
    size?: number;
    hasContents?: boolean;
    /** The savings line of the latest launch that optimized mods. */
    lastRun?: string;
    error?: string;
  }>;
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
  ) => void;
  getWorkshopOptimizerBackgroundStatus: () => Promise<WorkshopOptimizerBackgroundStatus | undefined>;
  cancelWorkshopOptimizerBackground: () => void;
  runWorkshopOptimizerBackgroundNow: () => void;
  onWorkshopOptimizerBackgroundStatus: (
    callback: (event: RendererEvent, status: WorkshopOptimizerBackgroundStatus) => void,
  ) => () => void;
  onWorkshopOptimizerLastRun: (callback: (event: RendererEvent, text: string) => void) => () => void;
  /** `stopBackground`: stop background optimization first (used when leaving copy mode). */
  clearWorkshopOptimizerCache: (options?: { stopBackground?: boolean }) => Promise<{
    success: boolean;
    code?: "STAGING_ACTIVE" | "CLEAR_FAILED";
    error?: string;
  }>;
  getWorkshopOptimizerRunReport: () => Promise<WorkshopOptimizerRunReport | undefined>;
  onWorkshopOptimizerRunReport: (
    callback: (event: RendererEvent, report: WorkshopOptimizerRunReport) => void,
  ) => () => void;
  openWorkshopOptimizerReport: (modName: string) => Promise<{
    success: boolean;
    error?: string;
  }>;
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
  ) => Promise<{
    success: boolean;
    code?: "BUSY" | "NOT_A_PACK" | "NO_GAME" | "HOST_MISSING";
  }>;
  cancelVisualAssetCheck: () => void;
  getVisualAssetCheckState: () => Promise<VisualAssetCheckState>;
  onVisualAssetCheckState: (callback: (event: RendererEvent, state: VisualAssetCheckState) => void) => () => void;
  backendCommand: (name: string, argsJson: string, requestId?: string) => Promise<string>;
  backendCancel: (requestId: string) => void;
  onBackendEvent: (callback: (name: string, payloadJson: string) => void) => () => void;
  gameLogList: () => Promise<GameLogListResult>;
  gameLogOpen: (path: string) => Promise<GameLogOpenResult>;
  gameLogClose: () => Promise<{
    success: boolean;
  }>;
  gameLogStopWatching: () => Promise<{
    success: boolean;
  }>;
  gameLogSearch: (request: { query: string; isRegex: boolean; caseSensitive: boolean }) => Promise<GameLogSearchResult>;
  /** The installed mods (pack paths) containing each script, keyed as asked; scripts no mod has are left out. */
  gameLogScriptMods: (scripts: string[]) => Promise<Record<string, string[]>>;
  onGameLogAppend: (callback: (payload: { path: string; lines: string[]; isReset: boolean }) => void) => () => void;
  onGameLogErrorCounts: (callback: (counts: Record<string, number>) => void) => () => void;
  onGameLogListChanged: (callback: () => void) => () => void;
  openVisualAssetCheckReport: () => Promise<{
    success: boolean;
    error?: string;
  }>;
  showVisualAssetCheckReportInFolder: () => Promise<{
    success: boolean;
    error?: string;
  }>;
  saveVisualAssetCheckReport: () => Promise<{
    success: boolean;
    canceled?: boolean;
    savedPath?: string;
    error?: string;
  }>;
  onWorkshopModStagingProgress: (
    callback: (event: RendererEvent, progress: WorkshopModStagingProgressEvent) => void,
  ) => () => void;
  onCompressionAnalysisProgress: (
    callback: (event: RendererEvent, progress: CompressionAnalysisProgress) => void,
  ) => () => void;
  fromAppConfig: (callback: (event: RendererEvent, config: ConfigForRenderer) => void) => void;
  failedReadingConfig: (callback: (event: RendererEvent) => void) => void;
  importModsFromUsedMods: (callback: (event: RendererEvent, modNames: string[]) => void) => void;
  modsPopulated: (callback: (event: RendererEvent, mods: Mod[]) => void) => void;
  onAppControlRequest: (callback: (event: RendererEvent, request: AppControlRequest) => void) => void;
  sendAppControlResponse: (response: AppControlResponse) => void;
  sendAppControlReady: () => void;
  sendMainPageReady: () => void;
  addMod: (callback: (event: RendererEvent, mod: Mod) => void) => void;
  setModThumbnails: (callback: (event: RendererEvent, thumbnails: ModThumbnail[]) => void) => void;
  removeMod: (callback: (event: RendererEvent, modPath: string) => void) => void;
  setModData: (callback: (event: RendererEvent, modDatas: ModData[]) => void) => void;
  setPackHeaderData: (callback: (event: RendererEvent, packHeaderData: PackHeaderData[]) => void) => void;
  setModLoadOrderRules: (
    callback: (event: RendererEvent, modLoadOrderRules: Record<string, LoadOrderRule[]>) => void,
  ) => void;
  setPacksData: (callback: (event: RendererEvent, packsData: PackViewData[]) => void) => void;
  applySavedPackData: (callback: (event: RendererEvent, payload: ApplySavedPackDataPayload) => void) => void;
  setUnsavedPacksData: (
    callback: (event: RendererEvent, packPath: string, unsavedFileData: PackedFile[]) => void,
  ) => void;
  setDeletedPackFilePaths: (
    callback: (event: RendererEvent, packPath: string, deletedFilePaths: string[]) => void,
  ) => void;
  setSkillsData: (callback: (event: RendererEvent, skillsData: SkillsData) => void) => void;
  setPackCollisionsCheckProgress: (
    callback: (event: RendererEvent, progressData: PackCollisionsCheckProgressData) => void,
  ) => void;
  onVanillaDbCacheBuildProgress: (
    callback: (event: RendererEvent, progress: VanillaDbCacheBuildProgress) => void,
  ) => () => void;
  setPacksDataRead: (callback: (event: RendererEvent, packPaths: string[]) => void) => void;
  setPackCollisions: (callback: (event: RendererEvent, packCollisions: PackCollisions) => void) => void;
  addToast: (callback: (event: RendererEvent, toast: Toast) => void) => void;
  setDBDuplicationProgress: (callback: (event: RendererEvent, progress: DBDuplicationProgress) => void) => void;
  setAppFolderPaths: (callback: (event: RendererEvent, appFolderPaths: GameFolderPaths) => void) => void;
  requestGameFolderPaths: (callback: (event: RendererEvent, request: GameFolderPathsRequest) => void) => void;
  requestShortcutGame: (callback: (event: RendererEvent, game: SupportedGames) => void) => void;
  getAllModData: (ids: string[]) => void;
  getCustomizableMods: ((modPaths: string[], tables: string[]) => void) & {
    cancel: () => void;
    flush: () => void;
  };
  setCustomizableMods: (callback: (event: RendererEvent, customizableMods: Record<string, string[]>) => void) => void;
  getCompatData: (mods: Mod[]) => void;
  selectContentFolder: (requestedGame: SupportedGames | undefined) => void;
  selectWarhammer3Folder: (requestedGame: SupportedGames | undefined) => void;
  savesPopulated: (callback: (event: RendererEvent, saves: GameSave[]) => void) => void;
  setContentFolder: (callback: (event: RendererEvent, path: string) => void) => void;
  setWarhammer3Folder: (callback: (event: RendererEvent, path: string) => void) => void;
  setOverwrittenDataPackedFiles: (
    callback: (event: RendererEvent, overwrittenDataPackedFiles: Record<string, string[]>) => void,
  ) => void;
  setOutdatedPackFiles: (callback: (event: RendererEvent, outdatedPackFiles: Record<string, string[]>) => void) => void;
  setDataModLastChangedLocal: (callback: (event: RendererEvent, dataModLastChangedLocal: number) => void) => void;
  setCurrentlyReadingMod: (callback: (event: RendererEvent, modName: string) => void) => void;
  setLastModThatWasRead: (callback: (event: RendererEvent, modName: string) => void) => void;
  getSteamCollectionName: (url: string) => Promise<string>;
  requestLanguageChange: (language: string) => void;
  requestGameChange: (game: string, payload: ConfigSavePayload) => void;
  getInstalledGames: () => Promise<SupportedGames[]>;
  /** Answers the shortcut's path. */
  createGameShortcut: (game: SupportedGames, location: ShortcutLocation) => Promise<string>;
  setCurrentLanguage: (callback: (event: RendererEvent, language: string) => void) => void;
  setCurrentGame: (callback: (event: RendererEvent, payload: SetCurrentGamePayload) => void) => void;
  setCurrentGameNaive: (callback: (event: RendererEvent, game: SupportedGames) => void) => void;
  getSkillsForSubtype: (subtype: string, subtypeIndex: number, requestId?: string) => void;
  prefetchSkillsForSubtype: (subtype: string, subtypeIndex: number) => Promise<SkillsData | undefined>;
  setSkillsSelection: (subtype: string, subtypeIndex: number) => void;
  createNewSkillTree: (subtype: string) => void;
  getSkillsEditorData: () => Promise<SkillsEditorData | undefined>;
  saveSkillsPack: (data: any) => Promise<any>;
  saveSkillsChanges: (data: any) => Promise<any>;
  getTechnologyNodeSets: () => Promise<TechnologyNodeSetSummary[]>;
  getTechnologyTree: (setKey: string) => Promise<TechnologyTreePayload | undefined>;
  getTechnologyModelKey: () => Promise<string | undefined>;
  getTechnologyCatalog: () => Promise<TechnologyCatalog | undefined>;
  saveTechnologyPack: (payload: SaveTechnologyPackPayload) => Promise<{
    success: boolean;
    packName?: string;
    packPath?: string;
    warning?: string;
    error?: string;
  }>;
  saveTechnologyChanges: (payload: SaveTechnologyChangesPayload) => Promise<{
    success: boolean;
    packName?: string;
    packPath?: string;
    warning?: string;
    error?: string;
  }>;
  getBuildingsCatalog: (enabledMods: Mod[], pendingEdits?: BuildingsEditState) => Promise<BuildingsCatalogResponse>;
  onBuildingsDataRebuild: (callback: (event: RendererEvent, isRebuilding: boolean) => void) => () => void;
  getBuildingsRegionView: (
    enabledMods: Mod[],
    query: BuildingsRegionQuery,
    pendingEdits?: BuildingsEditState,
  ) => Promise<BuildingsRegionViewResponse>;
  getBuildingsLandmarks: (enabledMods: Mod[], query: BuildingsLandmarksQuery) => Promise<BuildingsLandmarksResponse>;
  getBuildingsCaiRows: (
    enabledMods: Mod[],
    chainKey: string,
    pendingEdits?: BuildingsEditState,
  ) => Promise<BuildingsCaiRowsResponse>;
  getAncillariesCatalog: (
    enabledMods: Mod[],
    pendingEdits?: AncillariesEditState,
  ) => Promise<AncillariesCatalogResponse>;
  getAncillariesDetail: (
    enabledMods: Mod[],
    key: string,
    pendingEdits?: AncillariesEditState,
  ) => Promise<AncillariesDetailResponse>;
  getEsfMap: (enabledMods: Mod[], campaignName?: string) => Promise<EsfMapResponse>;
  searchInsidePacks: (searchTerm: string, mods: Mod[]) => void;
  setPackSearchResults: (callback: (event: RendererEvent, packNames: string[]) => void) => void;
  runGlobalSearch: (request: GlobalSearchRequest) => Promise<GlobalSearchResponse>;
  cancelGlobalSearch: () => void;
  onGlobalSearchProgress: (callback: (event: RendererEvent, progress: GlobalSearchProgress) => void) => () => void;
  onGlobalSearchResults: (callback: (event: RendererEvent, batch: GlobalSearchResultBatch) => void) => () => void;
  terminateGame: () => void;
  setDBNameToDBVersions: (
    callback: (
      event: RendererEvent,
      DBNameToDBVersions: Record<string, DBVersion[]>,
      DBFieldsThatReference: Record<DBFileName, Record<DBFieldName, string[]>>,
      referencedColums: Record<string, string[]>,
    ) => void,
  ) => void;
  executeDBDuplication: (
    packPath: string,
    nodesNamesToDuplicate: string[],
    nodeNameToRef: Record<string, IViewerTreeNodeWithData>,
    nodeNameToRenameValue: Record<string, string>,
    defaultNodeNameToRenameValue: Record<string, string>,
    treeData: IViewerTreeNodeWithData,
    DBCloneSaveOptions: DBCloneSaveOptions,
  ) => Promise<DBCloneExecutionResult>;
  cancelDBDuplication: () => void;
  buildDBIndirectReferences: (
    packPath: string,
    selectedNode: IViewerTreeNodeWithData,
    existingRefs: DBCell[],
  ) => Promise<IViewerTreeNodeWithData[]>;
  buildDBReferenceTree: (
    packPath: string,
    currentDBTableSelection: DBTableSelection,
    deepCloneTarget: {
      row: number;
      col: number;
    },
    existingRefs: DBCell[],
    selectedNodesByName: IViewerTreeNodeWithData[],
    existingTree?: IViewerTreeNodeWithData,
  ) => Promise<IViewerTreeNodeWithData | undefined>;
  runDbTableTool: RunDbTableTool;
  getDBNameToDBVersions: () => Promise<Record<string, DBVersion[]>>;
  getDefaultTableVersions: () => Promise<Record<string, number>>;
  getListOfPacksInSave: (saveName: string) => Promise<string[]>;
  getPackFilesList: (packPath: string) => Promise<string[]>;
  getViewerPackCatalog: () => Promise<{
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
  }>;
  copyPackedFileToPack: (
    sourcePackPath: string,
    filePath: string,
    targetPackPath: string,
    overwriteExisting?: boolean,
    destinationFilePath?: string,
  ) => Promise<{
    success: boolean;
    targetPackPath?: string;
    filePath?: string;
    overwriteRequired?: boolean;
    tableNameRequired?: boolean;
    tableName?: string;
    error?: string;
  }>;
  getPackRowsForSave: (packPath: string, tableNames: string[], includeLocs: boolean) => Promise<PackRowsForSave>;
  renamePackedFiles: (
    packPath: string,
    searchRegex: string,
    replaceText: string,
    useRegex: boolean,
    isDev?: boolean,
    pathFilter?: string,
  ) => Promise<void>;
  deletePackedFiles: (
    packPath: string,
    filePaths: string[],
  ) => Promise<{
    success: boolean;
    removedPaths?: string[];
    error?: string;
  }>;
  renamePackedFilesInPack: (
    packPath: string,
    entries: PackFileRenameEntry[],
  ) => Promise<{
    success: boolean;
    removedPaths?: string[];
    error?: string;
  }>;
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
  }) => Promise<{
    success: boolean;
    executionResults: Array<
      [
        string,
        {
          success: boolean;
          data?: any;
          error?: string;
          warnings?: string[];
        },
      ]
    >;
    totalExecuted: number;
    successCount: number;
    failureCount: number;
    skippedNodeIds?: string[];
    error?: string;
  }>;
  saveNodeFlow: (
    flowName: string,
    flowData: string,
    packPath: string,
  ) => Promise<{
    success: boolean;
    filePath?: string;
    error?: string;
  }>;
  saveDBTableEdits: (
    packPath: string,
    packedFile: PackedFile,
  ) => Promise<{
    success: boolean;
    error?: string;
  }>;
  saveTextPackedFileEdits: (
    packPath: string,
    filePath: string,
    text: string,
  ) => Promise<{
    success: boolean;
    error?: string;
  }>;
  savePackWithUnsavedFiles: (packPath: string) => Promise<{
    success: boolean;
    savedPath?: string;
    replacedOriginal?: boolean;
    warning?: string;
    error?: string;
  }>;
  savePackAsWithUnsavedFiles: (
    packPath: string,
    newPackName: string,
    newPackDirectory: string,
    overwriteExisting?: boolean,
  ) => Promise<{
    success: boolean;
    savedPath?: string;
    /** A pack is already at savedPath and overwriteExisting was not set. Nothing was written. */
    alreadyExists?: boolean;
    warning?: string;
    error?: string;
  }>;
  getVisualsUnitsData: (enabledMods: Mod[]) => Promise<{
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
      cultures?: {
        key: string;
        name: string;
      }[];
      caste?: string;
    }[];
    error?: string;
  }>;
  getVisualsUnitParts: (enabledMods: Mod[]) => Promise<{
    success: boolean;
    units?: Record<string, VisualsUnitPartsInfo>;
    error?: string;
  }>;
  getUnitViewerCatalog: (enabledMods: Mod[]) => Promise<UnitViewerCatalogResponse>;
  getUnitViewerDetails: (sessionId: string, unitKey: string) => Promise<UnitViewerDetailsResponse>;
  getUnitViewerModVariants: (sessionId: string, unitKey: string) => Promise<UnitViewerModVariantsResponse>;
  getUnitViewerLookChanges: (sessionId: string) => Promise<UnitViewerLookChangesResponse>;
  getUnitViewerLookSides: (
    sessionId: string,
    unitKey: string,
    modPaths: string[],
  ) => Promise<UnitViewerLookSidesResponse>;
  getUnitViewerAnimationBinClips: (
    sessionId: string,
    tableName: string,
    profile?: "ground" | "rider" | "flying" | "riderFlying",
  ) => Promise<{
    success: boolean;
    clips?: string[];
    standingClip?: string;
    standingClipMetadataPath?: string;
    fragmentPath?: string;
    entries?: BinAnimationEntry[];
    error?: string;
  }>;
  getUnitViewerSkeletonAnim: (
    sessionId: string,
    assetPath: string,
  ) => Promise<{
    success: boolean;
    resolvedPath?: string;
    bones?: Array<{
      name: string;
      parent: number;
      translation: [number, number, number];
      rotation: [number, number, number, number];
    }>;
    error?: string;
  }>;
  getUnitViewerVariantMeshCatalog: (sessionId: string, assetPath: string) => Promise<VariantMeshCatalogResponse>;
  getVisualsVariantMeshCatalog: (sessionId: string, assetPath: string) => Promise<VariantMeshCatalogResponse>;
  onWh3AssetHostDecisionRequest: (
    callback: (event: RendererEvent, request: Wh3AssetHostDecisionRequest) => void,
  ) => () => void;
  onWh3AssetHostDecisionCancelled: (
    callback: (
      event: RendererEvent,
      value: {
        requestId: string;
      },
    ) => void,
  ) => () => void;
  respondWh3AssetHostDecision: (
    requestId: string,
    action: Wh3AssetHostDecisionAction,
  ) => Promise<{
    success: boolean;
    error?: string;
  }>;
  startWh3AssetHost: () => Promise<{
    success: boolean;
    error?: string;
  }>;
  stopWh3AssetHost: () => Promise<{
    success: boolean;
  }>;
  onWh3AssetHostReset: (callback: () => void) => () => void;
  exportVisualsModel: (
    assetPath: string,
    mods: unknown[],
    animationPaths: unknown[],
    variantSelections: unknown[],
    ddsTextures: boolean,
  ) => Promise<any>;
  exportVisualsModelAnimations: (
    assetPath: string,
    mods: unknown[],
    animationSelections: unknown[],
    variantSelections: unknown[],
  ) => Promise<any>;
  exportVisualsModelBatch: (
    assetPath: string,
    mods: unknown[],
    animationPaths: unknown[],
    items: unknown[],
    ddsTextures: boolean,
  ) => Promise<any>;
  getVisualsModelAnimationCatalog: (assetPath: string, mods: unknown[]) => Promise<any>;
  reportVisualsModelPreviewTiming: (report: unknown) => Promise<any>;
  releaseVisualsModelPreview: (previewId: string) => Promise<any>;
  getUnitPainterFactionMaskBindings: (sessionId: string, assetPath: string) => Promise<any>;
  exportUnitPainterTextures: (
    assetPath: string,
    mods: unknown[],
    variantSelections: unknown[],
    textures: unknown[],
    projectState: unknown,
    targetPackPath?: string,
  ) => Promise<any>;
  openUnitPainterProject: (packPath?: string) => Promise<any>;
  prewarmUnitViewerAssets: (sessionId: string, assetPaths: string[]) => Promise<UnitViewerAssetsPrewarmResponse>;
  readVariantMeshDefinition: (
    sessionId: string,
    fileName: string,
  ) => Promise<{
    success: boolean;
    text?: string;
    resolved?: {
      packPath: string;
      fileName: string;
    };
    error?: string;
  }>;
  searchVisualsFiles: (
    sessionId: string,
    query: string,
    offset?: number,
    limit?: number,
  ) => Promise<{
    success: boolean;
    total?: number;
    results?: {
      path: string;
      ext: "variantmeshdefinition" | "wsmodel" | "rigid_model_v2" | "xml.material" | "dds";
    }[];
    error?: string;
  }>;
  openInAssetEditor: (
    sessionId: string,
    packInternalPath: string,
    mode: "new" | "existing",
    preferredPackPath?: string,
  ) => Promise<{
    success: boolean;
    resolved?: {
      packPath: string;
      fileName: string;
    };
    response?: {
      ok?: boolean;
      error?: string;
      normalizedPath?: string;
    };
    error?: string;
  }>;
  readFileFromPack: (
    packPath: string,
    fileName: string,
  ) => Promise<{
    success: boolean;
    text?: string;
    base64?: string;
    mimeType?: string;
    error?: string;
  }>;
  listNativePatchFlowTemplates: (packPath: string) => Promise<{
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
        columns: Array<{
          name: string;
          type: "ascii" | "bool" | "u32" | "i32" | "f32";
          max_bytes?: number;
        }>;
      }>;
    }>;
    errors?: Array<{
      path: string;
      error: string;
    }>;
    error?: string;
  }>;
  inspectOnnxFlowPack: (request: {
    packPath: string;
    mode: "bundle" | "standalone";
    rootTableName: string;
    modelsDirectory?: string;
    modelsManifestPath?: string;
    preprocessorManifestPath?: string;
    preprocessorModelPath?: string;
    standaloneModelPath?: string;
  }) => Promise<{
    success: boolean;
    mode?: "bundle" | "standalone";
    inputs?: Array<{
      name: string;
      type: "float32" | "string";
      width?: number;
      defaultBinding?: Record<string, unknown>;
      options?: Array<{
        id: string;
        tableName: string;
        column: string;
        path: unknown[];
        label: string;
      }>;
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
    outputs?: Array<{
      name: string;
      type: string;
      shape: Array<number | string>;
    }>;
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
    defaultOutput?: {
      tableName: string;
      column: string;
      paths: unknown[][];
    };
    warnings?: string[];
    errors?: string[];
    error?: string;
  }>;
  getFlowFilesFromPack: (packPath: string) => Promise<{
    success: boolean;
    flowFiles?: {
      name: string;
      content: string;
    }[];
    error?: string;
  }>;
  getFlowPackCatalog: () => Promise<{
    success: boolean;
    packs?: Array<{
      path: string;
      name: string;
      humanName?: string;
      isEnabled: boolean;
      hasFlows: boolean;
    }>;
    error?: string;
  }>;
  selectFlowPackFile: () => Promise<string | undefined>;
  selectFlowPackSavePath: (suggestedName?: string) => Promise<string | undefined>;
  saveFlowToPack: (
    packPath: string,
    flowName: string,
    flowData: string,
    overwriteExisting?: boolean,
  ) => Promise<{
    success: boolean;
    alreadyExists?: boolean;
    packPath?: string;
    flowName?: string;
    error?: string;
  }>;
  writeTextFilesToDirectory: (
    baseDirectory: string,
    files: {
      relativePath: string;
      content: string;
    }[],
  ) => Promise<{
    success: boolean;
    writtenFiles?: string[];
    error?: string;
  }>;
  selectDirectory: (defaultPath?: string) => Promise<string | undefined>;
  selectImportFiles: () => Promise<string[]>;
  selectImportFolders: () => Promise<string[]>;
  planPackImportFromDisk: (
    packPath: string,
    sources: PackImportSource[],
    targetFolder: string,
  ) => Promise<PackImportPlan>;
  applyPackImportFromDisk: (packPath: string, items: PackImportItem[]) => Promise<PackImportApplyResult>;
  exportPackedFilesToDirectory: (
    packPath: string,
    outputDirectory: string,
    filePaths: string[] | "all",
  ) => Promise<PackExportResult>;
  extractVisualsFilesToDirectory: (
    sessionId: string,
    outputDirectory: string,
    filePaths: string[],
    preserveFolders: boolean,
    preferredPackPath?: string,
    excludeCommonTextures?: boolean,
    recursive?: boolean,
  ) => Promise<PackExportResult>;
  getDataFolder: () => Promise<string | undefined>;
  exportCompatReport: (
    reportText: string,
    suggestedName: string,
  ) => Promise<{
    success: boolean;
    savedPath?: string;
    canceled?: boolean;
    error?: string;
  }>;
  exportRegionOwnership: (
    json: string,
    suggestedName: string,
  ) => Promise<{
    success: boolean;
    savedPath?: string;
    canceled?: boolean;
    error?: string;
  }>;
  /** With `saveName` (a file in the game saves folder) the save is read directly, without the open dialog. */
  importRegionOwnership: (saveName?: string) => Promise<{
    success: boolean;
    text?: string;
    filePath?: string;
    /** Set for `.save`/`.esf` imports: the save's campaign key (may be null) and undecoded-field notes. */
    campaignKey?: string | null;
    warnings?: string[];
    canceled?: boolean;
    error?: string;
  }>;
  /** Writes the map edits into a copy of the save `sourcePath` (save dialog; never overwrites the source). */
  exportCampaignSave: (
    sourcePath: string,
    edits: {
      ownership?: Record<string, string | null>;
      actions: unknown[];
    },
  ) => Promise<{
    success: boolean;
    savedPath?: string;
    applied?: string[];
    skipped?: string[];
    canceled?: boolean;
    error?: string;
  }>;
  updateCustomModSources: (data: {
    game: SupportedGames;
    customModFolders: CustomModFolder[];
    modSourceOrder: string[];
  }) => Promise<{
    success: boolean;
    folderPaths?: GameFolderPaths;
    error?: string;
  }>;
  getCustomModFolderStatuses: (folderPaths: string[]) => Promise<Record<string, boolean>>;
  copyModsToNewCustomFolder: (data: { destinationPath: string; modPaths: string[]; overwrite: boolean }) => Promise<{
    success: boolean;
    copied?: string[];
    failed?: Array<{
      path: string;
      error: string;
    }>;
    conflicts?: string[];
    requiresConfirmation?: boolean;
    folderPaths?: GameFolderPaths;
    error?: string;
  }>;
  syncWorkshopModsToCustomFolder: (data: { customSourceId: string; enabledWorkshopModNames: string[] }) => Promise<{
    success: boolean;
    updated?: string[];
    added?: string[];
    failed?: Array<{
      path: string;
      error: string;
    }>;
    error?: string;
  }>;
  createNewPack: (
    packName: string,
    packDirectory: string,
  ) => Promise<{
    success: boolean;
    packPath?: string;
    error?: string;
  }>;
  syncIsFeaturesForModdersEnabled: (isFeaturesForModdersEnabled: boolean) => void;
  syncModdersPrefix: (moddersPrefix: string) => void;
  syncTreeDisplayModes: (treeDisplayModes: {
    skillTreesDisplayMode: TreeDisplayMode;
    technologyTreesDisplayMode: TreeDisplayMode;
  }) => void;
  setIsFeaturesForModdersEnabled: (callback: (event: any, isFeaturesForModdersEnabled: boolean) => void) => void;
  setModdersPrefix: (callback: (event: any, moddersPrefix: string) => void) => void;
  setRecentPackPaths: (callback: (event: RendererEvent, packPaths: string[]) => void) => void;
}

export type WhmmApiMember = keyof WhmmApi;

/** What `Window["api"]` (src/globalTypes.ts) holds, so the two can never drift apart. */
type Assert<T extends true> = T;
export type _WindowApiIsTheContract = Assert<
  NonNullable<Window["api"]> extends WhmmApi ? (WhmmApi extends NonNullable<Window["api"]> ? true : false) : false
>;
