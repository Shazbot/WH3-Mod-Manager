import { describe, expect, it } from "vitest";
import {
  buildUnitViewerBuildArgs,
  isUnitViewerModelGone,
  UNIT_VIEWER_TABLE_NAMES,
  unitViewerCoreCacheRelativePath,
  unitViewerTablePathPrefixes,
} from "../../src/backend/unitViewer";

describe("unit viewer backend helpers", () => {
  const base = {
    game: "wh3",
    language: "en",
    schemaPath: "s.zst",
    dbPackPath: "db.pack",
    vanillaTablePackPaths: [],
    vanillaPackIndex: null,
    vanillaPackPaths: ["a.pack"],
    sortedMods: [{ path: "m1.pack", loadOrder: 2 }, { path: "m2.pack" }],
    cachePath: "c.bin",
    appVersion: "1.0.0",
  };

  it("builds the unit_viewer_build arguments with the mods reversed and no missing optionals", () => {
    const args = buildUnitViewerBuildArgs(base);
    // the backend takes the mods in the reverse of the sorted order (the first sorted mod wins)
    expect(args.mods).toEqual([{ path: "m2.pack" }, { path: "m1.pack", loadOrder: 2 }]);
    expect(args).not.toHaveProperty("vanillaLocCachePath");
    expect(buildUnitViewerBuildArgs({ ...base, vanillaLocCachePath: "l.bin" })).toMatchObject({
      vanillaLocCachePath: "l.bin",
    });
    expect(base.sortedMods[0].path).toBe("m1.pack");
  });

  it("keeps the core cache under the unit-viewer folder", () => {
    expect(unitViewerCoreCacheRelativePath("wh3").replaceAll("\\", "/")).toBe("unit-viewer/core-cache-wh3.bin");
  });

  it("lists the 45 tables as prefixes, adding what the resolver pulls in once", () => {
    expect(UNIT_VIEWER_TABLE_NAMES).toHaveLength(45);
    expect(new Set(UNIT_VIEWER_TABLE_NAMES).size).toBe(45);
    expect(unitViewerTablePathPrefixes()).toHaveLength(45);
    expect(unitViewerTablePathPrefixes()[0]).toBe("db\\main_units_tables\\");
    const extra = unitViewerTablePathPrefixes((table) =>
      table === "main_units_tables" ? [table, "land_units_tables", "x_tables"] : [table],
    );
    expect(extra).toHaveLength(46);
    expect(extra).toContain("db\\x_tables\\");
  });

  it("recognises the unit viewer model errors only", () => {
    expect(isUnitViewerModelGone(new Error(JSON.stringify({ code: "UNIT_VIEWER_MODEL_STALE", message: "x" })))).toBe(
      true,
    );
    expect(isUnitViewerModelGone(new Error(JSON.stringify({ code: "UNIT_VIEWER_MODEL_MISSING", message: "x" })))).toBe(
      true,
    );
    expect(isUnitViewerModelGone(new Error(JSON.stringify({ code: "TECH_MODEL_MISSING" })))).toBe(false);
    expect(isUnitViewerModelGone(new Error("plain"))).toBe(false);
  });
});
