import React, { memo, useCallback } from "react";
import { createBisectedModListPresets, setIsPackSearcherOpen } from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { useOptionsContext } from "./OptionsContext";
import type { OptionDefinition } from "./types";

const LogsOption = memo(() => {
  const localized = useLocalizations();
  const gamePath = useAppSelector((state) => state.app.appFolderPaths.gamePath);
  const {
    logs: { logPathStatus, openDiagnosticPath },
  } = useOptionsContext();

  return (
    <div>
      <section className="rounded border border-gray-600 p-4">
        <h6>{localized.applicationLogs || "Application Logs"}</h6>
        <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
          {localized.applicationLogsHelp ||
            "Open application diagnostics. Hold Shift while clicking to copy the path instead."}
        </p>
        <div className="flex flex-col gap-2 sm:flex-row">
          <button
            type="button"
            className="flex-1 rounded bg-purple-600 px-4 py-2 text-xs font-medium uppercase text-white hover:bg-purple-700"
            onClick={(event) => void openDiagnosticPath("appLogFile", event.shiftKey)}
          >
            {localized.openMainLog || "Open main.log"}
          </button>
          <button
            type="button"
            className="flex-1 rounded bg-purple-600 px-4 py-2 text-xs font-medium uppercase text-white hover:bg-purple-700"
            onClick={(event) => void openDiagnosticPath("appLogsFolder", event.shiftKey)}
          >
            {localized.openLogsFolder || "Open Logs Folder"}
          </button>
        </div>
      </section>

      <section className="mt-6 rounded border border-gray-600 p-4">
        <h6>{localized.gameLogs || "Game Logs"}</h6>
        <p className="mb-3 text-sm text-gray-500 dark:text-gray-400">
          {localized.gameLogsHelp ||
            "Open the newest script_log_* file from the configured game folder. Hold Shift to copy its path instead."}
        </p>
        <button
          type="button"
          disabled={!gamePath}
          className="w-full rounded bg-purple-600 px-4 py-2 text-xs font-medium uppercase text-white hover:bg-purple-700 disabled:cursor-not-allowed disabled:opacity-40"
          onClick={(event) => void openDiagnosticPath("latestGameScriptLog", event.shiftKey)}
        >
          {localized.openLatestGameLog || "Open Latest Script Log"}
        </button>
      </section>

      {logPathStatus && (
        <p
          className={`mt-3 break-all text-sm ${logPathStatus.isError ? "text-red-400" : "text-green-400"}`}
          role={logPathStatus.isError ? "alert" : "status"}
        >
          {logPathStatus.message}
        </p>
      )}
    </div>
  );
});

const BisectOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();

  const bisectModList = useCallback(
    (e: React.MouseEvent<HTMLButtonElement, MouseEvent>, isModSelectionRandom = false) => {
      dispatch(
        createBisectedModListPresets({
          isRandom: isModSelectionRandom,
          ignoreDependencies: e.shiftKey,
        }),
      );
    },
    [dispatch],
  );

  return (
    <div>
      <h6>{localized.bisectModList}</h6>
      <p className="text-sm text-gray-500 dark:text-gray-400">{localized.bisectModListMsg}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={(e) => bisectModList(e)}
        >
          <span className="uppercase">{localized.bisectModList}</span>
        </button>
      </div>
      <p className="mt-4 text-sm text-gray-500 dark:text-gray-400">{localized.bisectModListRandomMsg}</p>
      <div className="flex mt-2 mb-4 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={(e) => bisectModList(e, true)}
        >
          <span className="uppercase">{localized.bisectModListRandomly}</span>
        </button>
      </div>
    </div>
  );
});

const SearchInsidePacksOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();

  return (
    <div>
      <h6>{localized.searchInsidePacks}</h6>
      <p className="text-sm text-gray-500 dark:text-gray-400">{localized.searchInsidePacksDescription}</p>
      <div className="flex mt-2 w-full">
        <button
          className="make-tooltip-w-full inline-block px-6 py-2.5 bg-purple-600 text-white font-medium text-xs leading-tight rounded shadow-md hover:bg-purple-700 hover:shadow-lg focus:bg-purple-700 focus:shadow-lg focus:outline-hidden focus:ring-0 active:bg-purple-800 active:shadow-lg transition duration-150 ease-in-out m-auto w-[70%]"
          onClick={() => dispatch(setIsPackSearcherOpen(true))}
        >
          <span className="uppercase">{localized.searchInsidePacks}</span>
        </button>
      </div>
    </div>
  );
});

export const troubleshootingOptions: OptionDefinition[] = [
  {
    id: "logs",
    category: "troubleshooting",
    label: { key: "applicationLogs", fallback: "Application Logs" },
    help: [
      {
        key: "applicationLogsHelp",
        fallback: "Open application diagnostics. Hold Shift while clicking to copy the path instead.",
      },
      { key: "openMainLog", fallback: "Open main.log" },
      { key: "openLogsFolder", fallback: "Open Logs Folder" },
      { key: "gameLogs", fallback: "Game Logs" },
      {
        key: "gameLogsHelp",
        fallback:
          "Open the newest script_log_* file from the configured game folder. Hold Shift to copy its path instead.",
      },
      { key: "openLatestGameLog", fallback: "Open Latest Script Log" },
    ],
    Component: LogsOption,
  },
  {
    id: "bisectModList",
    category: "troubleshooting",
    label: { key: "bisectModList" },
    help: [{ key: "bisectModListMsg" }, { key: "bisectModListRandomMsg" }, { key: "bisectModListRandomly" }],
    Component: BisectOption,
  },
  {
    id: "searchInsidePacks",
    category: "troubleshooting",
    label: { key: "searchInsidePacks" },
    help: [{ key: "searchInsidePacksDescription" }],
    Component: SearchInsidePacksOption,
  },
];
