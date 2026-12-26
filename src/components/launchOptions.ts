import {
  toggleIsFasterCampaignLoadingEnabled,
  toggleIsLowDetailAssetsEnabled,
  toggleIsNativeLoggingEnabled,
} from "../appSlice";

/**
 * The launch options that explain themselves with a tooltip, in the order shown by both the Options drawer and the
 * Play button's menu. The keys under `label` and `description` are localization keys.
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
] as const;
