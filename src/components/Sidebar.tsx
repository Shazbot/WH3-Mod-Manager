import Creatable from "react-select/creatable";
import Select, { ActionMeta, SingleValue } from "react-select";
import React, { memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useAppDispatch, useAppSelector } from "../hooks";
import {
  addPreset,
  deletePreset,
  replacePreset,
  selectPreset,
  setFilter,
  createOnGameStartPreset,
  setIsHelpOpen,
  toggleIsAutoStartCustomBattleEnabled,
  toggleIsAutoStartNewCampaignEnabled,
  toggleIsRemoveUnusedMixerFactionsEnabled,
  toggleIsChangingGameProcessPriority,
  toggleIsScriptLoggingEnabled,
  toggleIsSkipIntroMoviesEnabled,
  toggleMakeUnitsGenerals,
} from "../appSlice";
import { UpdateNotification } from "./UpdateNotification";
import OptionsMenu from "./OptionsMenu";
import GameSwitcher from "./GameSwitcher";
import selectStyle, { wrappedValueSelectStyle } from "../styles/selectStyle";
import SaveGames from "./SaveGames";
import SidebarTooltip from "./SidebarTooltip";
import { launchOptionsFor } from "./launchOptions";
import GameOptimizationsModal from "./GameOptimizationsModal";
import LowDetailExclusionsModal from "./LowDetailExclusionsModal";
import { faXmark } from "@fortawesome/free-solid-svg-icons";
import { FontAwesomeIcon } from "@fortawesome/react-fontawesome";
import CompatScreen from "./CompatScreen";
import RequiredMods from "./RequiredMods";
import localizationContext from "../localizationContext";
import Help from "./Help";
import { gameToPackWithDBTablesName, gameToSupportedGameOptions } from "../supportedGames";
import { isWorkshopMod } from "../modSources";
import { toPresetEntries } from "../config/presetEntries";
import { Modal } from "../flowbite";
import { getConflictingStartposMods } from "../utility/startposConflicts";
import { getEnabledMods } from "../modsHelpers";
import { hasEnabledMixer } from "../mixerStartpos/mixerPack";
import { splitIgnoredMissingModDependencies } from "../utility/frontend/missingModDependencies";
import { runGuarded } from "../utility/runGuarded";

type OptionType = {
  value: string;
  label: string;
};

const WORKSHOP_STATE_DOWNLOADING = 16;
const WORKSHOP_STATE_DOWNLOAD_PENDING = 32;

const formatWorkshopBytes = (rawBytes: string) => {
  const bytes = Number(rawBytes);
  if (!Number.isFinite(bytes) || bytes < 0) return `${rawBytes} bytes`;
  const units = ["B", "KB", "MB", "GB", "TB"];
  const unitIndex = Math.min(Math.floor(Math.log(Math.max(bytes, 1)) / Math.log(1024)), units.length - 1);
  const value = bytes / 1024 ** unitIndex;
  return `${value.toLocaleString(undefined, { maximumFractionDigits: 1 })} ${units[unitIndex]}`;
};

const formatWorkshopDownloadProgress = (downloadedBytes: string, totalBytes?: string) =>
  totalBytes == null
    ? formatWorkshopBytes(downloadedBytes)
    : `${formatWorkshopBytes(downloadedBytes)} / ${formatWorkshopBytes(totalBytes)}`;

const hasMeaningfulWorkshopDownloadProgress = (updateResult: WorkshopUpdateCheckItem) => {
  try {
    return BigInt(updateResult.totalBytes ?? "0") > BigInt(0);
  } catch {
    return false;
  }
};

const formatWorkshopUpdateStatus = (updateResult: WorkshopUpdateCheckItem) => {
  const hasProgress = hasMeaningfulWorkshopDownloadProgress(updateResult);
  let status: string = updateResult.status;
  if (status === "requested") status = "waiting for Steam";
  if ((status === "downloading" || status === "already-downloading") && !hasProgress) {
    status =
      (updateResult.finalState & WORKSHOP_STATE_DOWNLOAD_PENDING) !== 0 ? "queued by Steam" : "preparing download";
  }
  return (
    status +
    (hasProgress && updateResult.downloadedBytes != null
      ? ` (${formatWorkshopDownloadProgress(updateResult.downloadedBytes, updateResult.totalBytes)})`
      : "")
  );
};

const Sidebar = memo(() => {
  const dispatch = useAppDispatch();
  const isWH3Running = useAppSelector((state) => state.app.isWH3Running);
  const isMakeUnitsGeneralsEnabled = useAppSelector((state) => state.app.isMakeUnitsGeneralsEnabled);
  const isScriptLoggingEnabled = useAppSelector((state) => state.app.isScriptLoggingEnabled);
  const isSkipIntroMoviesEnabled = useAppSelector((state) => state.app.isSkipIntroMoviesEnabled);
  const isGameOptimizationsEnabled = useAppSelector((state) => state.app.isGameOptimizationsEnabled);
  const disabledGameOptimizations = useAppSelector((state) => state.app.disabledGameOptimizations);
  const enabledGameOptimizations = useAppSelector((state) => state.app.enabledGameOptimizations);
  const isNativeLoggingEnabled = useAppSelector((state) => state.app.isNativeLoggingEnabled);
  const isLowDetailAssetsEnabled = useAppSelector((state) => state.app.isLowDetailAssetsEnabled);
  const isLowDetailModAssetsEnabled = useAppSelector((state) => state.app.isLowDetailModAssetsEnabled);
  const isLowDetailSkipDataModsEnabled = useAppSelector((state) => state.app.isLowDetailSkipDataModsEnabled);
  const lowDetailExcludedMods = useAppSelector((state) => state.app.lowDetailExcludedMods);
  const isAutoStartCustomBattleEnabled = useAppSelector((state) => state.app.isAutoStartCustomBattleEnabled);
  const isAutoStartNewCampaignEnabled = useAppSelector((state) => state.app.isAutoStartNewCampaignEnabled);
  const isRemoveUnusedMixerFactionsEnabled = useAppSelector((state) => state.app.isRemoveUnusedMixerFactionsEnabled);
  const isChangingGameProcessPriority = useAppSelector((state) => state.app.isChangingGameProcessPriority);
  const isClosedOnPlay = useAppSelector((state) => state.app.isClosedOnPlay);
  const workshopModStagingMode = useAppSelector((state) => state.app.workshopModStagingMode);
  const compressWorkshopModsOnStart = useAppSelector((state) => state.app.compressWorkshopModsOnStart);
  const optimizeWorkshopModsOnStart = useAppSelector((state) => state.app.optimizeWorkshopModsOnStart);
  const workshopOptimizerOptions = useAppSelector((state) => state.app.workshopOptimizerOptions);
  const isRigidModelV2CompressionEnabled = useAppSelector((state) => state.app.isRigidModelV2CompressionEnabled);
  const cleanUpWorkshopModStagingAfterGameExit = useAppSelector(
    (state) => state.app.cleanUpWorkshopModStagingAfterGameExit,
  );
  const packDataOverwrites = useAppSelector((state) => state.app.packDataOverwrites);
  const userFlowOptions = useAppSelector((state) => state.app.userFlowOptions);
  const filter = useAppSelector((state) => state.app.filter);
  const overwrittenDataPackedFiles = useAppSelector((state) => state.app.overwrittenDataPackedFiles);
  const outdatedPackFiles = useAppSelector((state) => state.app.outdatedPackFiles);
  const dataModLastChangedLocal = useAppSelector((state) => state.app.dataModLastChangedLocal);
  const currentGame = useAppSelector((state) => state.app.currentGame);
  const removedModsData = useAppSelector((state) => state.app.removedModsData);
  const isFeaturesForModdersEnabled = useAppSelector((state) => state.app.isFeaturesForModdersEnabled);
  const skillTreesDisplayMode = useAppSelector((state) => state.app.skillTreesDisplayMode);
  const technologyTreesDisplayMode = useAppSelector((state) => state.app.technologyTreesDisplayMode);
  const ignoredMissingReqModNames = useAppSelector((state) => state.app.ignoredMissingReqModNames);

  const savesState = useAppSelector((state) => state.app.saves);
  const saves = useMemo(
    () => [...savesState].sort((first, second) => second.lastChanged - first.lastChanged),
    [savesState],
  );

  const [isEditPresetsPanelOpen, setIsEditPresetsPanelOpen] = useState<boolean>(false);
  const [isUpdateAvailable, setIsUpdateAvailable] = useState<boolean>(false);
  const [downloadURL, setDownloadURL] = useState<string>("");
  const [releaseNotesURL, setReleaseNotesURL] = useState<string>("");
  const [isShowingSavedGames, setIsShowingSavedGames] = useState<boolean>(false);
  const [isShowingRequiredMods, setIsShowingRequiredMods] = useState<boolean>(false);
  const [isWaitingForRelaunch, setIsWaitingForRelaunch] = useState<boolean>(false);
  const [isWaitingForContinueRelaunch, setIsWaitingForContinueRelaunch] = useState<boolean>(false);
  const [isPlayDelayPending, setIsPlayDelayPending] = useState(false);
  const [isContinueDelayPending, setIsContinueDelayPending] = useState(false);
  const [isTreeMenuOpen, setIsTreeMenuOpen] = useState(false);
  const [gameStartMenuPosition, setGameStartMenuPosition] = useState<{ left: number; top: number } | null>(null);
  const [isWorkshopRepairModalOpen, setIsWorkshopRepairModalOpen] = useState(false);
  const [isGameOptimizationsModalOpen, setIsGameOptimizationsModalOpen] = useState(false);
  const [isLowDetailExclusionsModalOpen, setIsLowDetailExclusionsModalOpen] = useState(false);
  const [workshopRepairCandidateIds, setWorkshopRepairCandidateIds] = useState<string[]>([]);
  const [selectedWorkshopRepairIds, setSelectedWorkshopRepairIds] = useState<string[]>([]);

  const localized: Record<string, string> = useContext(localizationContext);

  const mods = useAppSelector((state) => state.app.currentPreset.mods);
  const allMods = useAppSelector((state) => state.app.allMods);
  const workshopInstallStatuses = useAppSelector((state) => state.app.workshopInstallStatuses);
  const workshopUpdateCheckResults = useAppSelector((state) => state.app.workshopUpdateCheckResults);
  const alwaysEnabledModNames = useAppSelector((state) => state.app.alwaysEnabledModNames);
  const canDisableAlwaysEnabledMods = useAppSelector((state) => state.app.canDisableAlwaysEnabledMods);
  const lastSelectedPreset: SavedPreset | null = useAppSelector((state) => state.app.lastSelectedPreset);
  const areModsInOrder = useAppSelector((state) => state.app.currentPreset.version) != undefined;

  const describedLaunchOptionValues = {
    isGameOptimizationsEnabled,
    isNativeLoggingEnabled,
    isLowDetailAssetsEnabled,
    isLowDetailModAssetsEnabled,
    isLowDetailSkipDataModsEnabled,
  };

  const playDelayTimeoutId = useRef<NodeJS.Timeout | undefined>(undefined);
  const continueDelayTimeoutId = useRef<NodeJS.Timeout | undefined>(undefined);
  const updateNotificationTimeoutId = useRef<NodeJS.Timeout | undefined>(undefined);
  const treeMenuRef = useRef<HTMLDivElement | null>(null);
  const filterInputRef = useRef<HTMLInputElement>(null);
  const gameStartMenuRef = useRef<HTMLDivElement | null>(null);
  const previousIsWH3RunningRef = useRef(isWH3Running);
  const isShiftDownRef = useRef(false);
  const isControlDownRef = useRef(false);

  const terminateGameClicked = () => {
    window.api?.terminateGame();
  };

  const canOpenSkillsWindow = currentGame === "wh3" && skillTreesDisplayMode === "window";
  const canOpenTechTreesWindow = currentGame === "wh3" && technologyTreesDisplayMode === "window";
  const gameStartOptions = gameToSupportedGameOptions[currentGame];

  useEffect(() => {
    if (!isTreeMenuOpen) return;

    const onPointerDown = (event: MouseEvent) => {
      if (treeMenuRef.current?.contains(event.target as Node)) return;
      setIsTreeMenuOpen(false);
    };

    document.addEventListener("mousedown", onPointerDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
    };
  }, [isTreeMenuOpen]);

  useEffect(() => {
    if (!gameStartMenuPosition) return;

    const onPointerDown = (event: MouseEvent) => {
      if (gameStartMenuRef.current?.contains(event.target as Node)) return;
      setGameStartMenuPosition(null);
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setGameStartMenuPosition(null);
        document.getElementById("playGame")?.focus();
      }
    };

    document.addEventListener("mousedown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    return () => {
      document.removeEventListener("mousedown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    };
  }, [gameStartMenuPosition]);

  useLayoutEffect(() => {
    const menu = gameStartMenuRef.current;
    if (!gameStartMenuPosition || !menu) return;
    // The height depends on the game's options and on how translated labels wrap, so it is measured.
    menu.style.top = `${Math.max(8, Math.min(gameStartMenuPosition.top, window.innerHeight - menu.offsetHeight - 8))}px`;
    menu.querySelector<HTMLButtonElement>("button")?.focus();
  }, [gameStartMenuPosition]);

  const openGameStartMenu = (event: React.MouseEvent<HTMLButtonElement>) => {
    event.preventDefault();
    if (gameStartOptions.length === 0) return;
    const bounds = event.currentTarget.getBoundingClientRect();
    const left = event.clientX || bounds.left;
    const top = event.clientY || bounds.bottom;
    setGameStartMenuPosition({
      left: Math.max(8, Math.min(left, window.innerWidth - 296)),
      top: Math.max(8, top),
    });
  };

  const renderGameStartMenuOption = (
    key: string,
    label: string,
    checked: boolean,
    onToggle: () => void,
    disabledReason?: string,
    description?: string,
    level = 0,
  ) => {
    const descriptionId = description ? `game-start-option-${key}-description` : undefined;
    const button = (
      <button
        key={key}
        type="button"
        aria-describedby={descriptionId}
        role="menuitemcheckbox"
        aria-checked={checked}
        aria-disabled={disabledReason ? true : undefined}
        className={`${
          disabledReason
            ? "flex w-full cursor-not-allowed items-start gap-2 rounded px-3 py-2 text-left text-sm text-gray-400 focus:bg-gray-700 focus:outline-hidden"
            : "flex w-full items-start gap-2 rounded px-3 py-2 text-left text-sm text-white hover:bg-gray-700 focus:bg-gray-700 focus:outline-hidden"
        }${["", " pl-8", " pl-13"][level]}`}
        onClick={disabledReason ? undefined : onToggle}
      >
        <input
          type="checkbox"
          readOnly
          disabled={!!disabledReason}
          checked={checked}
          className="pointer-events-none mt-0.5 accent-blue-500"
        />
        <span>
          {label}
          {disabledReason && <span className="block text-xs text-gray-400">{disabledReason}</span>}
        </span>
      </button>
    );
    if (!description) return button;
    return (
      <div key={key} className="make-tooltip-w-full">
        {/* Portalled above the menu's layer; shows on hover and on keyboard focus. */}
        <SidebarTooltip placement="right" content={<p className="max-w-xs">{description}</p>}>
          {button}
        </SidebarTooltip>
        <span id={descriptionId} hidden>
          {description}
        </span>
      </div>
    );
  };

  const playGameClicked = useCallback(
    (forcedDelayTime?: number) => {
      console.log("playGameClicked: launch requested (play)");

      if (isWaitingForContinueRelaunch) return;
      if (isWH3Running) {
        setIsWaitingForRelaunch(!isWaitingForRelaunch);
        console.log("playGameClicked: waiting for relaunch");
        return;
      }
      if (forcedDelayTime || removedModsData.some((removedModData) => Date.now() - removedModData.time < 3000)) {
        console.log(
          `playGameClicked: ${forcedDelayTime && "An enabled mod was recently removed. "}Waiting ${
            forcedDelayTime || "3.5"
          } seconds before starting.`,
          Date.now(),
        );
        if (!playDelayTimeoutId.current) {
          setIsPlayDelayPending(true);
          playDelayTimeoutId.current = setTimeout(() => {
            console.log("playGameClicked: triggering delayed play game", Date.now());
            playDelayTimeoutId.current = undefined;
            setIsPlayDelayPending(false);
            dispatch(createOnGameStartPreset());
            window.api?.startGame(mods, areModsInOrder, {
              isMakeUnitsGeneralsEnabled,
              isSkipIntroMoviesEnabled,
              isGameOptimizationsEnabled,
              disabledGameOptimizations,
              enabledGameOptimizations,
              isNativeLoggingEnabled,
              isLowDetailAssetsEnabled,
              isLowDetailModAssetsEnabled,
              isLowDetailSkipDataModsEnabled,
              lowDetailExcludedMods,
              isScriptLoggingEnabled,
              isAutoStartCustomBattleEnabled,
              isAutoStartNewCampaignEnabled,
              isRemoveUnusedMixerFactionsEnabled,
              isClosedOnPlay,
              workshopModStagingMode,
              compressWorkshopModsOnStart,
              optimizeWorkshopModsOnStart,
              workshopOptimizerOptions,
              isRigidModelV2CompressionEnabled,
              cleanUpWorkshopModStagingAfterGameExit,
              packDataOverwrites,
              userFlowOptions,
            });
          }, forcedDelayTime || 3500);
        }
        return;
      }
      dispatch(createOnGameStartPreset());
      window.api?.startGame(mods, areModsInOrder, {
        isMakeUnitsGeneralsEnabled,
        isSkipIntroMoviesEnabled,
        isGameOptimizationsEnabled,
        disabledGameOptimizations,
        enabledGameOptimizations,
        isNativeLoggingEnabled,
        isLowDetailAssetsEnabled,
        isLowDetailModAssetsEnabled,
        isLowDetailSkipDataModsEnabled,
        lowDetailExcludedMods,
        isScriptLoggingEnabled,
        isAutoStartCustomBattleEnabled,
        isAutoStartNewCampaignEnabled,
        isRemoveUnusedMixerFactionsEnabled,
        isClosedOnPlay,
        workshopModStagingMode,
        compressWorkshopModsOnStart,
        optimizeWorkshopModsOnStart,
        workshopOptimizerOptions,
        isRigidModelV2CompressionEnabled,
        cleanUpWorkshopModStagingAfterGameExit,
        packDataOverwrites,
        userFlowOptions,
      });
    },
    [
      areModsInOrder,
      dispatch,
      isAutoStartCustomBattleEnabled,
      isAutoStartNewCampaignEnabled,
      isRemoveUnusedMixerFactionsEnabled,
      isClosedOnPlay,
      workshopModStagingMode,
      compressWorkshopModsOnStart,
      optimizeWorkshopModsOnStart,
      workshopOptimizerOptions,
      isRigidModelV2CompressionEnabled,
      cleanUpWorkshopModStagingAfterGameExit,
      isMakeUnitsGeneralsEnabled,
      isScriptLoggingEnabled,
      isSkipIntroMoviesEnabled,
      isGameOptimizationsEnabled,
      disabledGameOptimizations,
      enabledGameOptimizations,
      isNativeLoggingEnabled,
      isLowDetailAssetsEnabled,
      isLowDetailModAssetsEnabled,
      isLowDetailSkipDataModsEnabled,
      lowDetailExcludedMods,
      isWaitingForContinueRelaunch,
      isWaitingForRelaunch,
      isWH3Running,
      mods,
      packDataOverwrites,
      removedModsData,
      userFlowOptions,
    ],
  );

  const onContinueGameClicked = useCallback(
    (forcedDelayTime?: number) => {
      console.log("onContinueGameClicked: launch requested (continue)");

      if (isWaitingForRelaunch) return;

      if (isWH3Running) {
        setIsWaitingForContinueRelaunch(!isWaitingForContinueRelaunch);
        console.log("onContinueGameClicked: waiting for relaunch");
        return;
      }

      if (forcedDelayTime || removedModsData.some((removedModData) => Date.now() - removedModData.time < 3000)) {
        console.log(
          `onContinueGameClicked: ${forcedDelayTime && "An enabled mod was recently removed. "}Waiting ${
            forcedDelayTime || "3.5"
          } seconds before starting.`,
          Date.now(),
        );
        if (!continueDelayTimeoutId.current) {
          setIsContinueDelayPending(true);
          continueDelayTimeoutId.current = setTimeout(() => {
            console.log("onContinueGameClicked: triggering delayed continue game", Date.now());
            continueDelayTimeoutId.current = undefined;
            setIsContinueDelayPending(false);
            window.api?.startGame(
              mods,
              areModsInOrder,
              {
                isMakeUnitsGeneralsEnabled,
                isSkipIntroMoviesEnabled,
                isGameOptimizationsEnabled,
                disabledGameOptimizations,
                enabledGameOptimizations,
                isNativeLoggingEnabled,
                isLowDetailAssetsEnabled,
                isLowDetailModAssetsEnabled,
                isLowDetailSkipDataModsEnabled,
                lowDetailExcludedMods,
                isScriptLoggingEnabled,
                isAutoStartCustomBattleEnabled,
                isAutoStartNewCampaignEnabled,
                isRemoveUnusedMixerFactionsEnabled,
                isClosedOnPlay,
                workshopModStagingMode,
                compressWorkshopModsOnStart,
                optimizeWorkshopModsOnStart,
                workshopOptimizerOptions,
                isRigidModelV2CompressionEnabled,
                cleanUpWorkshopModStagingAfterGameExit,
                packDataOverwrites,
                userFlowOptions,
              },
              saves[0]?.name,
            );
          }, forcedDelayTime || 3500);
        }
        return;
      }

      window.api?.startGame(
        mods,
        areModsInOrder,
        {
          isMakeUnitsGeneralsEnabled,
          isSkipIntroMoviesEnabled,
          isGameOptimizationsEnabled,
          disabledGameOptimizations,
          enabledGameOptimizations,
          isNativeLoggingEnabled,
          isLowDetailAssetsEnabled,
          isLowDetailModAssetsEnabled,
          isLowDetailSkipDataModsEnabled,
          lowDetailExcludedMods,
          isScriptLoggingEnabled,
          isAutoStartCustomBattleEnabled,
          isAutoStartNewCampaignEnabled,
          isRemoveUnusedMixerFactionsEnabled,
          isClosedOnPlay,
          workshopModStagingMode,
          compressWorkshopModsOnStart,
          optimizeWorkshopModsOnStart,
          workshopOptimizerOptions,
          isRigidModelV2CompressionEnabled,
          cleanUpWorkshopModStagingAfterGameExit,
          packDataOverwrites,
          userFlowOptions,
        },
        saves[0]?.name,
      );
    },
    [
      areModsInOrder,
      isAutoStartCustomBattleEnabled,
      isAutoStartNewCampaignEnabled,
      isRemoveUnusedMixerFactionsEnabled,
      isClosedOnPlay,
      workshopModStagingMode,
      compressWorkshopModsOnStart,
      optimizeWorkshopModsOnStart,
      workshopOptimizerOptions,
      isRigidModelV2CompressionEnabled,
      cleanUpWorkshopModStagingAfterGameExit,
      isMakeUnitsGeneralsEnabled,
      isScriptLoggingEnabled,
      isSkipIntroMoviesEnabled,
      isGameOptimizationsEnabled,
      disabledGameOptimizations,
      enabledGameOptimizations,
      isNativeLoggingEnabled,
      isLowDetailAssetsEnabled,
      isLowDetailModAssetsEnabled,
      isLowDetailSkipDataModsEnabled,
      lowDetailExcludedMods,
      isWaitingForContinueRelaunch,
      isWaitingForRelaunch,
      isWH3Running,
      mods,
      packDataOverwrites,
      removedModsData,
      saves,
      userFlowOptions,
    ],
  );

  const presets = useAppSelector((state) => state.app.presets);
  const options: OptionType[] = useMemo(
    () =>
      presets
        .map((preset) => ({ value: preset.name, label: preset.name }))
        .sort((firstOption, secondOption) => firstOption.label.localeCompare(secondOption.label)),
    [presets],
  );

  const newPresetMade = (name: string) => {
    const trimmedName = name.trim();
    if (!trimmedName) return;
    dispatch(addPreset({ name: trimmedName, mods: toPresetEntries(mods) }));
    console.log(trimmedName);
  };

  const onChange = (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
    if (!newValue) return;
    console.log(`label: ${newValue.label}, value: ${newValue.value}, action: ${actionMeta.action}`);
    if (actionMeta.action !== "select-option") return;

    let selectOperation = "unary" as SelectOperation;
    if (isControlDownRef.current) selectOperation = "subtraction" as SelectOperation;
    else if (isShiftDownRef.current) selectOperation = "addition" as SelectOperation;

    dispatch(selectPreset([newValue.value, selectOperation]));
  };

  const onDeleteChange = (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
    if (!newValue) return;
    console.log(`label: ${newValue.label}, value: ${newValue.value}, action: ${actionMeta.action}`);
    if (actionMeta.action === "select-option") dispatch(deletePreset(newValue.value));
  };

  const onReplaceChange = (newValue: SingleValue<OptionType>, actionMeta: ActionMeta<OptionType>) => {
    if (!newValue) return;
    console.log(`label: ${newValue.label}, value: ${newValue.value}, action: ${actionMeta.action}`);
    if (actionMeta.action === "select-option") dispatch(replacePreset(newValue.value));
  };

  const defaultOption =
    (lastSelectedPreset != null && options.filter((option) => option.value === lastSelectedPreset.name)[0]) || null;

  const onFilterChange = (e: React.ChangeEvent<HTMLInputElement>) => {
    dispatch(setFilter(e.target.value));
  };

  const onMissingDependenciesClicked = () => {
    setIsShowingRequiredMods(true);
  };

  const onShowSavedGamesClicked = () => {
    setIsShowingSavedGames(true);
  };

  const clearFilter = () => {
    dispatch(setFilter(""));
  };

  const onFilterKeyDown = (event: React.KeyboardEvent<HTMLInputElement>) => {
    // An empty input lets Escape through, as does an IME that is using it to cancel a composition.
    if (event.key !== "Escape" || event.nativeEvent.isComposing || filter === "") return;
    event.preventDefault();
    event.stopPropagation();
    clearFilter();
  };

  const getUpdateData = async () => {
    await runGuarded(
      async () => {
        const appUpdateData = await window.api?.getUpdateData();
        if (!appUpdateData) return;
        if (appUpdateData.updateExists && appUpdateData.downloadURL) {
          console.log("UPDATE EXISTS");
          setIsUpdateAvailable(true);
          setDownloadURL(appUpdateData.downloadURL);

          if (appUpdateData.releaseNotesURL) {
            setReleaseNotesURL(appUpdateData.releaseNotesURL);
          }

          if (updateNotificationTimeoutId.current) {
            clearTimeout(updateNotificationTimeoutId.current);
          }
          updateNotificationTimeoutId.current = setTimeout(() => {
            setIsUpdateAvailable(false);
            updateNotificationTimeoutId.current = undefined;
          }, 15000);
        }
      },
      {
        onError: (err: any) => {
          console.log(err);
        },
      },
    );
  };
  useEffect(() => {
    getUpdateData();

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Shift") isShiftDownRef.current = true;
      if (e.key === "Control") isControlDownRef.current = true;
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (e.key === "Shift") isShiftDownRef.current = false;
      if (e.key === "Control") isControlDownRef.current = false;
    };

    const resetModifierKeys = () => {
      isShiftDownRef.current = false;
      isControlDownRef.current = false;
    };

    document.addEventListener("keydown", onKeyDown);
    document.addEventListener("keyup", onKeyUp);
    window.addEventListener("blur", resetModifierKeys);

    return () => {
      document.removeEventListener("keydown", onKeyDown);
      document.removeEventListener("keyup", onKeyUp);
      window.removeEventListener("blur", resetModifierKeys);
    };
  }, []);

  useEffect(() => {
    return () => {
      if (playDelayTimeoutId.current) {
        clearTimeout(playDelayTimeoutId.current);
      }
      if (continueDelayTimeoutId.current) {
        clearTimeout(continueDelayTimeoutId.current);
      }
      if (updateNotificationTimeoutId.current) {
        clearTimeout(updateNotificationTimeoutId.current);
      }
    };
  }, []);

  useEffect(() => {
    if (previousIsWH3RunningRef.current !== isWH3Running) {
      if (isWaitingForRelaunch && !isWH3Running) {
        console.log("calling PLAYGAMECLICKED", previousIsWH3RunningRef.current, isWH3Running, isWaitingForRelaunch);
        setIsWaitingForRelaunch(false);
        playGameClicked(1500);
      }
      if (isWaitingForContinueRelaunch && !isWH3Running) {
        console.log("calling PLAYGAMECLICKED", previousIsWH3RunningRef.current, isWH3Running, isWaitingForRelaunch);
        setIsWaitingForContinueRelaunch(false);
        onContinueGameClicked(1500);
      }
    }

    previousIsWH3RunningRef.current = isWH3Running;
  }, [isWH3Running, isWaitingForRelaunch, isWaitingForContinueRelaunch, onContinueGameClicked, playGameClicked]);

  const enabledMods = getEnabledMods(mods, alwaysEnabledModNames, canDisableAlwaysEnabledMods);
  const outdatedPackFilesForEnabledMods = Object.fromEntries(
    Object.entries(outdatedPackFiles).filter(([packName]) => enabledMods.some((mod) => mod.name === packName)),
  );
  const conflictingStartposMods = getConflictingStartposMods(enabledMods);
  const isMixerEnabled = hasEnabledMixer(enabledMods);

  const possiblyOutdatedWorkshopMods = enabledMods
    .filter((mod) => isWorkshopMod(mod) && mod.lastChanged != null)
    .map((mod) => {
      const installStatus = workshopInstallStatuses[mod.workshopId];
      const updateResult = workshopUpdateCheckResults[mod.workshopId];
      const installedTimestamp =
        updateResult?.installTimestampAfter ??
        updateResult?.installTimestampBefore ??
        installStatus?.installedTimestamp;
      const workshopState = updateResult?.finalState ?? installStatus?.state;
      return { mod, installedTimestamp, workshopState, updateResult };
    })
    .filter(({ mod, installedTimestamp, workshopState, updateResult }) => {
      if (installedTimestamp == null || mod.lastChanged == null) return false;
      if (
        updateResult?.status === "requested" ||
        updateResult?.status === "already-downloading" ||
        updateResult?.status === "downloading" ||
        updateResult?.status === "resubscribing"
      ) {
        return false;
      }
      if (
        updateResult?.status === "updated" &&
        (updateResult.installTimestampAfter == null || mod.lastChanged <= updateResult.installTimestampAfter * 1000)
      ) {
        return false;
      }
      if (
        workshopState != null &&
        (workshopState & (WORKSHOP_STATE_DOWNLOADING | WORKSHOP_STATE_DOWNLOAD_PENDING)) !== 0
      ) {
        return false;
      }
      return mod.lastChanged > installedTimestamp * 1000;
    });

  const workshopRepairCandidateMods = enabledMods.filter(
    (mod) => isWorkshopMod(mod) && workshopRepairCandidateIds.includes(mod.workshopId),
  );
  const selectedWorkshopRepairMods = workshopRepairCandidateMods.filter((mod) =>
    selectedWorkshopRepairIds.includes(mod.workshopId),
  );
  const isWorkshopRepairRunning = selectedWorkshopRepairIds.some((workshopId) => {
    const status = workshopUpdateCheckResults[workshopId]?.status;
    return (
      status === "requested" ||
      status === "already-downloading" ||
      status === "downloading" ||
      status === "resubscribing"
    );
  });

  const openWorkshopRepairModal = () => {
    const workshopIds = possiblyOutdatedWorkshopMods.map(({ mod }) => mod.workshopId);
    setWorkshopRepairCandidateIds(workshopIds);
    setSelectedWorkshopRepairIds(workshopIds);
    setIsWorkshopRepairModalOpen(true);
  };

  const resubscribeSelectedWorkshopMods = () => {
    if (selectedWorkshopRepairMods.length === 0) return;
    if (isWorkshopRepairRunning) {
      window.api?.cancelWorkshopRepairAndResubscribeMods(selectedWorkshopRepairMods);
    } else {
      window.api?.forceResubscribeMods(selectedWorkshopRepairMods);
    }
    setIsWorkshopRepairModalOpen(false);
  };

  const isDependencyEnabledByPackName = (reqId: string): boolean => {
    const modInAllById = allMods.find((mod) => mod.workshopId == reqId);
    if (!modInAllById) return false;
    return enabledMods.some((enabledMod) => enabledMod.name == modInAllById.name);
  };

  const allMissingModDependencies = enabledMods
    .filter((mod) => mod.reqModIdToName && mod.reqModIdToName.length > 0)
    .map((mod) => mod as ModWithDefinedReqModIdToName)
    .map(
      (mod) =>
        [
          mod,
          mod.reqModIdToName.filter(
            ([reqId]) =>
              !isDependencyEnabledByPackName(reqId) &&
              !enabledMods.some((enabledMod) => enabledMod.workshopId == reqId),
          ),
        ] as [Mod, [string, string][]],
    )
    .filter((member) => member[1].length > 0);
  const { active: missingModDependencies, ignored: ignoredMissingModDependencies } = splitIgnoredMissingModDependencies(
    allMissingModDependencies,
    ignoredMissingReqModNames,
  );

  const timeCheckedOverwrittenDataPackedFiles: typeof overwrittenDataPackedFiles = {};
  if (dataModLastChangedLocal) {
    for (const [packName, data] of Object.entries(overwrittenDataPackedFiles)) {
      const mod = enabledMods.find((iterMod) => isWorkshopMod(iterMod) && iterMod.name == packName);
      if (mod && mod.lastChanged && mod.lastChanged < dataModLastChangedLocal) {
        timeCheckedOverwrittenDataPackedFiles[packName] = data;
      }
    }
  }

  return (
    <div>
      <GameOptimizationsModal
        isOpen={isGameOptimizationsModalOpen}
        onClose={() => {
          setIsGameOptimizationsModalOpen(false);
          // The menu item that opened it is gone with the menu.
          document.getElementById("playGame")?.focus();
        }}
      />
      <LowDetailExclusionsModal
        isOpen={isLowDetailExclusionsModalOpen}
        onClose={() => {
          setIsLowDetailExclusionsModalOpen(false);
          document.getElementById("playGame")?.focus();
        }}
      />
      <Modal
        dismissible
        show={isWorkshopRepairModalOpen}
        onClose={() => setIsWorkshopRepairModalOpen(false)}
        size="lg"
        position="center"
      >
        <Modal.Header>{localized.repairWorkshopMods || "Repair Workshop Mods"}</Modal.Header>
        <Modal.Body>
          <p className="mb-4 text-gray-500 dark:text-gray-300">
            {localized.repairWorkshopModsHelp ||
              "Select the mods to repair. Only checked mods will be unsubscribed and resubscribed through Steam."}
          </p>
          <div className="max-h-72 overflow-y-auto space-y-2">
            {workshopRepairCandidateMods.map((mod) => {
              const updateResult = workshopUpdateCheckResults[mod.workshopId];
              const isSelected = selectedWorkshopRepairIds.includes(mod.workshopId);
              return (
                <label
                  className="flex items-start gap-3 rounded p-2 hover:bg-gray-100 dark:hover:bg-gray-700"
                  key={mod.workshopId}
                >
                  <input
                    type="checkbox"
                    className="mt-1"
                    checked={isSelected}
                    disabled={isWorkshopRepairRunning}
                    onChange={(event) => {
                      setSelectedWorkshopRepairIds((currentIds) =>
                        event.target.checked
                          ? [...new Set([...currentIds, mod.workshopId])]
                          : currentIds.filter((workshopId) => workshopId !== mod.workshopId),
                      );
                    }}
                  />
                  <span>
                    <span className="block font-semibold text-gray-900 dark:text-white">
                      {mod.humanName || mod.name}
                    </span>
                    {updateResult && (
                      <span className="block text-sm text-gray-500 dark:text-gray-300">
                        {(localized.workshopUpdateStatus || "Update status") +
                          `: ${formatWorkshopUpdateStatus(updateResult)}`}
                      </span>
                    )}
                  </span>
                </label>
              );
            })}
          </div>
        </Modal.Body>
        <Modal.Footer>
          <button
            type="button"
            className="px-4 py-2 bg-gray-500 text-white font-medium text-sm rounded hover:bg-gray-600"
            onClick={() => setIsWorkshopRepairModalOpen(false)}
          >
            {localized.close || "Close"}
          </button>
          <button
            type="button"
            className="px-4 py-2 bg-red-600 text-white font-medium text-sm rounded hover:bg-red-700 disabled:opacity-50"
            disabled={selectedWorkshopRepairMods.length === 0}
            onClick={resubscribeSelectedWorkshopMods}
          >
            {isWorkshopRepairRunning
              ? localized.cancelAndResubscribe || "Cancel and Resubscribe"
              : localized.forceResubscribe || "Force Resubscribe"}
          </button>
        </Modal.Footer>
      </Modal>
      <SaveGames isOpen={isShowingSavedGames} setIsOpen={setIsShowingSavedGames} />
      <Help></Help>

      <RequiredMods
        isOpen={isShowingRequiredMods}
        setIsOpen={setIsShowingRequiredMods}
        modDependencies={allMissingModDependencies}
      />
      <div className="fixed h-[min(90vh,calc(100vh-5rem))] max-h-[min(90vh,calc(100vh-5rem))] overflow-y-auto z-40 flex flex-col scrollbar scrollbar-track-gray-700 scrollbar-thumb-blue-700 [&>div.mt-4_.text-center.mt-4]:mt-0">
        <GameSwitcher />
        <div id="presetSection">
          <SidebarTooltip
            placement="left"
            style="light"
            content={
              <>
                <p>{localized.presetsTooltip1}</p>
                <p className="mt-3">{localized.presetsTooltip2}</p>
                <p>{localized.presetsTooltip3}</p>
                <p>{localized.presetsTooltip4}</p>
              </>
            }
          >
            <span className="text-slate-100 select-none">{localized.selectOrCreatePreset}</span>
          </SidebarTooltip>
          <Creatable
            id="createOrSelectPreset"
            value={defaultOption}
            options={options}
            onChange={onChange}
            styles={wrappedValueSelectStyle}
            onCreateOption={(name) => newPresetMade(name)}
          ></Creatable>
          <div
            className={
              "pb-1 border-slate-100-opacity-6 mt-5 w-full flex text-slate-100 items-center region-click cursor-pointer select-none icon-color-on-hover " +
              ((!isEditPresetsPanelOpen && "border-b-2") || "")
            }
            onClick={() => {
              setIsEditPresetsPanelOpen(!isEditPresetsPanelOpen);
            }}
          >
            <svg
              stroke="currentcolor"
              fill="currentcolor"
              strokeWidth="0"
              viewBox="0 0 24 24"
              height="0.9em"
              width="0.9em"
              xmlns="http://www.w3.org/2000/svg"
              style={{ marginTop: "1px" }}
            >
              {(isEditPresetsPanelOpen && (
                <path d="M11.178 19.569a.998.998 0 0 0 1.644 0l9-13A.999.999 0 0 0 21 5H3a1.002 1.002 0 0 0-.822 1.569l9 13z"></path>
              )) || (
                <path d="M5.536 21.886a1.004 1.004 0 0 0 1.033-.064l13-9a1 1 0 0 0 0-1.644l-13-9A1 1 0 0 0 5 3v18a1 1 0 0 0 .536.886z"></path>
              )}
            </svg>
            <span className="ml-1">{localized.editPresets}</span>
          </div>
          {isEditPresetsPanelOpen && (
            <div className="expandable-panel-rounded-border border-slate-100-opacity-6">
              <div className="">
                <span className="text-slate-100 select-none">{localized.replacePreset}</span>
                <Select
                  id="replacePreset"
                  options={options}
                  styles={selectStyle}
                  onChange={onReplaceChange}
                  value={null}
                ></Select>
              </div>
              <div className="mt-4">
                <span className="text-slate-100 select-none">{localized.deletePreset}</span>
                <Select
                  id="deletePreset"
                  options={options}
                  styles={selectStyle}
                  onChange={onDeleteChange}
                  value={null}
                ></Select>
              </div>
            </div>
          )}
        </div>

        <div className="mt-5 static">
          <span className="text-slate-100 select-none">{localized.filter}</span>
          <div className="relative">
            <input
              id="filterInput"
              ref={filterInputRef}
              type="text"
              onChange={(e) => onFilterChange(e)}
              onKeyDown={onFilterKeyDown}
              value={filter}
              className={
                "bg-gray-50 border text-gray-900 text-sm rounded-lg focus:ring-blue-500 focus:border-blue-500 block w-full p-2.5 pr-9 dark:bg-gray-700 dark:placeholder-gray-400 dark:text-white dark:focus:ring-blue-500 dark:focus:border-blue-500 " +
                (filter ? "border-blue-500 dark:border-blue-500" : "border-gray-300 dark:border-gray-600")
              }
            ></input>

            {filter && (
              <span className="absolute right-[0.65rem] top-1/2 -translate-y-1/2 flex text-gray-400">
                <button
                  type="button"
                  className="scale-150"
                  aria-label={localized.clearFilter || "Clear filter"}
                  onClick={() => {
                    clearFilter();
                    filterInputRef.current?.focus();
                  }}
                >
                  <FontAwesomeIcon icon={faXmark} />
                </button>
              </span>
            )}
          </div>
        </div>

        <div className="order-last mt-auto pt-3 w-0 min-w-full z-10">
          {conflictingStartposMods.length > 0 && (
            <div className="text-center text-red-700 font-semibold mb-4">
              <div className="make-tooltip-w-full">
                <SidebarTooltip
                  placement="left"
                  content={
                    <>
                      <p className="cursor-default">
                        {localized.multipleStartposModsTooltip ||
                          "Multiple enabled packs contain startpos.esf. Only one can take effect; disable all but the one you intend to use."}
                      </p>
                      {conflictingStartposMods.map((mod) => (
                        <div className="mt-1" key={mod.path}>
                          {mod.humanName || mod.name}
                        </div>
                      ))}
                    </>
                  }
                >
                  <span className="cursor-default">
                    {localized.multipleStartposMods || "Multiple startpos mods enabled!"}
                  </span>
                </SidebarTooltip>
              </div>
            </div>
          )}
          {possiblyOutdatedWorkshopMods.length > 0 && (
            <div className="text-center text-amber-500 font-semibold mb-4">
              <button
                type="button"
                className="make-tooltip-w-full w-full cursor-pointer"
                onClick={openWorkshopRepairModal}
              >
                <SidebarTooltip
                  placement="left"
                  content={
                    <>
                      <p className="cursor-default">
                        {localized.workshopModsMayBeOutdatedTooltip ||
                          "The Workshop content is newer than Steam's locally installed version."}
                      </p>
                      {possiblyOutdatedWorkshopMods.map(({ mod, installedTimestamp, updateResult }) => (
                        <div className="mt-2" key={mod.workshopId}>
                          <div className="font-semibold">{mod.humanName || mod.name}</div>
                          <div>
                            {(localized.workshopUpdated || "Workshop updated") +
                              `: ${new Date(mod.lastChanged as number).toLocaleString()}`}
                          </div>
                          <div>
                            {(localized.installedVersion || "Installed version") +
                              `: ${new Date((installedTimestamp as number) * 1000).toLocaleString()}`}
                          </div>
                          {(updateResult?.status === "request-failed" || updateResult?.status === "timed-out") && (
                            <div className="text-amber-400">
                              {(localized.workshopUpdateStatus || "Update status") + `: ${updateResult.status}`}
                            </div>
                          )}
                        </div>
                      ))}
                    </>
                  }
                >
                  <span className="cursor-pointer">
                    {localized.workshopModsMayBeOutdated || "Workshop mods may be outdated"}
                  </span>
                </SidebarTooltip>
              </button>
            </div>
          )}

          {missingModDependencies.length > 0 && (
            <div className="text-center text-red-700 font-semibold mb-4">
              <div className="make-tooltip-w-full cursor-pointer" onClick={() => onMissingDependenciesClicked()}>
                <SidebarTooltip
                  placement="left"
                  content={
                    <div className="max-h-[90vh] space-y-2 overflow-y-auto">
                      {missingModDependencies.map(([mod, reqs]) => (
                        <div key={mod.path}>
                          <span className="">{mod.humanName + ` ${localized.missing}`}</span>
                          {reqs.map(([reqId, reqHumanName]) => (
                            <div key={`${mod.path}_${reqHumanName}`} className="text-red-600">
                              {reqHumanName}
                            </div>
                          ))}
                        </div>
                      ))}
                    </div>
                  }
                >
                  {localized.missingReqMods}
                </SidebarTooltip>
              </div>
            </div>
          )}

          {missingModDependencies.length == 0 && ignoredMissingModDependencies.length > 0 && (
            <div className="text-center text-xs text-gray-500 mb-4">
              <span
                className="cursor-pointer underline decoration-dotted"
                onClick={() => onMissingDependenciesClicked()}
              >
                {`${localized.missingRequiredModsIgnored || "Ignored missing required mods"}: ${ignoredMissingModDependencies.length}`}
              </span>
            </div>
          )}

          {currentGame == "wh3" && Object.keys(timeCheckedOverwrittenDataPackedFiles).length > 0 && (
            <div className="text-center text-red-700 font-semibold mb-4">
              <div className="make-tooltip-w-full">
                <SidebarTooltip
                  placement="left"
                  content={
                    <>
                      <p className="cursor-default">{localized.outdatedOverwritingPacksTooltip}</p>
                      {Object.entries(timeCheckedOverwrittenDataPackedFiles).map(([packName, overwrittenFileNames]) => (
                        <div key={packName}>
                          <span className="">{packName + ` ${localized.overwrites}`}</span>
                          {overwrittenFileNames.map((packedFileName) => (
                            <div key={`${packName}_${packedFileName}`} className="text-red-600">
                              {packedFileName}
                            </div>
                          ))}
                        </div>
                      ))}
                    </>
                  }
                >
                  <span className="cursor-default">{localized.outdatedOverwritingPacks}</span>
                </SidebarTooltip>
              </div>
            </div>
          )}

          {currentGame == "wh3" && Object.keys(outdatedPackFilesForEnabledMods).length > 0 && (
            <div className="text-center text-red-700 font-semibold mb-4">
              <div className="make-tooltip-w-full">
                <SidebarTooltip
                  placement="left"
                  content={
                    <>
                      <p>{localized.packsWithOutdatedFiles}</p>
                      {Object.entries(outdatedPackFilesForEnabledMods).map(([packName, overwrittenFileNames]) => (
                        <div key={packName}>
                          <span className="">{`${packName}:`}</span>
                          {overwrittenFileNames.map((packedFileName) => (
                            <div key={`${packName}_${packedFileName}`} className="text-red-600">
                              {`Patch ${packedFileName}`}
                            </div>
                          ))}
                        </div>
                      ))}
                    </>
                  }
                >
                  {localized.outdatedPacks}
                </SidebarTooltip>
              </div>
            </div>
          )}

          {enabledMods.length > 0 && (
            <div className="text-center text-slate-100 mb-4">
              <div className="make-tooltip-w-full">
                <SidebarTooltip
                  placement="left"
                  content={enabledMods.map((mod) => (
                    <div key={mod.path}>{mod.name.replace(".pack", "")}</div>
                  ))}
                >
                  <span className="cursor-default">
                    {localized.enabledMods} {enabledMods.length}
                  </span>
                </SidebarTooltip>
              </div>
            </div>
          )}
          <div className="flex flex-col items-center">
            <button
              id="playGame"
              aria-haspopup={gameStartOptions.length > 0 ? "menu" : undefined}
              aria-expanded={gameStartMenuPosition !== null}
              className={`font-bold py-2 px-4 rounded h-14 w-36 m-auto ${
                (isWH3Running && "bg-green-500/50 hover:bg-green-700/50 text-white/50") ||
                "bg-green-500 hover:bg-green-700 text-white"
              }`}
              onContextMenu={openGameStartMenu}
              onClick={(e) => {
                setGameStartMenuPosition(null);
                if (e.ctrlKey) {
                  terminateGameClicked();
                  return;
                }
                playGameClicked();
              }}
            >
              {(isWH3Running && (
                <div className="make-tooltip-w-full flex">
                  <SidebarTooltip
                    placement="left"
                    content={
                      <div>
                        <p>{localized.gameCurrentlyRunning}</p>
                        {(isWaitingForRelaunch && <p>{localized.relaunchingGame}</p>) || (
                          <p>{localized.queueUpRelaunchingGame}</p>
                        )}
                        <p>{localized.holdCtrlToTerminateGame}</p>
                      </div>
                    }
                  >
                    <div className="flex justify-center items-center gap-[0.4rem]">
                      <img
                        style={{ filter: "drop-shadow(0px 0px 7.5px black)" }}
                        className="aspect-square w-10"
                        src={require(`../assets/game_icons/${currentGame}.png`)}
                      />
                    </div>
                  </SidebarTooltip>
                  {isWaitingForRelaunch && <div className="dots-loader h-3 w-3 self-center mt-2 opacity-90"></div>}
                </div>
              )) || (
                <div className="flex justify-center items-center gap-[0.4rem]">
                  <img
                    style={{ filter: "drop-shadow(0px 0px 7.5px black)" }}
                    className="aspect-square w-10"
                    src={require(`../assets/game_icons/${currentGame}.png`)}
                  />
                  {((isWaitingForRelaunch || isPlayDelayPending) && (
                    <div className="dots-loader h-3 w-3 self-center mt-2 opacity-90"></div>
                  )) || <span className="playButtonText uppercase">{localized.play}</span>}
                </div>
              )}
            </button>

            {gameStartMenuPosition && (
              <div
                ref={gameStartMenuRef}
                role="menu"
                aria-label={localized.gameStartParameters || "Game Start Parameters"}
                className="fixed z-250 max-h-[calc(100vh-1rem)] w-72 max-w-[calc(100vw-1rem)] overflow-y-auto rounded-lg border border-gray-700 bg-gray-800 p-1 text-left shadow-lg"
                style={{ left: gameStartMenuPosition.left, top: gameStartMenuPosition.top }}
                onContextMenu={(event) => event.preventDefault()}
              >
                <div className="border-b border-gray-700 px-3 py-2 text-xs font-semibold uppercase text-gray-400">
                  {localized.gameStartParameters || "Game Start Parameters"}
                </div>
                {gameStartOptions.includes("MakeUnitsGenerals") &&
                  renderGameStartMenuOption(
                    "make-units-generals",
                    localized.makeCustomBattleGenerals || "Make units generals",
                    !!isMakeUnitsGeneralsEnabled,
                    () => dispatch(toggleMakeUnitsGenerals()),
                  )}
                {gameStartOptions.includes("SkipIntroMovies") &&
                  renderGameStartMenuOption(
                    "skip-intro-movies",
                    localized.skipIntroMovies || "Skip intro movies",
                    !!isSkipIntroMoviesEnabled,
                    () => dispatch(toggleIsSkipIntroMoviesEnabled()),
                  )}
                {gameStartOptions.includes("ScriptLogging") &&
                  renderGameStartMenuOption(
                    "script-logging",
                    localized.enableScriptLogging || "Enable script logging",
                    !!isScriptLoggingEnabled,
                    () => dispatch(toggleIsScriptLoggingEnabled()),
                  )}
                {launchOptionsFor(gameStartOptions).map((entry) => (
                  <React.Fragment key={entry.option}>
                    {renderGameStartMenuOption(
                      entry.option,
                      localized[entry.label],
                      !!describedLaunchOptionValues[entry.stateKey],
                      () => dispatch(entry.toggle()),
                      "requires" in entry && !describedLaunchOptionValues[entry.requires]
                        ? localized.lowDetailSubOptionRequires
                        : undefined,
                      localized[
                        currentGame === "troy" && entry.option === "LowDetailAssets"
                          ? "lowDetailAssetsTooltipTroy"
                          : entry.description
                      ],
                      "level" in entry ? entry.level : 0,
                    )}
                    {entry.option === "GameOptimizations" && (
                      <button
                        type="button"
                        role="menuitem"
                        className="mb-1 ml-8 rounded-lg bg-gray-600 px-2 py-1 text-xs font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-500"
                        onClick={() => {
                          setGameStartMenuPosition(null);
                          setIsGameOptimizationsModalOpen(true);
                        }}
                      >
                        {localized.chooseGameOptimizations}
                      </button>
                    )}
                    {entry.option === "LowDetailSkipDataMods" && (
                      <button
                        type="button"
                        role="menuitem"
                        className="mb-1 ml-13 rounded-lg bg-gray-600 px-2 py-1 text-xs font-medium text-white hover:bg-gray-500 focus:outline-hidden focus:ring-2 focus:ring-blue-500"
                        onClick={() => {
                          setGameStartMenuPosition(null);
                          setIsLowDetailExclusionsModalOpen(true);
                        }}
                      >
                        {localized.chooseLowDetailExclusions}
                        {lowDetailExcludedMods.length > 0 && ` (${lowDetailExcludedMods.length})`}
                      </button>
                    )}
                  </React.Fragment>
                ))}
                {gameStartOptions.includes("AutoStartCustomBattle") &&
                  renderGameStartMenuOption(
                    "auto-start-custom-battle",
                    localized.autoStartCustomBattles || "Auto-start custom battles",
                    !!isAutoStartCustomBattleEnabled,
                    () => dispatch(toggleIsAutoStartCustomBattleEnabled()),
                  )}
                {gameStartOptions.includes("AutoStartNewCampaign") &&
                  renderGameStartMenuOption(
                    "auto-start-new-campaign",
                    localized.autoStartNewCampaign || "Auto-start new campaign",
                    !!isAutoStartNewCampaignEnabled,
                    () => dispatch(toggleIsAutoStartNewCampaignEnabled()),
                  )}
                {isFeaturesForModdersEnabled &&
                  gameStartOptions.includes("RemoveUnusedMixerFactions") &&
                  renderGameStartMenuOption(
                    "remove-unused-mixer-factions",
                    localized.removeUnusedMixerFactions || "Remove unused factions",
                    !!isRemoveUnusedMixerFactionsEnabled,
                    () => dispatch(toggleIsRemoveUnusedMixerFactionsEnabled()),
                    isMixerEnabled
                      ? undefined
                      : localized.removeUnusedMixerFactionsRequiresMixer ||
                          "Requires Mixer (!b_mixer.pack) to be enabled",
                  )}
                {renderGameStartMenuOption(
                  "game-process-priority",
                  localized.changeGameProcessPriority || "Change game process priority",
                  !!isChangingGameProcessPriority,
                  () => dispatch(toggleIsChangingGameProcessPriority()),
                )}
              </div>
            )}

            <div className="mt-2 w-36 h-7 relative">
              <button
                id="continueGame"
                className={`border-green-500 border-2 font-medium text-sm px-4 rounded h-7 w-36 m-auto ${
                  (isWH3Running && "bg-green-600/50 hover:bg-green-700/50 text-white/50") ||
                  "bg-green-600 hover:bg-green-700 text-white"
                }`}
                onClick={() => onContinueGameClicked()}
                disabled={saves.length < 1}
              >
                <div className="make-tooltip-w-full">
                  <SidebarTooltip placement="left" content={(saves[0] && `Load ${saves[0].name}`) || "No saves found!"}>
                    {((isWaitingForContinueRelaunch || isContinueDelayPending) && (
                      <div className="dots-loader mb-1 ml-2 h-3 w-3 self-center mt-2 opacity-90"></div>
                    )) || <span className="ml-[-25%]">{localized.continue}</span>}
                  </SidebarTooltip>
                </div>
              </button>
              <button
                id="showSaves"
                type="submit"
                className="absolute h-7 top-0 bottom-0 right-0 px-1 text-sm font-medium text-white bg-green-600 rounded-r-lg border-2 border-green-500 hover:bg-green-700 focus:ring-4 focus:outline-hidden focus:ring-blue-300 dark:bg-green-600 dark:hover:bg-green-700 dark:focus:ring-green-800"
                onClick={() => onShowSavedGamesClicked()}
                disabled={saves.length < 1}
              >
                <div className="make-tooltip-w-full">
                  <SidebarTooltip placement="left" content={(saves[0] && `Show all saves`) || "No saves found!"}>
                    <svg
                      aria-hidden="true"
                      className="h-6 w-6"
                      fill="none"
                      stroke="currentColor"
                      overflow="visible"
                      viewBox="0 0 24 24"
                      xmlns="http://www.w3.org/2000/svg"
                    >
                      <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M9 5l7 7-7 7"></path>
                    </svg>
                  </SidebarTooltip>
                </div>
              </button>
            </div>
          </div>
        </div>

        <div className="mt-6">
          <OptionsMenu />
        </div>
        <div className="mt-4">
          <CompatScreen />
        </div>
        <div className="mt-4">
          <div className="text-center mt-4">
            <button
              onClick={() => window.api?.requestOpenModInViewer(gameToPackWithDBTablesName[currentGame] || "db.pack")}
              className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
              type="button"
            >
              {localized.dbViewer}
            </button>
          </div>
        </div>

        {(canOpenSkillsWindow || canOpenTechTreesWindow) && (
          <div className="mt-4">
            <div className="text-center mt-4 relative" ref={treeMenuRef}>
              {canOpenSkillsWindow && canOpenTechTreesWindow ? (
                <>
                  <button
                    onClick={() => setIsTreeMenuOpen((currentValue) => !currentValue)}
                    className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
                    type="button"
                  >
                    {localized.treeWindows || "Trees"}
                  </button>
                  {isTreeMenuOpen && (
                    <div className="absolute left-1/2 z-250 mt-1 w-44 -translate-x-1/2 rounded-lg border border-gray-700 bg-gray-800 p-1 text-left shadow-lg">
                      <button
                        type="button"
                        className="block w-full rounded px-3 py-2 text-sm text-white hover:bg-gray-700"
                        onClick={() => {
                          window.api?.requestOpenSkillsWindow(mods);
                          setIsTreeMenuOpen(false);
                        }}
                      >
                        {localized.skillsViewer || "Skill Trees"}
                      </button>
                      <button
                        type="button"
                        className="block w-full rounded px-3 py-2 text-sm text-white hover:bg-gray-700"
                        onClick={() => {
                          window.api?.requestOpenTechTreesWindow();
                          setIsTreeMenuOpen(false);
                        }}
                      >
                        {localized.technologies || "Technologies"}
                      </button>
                    </div>
                  )}
                </>
              ) : canOpenSkillsWindow ? (
                <button
                  onClick={() => window.api?.requestOpenSkillsWindow(mods)}
                  className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
                  type="button"
                >
                  {localized.skillsViewer || "Skill Trees"}
                </button>
              ) : (
                <button
                  onClick={() => window.api?.requestOpenTechTreesWindow()}
                  className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
                  type="button"
                >
                  {localized.techTreesTab || "Tech Trees"}
                </button>
              )}
            </div>
          </div>
        )}

        <div className="mt-4">
          <div className="text-center mt-4">
            <button
              onClick={() => dispatch(setIsHelpOpen(true))}
              className="w-36 text-white bg-blue-700 hover:bg-blue-800 focus:ring-4 focus:ring-blue-300 font-medium rounded-lg text-sm px-5 py-2.5 mx-2 mb-2 m-auto dark:bg-transparent dark:hover:bg-gray-700 dark:border-gray-600 dark:border-2 focus:outline-hidden dark:focus:ring-gray-800"
              type="button"
            >
              {localized.faqAbbreviated}
            </button>
          </div>
        </div>
      </div>

      {isUpdateAvailable && (
        <div className={"dark fixed w-80 mx-auto inset-x-0 bottom-[1%] " + (isUpdateAvailable ? "" : "hidden")}>
          <UpdateNotification
            downloadURL={downloadURL}
            releaseNotesURL={releaseNotesURL}
            setIsUpdateAvailable={setIsUpdateAvailable}
          ></UpdateNotification>
        </div>
      )}
    </div>
  );
});

export default Sidebar;
