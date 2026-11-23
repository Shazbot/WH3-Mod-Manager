// Forked by writeCampaignSave (webpack entry "campaignSaveWriteWorker"). Decompressing, editing and recompressing a
// ~126 MB save takes tens of seconds; the Rust port does the work (there is no TypeScript fallback).
import { writeCampaignSaveEdits } from "./campaignSaveNative";
import type { CampaignSaveWriteWorkerRequest, CampaignSaveWriteWorkerResponse } from "./campaignSaveTypes";

process.once("message", async (request: CampaignSaveWriteWorkerRequest) => {
  let response: CampaignSaveWriteWorkerResponse;
  try {
    response = { ok: true, ...(await writeCampaignSaveEdits(request.sourcePath, request.outputPath, request.edits)) };
  } catch (error) {
    response = { ok: false, error: error instanceof Error ? error.message : String(error) };
  }
  process.send?.(response, () => process.exit(0));
});
