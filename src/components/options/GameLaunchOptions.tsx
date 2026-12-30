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
import { hasEnabledMixer } from "../../mixerStartpos/mixerPack";
import type { SupportedGameOptions } from "../../supportedGames";
import { describedLaunchOptions, launchOptionsFor } from "../launchOptions";
import { useOptionsContext } from "./OptionsContext";
import { CheckboxRow, OptionButton } from "./OptionRow";
import { selectEnabledMods } from "./selectors";
import { useOptionText } from "./text";
import type { OptionDefinition, OptionSection, OptionText } from "./types";

const TEXT = {
  startParameters: { key: "gameStartParameters", fallback: "Game Start Parameters" },
  keepInSync: { key: "keepInSync" },
  generals: { key: "makeCustomBattleGenerals" },
  generalsHelp: { key: "forCustomBattleTesting" },
  scriptLogging: { key: "enableScriptLogging" },
  scriptLogging1: { key: "enableScriptLogging1" },
  scriptLogging2: { key: "enableScriptLogging2" },
  skipIntro: { key: "skipIntroMovies" },
  chooseOptimizations: { key: "chooseGameOptimizations" },
  chooseExclusions: { key: "chooseLowDetailExclusions" },
  subOptionRequires: { key: "lowDetailSubOptionRequires" },
  customBattle: { key: "autoStartCustomBattles" },
  customBattle1: { key: "autoStartCustomBattles1" },
  customBattle2: { key: "autoStartCustomBattles2" },
  newCampaign: { key: "autoStartNewCampaign" },
  newCampaign1: { key: "autoStartNewCampaign1" },
  newCampaign2: { key: "autoStartNewCampaign2" },
  mixer: { key: "removeUnusedMixerFactions" },
  mixer1: { key: "removeUnusedMixerFactions1" },
  mixer2: { key: "removeUnusedMixerFactions2" },
  mixerRequires: { key: "removeUnusedMixerFactionsRequiresMixer" },
  priority: { key: "changeGameProcessPriority" },
  priority1: { key: "changeGameProcessPriority1" },
  priority2: { key: "changeGameProcessPriority2" },
};

const MakeUnitsGeneralsOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isMakeUnitsGeneralsEnabled = useAppSelector((state) => state.app.isMakeUnitsGeneralsEnabled);

  return (
    <CheckboxRow
      id="make-general-units"
      label={text(TEXT.generals)}
      help={text(TEXT.generalsHelp)}
      checked={!!isMakeUnitsGeneralsEnabled}
      onChange={() => dispatch(toggleMakeUnitsGenerals())}
    />
  );
});

const ScriptLoggingOption = memo(() => {
  const text = useOptionText();
  const isTroy = useAppSelector((state) => state.app.currentGame === "troy");
  const dispatch = useAppDispatch();
  const isScriptLoggingEnabled = useAppSelector((state) => state.app.isScriptLoggingEnabled);

  return (
    <CheckboxRow
      id="toggle-script-logging"
      label={text(TEXT.scriptLogging)}
      help={
        isTroy ? text({ key: "enableScriptLoggingTroy" }) : `${text(TEXT.scriptLogging1)} ${text(TEXT.scriptLogging2)}`
      }
      checked={!!isScriptLoggingEnabled}
      onChange={() => dispatch(toggleIsScriptLoggingEnabled())}
    />
  );
});

const SkipIntroMoviesOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isSkipIntroMoviesEnabled = useAppSelector((state) => state.app.isSkipIntroMoviesEnabled);

  return (
    <CheckboxRow
      id="toggle-intro-movies"
      label={text(TEXT.skipIntro)}
      checked={!!isSkipIntroMoviesEnabled}
      onChange={() => dispatch(toggleIsSkipIntroMoviesEnabled())}
    />
  );
});

const DescribedLaunchOption = memo(({ optionId }: { optionId: string }) => {
  const text = useOptionText();
  const isTroy = useAppSelector((state) => state.app.currentGame === "troy");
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
    <CheckboxRow
      id={`toggle-${option}`}
      label={text({ key: label })}
      labelId={`toggle-${option}-label`}
      help={
        <>
          <p>{text({ key: isTroy && option === "LowDetailAssets" ? "lowDetailAssetsTooltipTroy" : description })}</p>
          {disabled && <p className="text-amber-300">{text(TEXT.subOptionRequires)}</p>}
        </>
      }
      helpId={`toggle-${option}-description`}
      level={level}
      disabled={disabled}
      checked={!!values[stateKey]}
      onChange={() => dispatch(toggle())}
      action={
        <>
          {option === "GameOptimizations" && (
            <OptionButton ref={chooseGameOptimizationsRef} onClick={openGameOptimizations}>
              {text(TEXT.chooseOptimizations)}
            </OptionButton>
          )}
          {option === "LowDetailSkipDataMods" && (
            <OptionButton ref={chooseLowDetailExclusionsRef} onClick={openLowDetailExclusions}>
              {text(TEXT.chooseExclusions)}
              {lowDetailExcludedMods.length > 0 && ` (${lowDetailExcludedMods.length})`}
            </OptionButton>
          )}
        </>
      }
    />
  );
});

const AutoStartCustomBattleOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isAutoStartCustomBattleEnabled = useAppSelector((state) => state.app.isAutoStartCustomBattleEnabled);

  return (
    <CheckboxRow
      id="toggleIsAutoStartCustomBattleEnabled"
      label={text(TEXT.customBattle)}
      help={`${text(TEXT.customBattle1)} ${text(TEXT.customBattle2)}`}
      checked={!!isAutoStartCustomBattleEnabled}
      onChange={() => dispatch(toggleIsAutoStartCustomBattleEnabled())}
    />
  );
});

const AutoStartNewCampaignOption = memo(() => {
  const text = useOptionText();
  const isTroy = useAppSelector((state) => state.app.currentGame === "troy");
  const dispatch = useAppDispatch();
  const isAutoStartNewCampaignEnabled = useAppSelector((state) => state.app.isAutoStartNewCampaignEnabled);

  return (
    <CheckboxRow
      id="toggleIsAutoStartNewCampaignEnabled"
      label={text(TEXT.newCampaign)}
      help={`${text(TEXT.newCampaign1)} ${text(isTroy ? { key: "autoStartNewCampaign2Troy" } : TEXT.newCampaign2)}`}
      checked={!!isAutoStartNewCampaignEnabled}
      onChange={() => dispatch(toggleIsAutoStartNewCampaignEnabled())}
    />
  );
});

const RemoveUnusedMixerFactionsOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isRemoveUnusedMixerFactionsEnabled = useAppSelector((state) => state.app.isRemoveUnusedMixerFactionsEnabled);
  const enabledMods = useSelector(selectEnabledMods);
  const isMixerEnabled = hasEnabledMixer(enabledMods);

  return (
    <CheckboxRow
      id="toggleIsRemoveUnusedMixerFactionsEnabled"
      label={text(TEXT.mixer)}
      help={
        <>
          <p>{`${text(TEXT.mixer1)} ${text(TEXT.mixer2)}`}</p>
          {!isMixerEnabled && <p className="text-amber-300">{text(TEXT.mixerRequires)}</p>}
        </>
      }
      disabled={!isMixerEnabled}
      checked={!!isRemoveUnusedMixerFactionsEnabled}
      onChange={() => dispatch(toggleIsRemoveUnusedMixerFactionsEnabled())}
    />
  );
});

const ProcessPriorityOption = memo(() => {
  const text = useOptionText();
  const dispatch = useAppDispatch();
  const isChangingGameProcessPriority = useAppSelector((state) => state.app.isChangingGameProcessPriority);

  return (
    <CheckboxRow
      id="toggleIsChangingGameProcessPriority"
      label={text(TEXT.priority)}
      help={`${text(TEXT.priority1)} ${text(TEXT.priority2)}`}
      checked={!!isChangingGameProcessPriority}
      onChange={() => dispatch(toggleIsChangingGameProcessPriority())}
    />
  );
});

const startParameters: OptionSection = {
  id: "startParameters",
  title: TEXT.startParameters,
  help: TEXT.keepInSync,
  helpClassName: "text-sm text-red-500",
};

const startParameter = (
  id: string,
  gameOption: SupportedGameOptions,
  label: OptionText,
  help: OptionText[],
  Component: OptionDefinition["Component"],
): OptionDefinition => ({
  id,
  category: "launch",
  section: startParameters,
  label,
  help,
  isVisible: ({ gameOptions }) => gameOptions.includes(gameOption),
  Component,
});

export const gameLaunchOptions: OptionDefinition[] = [
  startParameter("makeUnitsGenerals", "MakeUnitsGenerals", TEXT.generals, [TEXT.generalsHelp], MakeUnitsGeneralsOption),
  startParameter(
    "scriptLogging",
    "ScriptLogging",
    TEXT.scriptLogging,
    [TEXT.scriptLogging1, TEXT.scriptLogging2],
    ScriptLoggingOption,
  ),
  startParameter("skipIntroMovies", "SkipIntroMovies", TEXT.skipIntro, [], SkipIntroMoviesOption),
  ...describedLaunchOptions.map((entry): OptionDefinition => ({
    id: entry.option,
    category: "launch",
    section: startParameters,
    // The deepest sub-option is shown under the one before it, whatever it requires.
    parent:
      entry.option === "LowDetailSkipDataMods" ? "LowDetailModAssets" : "parent" in entry ? entry.parent : undefined,
    label: { key: entry.label },
    help: [
      { key: entry.description },
      ...(entry.option === "GameOptimizations" ? [TEXT.chooseOptimizations] : []),
      ...(entry.option === "LowDetailSkipDataMods" ? [TEXT.chooseExclusions] : []),
    ],
    isVisible: ({ gameOptions }) =>
      launchOptionsFor(gameOptions).some((supported) => supported.option === entry.option),
    Component: DescribedLaunchOption,
  })),
  startParameter(
    "autoStartCustomBattle",
    "AutoStartCustomBattle",
    TEXT.customBattle,
    [TEXT.customBattle1, TEXT.customBattle2],
    AutoStartCustomBattleOption,
  ),
  startParameter(
    "autoStartNewCampaign",
    "AutoStartNewCampaign",
    TEXT.newCampaign,
    [TEXT.newCampaign1, TEXT.newCampaign2],
    AutoStartNewCampaignOption,
  ),
  startParameter(
    "removeUnusedMixerFactions",
    "RemoveUnusedMixerFactions",
    TEXT.mixer,
    [TEXT.mixer1, TEXT.mixer2, TEXT.mixerRequires],
    RemoveUnusedMixerFactionsOption,
  ),
  {
    id: "gameProcessPriority",
    category: "launch",
    section: startParameters,
    label: TEXT.priority,
    help: [TEXT.priority1, TEXT.priority2],
    isVisible: ({ gameOptions }) => gameOptions.length > 0,
    Component: ProcessPriorityOption,
  },
];
