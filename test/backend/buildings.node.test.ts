import { describe, expect, it } from "vitest";
import { BUILDINGS_TABLES } from "../../src/buildingsData/data";
import {
  buildBuildingsBuildArgs,
  buildingsCoreCacheRelativePath,
  buildingsTablePathPrefixes,
  isBuildingsModelGone,
} from "../../src/backend/buildings";

describe("buildings backend helpers", () => {
  const base = {
    game: "wh3",
    language: "en",
    schemaPath: "s.zst",
    dbPackPath: "db.pack",
    vanillaTablePackPaths: [],
    vanillaPackIndex: null,
    vanillaPackPaths: ["a.pack", "ui2.pack"],
    sortedMods: [{ path: "m1.pack", loadOrder: 2 }, { path: "m2.pack" }],
    cachePath: "buildings/core-cache-wh3.bin",
    appVersion: "1.0.0",
  };
  const startpos = { dataFolder: "K:\\game\\data", cachePath: "startpos-slot-templates.bin" };

  it("builds the buildings_build arguments with the mods reversed, the startpos source and no missing optionals", () => {
    const args = buildBuildingsBuildArgs(base, startpos);
    // the backend takes the mods in the reverse of the sorted order (the first sorted mod wins)
    expect(args.mods).toEqual([{ path: "m2.pack" }, { path: "m1.pack", loadOrder: 2 }]);
    // the backend reads the startpos rows itself (S3e): none are sent
    expect(args).not.toHaveProperty("startposSlotTemplateRows");
    expect(args).toMatchObject({
      dataFolder: "K:\\game\\data",
      startposSlotTemplateCachePath: "startpos-slot-templates.bin",
    });
    expect(args.vanillaPackPaths).toEqual(["a.pack", "ui2.pack"]);
    expect(args).not.toHaveProperty("cacheOnly");
    expect(args.modelCachePath.replaceAll("\\", "/")).toBe("buildings/model-cache-wh3.bin");
    expect(buildBuildingsBuildArgs(base, startpos, true)).toMatchObject({ cacheOnly: true });
    expect(base.sortedMods[0].path).toBe("m1.pack");
  });

  it("keeps the core cache under the buildings folder", () => {
    expect(buildingsCoreCacheRelativePath("wh3").replaceAll("\\", "/")).toBe("buildings/core-cache-wh3.bin");
  });

  it("lists every buildings table as a prefix, adding what the resolver pulls in once", () => {
    expect(buildingsTablePathPrefixes()).toHaveLength(BUILDINGS_TABLES.length);
    expect(buildingsTablePathPrefixes()[0]).toBe(`db\\${BUILDINGS_TABLES[0]}\\`);
    const extra = buildingsTablePathPrefixes((table) =>
      table === BUILDINGS_TABLES[0] ? [table, BUILDINGS_TABLES[1], "x_tables"] : [table],
    );
    expect(extra).toHaveLength(BUILDINGS_TABLES.length + 1);
    expect(extra).toContain("db\\x_tables\\");
  });

  it("recognises the buildings model errors only", () => {
    expect(isBuildingsModelGone(new Error(JSON.stringify({ code: "BUILDINGS_MODEL_STALE", message: "x" })))).toBe(true);
    expect(isBuildingsModelGone(new Error(JSON.stringify({ code: "BUILDINGS_MODEL_MISSING", message: "x" })))).toBe(
      true,
    );
    expect(isBuildingsModelGone(new Error(JSON.stringify({ code: "ANCILLARIES_MODEL_MISSING" })))).toBe(false);
    expect(isBuildingsModelGone(new Error("plain"))).toBe(false);
  });
});
