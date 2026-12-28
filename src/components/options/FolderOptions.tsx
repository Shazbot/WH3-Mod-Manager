import { Tooltip } from "flowbite-react";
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
import WorkshopOptimizerOptions from "../WorkshopOptimizerOptions";
import { formatWorkshopStagingBytes, formatWorkshopStagingFolderSize } from "./format";
import { useOptionsContext } from "./OptionsContext";
import { selectEnabledMods } from "./selectors";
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

const FolderPathsOption = memo(() => {
  const localized = useLocalizations();
  const { openFolderPaths } = useOptionsContext();

  return (
    <div>
      <h6>{localized.setFolderPaths}</h6>
      <p className="mb-4 text-sm text-gray-500 dark:text-gray-400">{localized.setFolderPathsMsg}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={openFolderPaths}
        >
          <span className="uppercase">{localized.setFolderPaths}</span>
        </button>
      </div>
    </div>
  );
});

const ModFoldersOption = memo(() => {
  const localized = useLocalizations();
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
      <h6>{localized.modFolders || "Mod Folders"}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
        {localized.modFoldersHelp ||
          "Add folders containing pack files and order them from highest to lowest priority."}
      </p>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
        {localized.modFolderPriorityHelp ||
          "Priority: If a mod exists in multiple folders, the copy from the highest-priority folder is used."}
      </p>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
        {localized.customModFoldersVersionHelp ||
          "Tip: Copy enabled mods to a higher-priority custom folder to keep those exact versions. Workshop updates will not replace the active custom copies; use Update when you want to refresh them."}
      </p>
      <div className="space-y-2">
        {listedSourceOrder.map((sourceId, index) => {
          const customFolder = customModFolders.find((folder) => folder.id === sourceId);
          const isBuiltIn = sourceId === DATA_MOD_SOURCE_ID || sourceId === WORKSHOP_MOD_SOURCE_ID;
          const canMoveSource = !isBuiltIn || isFeaturesForModdersEnabled;
          const label =
            sourceId === DATA_MOD_SOURCE_ID
              ? localized.dataFolder || "Data"
              : sourceId === WORKSHOP_MOD_SOURCE_ID
                ? localized.workshop || "Workshop"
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
              <div className="flex items-center gap-2">
                <span className="w-5 text-xs text-gray-400">{index + 1}</span>
                <div className="min-w-0 flex-1">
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
                    <button
                      type="button"
                      hidden={isEpic}
                      disabled={isMissing || syncingCustomFolderId !== undefined}
                      title={
                        localized.updateCustomFolderFromWorkshopHelp ||
                        "Copies newer Workshop versions already in this folder and adds enabled Workshop mods."
                      }
                      onClick={() => syncWorkshopModsToCustomFolder(sourceId)}
                      className="px-2 py-1 text-xs text-purple-300 hover:text-purple-200 disabled:cursor-not-allowed disabled:opacity-40"
                    >
                      {syncingCustomFolderId === sourceId
                        ? localized.updating || "Updating…"
                        : localized.update || "Update"}
                    </button>
                    <button
                      type="button"
                      onClick={() => removeCustomModFolder(sourceId)}
                      className="px-2 py-1 text-xs text-red-400 hover:text-red-300"
                    >
                      {localized.remove || "Remove"}
                    </button>
                  </>
                )}
              </div>
            </div>
          );
        })}
      </div>
      {modFolderMessage && <p className="mt-2 text-sm text-gray-300">{modFolderMessage}</p>}
      <div className="mt-3 flex gap-2">
        <button
          type="button"
          onClick={addCustomModFolder}
          className="flex-1 rounded bg-purple-600 px-3 py-2 text-xs font-medium uppercase text-white hover:bg-purple-700"
        >
          {localized.addModFolder || "Add Folder"}
        </button>
        <button
          type="button"
          onClick={copyModsToNewCustomFolder}
          title={localized.copyModsToFolderHelp || "Copies enabled mods; hold Shift to copy all mods."}
          className="flex-1 rounded bg-purple-600 px-3 py-2 text-xs font-medium uppercase text-white hover:bg-purple-700"
        >
          {localized.copyModsToFolder || "Copy Mods to New Folder"}
        </button>
      </div>
    </div>
  );
});

const CopyToDataOption = memo(() => {
  const localized = useLocalizations();
  const enabledMods = useSelector(selectEnabledMods);

  const copyToData = useCallback(
    (e: React.MouseEvent<HTMLButtonElement, MouseEvent>) => {
      if (e.shiftKey) {
        window.api?.copyToData();
      } else {
        window.api?.copyToData(enabledMods.map((mod) => mod.path));
      }
    },
    [enabledMods],
  );

  return (
    <div>
      <div className="flex mt-2">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={(e) => copyToData(e)}
        >
          <Tooltip
            placement="top"
            style="light"
            content={
              <>
                <div>{localized.copyToDataMsg1}</div>
                <div>{localized.copyToDataMsg2}</div>
                <div>{localized.copyToDataMsg3}</div>
                <div>{localized.copyToDataMsg4}</div>
              </>
            }
          >
            <span className="uppercase">{localized.copyToData}</span>
          </Tooltip>
        </button>
      </div>

      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => cleanData()}
        >
          <Tooltip placement="bottom" style="light" content={localized.cleanDataMsg}>
            <span className="uppercase">{localized.cleanData}</span>
          </Tooltip>
        </button>
      </div>
    </div>
  );
});

const SymbolicLinksOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const enabledMods = useSelector(selectEnabledMods);
  const isDev = useAppSelector((state) => state.app.isDev);
  const isAdmin = useAppSelector((state) => state.app.isAdmin);

  const copyToDataAsSymbolicLink = useCallback(
    (e: React.MouseEvent<HTMLButtonElement, MouseEvent>) => {
      if (e.shiftKey) {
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
    <div>
      <p className="mt-6 mb-4 text-sm text-gray-500 dark:text-gray-400">{localized.symLink}</p>

      <div className="flex mt-2">
        <button
          className={
            "make-tooltip-w-full inline-block px-6 py-2.5 font-medium text-xs leading-tight rounded shadow-md hover:shadow-lg focus:shadow-lg focus:outline-hidden focus:ring-0 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%] " +
            ((!isAdmin &&
              "bg-purple-600/50 hover:bg-purple-700/50 text-white/50 cursor-not-allowed focus:bg-purple-700/50 active:bg-purple-800/50") ||
              "bg-purple-600 hover:bg-purple-700 text-white focus:bg-purple-700 active:bg-purple-800")
          }
          onClick={(e) => copyToDataAsSymbolicLink(e)}
          disabled={!isAdmin && !isDev}
        >
          <Tooltip
            placement="top"
            style="light"
            content={
              <>
                {!isAdmin && <div className="text-red-700 font-bold">{localized.reqAdmin}</div>}
                <div>{localized.symLinkMsg1}</div>
                <div>{localized.symLinkMsg2}</div>
                <div>{localized.symLinkMsg3}</div>
                <div>{localized.symLinkMsg4}</div>
              </>
            }
          >
            <span className="uppercase">{localized.createSymLinks}</span>
          </Tooltip>
        </button>
      </div>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => cleanSymbolicLinksInData()}
        >
          <Tooltip placement="bottom" style="light" content={localized.cleanSymLinksMsg}>
            <span className="uppercase">{localized.cleanSymLinks}</span>
          </Tooltip>
        </button>
      </div>
    </div>
  );
});

const StagingOption = memo(() => {
  const localized = useLocalizations();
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
      <h6>{localized.automaticWorkshopStagingTitle || "Automatic Workshop Mod Staging"}</h6>
      <p className="mb-4 text-sm text-gray-500 dark:text-gray-400">
        {localized.automaticWorkshopStagingHelp ||
          "This is the automatic launch-time alternative to the copy and symbolic-link tools above. It prepares enabled Workshop mods in game_folder/whmm_copied_mods."}
      </p>

      <fieldset className="mb-3 rounded border border-gray-600 p-3 text-sm">
        <legend className="px-1 font-medium text-gray-200">
          {localized.automaticWorkshopStagingMode || "On game start"}
        </legend>
        <div className="space-y-2">
          <label className="flex cursor-pointer items-center rounded px-2 py-2 hover:bg-gray-700/50">
            <input
              type="radio"
              name="automatic-workshop-staging-mode"
              id="disable-automatic-workshop-staging"
              checked={workshopModStagingMode === "disabled"}
              onChange={() => changeWorkshopModStagingMode("disabled")}
            />
            <span className="ml-3">{localized.automaticWorkshopStagingDisabled || "Off"}</span>
          </label>
          <label className="flex cursor-pointer items-center rounded px-2 py-2 hover:bg-gray-700/50">
            <input
              type="radio"
              name="automatic-workshop-staging-mode"
              id="automatically-copy-workshop-mods-on-start"
              aria-label={localized.automaticallyCopyWorkshopModsOnStart || "Copy mod files"}
              checked={workshopModStagingMode === "copy"}
              onChange={() => changeWorkshopModStagingMode("copy")}
            />
            <span className="ml-3 flex min-w-0 flex-1 items-center justify-between gap-2">
              <span>{localized.automaticallyCopyWorkshopModsOnStart || "Copy mod files"}</span>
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
            <span className="ml-3">{localized.automaticallyCopySymbolicLinksOnStart || "Create symbolic links"}</span>
          </label>
        </div>
        {workshopStagingFolderInfo.hasContents && (
          <div className="mt-2 border-t border-gray-600 px-2 pt-2">
            <button
              type="button"
              className="rounded border border-gray-600 bg-gray-800 px-3 py-1.5 text-xs font-medium uppercase text-gray-200 hover:bg-gray-700 focus:outline-hidden focus:ring-1 focus:ring-gray-500 disabled:cursor-not-allowed disabled:opacity-50"
              disabled={isClearingWorkshopStaging}
              onClick={clearWorkshopStagingFolder}
            >
              {isClearingWorkshopStaging
                ? localized.automaticWorkshopStagingClearing || "Clearing…"
                : localized.automaticWorkshopStagingClearFolder || "Clear copied mods"}
            </button>
            {isWH3Running && (
              <p className="mt-2 text-xs text-amber-300">
                {localized.automaticWorkshopStagingClearHelp ||
                  "Clearing these copied packs will fail while the game is running. Close the game before clearing this folder."}
              </p>
            )}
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
        {!canCreateSymbolicLinks && (
          <p className="mt-2 px-2 text-xs text-red-400">
            {localized.automaticWorkshopSymlinkUnavailable ||
              "Symbolic-link staging requires administrator access or Windows Developer Mode."}
          </p>
        )}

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
                <span className="block">{localized.compressWorkshopModsOnStart || "Compress mods"}</span>
                <span className="mt-1 block text-xs text-gray-400">
                  {optimizeWorkshopModsOnStart
                    ? localized.compressWorkshopModsOptimizeHelp ||
                      "Compression is part of mod optimization and stays on while it is enabled."
                    : localized.compressWorkshopModsHelp ||
                      "Copies the pack, then compresses eligible files in the staged copy."}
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
                <span className="block">{localized.optimizeWorkshopModsOnStart || "Optimize mods (experimental)"}</span>
                <span className="mt-1 block text-xs text-gray-400">
                  {localized.optimizeWorkshopModsHelp ||
                    "Merges and shrinks the unit models and textures of Workshop and custom-folder mods, never mods in the Data folder. Results are kept in whmm_optimized_mods and made in the background while you change the mod list."}
                </span>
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
                <button
                  type="button"
                  className="rounded border border-gray-600 bg-gray-800 px-3 py-1.5 text-xs font-medium uppercase text-gray-200 hover:bg-gray-700 focus:outline-hidden focus:ring-1 focus:ring-gray-500 disabled:cursor-not-allowed disabled:opacity-50"
                  disabled={isClearingWorkshopOptimizerCache}
                  onClick={() => void clearWorkshopOptimizerCache()}
                >
                  {isClearingWorkshopOptimizerCache
                    ? localized.automaticWorkshopStagingClearing || "Clearing…"
                    : localized.clearWorkshopOptimizerCache || "Clear optimized mods cache"}
                </button>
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
                <span className="block">
                  {localized.cleanUpWorkshopModsAfterGameExit || "Clean up after game exit"}
                </span>
                <span className="mt-1 block text-xs text-gray-400">
                  {localized.cleanUpWorkshopModsHelp ||
                    "Applies to both copy and symbolic-link modes and removes staged mods after the game closes."}
                </span>
              </span>
            </label>
          </div>
        )}
      </fieldset>
    </div>
  );
});

const ForceReDownloadOption = memo(() => {
  const localized = useLocalizations();
  const enabledMods = useSelector(selectEnabledMods);
  const workshopMods = useWorkshopMods();
  const forceDownloadMods = useCallback((contentModsWorshopIds: string[]) => {
    window.api?.forceDownloadMods(contentModsWorshopIds);
  }, []);

  return (
    <div>
      <h6>{localized.forceReDownload}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">{localized.forceDownloadMsg}</p>

      <div className="flex mt-2">
        <button
          className="inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={(e) => {
            const modIds = (
              e.shiftKey
                ? workshopMods
                : workshopMods.filter((mod) => enabledMods.some((enabledMod) => enabledMod.name === mod.name))
            ).map((mod) => mod.workshopId);
            forceDownloadMods(modIds);
          }}
        >
          <span className="uppercase">{localized.forceReDownload}</span>
        </button>
      </div>
    </div>
  );
});

const ForceResubscribeOption = memo(() => {
  const localized = useLocalizations();
  const enabledMods = useSelector(selectEnabledMods);
  const workshopMods = useWorkshopMods();
  const { openForceResubscribeConfirm } = useOptionsContext();

  return (
    <div>
      <h6>{localized.forceResubscribe}</h6>
      <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">{localized.forceResubscribeMsg}</p>

      <div className="flex mt-2">
        <button
          className="inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={(e) => {
            const mods = e.shiftKey
              ? workshopMods
              : workshopMods.filter((mod) => enabledMods.some((enabledMod) => enabledMod.name === mod.name));
            openForceResubscribeConfirm(mods);
          }}
        >
          <span className="uppercase">{localized.forceResubscribe}</span>
        </button>
      </div>
    </div>
  );
});

const contentVsData: OptionSection = {
  id: "contentVsData",
  title: { key: "contentVsData" },
  help: { key: "contentVsDataMsg" },
};

export const folderOptions: OptionDefinition[] = [
  {
    id: "folderPaths",
    category: "folders",
    label: { key: "setFolderPaths" },
    help: [{ key: "setFolderPathsMsg" }],
    Component: FolderPathsOption,
  },
  {
    id: "modFolders",
    category: "folders",
    label: { key: "modFolders", fallback: "Mod Folders" },
    help: [
      {
        key: "modFoldersHelp",
        fallback: "Add folders containing pack files and order them from highest to lowest priority.",
      },
      {
        key: "modFolderPriorityHelp",
        fallback: "Priority: If a mod exists in multiple folders, the copy from the highest-priority folder is used.",
      },
      {
        key: "customModFoldersVersionHelp",
        fallback:
          "Tip: Copy enabled mods to a higher-priority custom folder to keep those exact versions. Workshop updates will not replace the active custom copies; use Update when you want to refresh them.",
      },
      { key: "addModFolder", fallback: "Add Folder" },
      { key: "copyModsToFolder", fallback: "Copy Mods to New Folder" },
      { key: "copyModsToFolderHelp", fallback: "Copies enabled mods; hold Shift to copy all mods." },
    ],
    Component: ModFoldersOption,
  },
  {
    id: "copyToData",
    category: "folders",
    section: contentVsData,
    label: { key: "copyToData" },
    help: [
      { key: "copyToDataMsg1" },
      { key: "copyToDataMsg2" },
      { key: "copyToDataMsg3" },
      { key: "copyToDataMsg4" },
      { key: "cleanData" },
      { key: "cleanDataMsg" },
    ],
    Component: CopyToDataOption,
  },
  {
    id: "symbolicLinks",
    category: "folders",
    section: contentVsData,
    label: { key: "createSymLinks" },
    help: [
      { key: "symLink" },
      { key: "symLinkMsg1" },
      { key: "symLinkMsg2" },
      { key: "symLinkMsg3" },
      { key: "symLinkMsg4" },
      { key: "cleanSymLinks" },
      { key: "cleanSymLinksMsg" },
    ],
    Component: SymbolicLinksOption,
  },
  {
    id: "workshopStaging",
    category: "folders",
    label: { key: "automaticWorkshopStagingTitle", fallback: "Automatic Workshop Mod Staging" },
    help: [
      {
        key: "automaticWorkshopStagingHelp",
        fallback:
          "This is the automatic launch-time alternative to the copy and symbolic-link tools above. It prepares enabled Workshop mods in game_folder/whmm_copied_mods.",
      },
      { key: "automaticWorkshopStagingMode", fallback: "On game start" },
      { key: "automaticallyCopyWorkshopModsOnStart", fallback: "Copy mod files" },
      { key: "automaticallyCopySymbolicLinksOnStart", fallback: "Create symbolic links" },
      { key: "compressWorkshopModsOnStart", fallback: "Compress mods" },
      {
        key: "compressWorkshopModsHelp",
        fallback: "Copies the pack, then compresses eligible files in the staged copy.",
      },
      { key: "optimizeWorkshopModsOnStart", fallback: "Optimize mods (experimental)" },
      {
        key: "optimizeWorkshopModsHelp",
        fallback:
          "Merges and shrinks the unit models and textures of Workshop and custom-folder mods, never mods in the Data folder. Results are kept in whmm_optimized_mods and made in the background while you change the mod list.",
      },
      { key: "cleanUpWorkshopModsAfterGameExit", fallback: "Clean up after game exit" },
      {
        key: "cleanUpWorkshopModsHelp",
        fallback: "Applies to both copy and symbolic-link modes and removes staged mods after the game closes.",
      },
    ],
    Component: StagingOption,
  },
  {
    id: "forceReDownload",
    category: "folders",
    label: { key: "forceReDownload" },
    help: [{ key: "forceDownloadMsg" }],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ForceReDownloadOption,
  },
  {
    id: "forceResubscribe",
    category: "folders",
    label: { key: "forceResubscribe" },
    help: [{ key: "forceResubscribeMsg" }],
    isVisible: ({ isEpic }) => !isEpic,
    Component: ForceResubscribeOption,
  },
];
