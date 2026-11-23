// Forked by readCampaignSaveMap (webpack entry "campaignSaveWorker"). A save decompresses to ~126 MB and takes a few
// seconds to walk, which would block the main process. The Rust port does the work (there is no TypeScript fallback).
import { readCampaignSaveState } from "./campaignSaveNative";
import type { CampaignSaveWorkerRequest, CampaignSaveWorkerResponse } from "./campaignSaveTypes";

process.once("message", async (request: CampaignSaveWorkerRequest) => {
  let response: CampaignSaveWorkerResponse;
  try {
    response = { ok: true, ...(await readCampaignSaveState(request.filePath, request.resourceBySlotTemplate)) };
  } catch (error) {
    response = { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
  process.send?.(response, () => process.exit(0));
});
