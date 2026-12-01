import { requireNativeBinding } from "../native/loader";
import type { CampaignSaveEdits } from "./campaignSaveTypes";

/** What `campaignSaveWorker` answers with, minus `ok`. */
export interface CampaignSaveReadResult {
  campaignKey: string | null;
  /** `JSON.stringify({ regions, faction_to_chars })`. */
  text: string;
  warnings: string[];
}

/** What `campaignSaveWriteWorker` answers with, minus `ok`. */
export interface CampaignSaveWriteResult {
  applied: string[];
  skipped: string[];
}

/**
 * Extracts the campaign state of a save or startpos with the Rust port (`native/crates/whmm-esf`). Throws when the
 * native addon is unavailable.
 */
export const readCampaignSaveState = async (
  filePath: string,
  resourceBySlotTemplate: Record<string, string> | undefined,
): Promise<CampaignSaveReadResult> => {
  const binding = requireNativeBinding("Reading a campaign save");
  const state = JSON.parse(
    await binding.readCampaignStateFile(
      filePath,
      resourceBySlotTemplate ? JSON.stringify(resourceBySlotTemplate) : null,
    ),
  ) as { campaignKey: string | null; regions: unknown; faction_to_chars: unknown; warnings: string[] };
  return {
    campaignKey: state.campaignKey,
    text: JSON.stringify({ regions: state.regions, faction_to_chars: state.faction_to_chars }),
    warnings: state.warnings,
  };
};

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

/** Applies the edits to the save at `sourcePath` and writes `outputPath` with the Rust port. Throws when the addon is unavailable. */
export const writeCampaignSaveEdits = async (
  sourcePath: string,
  outputPath: string,
  edits: CampaignSaveEdits,
): Promise<CampaignSaveWriteResult> => {
  const binding = requireNativeBinding("Writing a campaign save");
  return JSON.parse(
    await binding.applyCampaignEditsFile(sourcePath, outputPath, campaignEditsToJson(edits)),
  ) as CampaignSaveWriteResult;
};
