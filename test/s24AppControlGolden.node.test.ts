import { describe, expect, it, vi } from "vitest";

import golden from "./fixtures/s24AppControlGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildAppControlFixture } from "./helpers/s24Freeze/appControl";

// Fakes live in appControlWorld.ts (no src imports, so the factories cannot deadlock on their own mocks).
vi.mock("electron", async () => (await import("./helpers/s24Freeze/appControlWorld")).electronModule);
vi.mock(
  "../src/utility/gameProcess",
  async () => (await import("./helpers/s24Freeze/appControlWorld")).gameProcessModule,
);
vi.mock(
  "../src/appControl/campaignLoadTiming",
  async () => (await import("./helpers/s24Freeze/appControlWorld")).campaignModule,
);
vi.mock("node:net", async () => {
  const { netModule } = await import("./helpers/s24Freeze/appControlWorld");
  return { ...netModule, default: netModule };
});

describe("S24 frozen app control behavior", () => {
  it("matches the stored protocol, gate, stop, launch, campaign and startup results", async () => {
    const built = await buildAppControlFixture();
    expect(built).toEqual(loadOrRegenerate("s24AppControlGolden.json", built, golden));
  }, 120_000);
});
