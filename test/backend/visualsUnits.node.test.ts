// The pure helpers of the `getVisualsUnitsData` handler (S3a): arguments of `visuals_units`, mod labels and the wire
// response that splices the command's raw JSON.
import { describe, expect, it } from "vitest";
import {
  buildVisualsUnitsArgs,
  buildVisualsUnitsResponse,
  getVisualsModLabel,
  visualsUnitsCacheFileName,
} from "../../src/backend/visualsUnits";

describe("visuals units helpers", () => {
  it("labels a mod by its trimmed human name, else its file name without .pack", () => {
    expect(getVisualsModLabel({ path: "C:\\mods\\a.pack", humanName: "  Fancy Mod " })).toBe("Fancy Mod");
    expect(getVisualsModLabel({ path: "C:\\mods\\a.pack", humanName: "   " })).toBe("a");
    expect(getVisualsModLabel({ path: "/mods/B.PACK" })).toBe("B");
    expect(getVisualsModLabel({ path: "/mods/readme.txt", humanName: null })).toBe("readme.txt");
  });

  it("builds the command arguments in the given mod order and leaves out an absent DB cache", () => {
    const base = {
      game: "wh3",
      schemaPath: "schema.zst",
      dbPackPath: "data/db.pack",
      vanillaLocCachePath: "loc.bin",
      sortedMods: [{ path: "/m/b.pack", humanName: "B" }, { path: "/m/a.pack" }],
      cachePath: "visuals/units-cache-wh3.bin",
      appVersion: "1.2.3",
    };
    const args = buildVisualsUnitsArgs(base);
    expect(args.mods).toEqual([
      { path: "/m/b.pack", label: "B" },
      { path: "/m/a.pack", label: "a" },
    ]);
    expect("vanillaDbCachePath" in args).toBe(false);
    expect(buildVisualsUnitsArgs({ ...base, vanillaDbCachePath: "db.bin" }).vanillaDbCachePath).toBe("db.bin");
    expect(visualsUnitsCacheFileName("wh3")).toBe("units-cache-wh3.bin");
  });

  it("splices the raw units into the response without parsing them", () => {
    const raw = '{"units":[{"unitKey":"a\\"b"}]}';
    const response = buildVisualsUnitsResponse("visuals_x", raw);
    expect(response).toBe('{"success":true,"sessionId":"visuals_x","units":[{"unitKey":"a\\"b"}]}');
    expect(JSON.parse(response)).toEqual({ success: true, sessionId: "visuals_x", units: [{ unitKey: 'a"b' }] });
    expect(() => buildVisualsUnitsResponse("s", "[]")).toThrow(/unexpected/);
  });
});
