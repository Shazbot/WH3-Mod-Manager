import {
  toggleIsFasterCampaignLoadingEnabled,
  toggleIsLowDetailAssetsEnabled,
  toggleIsLowDetailModAssetsEnabled,
  toggleIsLowDetailSkipDataModsEnabled,
  toggleIsNativeLoggingEnabled,
} from "../appSlice";

/**
 * The launch options that explain themselves with a tooltip, in the order shown by both the Options drawer and the
 * Play button's menu. The keys under `label` and `description` are localization keys. A sub-option follows its `parent`
 * and is indented one step (`level`) further; it is disabled while the option named by `requires` is off.
 */
export const describedLaunchOptions = [
  {
    option: "NativeLogging",
    stateKey: "isNativeLoggingEnabled",
    toggle: toggleIsNativeLoggingEnabled,
    label: "nativeLogging",
    description: "nativeLoggingTooltip",
  },
  {
    option: "FasterCampaignLoading",
    stateKey: "isFasterCampaignLoadingEnabled",
    toggle: toggleIsFasterCampaignLoadingEnabled,
    label: "fasterCampaignLoading",
    description: "fasterCampaignLoadingTooltip",
  },
  {
    option: "LowDetailAssets",
    stateKey: "isLowDetailAssetsEnabled",
    toggle: toggleIsLowDetailAssetsEnabled,
    label: "lowDetailAssets",
    description: "lowDetailAssetsTooltip",
  },
  {
    option: "LowDetailModAssets",
    parent: "LowDetailAssets",
    level: 1,
    requires: "isLowDetailAssetsEnabled",
    stateKey: "isLowDetailModAssetsEnabled",
    toggle: toggleIsLowDetailModAssetsEnabled,
    label: "lowDetailModAssets",
    description: "lowDetailModAssetsTooltip",
  },
  {
    option: "LowDetailSkipDataMods",
    // shown under the mods option, but it also keeps the game's own assets sharp, so it only needs the main one
    parent: "LowDetailAssets",
    level: 2,
    requires: "isLowDetailAssetsEnabled",
    stateKey: "isLowDetailSkipDataModsEnabled",
    toggle: toggleIsLowDetailSkipDataModsEnabled,
    label: "lowDetailSkipDataMods",
    description: "lowDetailSkipDataModsTooltip",
  },
] as const;

/** The options of `supported`, a sub-option wherever its parent is. */
export const launchOptionsFor = (supported: readonly string[]) =>
  describedLaunchOptions.filter((entry) => supported.includes("parent" in entry ? entry.parent : entry.option));
