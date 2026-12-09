import { describe, expect, it } from "vitest";
import { pickStandingClip } from "../src/visuals/twAnimBin";

describe("standing clip selection", () => {
  it("prefers crew idles, then stand idles, and skips excluded clips", () => {
    expect(
      pickStandingClip([
        "a\\death\\stand_idle_dead.anim",
        "a\\stand\\hu1_stand_idle_01.anim",
        "a\\hu1_crew_stand_idle.anim",
      ]),
    ).toBe("a\\hu1_crew_stand_idle.anim");
    expect(pickStandingClip(["a\\stand\\hu1_stand_idle_01.anim", "a\\walk.anim"])).toBe(
      "a\\stand\\hu1_stand_idle_01.anim",
    );
    expect(pickStandingClip(["a\\walk.anim"])).toBeUndefined();
  });
});
