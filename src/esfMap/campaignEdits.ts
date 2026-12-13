import type { CampaignSaveEdits } from "./campaignSaveTypes";

/**
 * `edits` as the JSON the Rust port reads. `JSON.stringify` alone would turn `undefined` ownership targets into missing
 * keys (TypeScript treats them like `null`) and non-finite numbers into `null` (TypeScript keeps them as numbers); those
 * become `null` / the number's string, which the port coerces the same way.
 */
export const campaignEditsToJson = (edits: CampaignSaveEdits): string =>
  JSON.stringify(
    edits.ownership
      ? {
          ...edits,
          ownership: Object.fromEntries(Object.entries(edits.ownership).map(([key, owner]) => [key, owner ?? null])),
        }
      : edits,
    (_key, value) => (typeof value === "number" && !Number.isFinite(value) ? String(value) : value),
  );
