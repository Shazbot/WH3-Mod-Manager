// Forked by getTrimmedMixerStartpos (webpack entry "mixerStartposWorker"). Faction removal runs in the Rust port
// (src/native); it is kept off the main process because it still reads and rewrites a ~100 MB file.
import { removeStartposFactions } from "./removal";
import type { MixerStartposWorkerRequest, MixerStartposWorkerResponse } from "./types";

process.once("message", async (request: MixerStartposWorkerRequest) => {
  let response: MixerStartposWorkerResponse;
  try {
    const { removedCount, keptRegionOwners } = await removeStartposFactions(request);
    response = { ok: true, removedCount, keptRegionOwners };
  } catch (error) {
    response = { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
  process.send?.(response, () => process.exit(0));
});
