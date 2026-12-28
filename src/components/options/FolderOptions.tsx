import React, { memo, useCallback, useMemo } from "react";
import { useSelector } from "react-redux";
import {
  queueDataModsToEnableByName,
  toggleCleanUpWorkshopModStagingAfterGameExit,
  toggleCompressWorkshopModsOnStart,
  toggleOptimizeWorkshopModsOnStart,
} from "../../appSlice";
import { EPIC_MODS_SOURCE_ID, getEpicModsFolder, isEpicGame } from "../../gameFolderPaths";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { DATA_MOD_SOURCE_ID, isWorkshopMod, WORKSHOP_MOD_SOURCE_ID } from "../../modSources";
import OptimizeNowButton from "../OptimizeNowButton";
import OptimizerRunReportButton from "../OptimizerRunReportButton";
import WorkshopOptimizerOptions, { workshopOptimizerSearchTexts } from "../WorkshopOptimizerOptions";
import { formatWorkshopStagingBytes, formatWorkshopStagingFolderSize } from "./format";
import { useOptionsContext } from "./OptionsContext";
import { ModChoiceButtons, modChoiceTexts, OptionButton, OptionHeading, OptionRow } from "./OptionRow";
import { selectEnabledMods } from "./selectors";
import { useOptionText } from "./text";
import type { OptionDefinition, OptionSection } from "./types";

const cleanData = () => {
  window.api?.cleanData();
};

const cleanSymbolicLinksInData = () => {
  window.api?.cleanSymbolicLinksInData();
};

const useWorkshopMods = () => {
  const allMods = useAppSelector((state) => state.app.allMods);
  return useMemo(() => allMods.filter(isWorkshopMod), [allMods]);
};

const TEXT = {
  folderPaths: { key: "setFolderPaths" },
  folderPathsHelp: { key: "setFolderPathsMsg" },
  modFolders: { key: "modFolders", fallback: "Mod Folders" },
  modFoldersHelp: {
    key: "modFoldersHelp",
    fallback: "Add folders containing pack files and order them from highest to lowest priority.",
  },
  priorityHelp: {
    key: "modFolderPriorityHelp",
    fallback: "Priority: If a mod exists in multiple folders, the copy from the highest-priority folder is used.",
  },
  versionHelp: {
    key: "customModFoldersVersionHelp",
    fallback:
      "Tip: Copy enabled mods to a higher-priority custom folder to keep those exact versions. Workshop updates will not replace the active custom copies; use Update when you want to refresh them.",
  },
  addFolder: { key: "addModFolder", fallback: "Add Folder" },
  copyToFolder: { key: "copyModsToFolder", fallback: "Copy Mods to New Folder" },
  copyToFolderHelp: {
    key: "copyModsToFolderHelp",
    fallback: "Copies enabled mods, or all mods, to a folder you choose.",
  },
  update: { key: "update", fallback: "Update" },
  updating: { key: "updating", fallback: "Updating…" },
  updateHelp: {
    key: "updateCustomFolderFromWorkshopHelp",
    fallback: "Copies newer Workshop versions already in this folder and adds enabled Workshop mods.",
  },
  remove: { key: "remove", fallback: "Remove" },
  dataFolder: { key: "dataFolder", fallback: "Data" },
  workshop: { key: "workshop", fallback: "Workshop" },
  contentVsData: { key: "contentVsData" },
  contentVsDataHelp: { key: "contentVsDataMsg" },
  copyToData: { key: "copyToData" },
  copyToData1: { key: "copyToDataMsg1" },
  copyToData3: { key: "copyToDataMsg3" },
  copyToData4: { key: "copyToDataMsg4" },
  cleanData: { key: "cleanData" },
  cleanDataHelp: { key: "cleanDataMsg" },
  symLinks: { key: "createSymLinks" },
  symLinksIntro: { key: "symLink" },
  symLinks1: { key: "symLinkMsg1" },
  symLinks3: { key: "symLinkMsg3" },
  symLinks4: { key: "symLinkMsg4" },
  reqAdmin: { key: "reqAdmin" },
  cleanSymLinks: { key: "cleanSymLinks" },
  cleanSymLinksHelp: { key: "cleanSymLinksMsg" },
  staging: { key: "automaticWorkshopStagingTitle", fallback: "Automatic Workshop Mod Staging" },
  stagingHelp: {
    key: "automaticWorkshopStagingHelp",
    fallback:
      "This is the automatic launch-time alternative to the copy and symbolic-link tools above. It prepares enabled Workshop mods in game_folder/whmm_copied_mods.",
  },
  stagingMode: { key: "automaticWorkshopStagingMode", fallback: "On game start" },
  stagingOff: { key: "automaticWorkshopStagingDisabled", fallback: "Off" },
  stagingCopy: { key: "automaticallyCopyWorkshopModsOnStart", fallback: "Copy mod files" },
  stagingLink: { key: "automaticallyCopySymbolicLinksOnStart", fallback: "Create symbolic links" },
  clearCopied: { key: "automaticWorkshopStagingClearFolder", fallback: "Clear copied mods" },
  clearing: { key: "automaticWorkshopStagingClearing", fallback: "Clearing…" },
  clearHelp: {
    key: "automaticWorkshopStagingClearHelp",
    fallback:
      "Clearing these copied packs will fail while the game is running. Close the game before clearing this folder.",
  },
  symlinkUnavailable: {
    key: "automaticWorkshopSymlinkUnavailable",
    fallback: "Symbolic-link staging requires administrator access or Windows Developer Mode.",
  },
  compress: { key: "compressWorkshopModsOnStart", fallback: "Compress mods" },
  compressHelp: {
    key: "compressWorkshopModsHelp",
    fallback: "Copies the pack, then compresses eligible files in the staged copy.",
  },
  compressOptimizeHelp: {
    key: "compressWorkshopModsOptimizeHelp",
    fallback: "Compression is part of mod optimization and stays on while it is enabled.",
  },
  optimize: { key: "optimizeWorkshopModsOnStart", fallback: "Optimize mods (experimental)" },
  optimizeHelp: {
    key: "optimizeWorkshopModsHelp",
    fallback:
      "Merges and shrinks the unit models and textures of Workshop and custom-folder mods, never mods in the Data folder. Results are kept in whmm_optimized_mods and made in the background while you change the mod list.",
  },
  optimizeNow: { key: "optimizeNowButton", fallback: "Optimize now" },
  optimizerResults: { key: "optimizerReportButton", fallback: "Optimizer results" },
  clearCache: { key: "clearWorkshopOptimizerCache", fallback: "Clear optimized mods cache" },
  cleanUp: { key: "cleanUpWorkshopModsAfterGameExit", fallback: "Clean up after game exit" },
  cleanUpHelp: {
    key: "cleanUpWorkshopModsHelp",
    fallback: "Applies to both copy and symbolic-link modes and removes staged mods after the game closes.",
  },
  reDownload: { key: "forceReDownload" },
  reDownloadHelp: { key: "forceDownloadMsg" },
  resubscribe: { key: "forceResubscribe" },
  resubscribeHelp: { key: "forceResubscribeMsg" },
};

const FolderPathsOption = memo(() => {
  const text = useOptionText();
  const { openFolderPaths } = useOptionsContext();

  return (
    <OptionRow label={text(TEXT.folderPaths)} help={text(TEXT.folderPathsHelp)} helpId="option-folderPaths-help">
      <OptionButton aria-describedby="option-folderPaths-help" onClick={openFolderPaths}>
        {text(TEXT.folderPaths)}
      </OptionButton>
    </OptionRow>
  );
});

const ModFoldersOption = memo(() => {
  const localized = useLocalizations();
  const text = useOptionText();
  const appFolderPaths = useAppSelector((state) => state.app.appFolderPaths);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  // Epic has no Workshop: its Steam actions and the Workshop source are not offered.
  const isEpic = isEpicGame(appFolderPaths);
  const {
    folders: {
      customModFolders,
      listedSourceOrder,
      activeModCountBySourceId,
      customFolderStatuses,
      modFolderMessage,
      syncingCustomFolderId,
      addCustomModFolder,
      removeCustomModFolder,
      moveModSource,
      copyModsToNewCustomFolder,
      syncWorkshopModsToCustomFolder,
    },
  } = useOptionsContext();

  return (
    <div>
      <OptionHeading
        title={text(TEXT.modFolders)}
        help={
          <div className="mb-2 space-y-1">
            <p>{text(TEXT.modFoldersHelp)}</p>
            <p>{text(TEXT.priorityHelp)}</p>
            <p>{text(TEXT.versionHelp)}</p>
          </div>
        }
      />
      <div className="space-y-2">
        {listedSourceOrder.map((sourceId, index) => {
          const customFolder = customModFolders.find((folder) => folder.id === sourceId);
          const isBuiltIn = sourceId === DATA_MOD_SOURCE_ID || sourceId === WORKSHOP_MOD_SOURCE_ID;
          const canMoveSource = !isBuiltIn || isFeaturesForModdersEnabled;
          const label =
            sourceId === DATA_MOD_SOURCE_ID
              ? text(TEXT.dataFolder)
              : sourceId === WORKSHOP_MOD_SOURCE_ID
                ? text(TEXT.workshop)
                : sourceId === EPIC_MODS_SOURCE_ID
                  ? localized.gameModsFolder
                  : customFolder?.path.split(/[\\/]/).filter(Boolean).pop() || "Custom folder";
          const sourcePath =
            sourceId === DATA_MOD_SOURCE_ID
              ? appFolderPaths.dataFolder
              : sourceId === WORKSHOP_MOD_SOURCE_ID
                ? appFolderPaths.contentFolder
                : sourceId === EPIC_MODS_SOURCE_ID
                  ? getEpicModsFolder(appFolderPaths)
                  : customFolder?.path;
          const isMissing = customFolder ? customFolderStatuses[customFolder.path] === false : false;
          return (
            <div key={sourceId} className="rounded border border-gray-600 bg-gray-900/40 p-2">
              <div className="flex flex-wrap items-center gap-2">
                <span className="w-5 text-xs text-gray-400">{index + 1}</span>
                <div className="min-w-0 flex-1 basis-40">
                  <div className="truncate text-sm text-gray-200">
                    {label}
                    {isMissing && <span className="ml-2 text-xs text-red-400">{localized.missing || "Missing"}</span>}
                  </div>
                  {sourcePath && !isMissing ? (
                    <button
                      type="button"
                      className="block w-full truncate text-left text-xs text-gray-500 hover:text-gray-300 hover:underline focus:text-gray-300 focus:underline focus:outline-hidden"
                      title={sourcePath}
                      onClick={() => window.api?.openDirectoryInExplorer(sourcePath)}
                    >
                      {sourcePath}
                    </button>
                  ) : (
                    <div className="truncate text-xs text-gray-500" title={sourcePath || ""}>
                      {sourcePath || "—"}
                    </div>
                  )}
                  {customFolder && (
                    <div
                      className="mt-1 text-xs text-gray-400"
                      title="Mods currently selected from this folder by source priority."
                    >
                      {(localized.activeModsFromFolder || "Active mods: {{count}}").replace(
                        "{{count}}",
                        String(activeModCountBySourceId.get(sourceId) || 0),
                      )}
                    </div>
                  )}
                </div>
                {canMoveSource && (
                  <>
                    <button
                      type="button"
                      aria-label={`Move ${label} up`}
                      disabled={index === 0}
                      onClick={() => moveModSource(sourceId, -1)}
                      className="px-2 py-1 text-gray-300 disabled:opacity-30"
                    >
                      ↑
                    </button>
                    <button
                      type="button"
                      aria-label={`Move ${label} down`}
                      disabled={index === listedSourceOrder.length - 1}
                      onClick={() => moveModSource(sourceId, 1)}
                      className="px-2 py-1 text-gray-300 disabled:opacity-30"
                    >
                      ↓
                    </button>
                  </>
                )}
                {customFolder && (
                  <>
                    <OptionButton
                      hidden={isEpic}
                      disabled={isMissing || syncingCustomFolderId !== undefined}
                      title={text(TEXT.updateHelp)}
                      onClick={() => syncWorkshopModsToCustomFolder(sourceId)}
                      className="text-xs!"
                    >
                      {syncingCustomFolderId === sourceId ? text(TEXT.updating) : text(TEXT.update)}
                    </OptionButton>
                    <OptionButton color="red" onClick={() => removeCustomModFolder(sourceId)} className="text-xs!">
                      {text(TEXT.remove)}
                    </OptionButton>
                  </>
                )}
              </div>
            </div>
          );
        })}
      </div>
      {modFolderMessage && <p className="mt-2 text-sm text-gray-300">{modFolderMessage}</p>}
      <div className="mt-3">
        <OptionButton color="purple" onClick={addCustomModFolder}>
          {text(TEXT.addFolder)}
        </OptionButton>
      </div>
      <OptionRow
        label={text(TEXT.copyToFolder)}
        labelId="option-copyModsToFolder-label"
        help={text(TEXT.copyToFolderHelp)}
        helpId="option-copyModsToFolder-help"
      >
        <ModChoiceButtons
          labelId="option-copyModsToFolder-label"
          describedBy="option-copyModsToFolder-help"
          color="purple"
          onRun={copyModsToNewCustomFolder}
        />
      </OptionRow>
    </div>
  );
});

const CopyToDataOption = memo(() => {
  const text = useOptionText();
  const enabledMods = useSelector(selectEnabledMods);

  const copyToData = useCallback(
    (isAllMods: boolean) => {
      if (isAllMods) {
        window.api?.copyToData();
      } else {
        window.api?.copyToData(enabledMods.map((mod) => mod.path));
      }
    },
    [enabledMods],
  );

  return (
    <OptionRow
      label={text(TEXT.copyToData)}
      labelId="option-copyToData-label"
      help={`${text(TEXT.copyToData1)} ${text(TEXT.copyToData3)} ${text(TEXT.copyToData4)}`}
      helpId="option-copyToData-help"
    >
      <ModChoiceButtons labelId="option-copyToData-label" describedBy="option-copyToData-help" onRun={copyToData} />
    </OptionRow>
  );
});

const CleanDataOption = memo(() => {
  const text = useOptionText();

  return (
    <OptionRow label={text(TEXT.cleanData)} help={text(TEXT.cleanDataHelp)} helpId="option-cleanData-help">
      <OptionButton color="red" aria-describedby="option-cleanData-help" onClick={() => cleanData()}>
        {text(TEXT.cleanData)}
      </OptionButton>
    </OptionRow>
  );
});

const SymbolicLinksOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const enabledMods = useSelector(selectEnabledMods);
  const isDev = useAppSelector((state) => state.app.isDev);
  const isAdmin = useAppSelector((state) => state.app.isAdmin);

  const copyToDataAsSymbolicLink = useCallback(
    (isAllMods: boolean) => {
      if (isAllMods) {
        window.api?.copyToDataAsSymbolicLink();
      } else {
        const modsToCopy = enabledMods.filter((mod) => !mod.isInData);
        window.api?.copyToDataAsSymbolicLink(modsToCopy.map((mod) => mod.path));
        dispatch(queueDataModsToEnableByName(modsToCopy.map((mod) => mod.name)));
      }
    },
    [dispatch, enabledMods],
  );

  return (
    <OptionRow
      label={text(TEXT.symLinks)}
      labelId="option-symbolicLinks-label"
      help={
        <>
          {!isAdmin && <p className="font-bold text-red-400">{text(TEXT.reqAdmin)}</p>}
          <p>{text(TEXT.symLinksIntro)}</p>
          <p>{`${text(TEXT.symLinks1)} ${text(TEXT.symLinks3)} ${text(TEXT.symLinks4)}`}</p>
        </>
      }
      helpId="option-symbolicLinks-help"
    >
      <ModChoiceButtons
        labelId="option-symbolicLinks-label"
        describedBy="option-symbolicLinks-help"
        disabled={!isAdmin && !isDev}
        onRun={copyToDataAsSymbolicLink}
      />
    </OptionRow>
  );
});

const CleanSymbolicLinksOption = memo(() => {
  const text = useOptionText();

  return (
    <OptionRow
      label={text(TEXT.cleanSymLinks)}
      help={text(TEXT.cleanSymLinksHelp)}
      helpId="option-cleanSymbolicLinks-help"
    >
      <OptionButton
        color="red"
        aria-describedby="option-cleanSymbolicLinks-help"
        onClick={() => cleanSymbolicLinksInData()}
      >
        {text(TEXT.cleanSymLinks)}
      </OptionButton>
    </OptionRow>
  );
});

const StagingOption = memo(() => {
  const localized = useLocalizations();
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const isWH3Running = useAppSelector((state) => state.app.isWH3Running);
  const workshopModStagingMode = useAppSelector((state) => state.app.workshopModStagingMode);
  const compressWorkshopModsOnStart = useAppSelector((state) => state.app.compressWorkshopModsOnStart);
  const optimizeWorkshopModsOnStart = useAppSelector((state) => state.app.optimizeWorkshopModsOnStart);
  const cleanUpWorkshopModStagingAfterGameExit = useAppSelector(
    (state) => state.app.cleanUpWorkshopModStagingAfterGameExit,
  );
  const canCreateSymbolicLinks = useAppSelector((state) => state.app.canCreateSymbolicLinks);
  const {
    staging: {
      workshopStagingFolderInfo,
      isLoadingWorkshopStagingFolderInfo,
      isClearingWorkshopStaging,
      workshopOptimizerCacheInfo,
      isClearingWorkshopOptimizerCache,
      lastOptimizerRun,
      workshopStagingFolderMessage,
      changeWorkshopModStagingMode,
      clearWorkshopOptimizerCache,
      clearWorkshopStagingFolder,
    },
  } = useOptionsContext();

  return (
    <div>
      <OptionHeading title={text(TEXT.staging)} help={text(TEXT.stagingHelp)} helpId="option-workshopStaging-help" />
      <fieldset
        aria-describedby="option-workshopStaging-help"
        className="mt-2 rounded border border-gray-600 p-3 text-sm"
      >
        <legend className="px-1 font-medium text-gray-200">{text(TEXT.stagingMode)}</legend>
        <div className="space-y-2">
          <label className="flex cursor-pointer items-center rounded px-2 py-2 hover:bg-gray-700/50">
            <input
              type="radio"
              name="automatic-workshop-staging-mode"
              id="disable-automatic-workshop-staging"
              checked={workshopModStagingMode === "disabled"}
              onChange={() => changeWorkshopModStagingMode("disabled")}
            />
            <span className="ml-3">{text(TEXT.stagingOff)}</span>
          </label>
          <label className="flex cursor-pointer items-center rounded px-2 py-2 hover:bg-gray-700/50">
            <input
              type="radio"
              name="automatic-workshop-staging-mode"
              id="automatically-copy-workshop-mods-on-start"
              aria-label={text(TEXT.stagingCopy)}
              checked={workshopModStagingMode === "copy"}
              onChange={() => changeWorkshopModStagingMode("copy")}
            />
            <span className="ml-3 flex min-w-0 flex-1 items-center justify-between gap-2">
              <span>{text(TEXT.stagingCopy)}</span>
              {(isLoadingWorkshopStagingFolderInfo || workshopStagingFolderInfo.size > 0) && (
                <span className="shrink-0 text-xs text-gray-400">
                  {isLoadingWorkshopStagingFolderInfo
                    ? "…"
                    : formatWorkshopStagingFolderSize(
                        localized.automaticWorkshopStagingFolderSize,
                        workshopStagingFolderInfo.size,
                      )}
                </span>
              )}
            </span>
          </label>
          <label
            className={
              "flex items-center rounded px-2 py-2 " +
              (canCreateSymbolicLinks ? "cursor-pointer hover:bg-gray-700/50" : "cursor-not-allowed opacity-50")
            }
          >
            <input
              type="radio"
              name="automatic-workshop-staging-mode"
              id="automatically-link-workshop-mods-on-start"
              checked={workshopModStagingMode === "symlink"}
              disabled={!canCreateSymbolicLinks}
              onChange={() => changeWorkshopModStagingMode("symlink")}
            />
            <span className="ml-3">{text(TEXT.stagingLink)}</span>
          </label>
        </div>
        {workshopStagingFolderInfo.hasContents && (
          <div className="mt-2 border-t border-gray-600 px-2 pt-2">
            <OptionButton disabled={isClearingWorkshopStaging} onClick={clearWorkshopStagingFolder}>
              {isClearingWorkshopStaging ? text(TEXT.clearing) : text(TEXT.clearCopied)}
            </OptionButton>
            {isWH3Running && <p className="mt-2 text-xs text-amber-300">{text(TEXT.clearHelp)}</p>}
          </div>
        )}
        {workshopStagingFolderMessage && (
          <p
            className={`mt-2 px-2 text-xs ${workshopStagingFolderMessage.isError ? "text-red-400" : "text-green-400"}`}
            role={workshopStagingFolderMessage.isError ? "alert" : "status"}
          >
            {workshopStagingFolderMessage.message}
          </p>
        )}
        {!canCreateSymbolicLinks && <p className="mt-2 px-2 text-xs text-red-400">{text(TEXT.symlinkUnavailable)}</p>}

        {currentGame === "wh3" && workshopModStagingMode === "copy" && (
          <div className="mt-3 border-t border-gray-600 pt-3">
            <label className="flex cursor-pointer items-start px-2">
              <input
                className="mt-1"
                type="checkbox"
                id="compress-workshop-mods-on-start"
                checked={!!compressWorkshopModsOnStart || !!optimizeWorkshopModsOnStart}
                disabled={!!optimizeWorkshopModsOnStart}
                onChange={() => dispatch(toggleCompressWorkshopModsOnStart())}
              />
              <span className={`ml-3 ${optimizeWorkshopModsOnStart ? "opacity-60" : ""}`}>
                <span className="block">{text(TEXT.compress)}</span>
                <span className="mt-1 block text-xs text-gray-400">
                  {optimizeWorkshopModsOnStart ? text(TEXT.compressOptimizeHelp) : text(TEXT.compressHelp)}
                </span>
              </span>
            </label>
            <label className="mt-3 flex cursor-pointer items-start px-2">
              <input
                className="mt-1"
                type="checkbox"
                id="optimize-workshop-mods-on-start"
                checked={!!optimizeWorkshopModsOnStart}
                onChange={() => dispatch(toggleOptimizeWorkshopModsOnStart())}
              />
              <span className="ml-3">
                <span className="block">{text(TEXT.optimize)}</span>
                <span className="mt-1 block text-xs text-gray-400">{text(TEXT.optimizeHelp)}</span>
              </span>
            </label>
            {optimizeWorkshopModsOnStart && <WorkshopOptimizerOptions />}
            {optimizeWorkshopModsOnStart && lastOptimizerRun && (
              <p className="mt-2 px-2 text-xs text-gray-400">
                {(localized.optimizerLastRun || "Last run: {{summary}}").replace("{{summary}}", lastOptimizerRun)}
              </p>
            )}
            <div className="mt-2 flex flex-wrap items-center gap-2 px-2">
              {optimizeWorkshopModsOnStart && <OptimizeNowButton />}
              <OptimizerRunReportButton />
            </div>
            {(workshopOptimizerCacheInfo.hasContents || isClearingWorkshopOptimizerCache) && (
              <div className="mt-2 flex flex-wrap items-center gap-3 px-2">
                <OptionButton
                  disabled={isClearingWorkshopOptimizerCache}
                  onClick={() => void clearWorkshopOptimizerCache()}
                >
                  {isClearingWorkshopOptimizerCache ? text(TEXT.clearing) : text(TEXT.clearCache)}
                </OptionButton>
                <span className="text-xs text-gray-400">
                  {(localized.workshopOptimizerCacheSize || "Cache size: {{size}}").replace(
                    "{{size}}",
                    formatWorkshopStagingBytes(workshopOptimizerCacheInfo.size),
                  )}
                </span>
              </div>
            )}
            {(compressWorkshopModsOnStart || optimizeWorkshopModsOnStart) && (
              <p className="mt-2 px-2 text-xs text-amber-300">
                {localized.workshopMultiplayerWarning ||
                  "Multiplayer needs identical packs for every player: turn off Compress and Optimize mods for multiplayer sessions."}
              </p>
            )}
          </div>
        )}

        {workshopModStagingMode !== "disabled" && (
          <div className="mt-3 border-t border-gray-600 pt-3">
            <label className="flex cursor-pointer items-start px-2">
              <input
                className="mt-1"
                type="checkbox"
                id="clean-up-workshop-mods-after-game-exit"
                checked={!!cleanUpWorkshopModStagingAfterGameExit}
                onChange={() => dispatch(toggleCleanUpWorkshopModStagingAfterGameExit())}
              />
              <span className="ml-3">
                <span className="block">{text(TEXT.cleanUp)}</span>
                <span className="mt-1 block text-xs text-gray-400">{text(TEXT.cleanUpHelp)}</span>
              </span>
            </label>
          </div>
        )}
      </fieldset>
    </div>
  );
});

const ForceReDownloadOption = memo(() => {
  const text = useOptionText();
  const enabledMods = useSelector(selectEnabledMods);
  const workshopMods = useWorkshopMods();

  const forceDownload = useCallback(
    (isAllMods: boolean) => {
      const modIds = (
        isAllMods
          ? workshopMods
          : workshopMods.filter((mod) => enabledMods.some((enabledMod) => enabledMod.name === mod.name))
      ).map((mod) => mod.workshopId);
      window.api?.forceDownloadMods(modIds);
    },
    [enabledMods, workshopMods],
  );

  return (
    <OptionRow
      label={text(TEXT.reDownload)}
      labelId="option-forceReDownload-label"
      help={text(TEXT.reDownloadHelp)}
      helpId="option-forceReDownload-help"
    >
      <ModChoiceButtons
        labelId="option-forceReDownload-label"
        describedBy="option-forceReDownload-help"
        onRun={forceDownload}
      />
    </OptionRow>
  );
});

const ForceResubscribeOption = memo(() => {
  const text = useOptionText();
  const enabledMods = useSelector(selectEnabledMods);
  const workshopMods = useWorkshopMods();
  const { openForceResubscribeConfirm } = useOptionsContext();

  const resubscribe = useCallback(
    (isAllMods: boolean) => {
      const mods = isAllMods
        ? workshopMods
        : workshopMods.filter((mod) => enabledMods.some((enabledMod) => enabledMod.name === mod.name));
      openForceResubscribeConfirm(mods);
    },
    [enabledMods, openForceResubscribeConfirm, workshopMods],
  );

  return (
    <OptionRow
      label={text(TEXT.resubscribe)}
      labelId="option-forceResubscribe-label"
      help={text(TEXT.resubscribeHelp)}
      helpId="option-forceResubscribe-help"
    >
      <ModChoiceButtons
        labelId="option-forceResubscribe-label"
        describedBy="option-forceResubscribe-help"
        onRun={resubscribe}
      />
    </OptionRow>
  );
});

const contentVsData: OptionSection = {
  id: "contentVsData",
  title: TEXT.contentVsData,
  help: TEXT.contentVsDataHelp,
};

export const folderOptions: OptionDefinition[] = [
  {
    id: "folderPaths",
    category: "folders",
    label: TEXT.folderPaths,
    help: [TEXT.folderPathsHelp],
    Component: FolderPathsOption,
  },
  {
    id: "modFolders",
    category: "folders",
    label: TEXT.modFolders,
    help: [
      TEXT.modFoldersHelp,
      TEXT.priorityHelp,
      TEXT.versionHelp,
      TEXT.addFolder,
      TEXT.copyToFolder,
      TEXT.copyToFolderHelp,
      TEXT.update,
      TEXT.updateHelp,
      TEXT.remove,
      TEXT.dataFolder,
      TEXT.workshop,
      modChoiceTexts.enabled,
      modChoiceTexts.all,
    ],
    Component: ModFoldersOption,
  },
  {
    id: "copyToData",
    category: "folders",
    section: contentVsData,
    label: TEXT.copyToData,
    help: [TEXT.copyToData1, TEXT.copyToData3, TEXT.copyToData4, modChoiceTexts.enabled, modChoiceTexts.all],
    Component: CopyToDataOption,
  },
  {
    id: "cleanData",
    category: "folders",
    section: contentVsData,
    label: TEXT.cleanData,
    help: [TEXT.cleanDataHelp],
    Component: CleanDataOption,
  },
  {
    id: "symbolicLinks",
    category: "folders",
    section: contentVsData,
    label: TEXT.symLinks,
    help: [
      TEXT.symLinksIntro,
      TEXT.symLinks1,
      TEXT.symLinks3,
      TEXT.symLinks4,
      TEXT.reqAdmin,
      modChoiceTexts.enabled,
      modChoiceTexts.all,
    ],
    Component: SymbolicLinksOption,
  },
  {
    id: "cleanSymbolicLinks",
    category: "folders",
    section: contentVsData,
    label: TEXT.cleanSymLinks,
    help: [TEXT.cleanSymLinksHelp],
    Component: CleanSymbolicLinksOption,
  },
  {
    id: "workshopStaging",
    category: "folders",
    label: TEXT.staging,
    help: [
      TEXT.stagingHelp,
      TEXT.stagingMode,
      TEXT.stagingOff,
      TEXT.stagingCopy,
      TEXT.stagingLink,
      TEXT.clearCopied,
      TEXT.compress,
      TEXT.compressHelp,
      TEXT.optimize,
      TEXT.optimizeHelp,
      TEXT.optimizeNow,
      TEXT.optimizerResults,
      TEXT.clearCache,
      TEXT.cleanUp,
      TEXT.cleanUpHelp,
      ...workshopOptimizerSearchTexts.map((fallback) => ({ key: "", fallback })),
    ],
    Component: StagingOption,
  },
  {
    id: "forceReDownload",
    category: "folders",
    label: TEXT.reDownload,
    help: [TEXT.reDownloadHelp, modChoiceTexts.enabled, modChoiceTexts.all],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ForceReDownloadOption,
  },
  {
    id: "forceResubscribe",
    category: "folders",
    label: TEXT.resubscribe,
    help: [TEXT.resubscribeHelp, modChoiceTexts.enabled, modChoiceTexts.all],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ForceResubscribeOption,
  },
];
