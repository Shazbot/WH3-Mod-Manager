import { describe, expect, it } from "vitest";
import { buildTechBuildArgs, isTechModelGone, TECH_TABLE_NAMES, techTablePathPrefixes } from "../../src/backend/tech";

describe("tech backend helpers", () => {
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
    useEnglishLocalizations: true,
  };

  it("builds the tech_build arguments with the English flag and no missing optionals", () => {
    const args = buildTechBuildArgs(base);
    expect(args.useEnglishLocalizations).toBe(true);
    // the backend takes the mods in the reverse of the sorted order
    expect(args.mods).toEqual([{ path: "m2.pack" }, { path: "m1.pack", loadOrder: 2 }]);
    expect(args).not.toHaveProperty("vanillaLocCachePath");
    expect(buildTechBuildArgs({ ...base, useEnglishLocalizations: false, vanillaLocCachePath: "l.bin" })).toMatchObject(
      {
        useEnglishLocalizations: false,
        vanillaLocCachePath: "l.bin",
      },
    );
  });

  it("lists the ten tables as prefixes, adding what the resolver pulls in once", () => {
    expect(TECH_TABLE_NAMES).toHaveLength(10);
    expect(techTablePathPrefixes()).toHaveLength(10);
    expect(techTablePathPrefixes()[0]).toBe("db\\technology_node_sets_tables\\");
    const extra = techTablePathPrefixes((table) =>
      table === "technologies_tables" ? [table, "effects_tables", "x_tables"] : [table],
    );
    expect(extra).toHaveLength(11);
    expect(extra).toContain("db\\x_tables\\");
  });

  it("recognises the tech model errors only", () => {
    expect(isTechModelGone(new Error(JSON.stringify({ code: "TECH_MODEL_STALE", message: "x" })))).toBe(true);
    expect(isTechModelGone(new Error(JSON.stringify({ code: "TECH_MODEL_MISSING", message: "x" })))).toBe(true);
    expect(isTechModelGone(new Error(JSON.stringify({ code: "SKILLS_MODEL_MISSING" })))).toBe(false);
    expect(isTechModelGone(new Error("plain"))).toBe(false);
  });
});
