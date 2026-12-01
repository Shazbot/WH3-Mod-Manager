import { describe, expect, it } from "vitest";
import {
  SKILLS_TABLE_NAMES,
  backendErrorCode,
  buildSkillsBuildArgs,
  buildSkillsHandleKey,
  groupIconLoadsByPack,
  isSkillsModelGone,
  skillsTablePathPrefixes,
} from "../../src/backend/skills";

describe("skills backend helpers", () => {
  it("builds the skills_build arguments and leaves out missing optionals", () => {
    const args = buildSkillsBuildArgs({
      game: "wh3",
      language: "en",
      schemaPath: "s.zst",
      dbPackPath: "db.pack",
      vanillaTablePackPaths: [],
      vanillaPackIndex: null,
      vanillaPackPaths: ["a.pack"],
      sortedMods: [{ path: "m1.pack", loadOrder: 2 }, { path: "m2.pack", lastChangedLocal: 5 }, { path: "m3.pack" }],
      cachePath: "c.bin",
      appVersion: "1.0.0",
    });
    expect(args.mods).toEqual([
      { path: "m1.pack", loadOrder: 2 },
      { path: "m2.pack", lastChangedLocal: 5 },
      { path: "m3.pack" },
    ]);
    expect(args).not.toHaveProperty("vanillaDbCachePath");
    expect(args).not.toHaveProperty("vanillaLocCachePath");
    expect(args.vanillaPackIndex).toBeNull();
    expect(args.language).toBe("en");
  });

  it("passes the optional vanilla cache paths through", () => {
    const index = {
      identity: { game: "wh3", dataFolder: "data", manifestSize: 1, manifestMtimeMs: 2, packCount: 3 },
      path: null,
    };
    const args = buildSkillsBuildArgs({
      game: "wh3",
      language: "en",
      schemaPath: "s",
      dbPackPath: "d",
      vanillaTablePackPaths: ["d"],
      vanillaDbCachePath: "x.wdbc",
      vanillaLocCachePath: "x.wlcc",
      vanillaPackIndex: index,
      vanillaPackPaths: [],
      sortedMods: [],
      cachePath: "c",
      appVersion: "1",
    });
    expect([args.vanillaDbCachePath, args.vanillaLocCachePath, args.vanillaPackIndex]).toEqual([
      "x.wdbc",
      "x.wlcc",
      index,
    ]);
  });

  it("makes the handle key depend on the language", () => {
    expect(buildSkillsHandleKey("sig", "en")).not.toBe(buildSkillsHandleKey("sig", "fr"));
  });

  it("lists every table prefix once", () => {
    expect(new Set(SKILLS_TABLE_NAMES).size).toBe(SKILLS_TABLE_NAMES.length);
    expect(skillsTablePathPrefixes()[0]).toBe("db\\effects_tables\\");
  });

  it("groups icon loads by pack in first-seen order", () => {
    expect(
      groupIconLoadsByPack([
        { path: "a", packPath: "p2" },
        { path: "b", packPath: "p1" },
        { path: "c", packPath: "p2" },
      ]),
    ).toEqual([
      { packPath: "p2", paths: ["a", "c"] },
      { packPath: "p1", paths: ["b"] },
    ]);
  });

  it("reads the backend error code", () => {
    const stale = new Error(JSON.stringify({ code: "SKILLS_MODEL_STALE", message: "x" }));
    expect(backendErrorCode(stale)).toBe("SKILLS_MODEL_STALE");
    expect(isSkillsModelGone(stale)).toBe(true);
    expect(isSkillsModelGone(new Error(JSON.stringify({ code: "INVALID_ARGS", message: "x" })))).toBe(false);
    expect(backendErrorCode(new Error("plain"))).toBeUndefined();
  });
});
