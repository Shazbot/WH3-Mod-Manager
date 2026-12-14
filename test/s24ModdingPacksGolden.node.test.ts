import { describe, expect, it } from "vitest";

import golden from "./fixtures/s24ModdingPacksGolden.json";
import { loadOrRegenerate } from "./helpers/s24Freeze/common";
import { buildModdingPacksFixture } from "./helpers/s24Freeze/moddingPacks";

// Pack reading/writing goes through the native addon: with WHMM_NATIVE=off there is nothing to freeze.
describe.skipIf(process.env["WHMM_NATIVE"] === "off")("S24 frozen modding folder packs", () => {
  it("matches the stored pack names, bytes, entries, replacements and errors", async () => {
    const built = await buildModdingPacksFixture();
    expect(built).toEqual(loadOrRegenerate("s24ModdingPacksGolden.json", built, golden));
  }, 120_000);
});
