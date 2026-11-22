// Forked by getTrimmedMixerStartpos (webpack entry "mixerStartposWorker"). The TypeScript edit peaks around 3.2 GB,
// so it cannot run in the main process or a renderer; the Rust port (src/native) is used when it is available.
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
