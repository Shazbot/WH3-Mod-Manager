import { describe, expect, it } from "vitest";
import {
  buildEsfMapArgs,
  esfMapImageDir,
  esfMapPayloadCachePath,
  esfMapResponseText,
  slotTemplateResourceMap,
  startposSlotTemplatesCachePath,
} from "../../src/backend/esfMap";
import { backendErrorCode } from "../../src/backend/skills";
import { BackendCommandError } from "../../src/backend/client";

describe("campaign map backend helpers", () => {
  const inputs = {
    game: "wh3",
    dataFolder: "K:\\game\\data",
    vanillaPackPaths: ["a.pack"],
    vanillaPackIndex: null,
    englishLocalizationPackPaths: ["local_en.pack"],
    sortedMods: [{ path: "m1.pack", loadOrder: 3 }, { path: "m2.pack" }],
    buildingsSignature: "sig",
    iconGeneration: 4,
    diplomacyIconUrls: { b_key: "whmm://icon/4/b", a_key: "whmm://icon/4/a" },
    appVersion: "1.2.3",
    userDataPath: "U",
  };

  it("builds the esf_map arguments: mods in sorted order, optionals only when present, diplomacy urls in order", () => {
    const args = buildEsfMapArgs(inputs);
    expect(args.build).toEqual({
      game: "wh3",
      dataFolder: "K:\\game\\data",
      vanillaPackPaths: ["a.pack"],
      vanillaPackIndex: null,
      englishLocalizationPackPaths: ["local_en.pack"],
      mods: [{ path: "m1.pack" }, { path: "m2.pack" }],
    });
    expect(args.diplomacyIconUrls).toEqual([
      { key: "b_key", url: "whmm://icon/4/b" },
      { key: "a_key", url: "whmm://icon/4/a" },
    ]);
    expect(args).toMatchObject({ buildingsSignature: "sig", iconGeneration: 4, appVersion: "1.2.3" });
    expect(args.cachePath).toBe(esfMapPayloadCachePath("U"));
    expect(args.imageDir).toBe(esfMapImageDir("U"));
    const index = {
      identity: { game: "wh3", dataFolder: "data", manifestSize: 1, manifestMtimeMs: 2, packCount: 3 },
      path: "idx.bin",
    };
    const withOptionals = buildEsfMapArgs({ ...inputs, campaign: "wh3_main_chaos", vanillaPackIndex: index });
    expect(withOptionals.build).toMatchObject({ campaign: "wh3_main_chaos", vanillaPackIndex: index });
  });

  it("names the new cache files apart from the retired ones", () => {
    expect(esfMapPayloadCachePath("U")).not.toContain("esf-map-data-cache");
    expect(startposSlotTemplatesCachePath("U")).not.toContain("region-slot-templates-cache");
    expect(esfMapImageDir("U").replaceAll("\\", "/")).toBe("U/esf-map-images");
  });

  it("maps slot templates to resources by lower cased key, a later row winning", () => {
    expect(
      slotTemplateResourceMap([
        { key: "Tmpl_A", resource: "wood" },
        { key: "", resource: "x" },
        { key: "tmpl_b", resource: "" },
        { key: "TMPL_A", resource: "iron" },
      ]),
    ).toEqual({ tmpl_a: "iron" });
  });

  it("wraps the payload text without touching it, and reads codes of mapped backend errors", () => {
    expect(esfMapResponseText('{"a":1}')).toBe('{"success":true,"map":{"a":1}}');
    expect(backendErrorCode(new BackendCommandError("BUILDINGS_MODEL_STALE", "stale"))).toBe("BUILDINGS_MODEL_STALE");
    expect(backendErrorCode(new Error(JSON.stringify({ code: "X", message: "m" })))).toBe("X");
    expect(backendErrorCode(new Error("plain"))).toBeUndefined();
  });
});
