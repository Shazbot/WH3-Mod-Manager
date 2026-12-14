import { describe, expect, it } from "vitest";

import golden from "./fixtures/s24LogPathsGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildLogPathsFixture } from "./helpers/s24Freeze/logPaths";

describe("S24 frozen game log path behavior", () => {
  it("matches the stored filename filter, timestamp, environment, listing and latest-log results", async () => {
    const built = await buildLogPathsFixture();
    expect(built).toEqual(loadOrRegenerate("s24LogPathsGolden.json", built, golden));
  });
});
