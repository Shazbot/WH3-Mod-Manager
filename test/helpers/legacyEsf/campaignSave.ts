// Frozen TypeScript logic around the campaign save read (S22-0, HEAD d45b13fa): how the main process turned the
// native read JSON into the IPC reply (`src/esfMap/campaignSaveNative.ts` `readCampaignSaveState`) and how
// `readSaveForMap` built the slot template map (`src/backend/esfMap.ts` `slotTemplateResourceMap`). Do not edit.

/** `JSON.parse` of the native string, then `JSON.stringify({ regions, faction_to_chars })` (JS number formatting). */
export const legacyReadReply = (nativeJson: string) => {
  const state = JSON.parse(nativeJson) as {
    campaignKey: string | null;
    regions: unknown;
    faction_to_chars: unknown;
    warnings: string[];
  };
  return {
    campaignKey: state.campaignKey,
    text: JSON.stringify({ regions: state.regions, faction_to_chars: state.faction_to_chars }),
    warnings: state.warnings,
  };
};

export const legacySlotTemplateResourceMap = (
  resources: ReadonlyArray<{ key: string; resource: string }>,
): Record<string, string> =>
  Object.fromEntries(
    resources.filter((row) => row.key && row.resource).map((row) => [row.key.toLowerCase(), row.resource]),
  );

/** The native functions the workers called (typed here so the helper outlives their removal from the loader types). */
export interface LegacyEsfSaveBinding {
  readCampaignStateFile: (path: string, resourcesJson: string | null) => Promise<string>;
  applyCampaignEditsFile: (input: string, output: string, editsJson: string) => Promise<string>;
}
