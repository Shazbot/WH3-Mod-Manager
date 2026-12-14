import { Pack, PackCollisions, PackedFile } from "./packFileTypes";
import { SupportedGames, supportedGames, SupportedLanguage } from "./supportedGames";
import { emptyGameConfig } from "./config/migrateAppConfig";
import type { DegradedState } from "./utility/degradedHandle";

/**
 * The fields Rust owns (`native/crates/whmm-backend/src/app`). They are written ONLY by `applyAppStateDelta`
 * (`src/appStateMirror.ts`); everywhere else they are read-only (`Readonly` below, and a test greps for writes).
 * T1 moves more fields here as each sub-step ports its group.
 */
export interface MirroredAppData {
  startArgs: string[];
  isAdmin: boolean;
  canCreateSymbolicLinks: boolean;
  isWH3Running: boolean;
}

type AppData = OwnedAppData & Readonly<MirroredAppData>;

interface OwnedAppData {
  /**
   * The skills model lives in the Rust backend; this is its handle: the signature every skills command passes back,
   * the icon asset generation the tree URLs carry and the tree the first build selects.
   */
  skillsData?: {
    game: SupportedGames;
    signature: string;
    iconGeneration: number;
    defaultSubtype?: string;
    defaultIndex: number;
    /** Whether the model was built while the vanilla pack index was unconfirmed (see `utility/degradedHandle.ts`). */
    degraded: DegradedState;
  };

  // gamePaths: Record<string, string>;
  // contentFolders: Record<string, string>;
  // dataFolders: Record<string, string>;
  gamesToGameFolderPaths: Record<string, GameFolderPaths>;
  gamesToSteamAppsFolderPaths: Record<string, string>;
  gameSaves: GameSave[];
  /** The game the saves watcher is set up for; undefined until the first scan sets it up. */
  savesWatchedGame: string | undefined;
  isMakeUnitsGeneralsEnabled: boolean;
  isFeaturesForModdersEnabled: boolean;
  moddersPrefix: string;
  /** Include eligible .rigid_model_v2 files when compressing packs from the analysis panel. */
  isRigidModelV2CompressionEnabled: boolean;
  /** Compress mod packs in place before updating them on the Steam Workshop. */
  compressModsOnUpload: boolean;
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
  hasReadConfig: boolean;
  packsData: Pack[];
  unsavedPacksData: Record<string, PackedFile[]>;
  deletedPackFilePaths: Record<string, string[]>;
  /** Physical packs most recently opened in the mod viewer, newest first. */
  recentPackPaths: string[];
  compatData: PackCollisions;
  vanillaPacks: Pack[];
  allVanillaPackNames: Set<string>;
  overwrittenDataPackedFiles: Record<string, string[]>;
  outdatedPackFiles: Record<string, string[]>;
  enabledMods: Mod[];
  allMods: Mod[];
  /** Pack name -> the rules that pack ships inside itself, from the last mod scan. */
  modLoadOrderRules: Record<string, LoadOrderRule[]>;
  /** The current game's rules, mirrored from the last config payload the renderer sent. */
  loadOrderRules: LoadOrderRule[];
  disabledModLoadOrderRules: string[];
  loadOrderRuleDisabledPacks: string[];
  workshopStagingCleanupPending: boolean;
  workshopStagingCleanupGamePath?: string;
  gameUpdates: GameUpdateData[];
  currentGame: SupportedGames;
  gameToConfig: Record<SupportedGames, GameConfig>;
  vanillaPacksDBFileNames: string[];
  waitForModIds: string[];
  subscribedModIds: string[];
  isCompatCheckingVanillaPacks: boolean;
  isUsingEnglishLocalizations: boolean;
  /** Workshop ids waiting for their force resubscribe; re-resolved against the current game when replayed. */
  modsToResubscribeTo: { workshopId: string; game: string }[];
  isViewerReady: boolean;
  areSkillsReady: boolean;
  queuedViewerData: { packPath: string; data: PackViewData | string }[];
  /** Packs the viewer currently has tabs for, oldest first; replayed when the viewer reloads. */
  openViewerPackPaths: string[];
  /** Which of those is in front, for the native window title. */
  activeViewerPackPath?: string;
  /** The JSON text of the tree to send to the skills views next (the renderer side parses it). */
  queuedSkillsData: string | undefined;
  lastSkillsSelection?: {
    currentSubtype: string;
    currentSubtypeIndex: number;
  };
  lastSkillsDataSignature?: string;
  isChangingGameProcessPriority: boolean;
  /** Whether the CLI/MCP control pipe accepts mod and launch requests (src/appControl/server.ts). */
  isAppControlEnabled: boolean;
  currentLanguage?: SupportedLanguage;
  lastGetCustomizableMods?: string[];
  customizableMods: Record<string, string[]>;
  packMetaData: Record<string, { size: number; lastChangedLocal: number }>;
}

export type GameFolderPaths = {
  gamePath: string | undefined;
  contentFolder: string | undefined;
  dataFolder: string | undefined;
  customModFolders?: CustomModFolder[];
  modSourceOrder?: string[];
};

const appData = {
  // gamePaths: {},
  // contentFolders: {},
  // dataFolders: {},
  gamesToGameFolderPaths: {},
  gamesToSteamAppsFolderPaths: {},
  gameSaves: [],
  savesWatchedGame: undefined,
  isMakeUnitsGeneralsEnabled: false,
  isFeaturesForModdersEnabled: false,
  moddersPrefix: "",
  isRigidModelV2CompressionEnabled: true,
  compressModsOnUpload: true,
  isShowingSkillNodeSetNames: false,
  isShowingSkillsRankPanel: false,
  isShowingSkillDbKeys: false,
  hideRepeatedKeyPrefixes: true,
  isGroupingSkillSetsByCulture: true,
  isShowingHiddenSkills: true,
  isShowingHiddenModifiersInsideSkills: true,
  isCheckingSkillRequirements: true,
  skillTreesDisplayMode: "window",
  technologyTreesDisplayMode: "window",
  hasReadConfig: false,
  packsData: [],
  unsavedPacksData: {},
  deletedPackFilePaths: {},
  recentPackPaths: [],
  compatData: {
    packTableCollisions: [],
    packFileCollisions: [],
    missingTableReferences: {},
    uniqueIdsCollisions: {},
    scriptListenerCollisions: {},
    packFileAnalysisErrors: {},
    missingFileRefs: {},
  },
  overwrittenDataPackedFiles: {},
  outdatedPackFiles: {},
  enabledMods: [],
  allMods: [],
  modLoadOrderRules: {},
  loadOrderRules: [],
  disabledModLoadOrderRules: [],
  loadOrderRuleDisabledPacks: [],
  startArgs: [],
  isAdmin: false,
  canCreateSymbolicLinks: false,
  workshopStagingCleanupPending: false,
  workshopStagingCleanupGamePath: undefined,
  gameUpdates: [],
  isWH3Running: false,
  currentGame: "wh3",
  vanillaPacks: [],
  allVanillaPackNames: new Set<string>(),
  vanillaPacksDBFileNames: [],
  waitForModIds: [],
  subscribedModIds: [],
  isCompatCheckingVanillaPacks: false,
  isUsingEnglishLocalizations: false,
  modsToResubscribeTo: [],
  isViewerReady: false,
  areSkillsReady: false,
  queuedViewerData: [],
  openViewerPackPaths: [],
  activeViewerPackPath: undefined,
  queuedSkillsData: undefined,
  lastSkillsSelection: undefined,
  lastSkillsDataSignature: undefined,
  isChangingGameProcessPriority: false,
  isAppControlEnabled: true,
  customizableMods: {},
  packMetaData: {},
} as Omit<AppData, "gameToConfig">;
for (const supportedGame of supportedGames) {
  appData.gamesToGameFolderPaths[supportedGame] = {
    gamePath: undefined,
    dataFolder: undefined,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
}

(appData as AppData).gameToConfig = Object.fromEntries(
  supportedGames.map((game) => [game, emptyGameConfig()]),
) as Record<SupportedGames, GameConfig>;

export default appData as AppData;
