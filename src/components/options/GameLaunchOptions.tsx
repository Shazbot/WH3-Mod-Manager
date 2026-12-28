import { Tooltip } from "flowbite-react";
import React, { memo } from "react";
import { useSelector } from "react-redux";
import {
  toggleIsAutoStartCustomBattleEnabled,
  toggleIsAutoStartNewCampaignEnabled,
  toggleIsChangingGameProcessPriority,
  toggleIsRemoveUnusedMixerFactionsEnabled,
  toggleIsScriptLoggingEnabled,
  toggleIsSkipIntroMoviesEnabled,
  toggleMakeUnitsGenerals,
} from "../../appSlice";
import { useAppDispatch, useAppSelector } from "../../hooks";
import { useLocalizations } from "../../localizationContext";
import { hasEnabledMixer } from "../../mixerStartpos/mixerPack";
import type { SupportedGameOptions } from "../../supportedGames";
import { describedLaunchOptions, launchOptionsFor } from "../launchOptions";
import SidebarTooltip from "../SidebarTooltip";
import { useOptionsContext } from "./OptionsContext";
import { selectEnabledMods } from "./selectors";
import type { OptionDefinition, OptionSection } from "./types";

const MakeUnitsGeneralsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isMakeUnitsGeneralsEnabled = useAppSelector((state) => state.app.isMakeUnitsGeneralsEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="make-general-units"
        checked={!!isMakeUnitsGeneralsEnabled}
        onChange={() => dispatch(toggleMakeUnitsGenerals())}
      ></input>
      <label className="ml-2" htmlFor="make-general-units">
        <Tooltip
          placement="left"
          style="light"
          content={
            <>
              <div>{localized.forCustomBattleTesting}</div>
            </>
          }
        >
          {localized.makeCustomBattleGenerals}
        </Tooltip>
      </label>
    </div>
  );
});

const ScriptLoggingOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isScriptLoggingEnabled = useAppSelector((state) => state.app.isScriptLoggingEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggle-script-logging"
        checked={!!isScriptLoggingEnabled}
        onChange={() => dispatch(toggleIsScriptLoggingEnabled())}
      ></input>
      <label className="ml-2" htmlFor="toggle-script-logging">
        <Tooltip
          placement="left"
          style="light"
          content={
            <>
              <div>{localized.enableScriptLogging1}</div>
              <div>{localized.enableScriptLogging2}</div>
            </>
          }
        >
          {localized.enableScriptLogging}
        </Tooltip>
      </label>
    </div>
  );
});

const SkipIntroMoviesOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isSkipIntroMoviesEnabled = useAppSelector((state) => state.app.isSkipIntroMoviesEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggle-intro-movies"
        checked={!!isSkipIntroMoviesEnabled}
        onChange={() => dispatch(toggleIsSkipIntroMoviesEnabled())}
      ></input>
      <label className="ml-2" htmlFor="toggle-intro-movies">
        {localized.skipIntroMovies}
      </label>
    </div>
  );
});

const AutoStartCustomBattleOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isAutoStartCustomBattleEnabled = useAppSelector((state) => state.app.isAutoStartCustomBattleEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggleIsAutoStartCustomBattleEnabled"
        checked={!!isAutoStartCustomBattleEnabled}
        onChange={() => dispatch(toggleIsAutoStartCustomBattleEnabled())}
      ></input>
      <label className="ml-2" htmlFor="toggleIsAutoStartCustomBattleEnabled">
        <Tooltip
          placement="bottom"
          style="light"
          content={
            <>
              <div>{localized.autoStartCustomBattles1}</div>
              <div>{localized.autoStartCustomBattles2}</div>
            </>
          }
        >
          {localized.autoStartCustomBattles}
        </Tooltip>
      </label>
    </div>
  );
});

const AutoStartNewCampaignOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isAutoStartNewCampaignEnabled = useAppSelector((state) => state.app.isAutoStartNewCampaignEnabled);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggleIsAutoStartNewCampaignEnabled"
        checked={!!isAutoStartNewCampaignEnabled}
        onChange={() => dispatch(toggleIsAutoStartNewCampaignEnabled())}
      ></input>
      <label className="ml-2" htmlFor="toggleIsAutoStartNewCampaignEnabled">
        <Tooltip
          placement="bottom"
          style="light"
          content={
            <>
              <div>{localized.autoStartNewCampaign1}</div>
              <div>{localized.autoStartNewCampaign2}</div>
            </>
          }
        >
          {localized.autoStartNewCampaign}
        </Tooltip>
      </label>
    </div>
  );
});

const RemoveUnusedMixerFactionsOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isRemoveUnusedMixerFactionsEnabled = useAppSelector((state) => state.app.isRemoveUnusedMixerFactionsEnabled);
  const enabledMods = useSelector(selectEnabledMods);
  const isMixerEnabled = hasEnabledMixer(enabledMods);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggleIsRemoveUnusedMixerFactionsEnabled"
        checked={!!isRemoveUnusedMixerFactionsEnabled}
        disabled={!isMixerEnabled}
        onChange={() => dispatch(toggleIsRemoveUnusedMixerFactionsEnabled())}
      ></input>
      <label
        className={isMixerEnabled ? "ml-2" : "ml-2 text-gray-400"}
        htmlFor="toggleIsRemoveUnusedMixerFactionsEnabled"
      >
        <Tooltip
          placement="bottom"
          style="light"
          content={
            <>
              <div>{localized.removeUnusedMixerFactions1}</div>
              <div>{localized.removeUnusedMixerFactions2}</div>
              {!isMixerEnabled && <div>{localized.removeUnusedMixerFactionsRequiresMixer}</div>}
            </>
          }
        >
          {localized.removeUnusedMixerFactions}
        </Tooltip>
      </label>
    </div>
  );
});

const ProcessPriorityOption = memo(() => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isChangingGameProcessPriority = useAppSelector((state) => state.app.isChangingGameProcessPriority);

  return (
    <div className="flex items-center ml-1 mt-2">
      <input
        className=""
        type="checkbox"
        id="toggleIsChangingGameProcessPriority"
        checked={!!isChangingGameProcessPriority}
        onChange={() => dispatch(toggleIsChangingGameProcessPriority())}
      ></input>
      <label className="ml-2" htmlFor="toggleIsChangingGameProcessPriority">
        <Tooltip
          placement="bottom"
          style="light"
          content={
            <>
              <div>{localized.changeGameProcessPriority1}</div>
              <div>{localized.changeGameProcessPriority2}</div>
            </>
          }
        >
          {localized.changeGameProcessPriority}
        </Tooltip>
      </label>
    </div>
  );
});

const DescribedLaunchOption = memo(({ optionId }: { optionId: string }) => {
  const localized = useLocalizations();
  const dispatch = useAppDispatch();
  const isGameOptimizationsEnabled = useAppSelector((state) => state.app.isGameOptimizationsEnabled);
  const isNativeLoggingEnabled = useAppSelector((state) => state.app.isNativeLoggingEnabled);
  const isLowDetailAssetsEnabled = useAppSelector((state) => state.app.isLowDetailAssetsEnabled);
  const isLowDetailModAssetsEnabled = useAppSelector((state) => state.app.isLowDetailModAssetsEnabled);
  const isLowDetailSkipDataModsEnabled = useAppSelector((state) => state.app.isLowDetailSkipDataModsEnabled);
  const lowDetailExcludedMods = useAppSelector((state) => state.app.lowDetailExcludedMods);
  const { openGameOptimizations, openLowDetailExclusions, chooseGameOptimizationsRef, chooseLowDetailExclusionsRef } =
    useOptionsContext();

  const entry = describedLaunchOptions.find((described) => described.option === optionId);
  if (!entry) return null;
  const values = {
    isGameOptimizationsEnabled,
    isNativeLoggingEnabled,
    isLowDetailAssetsEnabled,
    isLowDetailModAssetsEnabled,
    isLowDetailSkipDataModsEnabled,
  };
  const { option, stateKey, toggle, label, description } = entry;
  const disabled = "requires" in entry && !values[entry.requires];
  const level = "level" in entry ? entry.level : 0;
  return (
    <div className={["ml-1 mt-2", "ml-6 mt-2", "ml-11 mt-2"][level]} key={option}>
      {/* Around the whole row, so focusing the checkbox shows the tooltip too. */}
      <SidebarTooltip placement="left" content={<p className="max-w-xs">{localized[description]}</p>}>
        <div className="flex items-center">
          <input
            type="checkbox"
            id={`toggle-${option}`}
            aria-describedby={`toggle-${option}-description`}
            aria-disabled={disabled ? true : undefined}
            disabled={disabled}
            className={disabled ? "cursor-not-allowed opacity-50" : ""}
            checked={!!values[stateKey]}
            onChange={() => dispatch(toggle())}
          />
          <label className={disabled ? "ml-2 cursor-not-allowed text-gray-400" : "ml-2"} htmlFor={`toggle-${option}`}>
            {localized[label]}
            {disabled && <span className="block text-xs text-gray-400">{localized.lowDetailSubOptionRequires}</span>}
          </label>
        </div>
      </SidebarTooltip>
      <span id={`toggle-${option}-description`} hidden>
        {localized[description]}
      </span>
      {option === "GameOptimizations" && (
        <button
          ref={chooseGameOptimizationsRef}
          type="button"
          className="ml-5 mt-1 rounded-lg bg-gray-600 px-2 py-1 text-xs font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-500"
          onClick={openGameOptimizations}
        >
          {localized.chooseGameOptimizations}
        </button>
      )}
      {option === "LowDetailSkipDataMods" && (
        <button
          ref={chooseLowDetailExclusionsRef}
          type="button"
          className="mt-1 rounded-lg bg-gray-600 px-2 py-1 text-xs font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-500"
          onClick={openLowDetailExclusions}
        >
          {localized.chooseLowDetailExclusions}
          {lowDetailExcludedMods.length > 0 && ` (${lowDetailExcludedMods.length})`}
        </button>
      )}
    </div>
  );
});

const startParameters: OptionSection = {
  id: "startParameters",
  title: { key: "gameStartParameters", fallback: "Game Start Parameters" },
  help: { key: "keepInSync" },
  helpClassName: "mb-1 text-sm text-gray-500 dark:text-red-500",
};

const startParameter = (
  id: string,
  gameOption: SupportedGameOptions,
  labelKey: string,
  helpKeys: string[],
  Component: OptionDefinition["Component"],
): OptionDefinition => ({
  id,
  category: "launch",
  section: startParameters,
  label: { key: labelKey },
  help: helpKeys.map((key) => ({ key })),
  isVisible: ({ gameOptions }) => gameOptions.includes(gameOption),
  Component,
});

export const gameLaunchOptions: OptionDefinition[] = [
  startParameter(
    "makeUnitsGenerals",
    "MakeUnitsGenerals",
    "makeCustomBattleGenerals",
    ["forCustomBattleTesting"],
    MakeUnitsGeneralsOption,
  ),
  startParameter(
    "scriptLogging",
    "ScriptLogging",
    "enableScriptLogging",
    ["enableScriptLogging1", "enableScriptLogging2"],
    ScriptLoggingOption,
  ),
  startParameter("skipIntroMovies", "SkipIntroMovies", "skipIntroMovies", [], SkipIntroMoviesOption),
  ...describedLaunchOptions.map((entry): OptionDefinition => ({
    id: entry.option,
    category: "launch",
    section: startParameters,
    label: { key: entry.label },
    help: [{ key: entry.description }],
    isVisible: ({ gameOptions }) =>
      launchOptionsFor(gameOptions).some((supported) => supported.option === entry.option),
    Component: DescribedLaunchOption,
  })),
  startParameter(
    "autoStartCustomBattle",
    "AutoStartCustomBattle",
    "autoStartCustomBattles",
    ["autoStartCustomBattles1", "autoStartCustomBattles2"],
    AutoStartCustomBattleOption,
  ),
  startParameter(
    "autoStartNewCampaign",
    "AutoStartNewCampaign",
    "autoStartNewCampaign",
    ["autoStartNewCampaign1", "autoStartNewCampaign2"],
    AutoStartNewCampaignOption,
  ),
  startParameter(
    "removeUnusedMixerFactions",
    "RemoveUnusedMixerFactions",
    "removeUnusedMixerFactions",
    ["removeUnusedMixerFactions1", "removeUnusedMixerFactions2", "removeUnusedMixerFactionsRequiresMixer"],
    RemoveUnusedMixerFactionsOption,
  ),
  {
    id: "gameProcessPriority",
    category: "launch",
    section: startParameters,
    label: { key: "changeGameProcessPriority" },
    help: [{ key: "changeGameProcessPriority1" }, { key: "changeGameProcessPriority2" }],
    isVisible: ({ gameOptions }) => gameOptions.length > 0,
    Component: ProcessPriorityOption,
  },
];
