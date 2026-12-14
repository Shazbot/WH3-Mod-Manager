import { describe, expect, it } from "vitest";

import golden from "./fixtures/s24PackImportPlanGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildPackImportPlanFixture } from "./helpers/s24Freeze/packImportPlan";

describe("S24 frozen pack import planning", () => {
  it("matches the stored file and folder plans, head sniffing and errors", async () => {
    const built = await buildPackImportPlanFixture();
    expect(built).toEqual(loadOrRegenerate("s24PackImportPlanGolden.json", built, golden));
  });
});
