import { describe, expect, it } from "vitest";
import {
  ANCILLARIES_TABLE_NAMES,
  ancillariesModelCacheRelativePath,
  buildAncillariesBuildArgs,
  isAncillariesModelGone,
} from "../../src/backend/ancillaries";

describe("ancillaries backend helpers", () => {
  const base = {
    game: "wh3",
    language: "en",
    schemaPath: "s.zst",
    dbPackPath: "db.pack",
    vanillaTablePackPaths: [],
    vanillaPackIndex: null,
    vanillaPackPaths: ["a.pack"],
    sortedMods: [{ path: "m1.pack", loadOrder: 2 }, { path: "m2.pack" }],
    cachePath: "ancillaries/core-cache-wh3.bin",
    appVersion: "1.0.0",
  };

  it("builds the ancillaries_build arguments with the mods reversed and no missing optionals", () => {
    const args = buildAncillariesBuildArgs(base);
    // the backend takes the mods in the reverse of the sorted order (the first sorted mod wins)
    expect(args.mods).toEqual([{ path: "m2.pack" }, { path: "m1.pack", loadOrder: 2 }]);
    expect(args).not.toHaveProperty("vanillaLocCachePath");
    expect(args).not.toHaveProperty("cacheOnly");
    expect(args.modelCachePath.replaceAll("\\", "/")).toBe("ancillaries/model-cache-wh3.bin");
    expect(buildAncillariesBuildArgs({ ...base, vanillaLocCachePath: "l.bin" })).toMatchObject({
      vanillaLocCachePath: "l.bin",
    });
    expect(buildAncillariesBuildArgs(base, true)).toMatchObject({ cacheOnly: true });
    expect(base.sortedMods[0].path).toBe("m1.pack");
  });

  it("keeps the model cache under the ancillaries folder", () => {
    expect(ancillariesModelCacheRelativePath("wh3").replaceAll("\\", "/")).toBe("ancillaries/model-cache-wh3.bin");
  });

  it("lists the 8 tables once (the prefixes the vanilla packs are chosen by are built in Rust)", () => {
    expect(ANCILLARIES_TABLE_NAMES).toHaveLength(8);
    expect(new Set(ANCILLARIES_TABLE_NAMES).size).toBe(8);
  });

  it("recognises the ancillaries model errors only", () => {
    expect(isAncillariesModelGone(new Error(JSON.stringify({ code: "ANCILLARIES_MODEL_STALE", message: "x" })))).toBe(
      true,
    );
    expect(isAncillariesModelGone(new Error(JSON.stringify({ code: "ANCILLARIES_MODEL_MISSING", message: "x" })))).toBe(
      true,
    );
    expect(isAncillariesModelGone(new Error(JSON.stringify({ code: "UNIT_VIEWER_MODEL_MISSING" })))).toBe(false);
    expect(isAncillariesModelGone(new Error("plain"))).toBe(false);
  });
});
