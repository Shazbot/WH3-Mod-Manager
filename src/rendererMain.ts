import { configureFlowbite } from "./flowbite/runtime";
import "./index.css";
import "ag-grid-community/styles/ag-grid.css";
import "ag-grid-community/styles/ag-theme-material.css";

import debounce from "just-debounce-it";
import { getEnabledMods } from "./modsHelpers";
import { selectConfigSavePayload } from "./config/configSavePayload";
import { createViewerTableOptionsSync } from "./utility/viewerTableOptions";
import hash from "object-hash";

import store from "./store";
import { reportMainPageReady } from "./appControl/mainPageReady";
import { registerAppControlHandler } from "./appControl/rendererHandler";
import { renderMainWindow } from "./appMain";
import { setupRendererLogging } from "./rendererCommon";
import {
  addMod,
  setModThumbnails,
  addToast,
  applySavedPackData,
  enableModsByName,
  importModsFromUsedMods,
  importSteamCollection,
  removeMod,
  requestGameFolderPaths,
  setAppFolderPaths,
  setContentFolder,
  setCurrentGame,
  setCurrentLanguage,
  setCurrentlyReadingMod,
  setCustomizableMods,
  setDeletedPackFilePaths,
  setDataModLastChangedLocal,
  setFromConfig,
  setHasConfigBeenRead,
  setIsAdmin,
  setCanCreateSymbolicLinks,
  setIsDev,
  setIsFeaturesForModdersEnabled,
  setModdersPrefix,
  setIsOnboardingToRun,
  setIsWH3Running,
  setLastModThatWasRead,
  setModData,
  setWorkshopUpdateCheckMessage,
  setMods,
  setOutdatedPackFiles,
  setOverwrittenDataPackedFiles,
  setPackCollisions,
  setPackCollisionsCheckProgress,
  setPackHeaderData,
  setModLoadOrderRules,
  setPackSearchResults,
  setPacksData,
  setPacksDataRead,
  setRecentPackPaths,
  setSaves,
  setSkillsData,
  setSkillsViewOptions,
  setViewerTableOptions,
  setStartArgs,
  setUnsavedPacksData,
  setWarhammer3Folder,
} from "./appSlice";
import { isWorkshopMod } from "./modSources";
import { PackedFile } from "./packFileTypes";
import { SupportedGames } from "./supportedGames";

configureFlowbite();
setupRendererLogging();

window.api?.subscribedToMods((event, ids: string[]) => {
  console.log("subbed to mods: ", ids);
});

window.api?.importSteamCollectionResponse((event, importSteamCollectionData: ImportSteamCollection) => {
  store.dispatch(importSteamCollection(importSteamCollectionData));
});

window.api?.setIsDev((event, isDev) => {
  store.dispatch(setIsDev(isDev));
});

window.api?.setIsAdmin((event, isAdmin) => {
  store.dispatch(setIsAdmin(isAdmin));
});

window.api?.setCanCreateSymbolicLinks((event, canCreate) => {
  store.dispatch(setCanCreateSymbolicLinks(canCreate));
});

window.api?.setIsWH3Running((event, isWH3Running) => {
  store.dispatch(setIsWH3Running(isWH3Running));
});

window.api?.setIsFeaturesForModdersEnabled((event, isFeaturesForModdersEnabled) => {
  store.dispatch(setIsFeaturesForModdersEnabled(isFeaturesForModdersEnabled));
});

window.api?.setModdersPrefix((event, moddersPrefix) => {
  store.dispatch(setModdersPrefix(moddersPrefix));
});

window.api?.addToast((event, toast) => {
  store.dispatch(addToast(toast));
});

window.api?.setStartArgs((event, startArgs) => {
  store.dispatch(setStartArgs(startArgs));
});

window.api?.setRecentPackPaths((event, packPaths) => {
  store.dispatch(setRecentPackPaths(packPaths));
});

window.api?.packsInSave((event, packNames: string[]) => {
  store.dispatch(enableModsByName(packNames));
});

window.api?.importModsFromUsedMods((event, packNames: string[]) => {
  store.dispatch(importModsFromUsedMods(packNames));
});

window.api?.setSkillsData((event, skillsData: SkillsData) => {
  if (store.getState().app.skillTreesDisplayMode !== "tab") {
    return;
  }
  store.dispatch(setSkillsData(skillsData));
});

const saveConfig = (appState: AppState) => {
  window.api?.saveConfig(selectConfigSavePayload(appState));
  const enabledMods = appState.currentPreset.mods.filter((mod) => mod.isEnabled);
  // don't do it if all are enabled, i.e. when user is resetting the enabled column
  const customizableModsHash = hash(appState.customizableMods);
  const readModsSignature = hash({
    currentGame: appState.currentGame,
    enabledModPaths: enabledMods.map((mod) => mod.path),
    customizableModsHash,
  });

  if (enabledMods.length != appState.currentPreset.mods.length && lastReadModsSignature !== readModsSignature) {
    lastReadModsSignature = readModsSignature;
    window.api?.readMods(enabledMods, true, true);
  }
};

const saveConfigDebounced = debounce((appState: AppState) => {
  saveConfig(appState);
}, 200);

window.addEventListener("beforeunload", () => {
  saveConfig(store.getState().app);
});

let lastReadModsSignature: string | undefined;

let lastSentTreeDisplayModes:
  | {
      skillTreesDisplayMode: TreeDisplayMode;
      technologyTreesDisplayMode: TreeDisplayMode;
    }
  | undefined;
let hasReceivedSkillsViewOptions = false;
let lastSentSkillsViewOptions: SkillsViewOptions | undefined;

const syncTreeDisplayModes = (appState: AppState) => {
  const nextTreeDisplayModes = {
    skillTreesDisplayMode: appState.skillTreesDisplayMode,
    technologyTreesDisplayMode: appState.technologyTreesDisplayMode,
  };

  if (
    lastSentTreeDisplayModes?.skillTreesDisplayMode === nextTreeDisplayModes.skillTreesDisplayMode &&
    lastSentTreeDisplayModes?.technologyTreesDisplayMode === nextTreeDisplayModes.technologyTreesDisplayMode
  ) {
    return;
  }

  lastSentTreeDisplayModes = nextTreeDisplayModes;
  window.api?.syncTreeDisplayModes(nextTreeDisplayModes);
};

const syncSkillsViewOptions = (appState: AppState) => {
  if (!hasReceivedSkillsViewOptions) return;

  const nextSkillsViewOptions: SkillsViewOptions = {
    isShowingSkillNodeSetNames: appState.isShowingSkillNodeSetNames,
    isShowingSkillsRankPanel: appState.isShowingSkillsRankPanel,
    isShowingSkillDbKeys: appState.isShowingSkillDbKeys,
    hideRepeatedKeyPrefixes: appState.hideRepeatedKeyPrefixes,
    isGroupingSkillSetsByCulture: appState.isGroupingSkillSetsByCulture,
    isShowingHiddenSkills: appState.isShowingHiddenSkills,
    isShowingHiddenModifiersInsideSkills: appState.isShowingHiddenModifiersInsideSkills,
    isCheckingSkillRequirements: appState.isCheckingSkillRequirements,
  };

  if (
    lastSentSkillsViewOptions?.isShowingSkillNodeSetNames === nextSkillsViewOptions.isShowingSkillNodeSetNames &&
    lastSentSkillsViewOptions?.isShowingSkillsRankPanel === nextSkillsViewOptions.isShowingSkillsRankPanel &&
    lastSentSkillsViewOptions?.isShowingSkillDbKeys === nextSkillsViewOptions.isShowingSkillDbKeys &&
    lastSentSkillsViewOptions?.hideRepeatedKeyPrefixes === nextSkillsViewOptions.hideRepeatedKeyPrefixes &&
    lastSentSkillsViewOptions?.isGroupingSkillSetsByCulture === nextSkillsViewOptions.isGroupingSkillSetsByCulture &&
    lastSentSkillsViewOptions?.isShowingHiddenSkills === nextSkillsViewOptions.isShowingHiddenSkills &&
    lastSentSkillsViewOptions?.isShowingHiddenModifiersInsideSkills ===
      nextSkillsViewOptions.isShowingHiddenModifiersInsideSkills &&
    lastSentSkillsViewOptions?.isCheckingSkillRequirements === nextSkillsViewOptions.isCheckingSkillRequirements
  ) {
    return;
  }

  lastSentSkillsViewOptions = nextSkillsViewOptions;
  window.api?.setSkillsViewOptions(nextSkillsViewOptions);
};

const viewerTableOptionsSync = createViewerTableOptionsSync((options) => window.api?.setViewerTableOptions(options));

let isSubscribedToStoreChanges = false;
const subscribeToStoreChanges = () => {
  if (isSubscribedToStoreChanges) return;
  isSubscribedToStoreChanges = true;
  store.subscribe(() => {
    const appState = store.getState().app;
    saveConfigDebounced(appState);
    syncTreeDisplayModes(appState);
    syncSkillsViewOptions(appState);
    viewerTableOptionsSync.sync(appState);
  });
};

window.api?.fromAppConfig((event, appState: ConfigForRenderer) => {
  store.dispatch(setFromConfig(appState));
  syncTreeDisplayModes(store.getState().app);
  subscribeToStoreChanges();
});

window.api?.setAppFolderPaths((event, appFolderPaths) => {
  store.dispatch(setAppFolderPaths(appFolderPaths));
});

window.api?.requestGameFolderPaths((event, request) => {
  store.dispatch(requestGameFolderPaths(request));
});

// A game shortcut opened while the app runs: the same request as the switcher, so unsaved edits are saved first.
window.api?.requestShortcutGame((_event, game) => {
  const appState = store.getState().app;
  if (game !== appState.currentGame) window.api?.requestGameChange(game, selectConfigSavePayload(appState));
});

window.api?.failedReadingConfig(() => {
  if (!isSubscribedToStoreChanges) {
    store.dispatch(setIsOnboardingToRun(true));
  }
  store.dispatch(setHasConfigBeenRead(true));
  syncTreeDisplayModes(store.getState().app);
  subscribeToStoreChanges();
});

window.api?.modsPopulated((event, mods: Mod[]) => {
  mods = mods.filter((mod) => mod !== undefined);
  store.dispatch(setMods(mods));
  window.api?.getAllModData(mods.filter(isWorkshopMod).map((mod) => mod.workshopId));
  registerAppControlHandler();
});

window.api?.setModThumbnails((event, thumbnails: ModThumbnail[]) => {
  store.dispatch(setModThumbnails(thumbnails));
});

window.api?.addMod((event, mod: Mod) => {
  store.dispatch(addMod(mod));
  if (isWorkshopMod(mod) && mod.workshopId && mod.workshopId !== "") {
    window.api?.getAllModData([mod.workshopId]);
  }
});

window.api?.removeMod((event, modPath: string) => {
  store.dispatch(removeMod(modPath));
});

window.api?.setContentFolder((event, path: string) => {
  store.dispatch(setContentFolder(path));
});

window.api?.setWarhammer3Folder((event, path: string) => {
  store.dispatch(setWarhammer3Folder(path));
});

window.api?.setOverwrittenDataPackedFiles((event, overwrittenDataPackedFiles) => {
  store.dispatch(setOverwrittenDataPackedFiles(overwrittenDataPackedFiles));
});

window.api?.setOutdatedPackFiles((event, outdatedPackFiles) => {
  store.dispatch(setOutdatedPackFiles(outdatedPackFiles));
});

window.api?.savesPopulated((event, saves: GameSave[]) => {
  store.dispatch(setSaves(saves));
});
window.api?.requestSaves();

window.api?.setModData((event, modDatas: ModData[]) => {
  store.dispatch(setModData(modDatas));
});

window.api?.workshopUpdateCheck((event, message) => {
  store.dispatch(setWorkshopUpdateCheckMessage(message));
});

window.api?.setPackHeaderData((event, packHeaderData: PackHeaderData[]) => {
  store.dispatch(setPackHeaderData(packHeaderData));
});

window.api?.setModLoadOrderRules((event, modLoadOrderRules: Record<string, LoadOrderRule[]>) => {
  store.dispatch(setModLoadOrderRules(modLoadOrderRules));
});

window.api?.setCustomizableMods((event, customizableMods: Record<string, string[]>) => {
  store.dispatch(setCustomizableMods(customizableMods));
});

window.api?.setPacksData((event, packsData: PackViewData[]) => {
  if (!packsData || packsData.length == 0) return;
  store.dispatch(setPacksData(packsData));
});

const stripUnsavedFileBuffers = (unsavedFileData: PackedFile[]): PackedFile[] =>
  unsavedFileData.map(({ buffer, ...unsavedFile }) => unsavedFile);

window.api?.applySavedPackData((event, payload: ApplySavedPackDataPayload) => {
  store.dispatch(
    applySavedPackData({
      ...payload,
      savedFileData: stripUnsavedFileBuffers(payload.savedFileData),
    }),
  );
});

window.api?.setUnsavedPacksData((event, packPath: string, unsavedFileData) => {
  store.dispatch(
    setUnsavedPacksData({
      packPath,
      unsavedFileData: stripUnsavedFileBuffers(unsavedFileData as PackedFile[]),
    } as SetUnsavedPacksDataPayload),
  );
});

window.api?.setDeletedPackFilePaths((event, packPath: string, deletedFilePaths: string[]) => {
  store.dispatch(
    setDeletedPackFilePaths({
      packPath,
      deletedFilePaths,
    }),
  );
});

window.api?.setPacksDataRead((event, packPaths: string[]) => {
  store.dispatch(setPacksDataRead(packPaths));

  const appState = store.getState().app;
  const presetMods = appState.currentPreset.mods;
  const enabledMods = getEnabledMods(presetMods, appState.alwaysEnabledModNames, appState.canDisableAlwaysEnabledMods);
  const customizableTables = [
    "units_to_groupings_military_permissions_tables",
    "building_culture_variants_tables",
    "faction_agent_permitted_subtypes_tables",
    "campaign_group_unique_agents_tables",
  ];
  window.api?.getCustomizableMods(
    enabledMods.map((mod) => mod.path),
    customizableTables,
  );
});

window.api?.setDataModLastChangedLocal((event, dataModLastChangedLocal: number) => {
  store.dispatch(setDataModLastChangedLocal(dataModLastChangedLocal));
});

window.api?.setCurrentLanguage((event, language: string) => {
  store.dispatch(setCurrentLanguage(language));
});

window.api?.onSkillsViewOptions((event, skillsViewOptions: SkillsViewOptions) => {
  hasReceivedSkillsViewOptions = true;
  lastSentSkillsViewOptions = skillsViewOptions;
  store.dispatch(setSkillsViewOptions(skillsViewOptions));
});

window.api?.onViewerTableOptions((event, viewerTableOptions: ViewerTableOptions) => {
  viewerTableOptionsSync.receive(viewerTableOptions);
  store.dispatch(setViewerTableOptions(viewerTableOptions));
});

window.api?.setCurrentGame((_event, payload) => {
  store.dispatch(setCurrentGame(payload));
});

window.api?.setCurrentlyReadingMod((event, modName: string) => {
  store.dispatch(setCurrentlyReadingMod(modName));
});

window.api?.setLastModThatWasRead((event, modName: string) => {
  store.dispatch(setLastModThatWasRead(modName));
});

window.api?.setPackCollisions((event, packCollisions) => {
  store.dispatch(setPackCollisions(packCollisions));
});

window.api?.setPackCollisionsCheckProgress((event, progressData) => {
  store.dispatch(setPackCollisionsCheckProgress(progressData));
});

window.api?.setPackSearchResults((event, packNames) => {
  store.dispatch(setPackSearchResults(packNames));
});

reportMainPageReady(store, () => window.api?.sendMainPageReady());
window.api?.sendApiExists();
window.api?.readAppConfig();

renderMainWindow();
