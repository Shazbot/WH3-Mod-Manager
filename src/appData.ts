import { Pack, PackCollisions, PackedFile } from "./packFileTypes";
import { SupportedGames, supportedGames, SupportedLanguage } from "./supportedGames";
import { emptyGameConfig } from "./config/emptyGameConfig";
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
  gamesToGameFolderPaths: Record<string, GameFolderPaths>;
  gamesToSteamAppsFolderPaths: Record<string, string>;
  isFeaturesForModdersEnabled: boolean;
  moddersPrefix: string;
  isRigidModelV2CompressionEnabled: boolean;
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
  recentPackPaths: string[];
  loadOrderRules: LoadOrderRule[];
  disabledModLoadOrderRules: string[];
  loadOrderRuleDisabledPacks: string[];
  currentGame: SupportedGames;
  gameToConfig: Record<SupportedGames, GameConfig>;
  isUsingEnglishLocalizations: boolean;
  isChangingGameProcessPriority: boolean;
  isAppControlEnabled: boolean;
  isCompatCheckingVanillaPacks: boolean;
  /** Never null once Rust initialised the state (it starts from the OS language). */
  currentLanguage?: SupportedLanguage;
  /** The mods the last scan found (after the Workshop subscription filter), then the renderer's copy of them. */
  allMods: Mod[];
  /** The mods that load: the enabled ones of the renderer's preset, with the always enabled ones. */
  enabledMods: Mod[];
  /** Pack name -> the rules that pack ships inside itself, from the last mod scan. */
  modLoadOrderRules: Record<string, LoadOrderRule[]>;
  subscribedModIds: string[];
  gameUpdates: GameUpdateData[];
  /** The `.pack` names of the game's manifest. */
  allVanillaPackNames: Set<string>;
  /** The number of the newest mod scan; the TypeScript rest of a scan is current while it still is the newest. */
  scanRunId: number;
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
  gameSaves: GameSave[];
  /** The game the saves watcher is set up for; undefined until the first scan sets it up. */
  savesWatchedGame: string | undefined;
  isMakeUnitsGeneralsEnabled: boolean;
  packsData: Pack[];
  unsavedPacksData: Record<string, PackedFile[]>;
  deletedPackFilePaths: Record<string, string[]>;
  compatData: PackCollisions;
  vanillaPacks: Pack[];
  overwrittenDataPackedFiles: Record<string, string[]>;
  outdatedPackFiles: Record<string, string[]>;
  workshopStagingCleanupPending: boolean;
  workshopStagingCleanupGamePath?: string;
  vanillaPacksDBFileNames: string[];
  waitForModIds: string[];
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
  scanRunId: 0,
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
// The first snapshot from Rust replaces all of this; it is what unit tests without the backend see.
const initialMirror = appData as unknown as MirroredAppData;
for (const supportedGame of supportedGames) {
  initialMirror.gamesToGameFolderPaths[supportedGame] = {
    gamePath: undefined,
    dataFolder: undefined,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
}

initialMirror.gameToConfig = Object.fromEntries(supportedGames.map((game) => [game, emptyGameConfig()])) as Record<
  SupportedGames,
  GameConfig
>;

export default appData as AppData;
