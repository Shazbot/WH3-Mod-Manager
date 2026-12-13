import { describe, expect, it } from "vitest";

import reportGolden from "./fixtures/s23OptimizerReportGolden.json";
import statusGolden from "./fixtures/s23OptimizerStatusGolden.json";
import { buildReportFixtures } from "./helpers/legacyOptimizerBackground/reportFixtures";
import { buildStatusSequences } from "./helpers/legacyOptimizerBackground/statusFixtures";

describe("S23 frozen optimizer behavior", () => {
  it("publishes the same status, job and log sequences", async () => {
    expect(await buildStatusSequences()).toEqual(statusGolden);
  });

  it.skipIf(process.platform !== "win32")(
    "matches report bytes, logs, storage and folder selection on Windows",
    async () => {
      expect(await buildReportFixtures()).toEqual(reportGolden);
    },
  );
});
