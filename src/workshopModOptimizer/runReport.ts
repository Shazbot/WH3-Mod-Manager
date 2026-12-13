/**
 * The per-mod result of the latest launch that ran "Optimize mods", for the results report. Built from
 * what the optimizer already knows (the staging outcomes, the host's savings summary and the skip
 * reasons the launch log uses); the window only formats it. Kept as plain JSON so it survives restarts.
 */
export type OptimizerRunSkipReason =
  | "noVisualAssets"
  | "dataFolder"
  | "notStaged"
  | "userSkipped"
  | "hostUnavailable"
  | "previouslyFailed";

export type OptimizerRunModStatus = "optimized" | "alreadyOptimal" | "skipped" | "failed";

export interface OptimizerRunModEntry {
  /** The mod's name as shown in the mod list. */
  name: string;
  packName: string;
  status: OptimizerRunModStatus;
  skipReason?: OptimizerRunSkipReason;
  failureMessage?: string;
  /** The result was reused from an earlier run or made in the background, not made during this launch. */
  reused?: boolean;
  /** Bytes; absent when the optimizer did not report them (skipped or failed mods, older cached results). */
  sourceBytes?: number;
  outputBytes?: number;
  textureBytesSaved?: number;
  drawCallsEliminated?: number;
  mergedModelsGenerated?: number;
}

export interface OptimizerRunReport {
  version: 1;
  /** Epoch milliseconds. */
  createdAt: number;
  game: string;
  mods: OptimizerRunModEntry[];
}

export interface OptimizerRunTotals {
  optimized: number;
  alreadyOptimal: number;
  skipped: number;
  failed: number;
  sourceBytes: number;
  outputBytes: number;
  savedBytes: number;
  drawCallsEliminated: number;
}

export const totalOptimizerRun = (
  report: OptimizerRunReport,
): OptimizerRunTotals => {
  const totals: OptimizerRunTotals = {
    optimized: 0,
    alreadyOptimal: 0,
    skipped: 0,
    failed: 0,
    sourceBytes: 0,
    outputBytes: 0,
    savedBytes: 0,
    drawCallsEliminated: 0,
  };
  for (const mod of report.mods) {
    totals[mod.status] += 1;
    if (mod.sourceBytes === undefined || mod.outputBytes === undefined) continue;
    totals.sourceBytes += mod.sourceBytes;
    totals.outputBytes += mod.outputBytes;
    totals.savedBytes += Math.max(0, mod.sourceBytes - mod.outputBytes);
    totals.drawCallsEliminated += Math.max(0, mod.drawCallsEliminated ?? 0);
  }
  return totals;
};
