import { describe, expect, it } from "vitest";

import { createModFilterMatcher, getFilteredMods } from "../src/modSortingHelpers";
import { getModFilterSummary, getShownModsToggle } from "../src/utility/frontend/modListFilter";

const createMod = (name: string, isEnabled = false, overrides: Partial<Mod> = {}): Mod =>
  ({ name: `${name}.pack`, humanName: "", author: "", isEnabled, ...overrides }) as Mod;

const getMarked = (filter: string, text: string) =>
  createModFilterMatcher(filter)
    .getRanges(text)
    .map(([start, end]) => text.slice(start, end));

describe("createModFilterMatcher", () => {
  it("marks every case-insensitive substring match", () => {
    expect(getMarked("emp", "Empire of the EMPeror")).toEqual(["Emp", "EMP"]);
    expect(createModFilterMatcher("emp").getRanges("Bretonnia")).toEqual([]);
  });

  it("marks regex matches", () => {
    expect(getMarked("/e.p|of/", "Empire of Emp")).toEqual(["Emp", "of", "Emp"]);
  });

  it("marks the substring an invalid regex falls back to", () => {
    expect(getMarked("/alpha(/", "Alpha( and alpha(")).toEqual(["Alpha(", "alpha("]);
  });

  it("matches but marks nothing for zero-length regex matches", () => {
    for (const filter of ["//", "/^/", "/x*/", "/(?=a)/"]) {
      expect(createModFilterMatcher(filter).matches("banana")).toBe(true);
      expect(getMarked(filter, "banana")).toEqual([]);
    }
    expect(getMarked("/a*/", "banana")).toEqual(["a", "a", "a"]);
  });

  it("keeps offsets right past a character that lowercases to two code units", () => {
    expect(getMarked("mod", "\u0130 Mod")).toEqual(["Mod"]);
  });
});

describe("getFilteredMods", () => {
  it("matches titles and authors with their entities decoded, as the rows show them", () => {
    const mods = [createMod("a", false, { humanName: "Bretonnia &amp; Co", author: "Tom &amp; Jo" })];

    expect(getFilteredMods(mods, "a & c", false)).toHaveLength(1);
    expect(getFilteredMods(mods, "m & j", true)).toHaveLength(1);
    expect(getFilteredMods(mods, "m & j", false)).toHaveLength(0);
  });
});

describe("getModFilterSummary", () => {
  it("counts each mod once across lists, and the enabled ones the filter removed", () => {
    const shown = createMod("shown", true);
    const hiddenEnabled = createMod("hidden-enabled", true);
    const hiddenDisabled = createMod("hidden-disabled");

    const summary = getModFilterSummary(
      [[shown, hiddenDisabled], [hiddenEnabled], [shown]],
      [[shown], [shown]],
      (mod) => mod.isEnabled,
    );

    expect(summary).toEqual({ shownMods: [shown], total: 3, enabledHidden: 1 });
  });
});

describe("getShownModsToggle", () => {
  const isLocked = (mod: Mod) => mod.name === "locked.pack";
  const toggled = (mods: Mod[]) =>
    getShownModsToggle(mods, isLocked).map(({ mod, isEnabled }) => [mod.name, isEnabled]);

  it("disables the shown mods when any of them is enabled, leaving locked ones on", () => {
    expect(toggled([createMod("locked", true), createMod("on", true), createMod("off")])).toEqual([
      ["on.pack", false],
      ["off.pack", false],
    ]);
  });

  it("enables the shown mods when only locked ones are on", () => {
    expect(toggled([createMod("locked", true), createMod("off")])).toEqual([["off.pack", true]]);
  });

  it("does nothing when nothing is shown", () => {
    expect(toggled([])).toEqual([]);
  });
});
