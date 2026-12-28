import React, { memo, useCallback, useState } from "react";
import { createBisectedModListPresets, setIsPackSearcherOpen } from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useOptionsContext } from "./OptionsContext";
import { CheckboxRow, OptionButton, OptionGroup, OptionHeading, OptionRow } from "./OptionRow";
import { useOptionText } from "./text";
import type { OptionDefinition, OptionText } from "./types";

const TEXT = {
  appLogs: { key: "applicationLogs", fallback: "Application Logs" },
  appLogsHelp: { key: "applicationLogsHelp", fallback: "Open application diagnostics, or copy their paths." },
  mainLog: { key: "openMainLog", fallback: "Open main.log" },
  logsFolder: { key: "openLogsFolder", fallback: "Open Logs Folder" },
  gameLogs: { key: "gameLogs", fallback: "Game Logs" },
  gameLogsHelp: {
    key: "gameLogsHelp",
    fallback: "Open the newest script_log_* file from the configured game folder, or copy its path.",
  },
  latestLog: { key: "openLatestGameLog", fallback: "Open Latest Script Log" },
  copyPath: { key: "optionsCopyPath", fallback: "Copy path" },
  bisect: { key: "bisectModList" },
  bisectHelp: { key: "bisectModListMsg" },
  bisectRandom: { key: "bisectModListRandomly" },
  bisectRandomHelp: { key: "bisectModListRandomMsg" },
  ignoreDependencies: { key: "optionsIgnoreDependencies", fallback: "Ignore dependencies" },
  ignoreDependenciesHelp: {
    key: "optionsIgnoreDependenciesHelp",
    fallback: "Use the old split without dependency checks.",
  },
  searchPacks: { key: "searchInsidePacks" },
  searchPacksHelp: { key: "searchInsidePacksDescription" },
};

type LogButtonsProps = {
  target: DiagnosticPathTarget;
  label: OptionText;
  disabled?: boolean;
};

/** Opening a log file or folder, and copying its path. Shift-clicking the open button copies too. */
const LogButtons = memo(({ target, label, disabled }: LogButtonsProps) => {
  const text = useOptionText();
  const {
    logs: { openDiagnosticPath },
  } = useOptionsContext();

  return (
    <div role="group" aria-label={text(label)} className="flex flex-wrap gap-2 py-1">
      <OptionButton
        color="purple"
        disabled={disabled}
        onClick={(event) => void openDiagnosticPath(target, event.shiftKey)}
      >
        {text(label)}
      </OptionButton>
      <OptionButton disabled={disabled} onClick={() => void openDiagnosticPath(target, true)}>
        {text(TEXT.copyPath)}
      </OptionButton>
    </div>
  );
});

const LogsOption = memo(() => {
  const text = useOptionText();
  const gamePath = useAppSelector((state) => state.app.appFolderPaths.gamePath);
  const {
    logs: { logPathStatus },
  } = useOptionsContext();

  return (
    <div className="flex flex-col gap-4">
      <div>
        <OptionHeading title={text(TEXT.appLogs)} help={text(TEXT.appLogsHelp)} />
        <OptionGroup>
          <LogButtons target="appLogFile" label={TEXT.mainLog} />
          <LogButtons target="appLogsFolder" label={TEXT.logsFolder} />
        </OptionGroup>
      </div>
      <div>
        <OptionHeading title={text(TEXT.gameLogs)} help={text(TEXT.gameLogsHelp)} />
        <OptionGroup>
          <LogButtons target="latestGameScriptLog" label={TEXT.latestLog} disabled={!gamePath} />
        </OptionGroup>
      </div>
      {logPathStatus && (
        <p
          className={`break-all text-sm ${logPathStatus.isError ? "text-red-400" : "text-green-400"}`}
          role={logPathStatus.isError ? "alert" : "status"}
        >
          {logPathStatus.message}
        </p>
      )}
    </div>
  );
});

const BisectOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const [isIgnoringDependencies, setIsIgnoringDependencies] = useState(false);

  const bisectModList = useCallback(
    (isRandom: boolean, isShiftClick: boolean) => {
      dispatch(
        createBisectedModListPresets({
          isRandom,
          ignoreDependencies: isIgnoringDependencies || isShiftClick,
        }),
      );
    },
    [dispatch, isIgnoringDependencies],
  );

  return (
    <div>
      <OptionHeading title={text(TEXT.bisect)} help={text(TEXT.bisectHelp)} helpId="option-bisect-help" />
      <OptionGroup>
        <div className="flex flex-wrap gap-2 py-1">
          <OptionButton aria-describedby="option-bisect-help" onClick={(e) => bisectModList(false, e.shiftKey)}>
            {text(TEXT.bisect)}
          </OptionButton>
          <OptionButton aria-describedby="option-bisectRandom-help" onClick={(e) => bisectModList(true, e.shiftKey)}>
            {text(TEXT.bisectRandom)}
          </OptionButton>
        </div>
        <p id="option-bisectRandom-help" className="text-xs text-gray-500 dark:text-gray-400">
          {`${text(TEXT.bisectRandom)}: ${text(TEXT.bisectRandomHelp)}`}
        </p>
        <CheckboxRow
          id="bisect-ignore-dependencies"
          label={text(TEXT.ignoreDependencies)}
          help={text(TEXT.ignoreDependenciesHelp)}
          checked={isIgnoringDependencies}
          onChange={setIsIgnoringDependencies}
        />
      </OptionGroup>
    </div>
  );
});

const SearchInsidePacksOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();

  return (
    <OptionRow label={text(TEXT.searchPacks)} help={text(TEXT.searchPacksHelp)} helpId="option-searchInsidePacks-help">
      <OptionButton
        aria-describedby="option-searchInsidePacks-help"
        onClick={() => dispatch(setIsPackSearcherOpen(true))}
      >
        {text(TEXT.searchPacks)}
      </OptionButton>
    </OptionRow>
  );
});

export const troubleshootingOptions: OptionDefinition[] = [
  {
    id: "logs",
    category: "troubleshooting",
    label: TEXT.appLogs,
    help: [
      TEXT.appLogsHelp,
      TEXT.mainLog,
      TEXT.logsFolder,
      TEXT.gameLogs,
      TEXT.gameLogsHelp,
      TEXT.latestLog,
      TEXT.copyPath,
    ],
    Component: LogsOption,
  },
  {
    id: "bisectModList",
    category: "troubleshooting",
    label: TEXT.bisect,
    help: [
      TEXT.bisectHelp,
      TEXT.bisectRandom,
      TEXT.bisectRandomHelp,
      TEXT.ignoreDependencies,
      TEXT.ignoreDependenciesHelp,
    ],
    Component: BisectOption,
  },
  {
    id: "searchInsidePacks",
    category: "troubleshooting",
    label: TEXT.searchPacks,
    help: [TEXT.searchPacksHelp],
    Component: SearchInsidePacksOption,
  },
];
