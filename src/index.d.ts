import { AmendedSchemaField, NewPackedFile, Pack, PackedFile, PackCollisions } from "./packFileTypes";
import type { GameFolderPaths } from "./gameFolderPaths";
import type { WhmmApi } from "./platform/apiContract";
import { SupportedGames } from "./supportedGames";

export {};

declare global {
  interface Window {
    whmmWindowControls?: {
      minimize: () => void;
      toggleMaximize: () => void;
      close: () => void;
    };
    api?: WhmmApi;
  }

  type VanillaDbCacheBuildProgress = import("./vanillaDbCache/progressTypes").VanillaDbCacheBuildProgress;
  type CompressionAnalysisProgress = import("./compressionAnalysis").CompressionAnalysisProgress;
  type CompressionAnalysisRequest = import("./compressionAnalysis").CompressionAnalysisRequest;
  type CompressionAnalysisResult = import("./compressionAnalysis").CompressionAnalysisResult;
  type CompressionAnalysisStartResponse = import("./compressionAnalysis").CompressionAnalysisStartResponse;
  type CompressPackRequest = import("./compressionAnalysis").CompressPackRequest;
  type CompressPackResponse = import("./compressionAnalysis").CompressPackResponse;
  type WorkshopStagingProgress = import("./utility/workshopStagingTypes").WorkshopStagingProgress;
  type WorkshopStagingProgressPhase = import("./utility/workshopStagingTypes").WorkshopStagingProgressPhase;

  type WorkshopModStagingProgressStatus = "running" | "canceling" | "cancelled" | "complete" | "failed";

  /** Progress envelope sent to the renderer for one Workshop-aware game-start request. */
  interface WorkshopModStagingProgressEvent {
    runId: string;
    status: WorkshopModStagingProgressStatus;
    stage: string;
    percent?: number;
    completedMods?: number;
    totalMods?: number;
    bytesCopied?: number;
    totalBytes?: number;
    fileIndex?: number;
    fileCount?: number;
    currentMod?: string;
    currentFile?: string;
    detail?: string;
    error?: string;
    /** The optimizing stage is restoring a cached result. */
    fromCache?: boolean;
  }

  /** Status of the background optimization, see the generated Rust backend bindings. */
  interface WorkshopOptimizerBackgroundStatus {
    state: "idle" | "waiting" | "running" | "paused";
    total: number;
    done: number;
    currentMod?: string;
    fraction?: number;
    stage?: string;
    upToDate?: boolean;
  }

  /** Per-mod results of the latest "Optimize mods" launch, see src/workshopModOptimizer/runReport.ts. */
  type WorkshopOptimizerRunReport = import("./workshopModOptimizer/runReport").OptimizerRunReport;
  /** State of the per-mod "Check visual assets" action, see whmm-backend workshop_optimizer/visual_check.rs. */
  type VisualAssetCheckState = import("./workshopModOptimizer/visualCheckTypes").VisualAssetCheckState;
  type VisualAssetCheckReport = import("./workshopModOptimizer/visualCheckTypes").VisualCheckReport;
  type VisualAssetCheckFinding = import("./workshopModOptimizer/visualCheckTypes").VisualCheckFinding;

  type DiagnosticPathTarget = "appLogFile" | "appLogsFolder" | "latestGameScriptLog";

  interface DiagnosticPathResult {
    success: boolean;
    path?: string;
    error?: string;
  }

  type LoadOrderRule = import("./loadOrderRules").LoadOrderRule;
  type LoadOrderEdges = import("./loadOrderRules").LoadOrderEdges;
  type LoadOrderRuleConflict = import("./loadOrderRules").LoadOrderRuleConflict;

  /**
   * What resolving the rules produced, minus the edge map, which holds Sets and so cannot live in
   * redux. Components rebuild the map from `rules` with buildLoadOrderEdges.
   */
  interface LoadOrderRulesResolution {
    rules: LoadOrderRule[];
    conflicts: LoadOrderRuleConflict[];
    disabledRules: LoadOrderRule[];
    supersededRules: LoadOrderRule[];
  }

  /** A mod's thumbnail after its image changed on disk; `imgVersion` is the image's mtime in ms, 0 without one. */
  interface ModThumbnail {
    path: string;
    imgPath: string;
    imgVersion: number;
  }

  interface Mod {
    humanName: string;
    name: string;
    path: string;
    imgPath: string;
    imgVersion?: number;
    workshopId: string;
    isEnabled: boolean;
    modDirectory: string;
    isInData: boolean;
    lastChanged?: number;
    lastChangedLocal?: number;
    loadOrder: number | undefined;
    author: string;
    isDeleted: boolean;
    isMovie: boolean;
    hasStartpos?: boolean;
    dependencyPacks?: string[];
    reqModIdToName?: [string, string][];
    size: number;
    subbedTime?: number;
    isSymbolicLink: boolean;
    categories?: string[];
    tags: string[];
    isInModding?: boolean;
    sourceId?: string;
    sourceKind?: ModSourceKind;
  }

  type ModSourceKind = "data" | "workshop" | "custom";

  interface CustomModFolder {
    id: string;
    path: string;
  }

  interface ModData {
    humanName: string;
    workshopId: string;
    reqModIdToName: [string, string][];
    reqModIds: string[];
    lastChanged: number;
    author: string;
    isDeleted: boolean;
    subscriptionTime: number;
    tags: string[];
    workshopInstallTimestamp?: number;
    workshopState?: number;
  }

  interface WorkshopInstallStatus {
    installedTimestamp?: number;
    state?: number;
  }

  interface PackHeaderData {
    path: string;
    isMovie: boolean;
    hasStartpos: boolean;
    /** Whether the pack ships its own whmm\load_order.whmm, spotted during the header's index walk. */
    hasLoadOrderRules?: boolean;
    /** Whether the pack ships native patch manifests or flow contributions. */
    hasNativePatches?: boolean;
    /** Whether the pack ships node flows, which run on game start. */
    hasFlows?: boolean;
    /** That file's name as the pack spells it, which is what a targeted read has to ask for. */
    loadOrderRulesFileName?: string;
    dependencyPacks: string[];
  }

  interface FetchedModData {
    id: string;
    name: string;
    author: string;
  }

  /**
   * The live mod list of the currently selected game. Only ever used for AppState.currentPreset —
   * saved presets are SavedPreset and hold lightweight entries instead of full Mod records.
   */
  interface Preset {
    mods: Mod[];
    name: string;
    version?: number;
  }

  /**
   * A mod's membership in a preset. `name` (the pack file name) is the join key against the installed
   * mods; array order is the display/load order.
   */
  interface PresetModEntry {
    name: string;
    /** Absent means enabled. Saved user presets omit it; full-list snapshots write false explicitly. */
    isEnabled?: boolean;
    /** Only set when the user pinned this mod to a position. */
    loadOrder?: number;
  }

  /** What AppState.presets and the config file hold. */
  interface SavedPreset {
    name: string;
    mods: PresetModEntry[];
    version?: number;
  }

  /** Per-mod state that is neither preset membership nor re-derivable from a disk scan. */
  interface StoredModUserData {
    categories?: string[];
    /** Workshop title cache, so mod names show up before Steam responds (or offline). */
    humanName?: string;
    author?: string;
    reqModIdToName?: [string, string][];
  }

  interface DeepCloneTarget {
    col: number;
    row: number;
  }

  interface SetUnsavedPacksDataPayload {
    packPath: string;
    unsavedFileData: PackedFile[];
  }

  interface SetDeletedPackFilePathsPayload {
    packPath: string;
    deletedFilePaths: string[];
  }

  interface ApplySavedPackDataPayload {
    packPath: string;
    savedFileData: PackedFile[];
    deletedFilePaths: string[];
  }

  interface AppState {
    categories: string[];
    categoryColors: Record<string, string>;
    currentPreset: Preset;
    importedMods: ModIdAndLoadOrder[];
    pendingUsedModsImport: string[] | undefined;
    presets: SavedPreset[];
    lastSelectedPreset: SavedPreset | null;
    filter: string;
    alwaysEnabledModNames: string[];
    hiddenModNames: string[];
    /** Pack names of mods whose missing required mods the user chose to stop being warned about. */
    ignoredMissingReqModNames: string[];
    saves: GameSave[];
    isOnboardingToRun: boolean;
    hasConfigBeenRead: boolean;
    wasOnboardingEverRun: boolean;
    areThumbnailsEnabled: boolean;
    lastModThatWasRead: ModReadingInfo | undefined;
    currentlyReadingMod: ModReadingInfo | undefined;
    isClosedOnPlay: boolean;
    workshopModStagingMode: WorkshopModStagingMode;
    compressWorkshopModsOnStart: boolean;
    optimizeWorkshopModsOnStart: boolean;
    workshopOptimizerOptions: WorkshopOptimizerOptions;
    cleanUpWorkshopModStagingAfterGameExit: boolean;
    /** Read the game's English locs even when the app is set to another language. */
    isUsingEnglishLocalizations: boolean;
    isCompatCheckingVanillaPacks: boolean;
    isAuthorEnabled: boolean;
    /** Show the optional Last Subscribed column in the wide mod list. */
    isSubbedTimeEnabled: boolean;
    /** Split the All Mods tab into a disabled-mods list on the left and an enabled-mods list on the right. */
    isDualModListLayoutEnabled: boolean;
    /** How much room a row gets in the dual layout, where two lists share the width one used to have. */
    modListDensity: ModListDensity;
    /** Width of the ordinary All Mods workspace, including its utility sidebar. */
    modListWidth: ModListWidth;
    /** Buildings panel zoom, as a multiplier (1 = 100%). */
    buildingsZoom: number;
    /**
     * Number the rows of the dual layout's disabled list. The index is the mod's rank among every mod
     * rather than a prediction of where it lands once enabled, so it can be turned off for a quieter
     * list. Pinned load orders show either way.
     */
    isShowingDisabledModsLoadOrder: boolean;
    /**
     * Group the dual layout's left list under category headers instead of showing one flat list. Only
     * that list is grouped: the enabled pane's row order is the load order, which grouping would scramble.
     */
    isModListCategoryViewEnabled: boolean;
    /** Show the mod author under the mod name in the presets tab lists. */
    isPresetAuthorEnabled: boolean;
    /** Show a thumbnail column in the presets tab lists. */
    arePresetThumbnailsEnabled: boolean;
    /** Show the mod author under the mod name in the categories tab grid. */
    isCategoryAuthorEnabled: boolean;
    /** Show a thumbnail column in the categories tab grid. */
    areCategoryThumbnailsEnabled: boolean;
    isDev: boolean;
    isAdmin: boolean;
    canCreateSymbolicLinks: boolean;
    startArgs: string[];
    isMakeUnitsGeneralsEnabled: boolean;
    isScriptLoggingEnabled: boolean;
    isSkipIntroMoviesEnabled: boolean;
    isAutoStartCustomBattleEnabled: boolean;
    isAutoStartNewCampaignEnabled: boolean;
    isRemoveUnusedMixerFactionsEnabled: boolean;
    isChangingGameProcessPriority: boolean;
    /** Lets the CLI and MCP change mods and launch the game through the control pipe. */
    isAppControlEnabled: boolean;
    isFeaturesForModdersEnabled: boolean;
    /** Allow mods marked always-enabled to be turned off in the mod manager. */
    canDisableAlwaysEnabledMods: boolean;
    moddersPrefix: string;
    /** Include eligible .rigid_model_v2 files when compressing packs from the analysis panel. */
    isRigidModelV2CompressionEnabled: boolean;
    /** Compress mod packs in place before updating them on the Steam Workshop. */
    compressModsOnUpload: boolean;
    allMods: Mod[];
    workshopInstallStatuses: Record<string, WorkshopInstallStatus>;
    workshopUpdateCheckResults: Record<string, WorkshopUpdateCheckItem>;
    packsData: Record<string, PackViewData>;
    unsavedPacksData: Record<string, PackedFile[]>;
    deletedPackFilePaths: Record<string, string[]>;
    /** Open viewer packs whose files changed on disk after they were loaded. */
    staleViewerPackPaths: Record<string, boolean>;
    /** Why a pack the viewer asked for could not be read, by pack path. */
    viewerPackLoadErrors: Record<string, string>;
    /** Physical packs most recently opened in the mod viewer, newest first. */
    recentPackPaths: string[];
    packCollisions: PackCollisions;
    packCollisionsCheckProgress: PackCollisionsCheckProgressData;
    dataFromConfig?: ConfigForRenderer;
    pathsOfReadPacks: string[];
    appFolderPaths: GameFolderPaths;
    isSetAppFolderPathsDone: boolean;
    requestFolderPathsForGame: SupportedGames | undefined;
    requestedGameFolderPaths?: GameFolderPaths;
    overwrittenDataPackedFiles: Record<string, string[]>;
    outdatedPackFiles: Record<string, string[]>;
    dataModLastChangedLocal?: number;
    currentDBTableSelection?: DBTableSelection;
    packOpenRequest?: PackOpenRequest;
    currentFlowFileSelection?: string;
    currentFlowFilePackPath?: string;
    /** Bumped to make the node editor re-read the open flow when the selection itself cannot change. */
    currentFlowFileReloadNonce: number;
    currentTab: MainWindowTab;
    /** Ordering rules the user made, for the current game. */
    loadOrderRules: LoadOrderRule[];
    disabledModLoadOrderRules: string[];
    loadOrderRuleDisabledPacks: string[];
    /** Pack name -> the rules that pack ships inside itself. Rebuilt by each mod scan. */
    modLoadOrderRules: Record<string, LoadOrderRule[]>;
    /** Derived from the four above; never persisted. */
    loadOrderRulesResolution: LoadOrderRulesResolution;
    /**
     * Left sidebar tabs the user has hidden. All Mods can never be in here: it is what the current
     * tab falls back to. Skill Trees and Tech Trees are steered by the tree display modes instead.
     */
    hiddenMainWindowTabs: MainWindowTab[];
    /** Group the Visuals unit list by culture and then by unit caste. */
    isVisualsSortByCultureEnabled: boolean;
    /** Hide repeated variant files in the Visuals Lord and Hero culture groups. */
    isVisualsHideDuplicatesEnabled: boolean;
    isCompatHidingSameSizeFiles: boolean;
    isCompatShowingOnlyRemovedListeners: boolean;
    /** Visuals split viewer layout; undefined follows the window shape. */
    visualsSplitOrientation?: "columns" | "rows";
    /** Share of the Visuals split given to the preview pane, 0.15–0.85. */
    visualsSplitRatio: number;
    /** Share of the Visuals Preview + Tree split given to the preview pane, 0.15–0.85. */
    visualsTreeSplitRatio: number;
    /** Whether the Unit Viewer shows one unit for visualization or multiple units for comparison. */
    unitViewerMode: UnitViewerMode;
    /** Whether the Unit Viewer shows the render wireframe beneath the unit visualization. */
    unitViewerShowWireframe: boolean;
    /** Whether the Unit Viewer starts comparison animations at independent points in their cycles. */
    unitViewerUnsyncedAnimations: boolean;
    /** Whether the Unit Viewer shows the unit card alongside the visualization. */
    unitViewerShowUnitCard: boolean;
    mapCampaignName: string;
    mapSelectedRegion?: MapRegionSelection;
    /** Save file name the map panel should import once its map is loaded; cleared when consumed. */
    pendingMapSaveImport?: string;
    isCreateSteamCollectionOpen: boolean;
    isImportSteamCollectionOpen: boolean;
    isPackSearcherOpen: boolean;
    isHelpOpen: boolean;
    isWH3Running: boolean;
    toasts: Toast[];
    removedModsCategories: Record<string, string[]>;
    dataModsToEnableByName: string[];
    removedModsData: RemovedModData[];
    modRowsSortingType: SortingType;
    /**
     * How the dual layout's enabled pane is sorted. The other pane keeps using modRowsSortingType, which
     * is also what the single list and the Enabled Mods tab sort by, so the two panes sort separately.
     */
    enabledModsPaneSortingType: SortingType;

    currentLanguage?: SupportedLanguages;
    currentLocalization: Record<string, string>;
    packDataOverwrites: Record<string, PackDataOverwrite[]>;
    modBeingCustomized: Mod | undefined;
    customizableMods: Record<string, string[]>;
    currentGame: SupportedGames;
    steamCollectionsToImport: Record<string, ImportSteamCollection>;
    isModTagPickerOpen: boolean;
    currentModToUpload: Mod | undefined;
    skillsData?: SkillsData;
    packSearchResults?: string[];
    userFlowOptions: UserFlowOptions;
    /** Node types pinned to the top of the node editor sidebar, in the user's own order. */
    nodeEditorFavorites: FlowNodeType[];

    // DB viewer
    deepCloneTarget?: DeepCloneTarget;
    deepClonereferencesHashTarget?: string;
    referencesHash?: string;
    // packDataStore: Record<string, Pack>;

    //skills view
    isLocalizingSubtypes: boolean;
    isShowingSkillNodeSetNames: boolean;
    isShowingSkillsRankPanel: boolean;
    isShowingSkillDbKeys: boolean;
    hideRepeatedKeyPrefixes: boolean;
    isGroupingSkillSetsByCulture: boolean;
    isShowingHiddenSkills: boolean;
    isShowingHiddenModifiersInsideSkills: boolean;
    isCheckingSkillRequirements: boolean;
    skillTreesDisplayMode: TreeDisplayMode;
    technologyTreesDisplayMode: TreeDisplayMode;
    skillNodesToLevel: Record<string, number>;
    /** The skill nodes whose level the rank sets, which cost no skill points. */
    autoSkillNodeIds: Record<string, true>;
    currentRank: number;
  }

  interface MapRegionSelection {
    campaign: string;
    region: string;
  }

  type TreeDisplayMode = "off" | "tab" | "window";

  type ModListDensity = "compact" | "comfortable" | "roomy";

  type ModListWidth = "default" | "wide" | "full";

  type UnitViewerMode = "visualize" | "compare";

  type WorkshopModStagingMode = import("./utility/workshopStagingTypes").WorkshopModStagingMode;
  type WorkshopOptimizerOptions = import("./workshopModOptimizer/options").WorkshopOptimizerOptions;

  type SkillsViewOptions = Pick<
    AppState,
    | "isShowingSkillNodeSetNames"
    | "isShowingSkillsRankPanel"
    | "isShowingSkillDbKeys"
    | "hideRepeatedKeyPrefixes"
    | "isGroupingSkillSetsByCulture"
    | "isShowingHiddenSkills"
    | "isShowingHiddenModifiersInsideSkills"
    | "isCheckingSkillRequirements"
  >;

  /** The options block shared by the config file and the renderer payload. */
  type ConfigOptions = Pick<
    AppState,
    | "wasOnboardingEverRun"
    | "isAuthorEnabled"
    | "isSubbedTimeEnabled"
    | "areThumbnailsEnabled"
    | "isDualModListLayoutEnabled"
    | "modListDensity"
    | "modListWidth"
    | "buildingsZoom"
    | "isShowingDisabledModsLoadOrder"
    | "isModListCategoryViewEnabled"
    | "isPresetAuthorEnabled"
    | "arePresetThumbnailsEnabled"
    | "isCategoryAuthorEnabled"
    | "areCategoryThumbnailsEnabled"
    | "isMakeUnitsGeneralsEnabled"
    | "isScriptLoggingEnabled"
    | "isSkipIntroMoviesEnabled"
    | "isAutoStartCustomBattleEnabled"
    | "isAutoStartNewCampaignEnabled"
    | "isRemoveUnusedMixerFactionsEnabled"
    | "isChangingGameProcessPriority"
    | "isAppControlEnabled"
    | "isFeaturesForModdersEnabled"
    | "canDisableAlwaysEnabledMods"
    | "moddersPrefix"
    | "isRigidModelV2CompressionEnabled"
    | "compressModsOnUpload"
    | "isClosedOnPlay"
    | "workshopModStagingMode"
    | "compressWorkshopModsOnStart"
    | "optimizeWorkshopModsOnStart"
    | "workshopOptimizerOptions"
    | "cleanUpWorkshopModStagingAfterGameExit"
    | "isUsingEnglishLocalizations"
    | "categories"
    | "categoryColors"
    | "modRowsSortingType"
    | "enabledModsPaneSortingType"
    | "currentLanguage"
    | "currentGame"
    | "packDataOverwrites"
    | "isCompatCheckingVanillaPacks"
    | "userFlowOptions"
    | "nodeEditorFavorites"
    | "isShowingSkillNodeSetNames"
    | "isShowingSkillsRankPanel"
    | "isShowingSkillDbKeys"
    | "hideRepeatedKeyPrefixes"
    | "isGroupingSkillSetsByCulture"
    | "isShowingHiddenSkills"
    | "isShowingHiddenModifiersInsideSkills"
    | "isCheckingSkillRequirements"
    | "skillTreesDisplayMode"
    | "technologyTreesDisplayMode"
    | "hiddenMainWindowTabs"
    | "isVisualsSortByCultureEnabled"
    | "isVisualsHideDuplicatesEnabled"
    | "isCompatHidingSameSizeFiles"
    | "isCompatShowingOnlyRemovedListeners"
    | "visualsSplitOrientation"
    | "visualsSplitRatio"
    | "visualsTreeSplitRatio"
    | "unitViewerMode"
    | "unitViewerShowWireframe"
    | "unitViewerUnsyncedAnimations"
    | "unitViewerShowUnitCard"
    | "recentPackPaths"
  >;

  /** Everything stored for one game. Per-mod data lives in modUserData, one copy, not once per preset. */
  interface GameConfig {
    /** Membership and order of that game's live mod list. */
    currentPreset: SavedPreset;
    presets: SavedPreset[];
    /** Mod name -> data. */
    modUserData: Record<string, StoredModUserData>;
    /**
     * Ordering rules the user made. Per game rather than global because a pack name only means
     * something within one game.
     */
    loadOrderRules: LoadOrderRule[];
    /** Canonical keys of individual mod-supplied rules the user switched off. */
    disabledModLoadOrderRules: string[];
    /** Packs whose own rules the user ignores wholesale, including any they add later. */
    loadOrderRuleDisabledPacks: string[];
  }

  /** The config.json document. */
  type AppConfig = ConfigOptions & {
    configVersion: number;
    gameFolderPaths: Record<SupportedGames, GameFolderPaths>;
    games: Record<SupportedGames, GameConfig>;
    alwaysEnabledModNames: string[];
    hiddenModNames: string[];
    ignoredMissingReqModNames: string[];
  };

  /** The flattened single-game view of the config that main sends to the renderer. */
  type ConfigForRenderer = ConfigOptions &
    GameConfig & {
      configVersion: number;
      alwaysEnabledModNames: string[];
      hiddenModNames: string[];
      ignoredMissingReqModNames: string[];
      appFolderPaths: GameFolderPaths;
    };

  /**
   * What the renderer sends to main on every debounced store change. The mod lists are only included
   * when they actually changed, since main needs them for appData/window title but they are large.
   */
  type ConfigSavePayload = {
    config: Omit<ConfigForRenderer, "appFolderPaths">;
    currentGame: SupportedGames;
    mods?: { allMods: Mod[]; currentPresetMods: Mod[] };
  };

  type StartGameSpecificOptions = Pick<
    AppState,
    | "isMakeUnitsGeneralsEnabled"
    | "isSkipIntroMoviesEnabled"
    | "isScriptLoggingEnabled"
    | "isAutoStartCustomBattleEnabled"
    | "isAutoStartNewCampaignEnabled"
    | "isRemoveUnusedMixerFactionsEnabled"
  >;

  type StartGameOptions = StartGameSpecificOptions & {
    isRigidModelV2CompressionEnabled?: boolean;
    isLuaSocketEnabled?: boolean;
  } & Pick<
      AppState,
      | "isClosedOnPlay"
      | "workshopModStagingMode"
      | "compressWorkshopModsOnStart"
      | "optimizeWorkshopModsOnStart"
      | "workshopOptimizerOptions"
      | "cleanUpWorkshopModStagingAfterGameExit"
      | "packDataOverwrites"
      | "userFlowOptions"
    >;

  type SetCurrentGamePayload = { game: SupportedGames } & Partial<GameConfig>;

  interface ModLoadOrderRelativeTo {
    modNameToChange: string;
    modNameRelativeTo: string;
    visualModList: Mods[];
    setAfterMod?: boolean;
  }

  interface ModUpdateExists {
    updateExists: boolean;
    downloadURL?: string;
    releaseNotesURL?: string;
  }

  type ModIdAndLoadOrder = Pick<Mod, "workshopId" | "loadOrder"> & {
    modName?: string;
  };

  interface GameSave {
    name: string;
    lastChanged: number;
  }

  type SelectOperation = "unary" | "addition" | "subtraction";

  interface ModWithDefinedReqModIdToName extends Omit<Mod, "reqModIdToName"> {
    reqModIdToName: [string, string][];
  }

  interface IGameUpdateDataSelection {
    regex: string;
    reason: string;
  }

  interface GameUpdateData {
    timestamp: string;
    version?: string;
    files?: IGameUpdateDataSelection[];
  }

  interface DBTable {
    dbName: string;
    dbSubname: string;
    /**
     * Folder the table file sits in, e.g. "unusedtables". Absent means "db", so a selection made
     * before spare folders existed - including one restored from persisted state - still means the
     * live table.
     */
    dbFolder?: string;
  }

  interface DBTableSelection extends DBTable {
    packPath: string;
  }

  interface PackOpenRequest {
    packPath: string;
    /** Monotonic: reopening the same pack must still be an event. */
    nonce: number;
  }

  interface PackViewData {
    packName: string;
    packPath: string;
    tables: string[];
    packedFiles: Record<string, PackedFile>;
  }

  interface ReloadPackForViewerResult {
    success: boolean;
    packData?: PackViewData;
    error?: string;
  }

  interface PackReadingOptions {
    skipParsingTables?: boolean;
    /** Read the live pack index without loading or updating the expanded vanilla pack cache. */
    skipVanillaIndexCache?: boolean;
    tablesToRead?: string[];
    readLocs?: boolean;
    readScripts?: boolean;
    filesToRead?: string[];
    skipSorting?: boolean;
    readFlows?: boolean;
    /** The game whose pack header is expected; defaults to the current game. */
    game?: SupportedGames;
  }

  type PackImportSource = import("./utility/packImportTypes").PackImportSource;
  type PackImportItem = import("./utility/packImportTypes").PackImportItem;
  type PackImportPlan = import("./utility/packImportTypes").PackImportPlan;
  type PackImportPlanError = import("./utility/packImportTypes").PackImportPlanError;
  type PackFileRenameEntry = import("./utility/packFileRenamePlan").PackFileRenameEntry;

  interface PackImportApplyResult {
    success: boolean;
    importedCount: number;
    errors: { diskPath: string; message: string }[];
  }

  interface PackExportResult {
    success: boolean;
    writtenCount: number;
    skipped: { name: string; reason: string }[];
    error?: string;
  }

  interface PackImportConflictRequest {
    packPath: string;
    plan: PackImportPlan;
  }

  interface FlowExecutionContext {
    readPackCache: Map<string, Promise<Pack>>;
    packIndexCache: Map<string, Promise<import("./utility/compactPackIndexTypes").CompactPackIndex>>;
    tableFilesByPackAndTable: Map<string, PackedFile[]>;
    rowsByPackedFile: WeakMap<PackedFile, AmendedSchemaField[][]>;
    columnIndexesByPackedFile: WeakMap<PackedFile, Map<string, number>>;
    outputPackByPath: Map<string, NewPackedFile[]>;
    /** Packs to read from somewhere other than their own path, keyed by original path. */
    packPathSubstitutes: Map<string, string>;
    isDebug: boolean;
  }

  interface UserFlowOptionValues {
    optionValues: Record<string, any>; // option id -> value
    graphEnabled?: boolean; // only if the flow has isGraphEnabled
  }

  type UserFlowOptions = Record<string, Record<string, UserFlowOptionValues>>; // packName -> flowFileName -> values

  type ToastType = "info" | "success" | "warning";

  /** Where `createGameShortcut` puts the shortcut; `menu` is the Start menu or the applications menu. */
  type ShortcutLocation = "desktop" | "menu";

  interface Toast {
    type: ToastType;
    messages: string[];
    duration?: number;
    startTime: number;
    isDismissed?: boolean;
    staticToastId?: string;
  }

  interface ImportSteamCollection {
    name: string;
    modIds: string[];
    isImmediateImport: boolean;
    doDisableOtherMods: boolean;
    isLoadOrdered: boolean;
    doCreatePreset: boolean;
    presetName: string;
    isPresetLoadOrdered: boolean;
  }

  interface AddCategoryPayload {
    mods: Mod[];
    category: string;
  }

  interface RemoveCategoryPayload {
    mods: Mod[];
    category: string;
  }

  interface RenameCategoryPayload {
    oldCategory: string;
    newCategory: string;
  }

  interface CategorySelectionPayload {
    mods: Mod[];
    category: string;
    selectOperation: SelectOperation;
  }

  interface PackDataOverwrite {
    packFilePath: string;
    columnsId: string;
    columnIndices: number[];
    columnValues: PlainPackDataTypes[];
    operation: PackDataOverwriteOperation;
    overwriteIndex?: number;
    overwriteData?: PlainPackDataTypes;
  }

  type PackDataOverwriteOperation = "REMOVE" | "APPEND" | "EDIT";

  type PlainPackDataTypes = string | boolean;
  type PlainPackFileDataRow = PlainPackDataTypes[];
  type PlainPackFileData = PlainPackFileDataRow[];

  interface PackDataOverwritePayload {
    packName: string;
    packFilePath: string;
    columnsId: string;
    columnIndices: number[];
    columnValues: PlainPackDataTypes[];
    operation: PackDataOverwriteOperation;
    overwriteIndex?: number;
    overwriteData?: PlainPackDataTypes;
  }

  interface SetIsModEnabledPayload {
    mod: Mod;
    isEnabled: boolean;
  }

  interface RemovedModData {
    isEnabled: boolean;
    modPath: string;
    indexInMods: number;
    loadOrder?: number;
    time: number;
    tags: string[];
  }

  interface EffectData {
    key: string;
    icon: string;
    isPositive: string;
    priority: string;
  }

  interface Effect {
    key: string;
    localizedKey?: string;
    effectScope: string;
    level: number;
    value: string;
    effectKey: string;
    icon?: string;
    iconData: string;
    priority: string;
    isGood?: boolean;
  }
  interface Skill {
    title: string;
    localizedTitle?: string;
    description: string;
    localizedDescription?: string;
    x: number;
    y: number;
    img: string;
    effects: Effect[];
    id: string;
    linkedToNode?: string | undefined;
    group?: string;
    maxLevel: number;
    origIndent: string;
    origTier: string;
    isHiddentInUI: boolean;
    nodeId: string;
    faction?: string;
    subculture?: string;
    unlockRank: number;
    autoUnlocks?: SkillAutoUnlock[];
  }
  /** A skill level that a character reaching a rank grants automatically. */
  interface SkillAutoUnlock {
    /** The character_level (raw DB value) it is granted at. */
    rank: number;
    /** The skill level it upgrades the skill to. */
    skillLevel: number;
  }

  interface AbilityEnableMapping {
    unitAbilityKey: string;
    bonusValueId: string;
  }

  interface AbilityTooltipProjectileExplosionData {
    key: string;
    totalDamage?: number;
    apDamage?: number;
    apPct?: number;
    radius?: number;
    duration?: number;
  }

  interface AbilityTooltipVortexData {
    key: string;
    dps?: number;
    apDps?: number;
    apPct?: number;
    duration?: number;
    radius?: number;
    movementSpeed?: number;
    numVortexes?: number;
  }

  interface AbilityTooltipProjectileData {
    key: string;
    totalDamage?: number;
    apDamage?: number;
    apPct?: number;
    numProjectiles?: number;
    explosion?: AbilityTooltipProjectileExplosionData;
    spawnedVortex?: AbilityTooltipVortexData;
  }

  interface AbilityTooltipDirectDamageData {
    dpsMin?: number;
    dpsMax?: number;
    duration?: number;
  }

  interface AbilityTooltipAdditionalUiEffectData {
    key: string;
    text: string;
    sortOrder?: number;
    effectState?: string;
  }

  interface AbilityTooltipBonusData {
    key: string;
    compareKey?: string;
    label: string;
    valueText: string;
    numericValue?: number;
    valueSuffix?: string;
    isPositive: boolean;
    iconPath?: string;
  }

  interface AbilityTooltipData {
    key: string;
    name: string;
    description: string;
    sourceTypeName: string;
    loreGroupName: string;
    abilityTypeName: string;
    overpowerOption?: string;
    iconPath?: string;
    loreIconPath?: string;
    typeIconPath?: string;
    stats: {
      range?: number;
      cooldown?: number;
      duration?: number;
      /** `null` is unlimited: the backend's JSON has no `Infinity`. */
      effectRange?: number | null;
      womCost?: number;
      miscastChance?: number;
      minRange?: number;
    };
    projectile?: AbilityTooltipProjectileData;
    vortex?: AbilityTooltipVortexData;
    directDamage?: AbilityTooltipDirectDamageData;
    bonuses: AbilityTooltipBonusData[];
    affectedUnitsText?: string;
    enabledIfText?: string;
    additionalUiEffects: AbilityTooltipAdditionalUiEffectData[];
  }

  interface SkillsData {
    /** Renderer request token used to discard out-of-order subtype responses. */
    requestId?: string;
    // subtypeToSkills: Record<string, Skill[]>;
    currentSubtype: string;
    currentSubtypeIndex: number;
    currentSkills: Skill[];
    subtypeToNumSets: subtypeToNumSets;
    subtypesToSet?: Record<string, string[]>;
    setToCulture?: Record<string, string>;
    culturesToLocalizedNames?: Record<string, string>;
    subtypeAndSets?: {
      key: string;
      agentSubtype: string;
      agentKey: string;
      campaignKey: string;
      factionKey: string;
      subculture: string;
      forArmy: string;
      forNavy: string;
    }[];
    nodeLinks: Record<
      string,
      {
        child: string;
        childLinkPosition?: string;
        parentLinkPosition?: string;
        childLinkPositionOffset?: string;
        parentLinkPositionOffset?: string;
        linkType?: "REQUIRED" | "SUBSET_REQUIRED";
      }[]
    >;
    nodeRequirements: Record<string, { single: string[]; multiple: string[]; numMultiple: number }>;
    /**
     * Asset protocol URLs keyed by pack path, covering what this subtype's tree draws.
     *
     * The editor's pickers need every icon in the game and ask for those separately.
     */
    icons: Record<string, string>;
    subtypes: string[];
    subtypesToLocalizedNames: Record<string, string>;
    nodeToSkillLocks: NodeToSkillLocks;
    abilityTooltipsByKey: Record<string, AbilityTooltipData>;
    effectToUnitAbilityEnables: Record<string, AbilityEnableMapping[]>;
    /** Icon paths keyed by the `[[img:tag]]` tags this tree's texts use. The icons are in `icons`. */
    taggedImages: Record<string, string>;
    /** The unit attributes each of this tree's effects grants, keyed by effect key. */
    effectAttributes: Record<string, UnitAttributeText[]>;
    /** The game's texts for why a skill is locked. */
    skillLockTexts: SkillLockTexts;
  }
  /** A unit attribute's name and description, as the skill tooltip shows them. */
  interface UnitAttributeText {
    /** The attribute's shown name, such as "Unbreakable". */
    name: string;
    /** What the attribute does. */
    description: string;
  }
  /** The game's lock texts for the skill tooltip. Each still holds its `%d` or `%S` placeholder. */
  interface SkillLockTexts {
    /** Shown when the character's rank is too low. */
    rank?: string;
    /** Shown when the skill is granted automatically at a rank. */
    autoUnlock?: string;
    /** Shown when one parent skill must be unlocked first. */
    singleParent?: string;
    /** Shown when points must be spent in the previous group. */
    multipleParents?: string;
  }
  /**
   * What the skill tree editor's pickers need, which is everything rather than one subtype's worth.
   *
   * Kept out of SkillsData and fetched over `getSkillsEditorData` when the editor opens: it is
   * several megabytes and only modders ever see it, where SkillsData is sent on every subtype
   * switch.
   */
  interface SkillsEditorData {
    allEffects: { effectKey: string; localizedKey: string; icon?: string; priority: string }[];
    allSkills: {
      key: string;
      localizedName: string;
      localizedDescription: string;
      iconPath: string;
      maxLevel: number;
      unlockRank: number;
      effects: {
        effectKey: string;
        effectScope: string;
        level: number;
        value: string;
        icon?: string;
        priority: string;
      }[];
    }[];
    allSkillIcons: { path: string; name: string }[];
    /** Every skill and effect icon in the game, as asset protocol URLs keyed by pack path. */
    icons: Record<string, string>;
    /** Image paths keyed by the `[[img:tag]]` tags that effect texts draw inline. */
    taggedImages: Record<string, string>;
  }
  interface SaveSkillsPackPayload {
    subtype: string;
    subtypeIndex: number;
    nodes: {
      nodeId: string;
      skillId: string;
      label: string;
      description: string;
      row: number;
      column: number;
      maxLevel: number;
      unlockRank: number;
      imgPath: string;
      faction: string;
      subculture: string;
      effects: Effect[];
      group?: string;
      requiredNumParents: number;
      existingSkillKey?: string;
      /** Preserve the source node's visibility when exporting an edited/full tree. */
      visibleInUI?: boolean;
      /** Clone an existing skill row when the editor changed its metadata. */
      cloneSkill?: boolean;
    }[];
    edges: {
      source: string;
      target: string;
      linkType: "REQUIRED" | "SUBSET_REQUIRED";
      parentLinkPosition?: string;
      childLinkPosition?: string;
      parentLinkPositionOffset?: string;
      childLinkPositionOffset?: string;
    }[];
    skillLocks: {
      lockedNodeId: string;
      lockingSkillKey: string;
      requiredLevel: number;
    }[];
    packName: string;
    packDirectory: string;
    cloneAllSkills: boolean;
    generationTimestamp?: string;
    tableNameTemplate?: string;
    nodeKeyTemplate?: string;
    skillKeyTemplate?: string;
  }

  interface SaveSkillsChangesPayload {
    subtype: string;
    subtypeIndex: number;
    overrideNodes: {
      originalNodeKey: string;
      characterSkillKey: string;
      tier: number;
      indent: number;
      faction: string;
      subculture: string;
      requiredNumParents: number;
      visibleInUI?: boolean;
    }[];
    replacedNodes: {
      originalNodeKey: string;
      newNodeKey: string;
      characterSkillKey: string;
      /** Set when this replacement carries a cloned/edited character skill row. */
      newSkillKey?: string;
      label?: string;
      description?: string;
      imgPath?: string;
      unlockRank?: number;
      effects?: Effect[];
      maxLevel?: number;
      tier: number;
      indent: number;
      faction: string;
      subculture: string;
      requiredNumParents: number;
      visibleInUI?: boolean;
    }[];
    newNodes: {
      newNodeKey: string;
      newSkillKey: string;
      shouldCreateCharacterSkill: boolean;
      tier: number;
      indent: number;
      faction: string;
      subculture: string;
      requiredNumParents: number;
      label: string;
      description: string;
      imgPath: string;
      unlockRank: number;
      effects: Effect[];
      maxLevel: number;
      visibleInUI?: boolean;
    }[];
    deletedNodeKeys: string[];
    edges: {
      parentKey: string;
      childKey: string;
      linkType: "REQUIRED" | "SUBSET_REQUIRED";
      parentLinkPosition?: string;
      childLinkPosition?: string;
      parentLinkPositionOffset?: string;
      childLinkPositionOffset?: string;
    }[];
    skillLocks: {
      lockedNodeKey: string;
      lockingSkillKey: string;
      requiredLevel: number;
    }[];
    packName: string;
    packDirectory: string;
    generationTimestamp?: string;
    tableNameTemplate?: string;
    nodeKeyTemplate?: string;
    skillKeyTemplate?: string;
  }

  interface TechnologyNodeSetSummary {
    key: string;
    nodeCount: number;
    campaignKey?: string;
    factionKey?: string;
    culture?: string;
    subculture?: string;
    technologyCategory?: string;
    localizedName?: string;
    tooltipString?: string;
  }

  interface TechEffect {
    effectKey: string;
    localizedKey: string;
    value?: string;
    icon?: string;
    iconData?: string;
  }

  interface TechnologyCatalogEntry {
    key: string;
    localizedName: string;
    researchPointsRequired: number;
    buildingLevel?: string;
    shortDescription?: string;
    longDescription?: string;
    iconPath?: string;
    iconData?: string;
    isHidden: boolean;
    effects: TechEffect[];
  }

  interface TechnologyIconEntry {
    path: string;
    name: string;
    iconData: string;
  }

  interface TechnologyNodeData {
    nodeKey: string;
    technologyKey: string;
    setKey: string;
    tier: number;
    indent: number;
    requiredParents: number;
    campaignKey?: string;
    factionKey?: string;
    pixelOffsetX: number;
    pixelOffsetY: number;
    researchPointsRequired: number;
    optionalUiGroup?: string;
    localizedName: string;
    shortDescription?: string;
    longDescription?: string;
    iconPath?: string;
    iconData?: string;
    isHidden: boolean;
    buildingLevel?: string;
    effects?: TechEffect[];
  }

  interface TechnologyLinkData {
    parentKey: string;
    childKey: string;
    parentLinkPosition: number;
    childLinkPosition: number;
    parentLinkPositionOffset: number;
    childLinkPositionOffset: number;
    initialDescentTiers: number;
    visibleInUi: boolean;
  }

  interface TechnologyUiTabData {
    key: string;
    sortOrder: number;
    tierOffset: number;
    localizedName?: string;
    tooltipString?: string;
  }

  interface TechnologyUiGroupData {
    key: string;
    colourRed: number;
    colourGreen: number;
    colourBlue: number;
    colourHex: string;
    optionalBackgroundImage?: string;
    optionalDisplayName?: string;
    optionalDisplayDescription?: string;
  }

  interface TechnologyUiGroupBoundsData {
    groupKey: string;
    topLeftNode: string;
    bottomRightNode: string;
    optionalTopRightNode?: string;
    optionalBottomLeftNode?: string;
  }

  interface TechnologyTreePayload {
    set: TechnologyNodeSetSummary;
    nodes: TechnologyNodeData[];
    links: TechnologyLinkData[];
    uiTabs: TechnologyUiTabData[];
    uiTabToNodes: Record<string, string[]>;
    uiGroups: TechnologyUiGroupData[];
    uiGroupBounds: TechnologyUiGroupBoundsData[];
  }

  /** The set-independent lists, fetched once per model (`getTechnologyCatalog`) and not part of a tree. */
  interface TechnologyCatalog {
    allTechnologies: TechnologyCatalogEntry[];
    allTechnologyIcons: TechnologyIconEntry[];
    allEffects: TechEffect[];
  }

  interface SaveTechnologyPackPayload {
    setKey: string;
    packName: string;
    packDirectory: string;
    tableNameOverride?: string;
    technologyNodeSetOverride?: string;
    cloneTechnologies?: boolean;
    nodeKeyTemplate?: string;
    technologyKeyTemplate?: string;
    nodes: {
      nodeKey: string;
      technologyKey: string;
      setKey: string;
      tier: number;
      indent: number;
      requiredParents: number;
      campaignKey?: string | null;
      factionKey?: string | null;
      pixelOffsetX: number;
      pixelOffsetY: number;
      optionalUiGroup?: string;
      researchPointsRequired: number;
      buildingLevel?: string | null;
      displayName: string;
      shortDescription?: string | null;
      longDescription?: string | null;
      iconPath?: string | null;
      isHidden: boolean;
      effects?: TechEffect[];
    }[];
    links: TechnologyLinkData[];
    uiTabToNodes: Record<string, string[]>;
    uiGroupBounds: TechnologyUiGroupBoundsData[];
  }

  interface SaveTechnologyChangesPayload {
    setKey: string;
    packName: string;
    packDirectory: string;
    tableNameOverride?: string;
    changedNodes: {
      nodeKey: string;
      tier: number;
      indent: number;
    }[];
    changedLinks: TechnologyLinkData[];
    hiddenTechnologies: {
      technologyKey: string;
      isHidden: boolean;
    }[];
    newNodes?: {
      nodeKey: string;
      technologyKey: string;
      displayName: string;
      tier: number;
      indent: number;
      setKey: string;
      requiredParents: number;
      optionalUiGroup?: string;
      researchPointsRequired: number;
      campaignKey?: string | null;
      factionKey?: string | null;
      isHidden: boolean;
      pixelOffsetX: number;
      pixelOffsetY: number;
      buildingLevel?: string | null;
      shortDescription?: string | null;
      longDescription?: string | null;
      iconPath?: string | null;
      effects?: TechEffect[];
    }[];
    deletedNodeKeys?: string[];
    deletedLinkKeys?: string[];
    uiTabToNodes?: Record<string, string[]>;
    editedNodes?: {
      nodeKey: string;
      technologyKey?: string;
      displayName?: string;
      requiredParents?: number;
      researchPointsRequired?: number;
      campaignKey?: string | null;
      factionKey?: string | null;
      isHidden?: boolean;
      pixelOffsetX?: number;
      pixelOffsetY?: number;
      buildingLevel?: string | null;
      shortDescription?: string | null;
      longDescription?: string | null;
      iconPath?: string | null;
      effects?: TechEffect[];
    }[];
  }

  type SkillAndLevel = [string, number];
  type NodeToSkillLocks = Record<string, SkillAndLevel[]>;

  type MainWindowTab =
    | "mods"
    | "enabledMods"
    | "categories"
    | "skills"
    | "visuals"
    | "unitViewer"
    | "twui"
    | "techTrees"
    | "buildings"
    | "ancillaries"
    | "map"
    | "nodeEditor"
    | "gameLog"
    | "loadOrderRules"
    | "presets";

  export interface WorkshopItemStatisticStringified {
    numSubscriptions: string;
    numFavorites: string;
    numFollowers: string;
    numUniqueSubscriptions: string;
    numUniqueFavorites: string;
    numUniqueFollowers: string;
    numUniqueWebsiteViews: string;
    reportScore: string;
    numSecondsPlayed: string;
    numPlaytimeSessions: string;
    numComments: string;
    numSecondsPlayedDuringTimePeriod: string;
    numPlaytimeSessionsDuringTimePeriod: string;
  }
  export interface WorkshopItemStringInsteadOfBigInt {
    publishedFileId: string;
    creatorAppId?: number;
    consumerAppId?: number;
    title: string;
    description: string;
    owner: PlayerSteamIdStringInsteadOfBigInt;
    /** Time created in unix epoch seconds format */
    timeCreated: number;
    /** Time updated in unix epoch seconds format */
    timeUpdated: number;
    /** Time when the user added the published item to their list (not always applicable), provided in Unix epoch format (time since Jan 1st, 1970). */
    timeAddedToUserList: number;
    visibility: UgcItemVisibility;
    banned: boolean;
    acceptedForUse: boolean;
    tags: Array<string>;
    tagsTruncated: boolean;
    url: string;
    numUpvotes: number;
    numDownvotes: number;
    numChildren: number;
    previewUrl?: string;
    statistics: WorkshopItemStatisticStringified;
    children?: string[];
  }

  export interface PlayerSteamIdStringInsteadOfBigInt {
    steamId64: string;
    steamId32: string;
    accountId: number;
  }

  export interface ModsData {
    dependencies: Record<string, string[]>;
    authors: Record<string, string>;
    mods: WorkshopItemStringInsteadOfBigInt[];
    installInfoDiagnostics?: WorkshopInstallInfoDiagnostic[];
  }

  export interface WorkshopInstallInfoDiagnostic {
    workshopId: string;
    remoteTimestamp: number;
    installedTimestamp?: number;
    state?: number;
    installFolder?: string;
    sizeOnDisk?: string;
    error?: string;
  }

  type WorkshopUpdateCheckStatus =
    | "requested"
    | "already-downloading"
    | "downloading"
    | "updated"
    | "request-failed"
    | "timed-out"
    | "resubscribing";

  interface WorkshopModRepairRequest {
    mod: Mod;
    remoteTimestampMs: number;
  }

  export interface WorkshopUpdateCheckItem {
    workshopId: string;
    initialState: number;
    finalState: number;
    status: WorkshopUpdateCheckStatus;
    requestAccepted: boolean;
    retryAccepted?: boolean;
    installTimestampBefore?: number;
    installTimestampAfter?: number;
    downloadedBytes?: string;
    totalBytes?: string;
    error?: string;
  }

  export interface WorkshopUpdateCheckMessage {
    type: "started" | "progress" | "finished";
    checkedCount: number;
    items: WorkshopUpdateCheckItem[];
  }

  interface TreeNode<T> {
    children: TreeNode<T>[];
    key: string;
    value?: T;
  }
  type RootNode<T> = Omit<TreeNode<T>, "key">;
  interface Tree<T> {
    node: RootNode<T>;
  }

  interface PackCollisionsCheckProgressData {
    currentIndex: number;
    maxIndex: number;
    firstPackName: string;
    secondPackName: string;
    type: PackCollisionCheckType;
  }

  interface ModReadingInfo {
    name: string;
    time: number;
  }

  type PackCollisionCheckType = "Files" | "TableKeys" | "MissingKeys";

  interface PacksAnalysisData {
    uniqueIdsCollisions: Record<string, UniqueIdsCollision[]>;
    missingRefs: Record<string, DBRefOrigin[]>;
    scriptListenerCollisions: Record<string, ScriptListenerCollision[]>;
    packFileAnalysisErrors: Record<string, Record<DBFileName, FileAnalysisError[]>>;
  }

  type ModUpdateResponse = {
    type: string;
  };

  type ModUpdateResponseSuccess = ModUpdateResponse & {
    type: "success";
    needsToAcceptAgreement: boolean;
  };
  type ModUpdateResponseError = ModUpdateResponse & {
    type: "error";
    // eslint-disable-next-line @typescript-eslint/no-explicit-any
    err: any;
  };
  type ModUpdateResponseProgress = ModUpdateResponse & {
    type: "progress";
    progress: number;
    total: number;
  };

  type ModUploadResponseSuccess = ModUpdateResponse & {
    type: "success";
    workshopId: string;
    needsToAcceptAgreement: boolean;
  };
  type ModUploadResponseError = ModUpdateResponse & {
    type: "error";
  };

  interface ITreeNode {
    name: string;
    children: ITreeNode[];
  }

  interface IViewerTreeNode {
    name: string;
    children: ITreeNode[];
    isIndirectRef?: boolean;
  }

  interface IViewerTreeNodeWithData extends IViewerTreeNode {
    tableName: string;
    columnName: string;
    value: string;
  }

  type DBCell = [tableName: string, tableColumnName: string, resolveKeyValue: string];

  interface DBCloneSaveOptions {
    isAppendSave: boolean;
    savePackedFileName: string;
    savePackFileName: string;
    destination: "pack" | "memory";
  }

  interface DBCloneExecutionResult {
    ok: boolean;
    outputPackPath?: string;
    /** Generated clone output returned to the Buildings tab's in-memory edit model. */
    generatedPackedFiles?: PackedFile[];
    error?: string;
  }

  type DBDuplicationStage =
    | "validating"
    | "discovering_indirect"
    | "cloning"
    | "localizing"
    | "writing"
    | "done"
    | "error"
    | "canceled";

  interface DBDuplicationProgress {
    stage: DBDuplicationStage;
    current?: number;
    total?: number;
    message?: string;
  }

  type NodeEdgeTypes =
    | "PackFiles"
    | "DBData"
    | "TableSelection"
    | "ColumnSelection"
    | "ChangedColumnSelection"
    | "IndexedTable"
    | "NestedTableSelection"
    | "Text"
    | "Text Lines"
    | "GroupedText";

  type FlowNodeType =
    | "packedfiles"
    | "packfilesdropdown"
    | "removepacksource"
    | "allenabledmods"
    | "tableselection"
    | "tableselectiondropdown"
    | "columnselection"
    | "columnselectiondropdown"
    | "groupbycolumns"
    | "filter"
    | "referencelookup"
    | "numericadjustment"
    | "mergechanges"
    | "savechanges"
    | "textsurround"
    | "appendtext"
    | "textjoin"
    | "groupedcolumnstotext"
    | "mathmax"
    | "mathceil"
    | "reversereferencelookup"
    | "indextable"
    | "lookup"
    | "flattennested"
    | "extracttable"
    | "aggregatenested"
    | "generaterows"
    | "generaterowsschema"
    | "groupby"
    | "dumptotsv"
    | "getcountercolumn"
    | "customschema"
    | "readtsvfrompack"
    | "nativepatch"
    | "customrowsinput"
    | "multifilter"
    | "addnewcolumn"
    | "deduplicate"
    | "combinesametables"
    | "deepclone"
    | "conditionalbranch"
    | "onnx"
    | "removetables"
    | "editloctext"
    | "edittextfile"
    | "editxmlfile"
    | "packfileoperations";

  // FlowNodeData = "string"|

  interface NodeExecutionRequest {
    nodeId: string;
    nodeType: string;
    textValue: string;
    inputData: any;
    config?: unknown;
    executionContext?: FlowExecutionContext;
  }

  interface NodeExecutionResult {
    success: boolean;
    data?:
      | PackFilesNodeData
      | DBTablesNodeData
      | DBColumnSelectionNodeData
      | DBNumericAdjustmentNodeData
      | DBSaveChangesNodeData
      | GroupedTextNodeData
      | TextNodeData
      | TextLinesNodeData
      | IndexedTableData
      | NestedTableSelection
      | MultiOutputTablesData
      | CustomSchemaData;
    elseData?: DBTablesNodeData; // For filter node's "else" output handle
    multiOutputs?: Record<string, any>; // For multi-output nodes like generaterows and multifilter
    /**
     * Control-flow gate: when set, only connections leaving these handles are followed, so the
     * branch not taken never runs. Absent means every outgoing connection is followed as usual.
     */
    activeOutputHandles?: string[];
    error?: string;
    /**
     * Things that went wrong without failing the node - a rule that matched nothing, a pack that
     * could not be read. A node that quietly produces no output looks identical to one with nothing
     * to do, so these are reported rather than only logged.
     */
    warnings?: string[];
  }

  interface PackFilesNodeFile {
    name: string;
    path: string;
    loaded: boolean;
    error?: Error | string;
  }

  interface PackFilesNodeData {
    type: "PackFiles";
    files: PackFilesNodeFile[];
    count: number;
    loadedCount: number;
  }

  interface PackSource {
    name: string;
    path: string;
  }

  interface DBTablesNodeTable {
    name: string;
    fileName: string;
    sourceFile: PackSource;
    table: PackedFile;
    /**
     * Overrides the default `db\<tableName>\` output folder when this table is written by the save
     * changes node. Used for non-db payloads such as generated loc files ("text\\db\\").
     */
    outputPathPrefix?: string;
    /** Appended after the generated file name, e.g. ".loc". Only meaningful with outputPathPrefix. */
    outputPathSuffix?: string;
    /**
     * Exact output path, used verbatim instead of any generated name. For payloads whose name is
     * meaningful to the game, such as art addressed by a unit key. Paired with a raw buffer on
     * `table` rather than schemaFields.
     */
    outputFileName?: string;
    /**
     * Path of a pack this entry is a copy of a file from, when the flow is producing a whole
     * replacement for that pack. The save node collects these so the game can be launched with the
     * output pack in place of the original - without that, a file the flow removed would still load
     * from the pack it came from.
     */
    replacesSourcePackPath?: string;
  }

  interface DBTablesNodeData {
    type: "TableSelection";
    tables: DBTablesNodeTable[];
    sourceFiles: PackFilesNodeFile[];
    tableCount: number;
  }

  interface DumpToTSVNodeData extends DBTablesNodeData {
    openInWindows: boolean;
    openInViewer?: boolean;
  }

  interface DBColumnSelectionTableValues {
    tableName: string;
    fileName: string;
    sourcePack: PackSource;
    sourceTable: PackedFile;
    selectedColumns: string[];
    data: { col: string; data: string }[];
  }

  interface DBColumnSelectionNodeData {
    type: "ColumnSelection";
    columns: DBColumnSelectionTableValues[];
    sourceTables: DBTablesNodeTable[];
    selectedColumnCount: number;
  }

  interface DBNumericAdjustmentNodeData {
    type: "ChangedColumnSelection";
    appliedFormula: string;
    adjustedInputData: DBColumnSelectionNodeData;
    originalData: DBColumnSelectionNodeData;
  }

  interface DBSaveChangesNodeData {
    type: "SaveResult";
    savedTo: string;
    format: string;
    fileName?: string;
    message: string;
    /** Packs this output was written as a replacement for, so they can be left out of the mod list. */
    replacedPackPaths?: string[];
  }

  interface GroupedTextNodeData {
    type: "GroupedText";
    text: string[];
    textLines: string[][];
    groupCount?: number;
  }

  interface TextLinesNodeData {
    type: "Text Lines";
    textLines: string[][];
    groupCount?: number;
  }

  interface TextNodeData {
    type: "Text";
    text: string;
  }

  interface IndexedTableData {
    type: "IndexedTable";
    indexColumns: string[];
    indexMap: Map<string, any[]>;
    sourceTable: DBTablesNodeTable;
    tableName: string;
  }

  interface CustomSchemaData {
    type: "CustomSchema";
    schemaColumns: CustomSchemaColumn[];
  }

  interface NestedRow {
    sourceRow: any;
    lookupMatches: any[];
  }

  interface NestedTableSelection {
    type: "NestedTableSelection";
    rows: NestedRow[];
    sourceTable: DBTablesNodeTable;
    lookupTable: DBTablesNodeTable;
  }

  interface GroupByNodeData {
    type: "GroupBy";
    groupByColumns: string[];
    aggregations: Array<{
      sourceColumn: string;
      operation: "max" | "min" | "sum" | "avg" | "count" | "first" | "last";
      outputName: string;
    }>;
    sourceTables: DBTablesNodeTable[];
    inputType: NodeEdgeTypes;
    outputType: NodeEdgeTypes;
    columnNames: string[];
    connectedTableName?: string;
    DBNameToDBVersions?: Record<string, DBVersion[]>;
  }

  interface DeduplicateNodeData {
    type: "Deduplicate";
    dedupeByColumns: string[];
    sourceTables: DBTablesNodeTable[];
    inputType: NodeEdgeTypes;
    outputType: NodeEdgeTypes;
    columnNames: string[];
    connectedTableName?: string;
    DBNameToDBVersions?: Record<string, DBVersion[]>;
  }

  // Multi-output data for nodes like Generate Rows (map of handleId -> TableSelection)
  type MultiOutputTablesData = Record<string, DBTablesNodeData>;

  type CustomSchemaColumn = {
    name: string;
    type: SCHEMA_FIELD_TYPE;
  };

  type CustomSchemaColumnWithId = CustomSchemaColumn & {
    id: string;
  };
}
