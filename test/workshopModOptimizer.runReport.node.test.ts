import { describe, expect, it } from "vitest";

import { totalOptimizerRun, type OptimizerRunReport } from "../src/workshopModOptimizer/runReport";

const mod = (name: string, status: OptimizerRunReport["mods"][number]["status"]) => ({ name, packName: name, status });

describe("optimizer run report", () => {
  it("totals the mods by status and their savings", () => {
    const report: OptimizerRunReport = {
      version: 1,
      createdAt: 0,
      game: "wh3",
      mods: [
        { ...mod("a.pack", "optimized"), sourceBytes: 1000, outputBytes: 400, drawCallsEliminated: 12 },
        { ...mod("b.pack", "alreadyOptimal"), sourceBytes: 100, outputBytes: 100, drawCallsEliminated: 0 },
        mod("c.pack", "failed"),
        mod("d.pack", "skipped"),
        mod("e.pack", "skipped"),
        mod("f.pack", "skipped"),
      ],
    };
    expect(totalOptimizerRun(report)).toMatchObject({
      optimized: 1,
      alreadyOptimal: 1,
      failed: 1,
      skipped: 3,
      sourceBytes: 1100,
      outputBytes: 500,
      savedBytes: 600,
      drawCallsEliminated: 12,
    });
  });
});
