/**
 * What "Optimize game" is made of, in the order the dialog shows it. The ids are what `disabledGameOptimizations`
 * saves and match `GAME_OPTIMIZATIONS` in `native/crates/whmm-backend/src/launch_packs.rs`. The other strings are
 * localization keys.
 */
import type en from "../locales/en/translation.json";

type TextKey = keyof typeof en;

export interface GameOptimization {
  id: string;
  group: "aiTurns" | "loading" | "saving";
  label: TextKey;
  description: TextKey;
  gain: TextKey;
  caveat?: TextKey;
}

export const gameOptimizations: readonly GameOptimization[] = [
  {
    id: "fpCheck",
    group: "aiTurns",
    label: "gameOptFpCheck",
    description: "gameOptFpCheckDescription",
    gain: "gameOptFpCheckGain",
  },
  {
    id: "smallBlocks",
    group: "aiTurns",
    label: "gameOptSmallBlocks",
    description: "gameOptSmallBlocksDescription",
    gain: "gameOptSmallBlocksGain",
  },
  {
    id: "poolFree",
    group: "aiTurns",
    label: "gameOptPoolFree",
    description: "gameOptPoolFreeDescription",
    gain: "gameOptPoolFreeGain",
  },
  {
    id: "sortedLookup",
    group: "aiTurns",
    label: "gameOptSortedLookup",
    description: "gameOptSortedLookupDescription",
    gain: "gameOptSortedLookupGain",
  },
  {
    id: "textFilter",
    group: "aiTurns",
    label: "gameOptTextFilter",
    description: "gameOptTextFilterDescription",
    gain: "gameOptTextFilterGain",
  },
  {
    id: "textCompare",
    group: "aiTurns",
    label: "gameOptTextCompare",
    description: "gameOptTextCompareDescription",
    gain: "gameOptTextCompareGain",
  },
  {
    id: "followerChecks",
    group: "aiTurns",
    label: "gameOptFollowerChecks",
    description: "gameOptFollowerChecksDescription",
    gain: "gameOptFollowerChecksGain",
    caveat: "gameOptScriptSwitchOff",
  },
  {
    id: "initiativeChecks",
    group: "aiTurns",
    label: "gameOptInitiativeChecks",
    description: "gameOptInitiativeChecksDescription",
    gain: "gameOptInitiativeChecksGain",
    caveat: "gameOptScriptSwitchOff",
  },
  {
    id: "diplomacyContacts",
    group: "aiTurns",
    label: "gameOptDiplomacyContacts",
    description: "gameOptDiplomacyContactsDescription",
    gain: "gameOptDiplomacyContactsGain",
    caveat: "gameOptScriptSwitchOff",
  },
  {
    id: "readAhead",
    group: "loading",
    label: "gameOptReadAhead",
    description: "gameOptReadAheadDescription",
    gain: "gameOptReadAheadGain",
    caveat: "gameOptReadAheadCaveat",
  },
  {
    id: "fileMapping",
    group: "loading",
    label: "gameOptFileMapping",
    description: "gameOptFileMappingDescription",
    gain: "gameOptFileMappingGain",
  },
  {
    id: "listSearches",
    group: "loading",
    label: "gameOptListSearches",
    description: "gameOptListSearchesDescription",
    gain: "gameOptListSearchesGain",
  },
  {
    id: "unpacking",
    group: "loading",
    label: "gameOptUnpacking",
    description: "gameOptUnpackingDescription",
    gain: "gameOptUnpackingGain",
  },
  {
    id: "memorySteps",
    group: "loading",
    label: "gameOptMemorySteps",
    description: "gameOptMemoryStepsDescription",
    gain: "gameOptMemoryStepsGain",
    caveat: "gameOptMemoryStepsCaveat",
  },
  {
    id: "lightProbes",
    group: "loading",
    label: "gameOptLightProbes",
    description: "gameOptLightProbesDescription",
    gain: "gameOptLightProbesGain",
    caveat: "gameOptLightProbesCaveat",
  },
  {
    id: "saveAffinity",
    group: "saving",
    label: "gameOptSaveAffinity",
    description: "gameOptSaveAffinityDescription",
    gain: "gameOptSaveAffinityGain",
  },
];

export const gameOptimizationGroups = [
  { group: "aiTurns", title: "gameOptimizationsAiTurns" },
  { group: "loading", title: "gameOptimizationsLoading" },
  { group: "saving", title: "gameOptimizationsSaving" },
] as const;
