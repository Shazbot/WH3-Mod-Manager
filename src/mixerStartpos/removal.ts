import { requireNativeBinding } from "../native/loader";
import type { MixerStartposWorkerRequest } from "./types";

export interface StartposRemovalResult {
  removedCount: number;
  keptRegionOwners: string[];
}

/**
 * Removes the keys from the startpos at `request.inputPath` and writes `request.outputPath` with the Rust port
 * (`native/crates/whmm-esf`). Throws when the native addon is unavailable.
 */
export const removeStartposFactions = async (request: MixerStartposWorkerRequest): Promise<StartposRemovalResult> => {
  const binding = requireNativeBinding("Removing factions from the startpos");
  const report = await binding.removeFactionsFromStartposFile(request.inputPath, request.outputPath, request.keys, {
    keepRegionOwners: true,
  });
  return { removedCount: report.removedKeys.length, keptRegionOwners: report.keptRegionOwners };
};
