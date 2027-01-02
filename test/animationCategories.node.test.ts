import { describe, expect, it } from "vitest";

import {
  findMatchingAnimation,
  formatAnimationSlot,
  getAnimationClipKey,
  getAnimationPrefetchOrder,
  listBinAnimations,
  type BinAnimationEntry,
} from "../src/visuals/animationCategories";

const entry = (slot: string, category: BinAnimationEntry["category"], path: string, metadataPath?: string) => ({
  slot,
  category,
  path,
  metadataPath,
});

describe("animation categories", () => {
  it("lists categories in display order and a clip once per category", () => {
    const listed = listBinAnimations(
      [
        entry("STAND", "idle", "a\\stand.anim", "m_stand"),
        entry("STAND_IDLE_1", "idle", "a\\Stand.anim", "m_idle"),
        entry("ATTACK_1", "melee", "a\\hit.anim"),
        entry("ATTACK_2", "melee", "a\\hit.anim"),
        entry("COMBAT_1", "duels", "a\\hit.anim"),
        entry("WALK_1", "movement", "a\\walk.anim"),
        entry("HAND_POSE_GRIP", "hidden", "a\\grip.anim"),
      ],
      { path: "a/stand.anim", metadataPath: "m_idle" },
    );
    expect(listed.map(({ category, slot }) => [category, slot])).toEqual([
      ["idle", "STAND"],
      ["movement", "WALK_1"],
      ["melee", "ATTACK_1"],
      ["duels", "COMBAT_1"],
    ]);
    // The standing clip keeps the standing entry's metadata.
    expect(listed[0].metadataPath).toBe("m_idle");
  });

  it("formats slot names", () => {
    expect(formatAnimationSlot("ATTACK_1")).toBe("Attack 1");
    expect(formatAnimationSlot("RIDER_STAND_IDLE_2")).toBe("Rider stand idle 2");
  });

  it("finds the same animation in another list", () => {
    const option = (path: string, fragmentPath?: string, metadataPath?: string) => ({
      path,
      reference: path ? { path, fragmentPath, metadataPath } : undefined,
    });
    const none = option("");
    const options = [none, option("a/x.anim", "f/other.bin"), option("a/x.anim", "f/t.bin", "m1")];
    expect(findMatchingAnimation(options, { path: "A\\x.anim", fragmentPath: "f\\t.bin" })).toBe(options[2]);
    expect(findMatchingAnimation(options, { path: "a/x.anim", fragmentPath: "f/none.bin" })).toBe(options[1]);
    expect(findMatchingAnimation(options, { path: "" })).toBe(none);
    expect(findMatchingAnimation(options, { path: "a/y.anim" })).toBeUndefined();
  });

  it("prefetches each clip once with duels last", () => {
    const clipKey = (path: string) => getAnimationClipKey({ path });
    expect(clipKey("A\\x.anim")).toBe(clipKey("a/x.anim"));
    expect(
      getAnimationPrefetchOrder([
        { clipKey: "" },
        { clipKey: "idle", category: "idle" },
        { clipKey: "duel", category: "duels" },
        { clipKey: "idle", category: "other" },
        { clipKey: "dead", category: "deaths" },
      ]),
    ).toEqual(["idle", "dead", "duel"]);
  });
});
