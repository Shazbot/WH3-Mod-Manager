/**
 * What "Optimize game" is made of, in the order the dialog shows it. The ids are what `disabledGameOptimizations`
 * saves and match `GAME_OPTIMIZATIONS` in `native/crates/whmm-backend/src/launch_packs.rs`; those with
 * `offByDefault` are saved in `enabledGameOptimizations` instead, when the user turns them on. The other strings are
 * localization keys.
 */
import type en from "../locales/en/translation.json";

type TextKey = keyof typeof en;

export interface GameOptimization {
  id: string;
  group: "aiTurns" | "loading" | "saving" | "experimental";
  label: TextKey;
  description: TextKey;
  gain: TextKey;
  caveat?: TextKey;
  /** Details of the caveat, shown when hovering over it. */
  caveatTooltip?: TextKey;
  offByDefault?: true;
  /** The optimization that changes the same code of the game: while it is on, this one is left out of the launch. */
  replacedBy?: { id: string; note: TextKey };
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
    replacedBy: { id: "mimalloc", note: "gameOptReplacedByMimalloc" },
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
    id: "tradePrices",
    group: "aiTurns",
    label: "gameOptTradePrices",
    description: "gameOptTradePricesDescription",
    gain: "gameOptTradePricesGain",
  },
  {
    id: "listErase",
    group: "aiTurns",
    label: "gameOptListErase",
    description: "gameOptListEraseDescription",
    gain: "gameOptListEraseGain",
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
    caveatTooltip: "gameOptLightProbesCaveatTooltip",
  },
  {
    id: "diplomacyAll",
    group: "loading",
    label: "gameOptDiplomacyAll",
    description: "gameOptDiplomacyAllDescription",
    gain: "gameOptDiplomacyAllGain",
    caveat: "gameOptScriptSwitchOff",
  },
  {
    id: "saveAffinity",
    group: "saving",
    label: "gameOptSaveAffinity",
    description: "gameOptSaveAffinityDescription",
    gain: "gameOptSaveAffinityGain",
  },
  {
    id: "mimalloc",
    group: "experimental",
    label: "gameOptMimalloc",
    description: "gameOptMimallocDescription",
    gain: "gameOptMimallocGain",
    caveat: "gameOptMimallocCaveat",
    offByDefault: true,
  },
];

export const gameOptimizationGroups = [
  { group: "aiTurns", title: "gameOptimizationsAiTurns" },
  { group: "loading", title: "gameOptimizationsLoading" },
  { group: "saving", title: "gameOptimizationsSaving" },
  { group: "experimental", title: "gameOptimizationsExperimental" },
] as const;
