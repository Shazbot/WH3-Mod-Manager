import { describe, expect, it, vi } from "vitest";

import golden from "./fixtures/s24CampaignLoadGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildCampaignLoadFixture } from "./helpers/s24Freeze/campaignLoad";

// The poll loop runs against a virtual game folder (see helpers/s24Freeze/campaignLoad.ts).
vi.mock("../src/utility/logPaths", async () => ({
  listGameLogs: (await import("./helpers/s24Freeze/campaignLoadWorld")).virtualListGameLogs,
}));
vi.mock("node:fs", async () => {
  const actual = await vi.importActual<typeof import("node:fs")>("node:fs");
  const { virtualReadFile } = await import("./helpers/s24Freeze/campaignLoadWorld");
  const readFile = (async (path: string, ...rest: unknown[]) =>
    (await virtualReadFile(path, rest[0] as string)) ??
    (actual.promises.readFile as (...args: unknown[]) => Promise<unknown>)(
      path,
      ...rest,
    )) as typeof actual.promises.readFile;
  return { ...actual, default: actual, promises: { ...actual.promises, readFile } };
});

describe("S24 frozen campaign load timing", () => {
  it("matches the stored parse results and poll scenarios", async () => {
    const built = await buildCampaignLoadFixture();
    expect(built).toEqual(loadOrRegenerate("s24CampaignLoadGolden.json", built, golden));
  });
});
