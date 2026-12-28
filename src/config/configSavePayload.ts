import hash from "object-hash";
import type { SupportedGames } from "../supportedGames";
import { toSnapshotEntries } from "./presetEntries";
import { CONFIG_VERSION } from "./emptyGameConfig";

/**
 * Per-mod data the config keeps for the current game. Built from the live mod list so it stays in
 * step with what Steam has told us, instead of being frozen into every preset the way it used to be.
 */
const buildModUserData = (
  mods: Mod[],
  presets: SavedPreset[],
  cachedModUserData: Record<string, StoredModUserData>,
) => {
  const referencedNames = new Set([
    ...mods.map((mod) => mod.name),
    ...presets.flatMap((preset) => preset.mods.map((entry) => entry.name)),
  ]);
  const modUserData: Record<string, StoredModUserData> = {};

  // Keep metadata for unavailable mods that are still referenced by a preset. A disk scan cannot
  // recreate their title, author, categories, or dependency information.
  for (const [name, userData] of Object.entries(cachedModUserData)) {
    if (referencedNames.has(name)) modUserData[name] = userData;
  }

  for (const mod of mods) {
    const cached = cachedModUserData[mod.name];
    const userData: StoredModUserData = {};
    // Categories are user-editable, so an empty live list intentionally clears the cached value.
    if (mod.categories && mod.categories.length > 0) userData.categories = mod.categories;
    const humanName = mod.humanName || cached?.humanName;
    const author = mod.author || cached?.author;
    const reqModIdToName =
      mod.reqModIdToName && mod.reqModIdToName.length > 0 ? mod.reqModIdToName : cached?.reqModIdToName;
    if (humanName) userData.humanName = humanName;
    if (author) userData.author = author;
    if (reqModIdToName && reqModIdToName.length > 0) userData.reqModIdToName = reqModIdToName;

    if (Object.keys(userData).length > 0) {
      modUserData[mod.name] = userData;
    } else {
      delete modUserData[mod.name];
    }
  }

  return modUserData;
};

let lastSentModsHash: string | undefined;
const lastModUserDataByGame: Partial<Record<SupportedGames, Record<string, StoredModUserData>>> = {};

/** Only for tests and for resetting between renderer sessions. */
export const resetConfigSavePayloadCache = () => {
  lastSentModsHash = undefined;
  for (const game of Object.keys(lastModUserDataByGame) as SupportedGames[]) {
    delete lastModUserDataByGame[game];
  }
};

/**
 * Builds what the renderer sends to main on every debounced store change.
 *
 * The renderer used to ship the whole Redux state — including parsed pack tables, skills data and
 * toasts — several times a second just so main could pick ~30 keys out of it. This sends the config
 * fields plus, only when they actually changed, the mod lists main needs for appData and the window
 * title.
 */
export function selectConfigSavePayload(appState: AppState): ConfigSavePayload {
  const currentPresetMods = appState.currentPreset.mods;
  const cachedModUserData = {
    ...(appState.dataFromConfig?.modUserData ?? {}),
    ...(lastModUserDataByGame[appState.currentGame] ?? {}),
  };
  const modUserData = buildModUserData(currentPresetMods, appState.presets, cachedModUserData);
  lastModUserDataByGame[appState.currentGame] = modUserData;

  const payload: ConfigSavePayload = {
    currentGame: appState.currentGame,
    config: {
      configVersion: CONFIG_VERSION,
      currentPreset: {
        name: appState.currentPreset.name,
        mods: toSnapshotEntries(currentPresetMods),
        version: appState.currentPreset.version,
      },
      presets: appState.presets,
      modUserData,
      alwaysEnabledModNames: appState.alwaysEnabledModNames,
      hiddenModNames: appState.hiddenModNames,
      ignoredMissingReqModNames: appState.ignoredMissingReqModNames,
      wasOnboardingEverRun: appState.wasOnboardingEverRun,
      isAuthorEnabled: appState.isAuthorEnabled,
      isSubbedTimeEnabled: appState.isSubbedTimeEnabled,
      areThumbnailsEnabled: appState.areThumbnailsEnabled,
      isDualModListLayoutEnabled: appState.isDualModListLayoutEnabled,
      modListDensity: appState.modListDensity,
      modListWidth: appState.modListWidth,
      buildingsZoom: appState.buildingsZoom,
      isShowingDisabledModsLoadOrder: appState.isShowingDisabledModsLoadOrder,
      isSingleClickDisablePrevented: appState.isSingleClickDisablePrevented,
      isModListCategoryViewEnabled: appState.isModListCategoryViewEnabled,
      isPresetAuthorEnabled: appState.isPresetAuthorEnabled,
      arePresetThumbnailsEnabled: appState.arePresetThumbnailsEnabled,
      isCategoryAuthorEnabled: appState.isCategoryAuthorEnabled,
      areCategoryThumbnailsEnabled: appState.areCategoryThumbnailsEnabled,
      isMakeUnitsGeneralsEnabled: appState.isMakeUnitsGeneralsEnabled,
      isScriptLoggingEnabled: appState.isScriptLoggingEnabled,
      isSkipIntroMoviesEnabled: appState.isSkipIntroMoviesEnabled,
      isGameOptimizationsEnabled: appState.isGameOptimizationsEnabled,
      disabledGameOptimizations: appState.disabledGameOptimizations,
      enabledGameOptimizations: appState.enabledGameOptimizations,
      isNativeLoggingEnabled: appState.isNativeLoggingEnabled,
      isLowDetailAssetsEnabled: appState.isLowDetailAssetsEnabled,
      isLowDetailModAssetsEnabled: appState.isLowDetailModAssetsEnabled,
      isLowDetailSkipDataModsEnabled: appState.isLowDetailSkipDataModsEnabled,
      lowDetailExcludedMods: appState.lowDetailExcludedMods,
      isAutoStartCustomBattleEnabled: appState.isAutoStartCustomBattleEnabled,
      isAutoStartNewCampaignEnabled: appState.isAutoStartNewCampaignEnabled,
      isRemoveUnusedMixerFactionsEnabled: appState.isRemoveUnusedMixerFactionsEnabled,
      isChangingGameProcessPriority: appState.isChangingGameProcessPriority,
      isAppControlEnabled: appState.isAppControlEnabled,
      isFeaturesForModdersEnabled: appState.isFeaturesForModdersEnabled,
      canDisableAlwaysEnabledMods: appState.canDisableAlwaysEnabledMods,
      moddersPrefix: appState.moddersPrefix,
      isRigidModelV2CompressionEnabled: appState.isRigidModelV2CompressionEnabled,
      compressModsOnUpload: appState.compressModsOnUpload,
      isClosedOnPlay: appState.isClosedOnPlay,
      workshopModStagingMode: appState.workshopModStagingMode,
      compressWorkshopModsOnStart: appState.compressWorkshopModsOnStart,
      optimizeWorkshopModsOnStart: appState.optimizeWorkshopModsOnStart,
      workshopOptimizerOptions: appState.workshopOptimizerOptions,
      cleanUpWorkshopModStagingAfterGameExit: appState.cleanUpWorkshopModStagingAfterGameExit,
      isCompatCheckingVanillaPacks: appState.isCompatCheckingVanillaPacks,
      isUsingEnglishLocalizations: appState.isUsingEnglishLocalizations,
      categories: appState.categories,
      categoryColors: appState.categoryColors,
      modRowsSortingType: appState.modRowsSortingType,
      enabledModsPaneSortingType: appState.enabledModsPaneSortingType,
      currentLanguage: appState.currentLanguage,
      currentGame: appState.currentGame,
      packDataOverwrites: appState.packDataOverwrites,
      userFlowOptions: appState.userFlowOptions,
      nodeEditorFavorites: appState.nodeEditorFavorites,
      isShowingSkillNodeSetNames: appState.isShowingSkillNodeSetNames,
      isShowingSkillsRankPanel: appState.isShowingSkillsRankPanel,
      isShowingSkillDbKeys: appState.isShowingSkillDbKeys,
      hideRepeatedKeyPrefixes: appState.hideRepeatedKeyPrefixes,
      isGroupingSkillSetsByCulture: appState.isGroupingSkillSetsByCulture,
      isShowingHiddenSkills: appState.isShowingHiddenSkills,
      isShowingHiddenModifiersInsideSkills: appState.isShowingHiddenModifiersInsideSkills,
      isCheckingSkillRequirements: appState.isCheckingSkillRequirements,
      isViewerKeyColumnFirst: appState.isViewerKeyColumnFirst,
      isViewerKeyColumnPinned: appState.isViewerKeyColumnPinned,
      isViewerShowingNames: appState.isViewerShowingNames,
      viewerTableTextSize: appState.viewerTableTextSize,
      skillTreesDisplayMode: appState.skillTreesDisplayMode,
      technologyTreesDisplayMode: appState.technologyTreesDisplayMode,
      hiddenMainWindowTabs: appState.hiddenMainWindowTabs,
      isVisualsSortByCultureEnabled: appState.isVisualsSortByCultureEnabled,
      isVisualsHideDuplicatesEnabled: appState.isVisualsHideDuplicatesEnabled,
      isCompatHidingSameSizeFiles: appState.isCompatHidingSameSizeFiles,
      isCompatShowingOnlyRemovedListeners: appState.isCompatShowingOnlyRemovedListeners,
      visualsSplitOrientation: appState.visualsSplitOrientation,
      visualsSplitRatio: appState.visualsSplitRatio,
      visualsTreeSplitRatio: appState.visualsTreeSplitRatio,
      unitViewerMode: appState.unitViewerMode,
      unitViewerShowWireframe: appState.unitViewerShowWireframe,
      unitViewerUnsyncedAnimations: appState.unitViewerUnsyncedAnimations,
      unitViewerShowUnitCard: appState.unitViewerShowUnitCard,
      unitViewerShowModdedStats: appState.unitViewerShowModdedStats,
      recentPackPaths: appState.recentPackPaths,
      loadOrderRules: appState.loadOrderRules,
      disabledModLoadOrderRules: appState.disabledModLoadOrderRules,
      loadOrderRuleDisabledPacks: appState.loadOrderRuleDisabledPacks,
    },
  };

  const modsHash = hash({
    allMods: appState.allMods.map((mod) => [mod.name, mod.path, mod.isEnabled]),
    currentPresetMods: currentPresetMods.map((mod) => [mod.name, mod.path, mod.isEnabled]),
  });
  if (modsHash !== lastSentModsHash) {
    lastSentModsHash = modsHash;
    payload.mods = { allMods: appState.allMods, currentPresetMods };
  }

  return payload;
}
