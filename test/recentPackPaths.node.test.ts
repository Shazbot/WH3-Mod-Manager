import { describe, expect, it } from "vitest";

import { getVisibleRecentPackCount, MAX_RECENT_PACKS, sanitizeRecentPackPaths } from "../src/utility/recentPackPaths";

describe("recent pack paths", () => {
  it("keeps the newest twenty physical non-vanilla packs", () => {
    const paths = Array.from({ length: 21 }, (_, index) => `/mods/pack-${index}.pack`);

    expect(sanitizeRecentPackPaths(paths, ["db.pack"])).toEqual(paths.slice(0, 20));
    expect(sanitizeRecentPackPaths(["C:\\game\\data\\db.pack"], ["db.pack"])).toEqual([]);
    expect(sanitizeRecentPackPaths(["memory://new-pack"], ["db.pack"])).toEqual([]);
    expect(MAX_RECENT_PACKS).toBe(20);
  });

  it("deduplicates paths without caring about slash direction or case", () => {
    expect(sanitizeRecentPackPaths(["c:/mods/example.pack", "C:\\Mods\\Example.pack", "C:\\mods\\other.pack"])).toEqual(
      ["c:/mods/example.pack", "C:\\mods\\other.pack"],
    );
  });

  it("sanitizes malformed persisted entries", () => {
    expect(
      sanitizeRecentPackPaths(
        ["", null, " memory://draft", "/mods/data.pack", "/mods/valid.pack", "/mods/VALID.PACK"],
        ["data.pack"],
      ),
    ).toEqual(["/mods/valid.pack"]);
  });

  it("limits the visible rows to the height available below the menu", () => {
    expect(getVisibleRecentPackCount(800, 36)).toBe(20);
    expect(getVisibleRecentPackCount(100, 36)).toBe(2);
    expect(getVisibleRecentPackCount(20, 36)).toBe(0);
  });
});
