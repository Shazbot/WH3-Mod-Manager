import { describe, expect, it } from "vitest";
import { hasEnabledMixer } from "../src/mixerStartpos/mixerPack";

describe("hasEnabledMixer", () => {
  it("matches the Mixer pack name case-insensitively", () => {
    expect(hasEnabledMixer([{ name: "x.pack" }, { name: "!B_Mixer.pack" }])).toBe(true);
    expect(hasEnabledMixer([{ name: "x.pack" }])).toBe(false);
  });
});
