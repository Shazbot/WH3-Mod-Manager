// The S18-0 comparer on two tiny hand-made dumps: identical records, the information-only differences (D-PNG,
// D-RESOLVED-ORDER), D-UNREADABLE, and what must never be "expected": a changed answer, a D-PRIORITY violation, a
// missing or extra record.
import { describe, expect, it } from "vitest";

import {
  compareAssetDumps,
  makeFind,
  uvWinner,
  type DumpRecord,
  type ModelPack,
} from "../helpers/unitViewerAssetsCompare";

const pack = (packPath: string, isMod: boolean, names: string[]): ModelPack => ({
  packPath,
  isMod,
  find: makeFind(names),
});
// highest priority first, as the session walks them
const PACKS = [
  pack("C:\\mods\\!!a.pack", true, ["ui\\icon.PNG"]),
  pack("C:\\mods\\b.pack", true, ["ui\\icon.png", "ui\\only_b.webp"]),
  pack("C:\\data\\vanilla.pack", false, ["ui\\icon.png", "ui\\card.png"]),
];

const asset = (path: string, extra: Record<string, unknown> = {}): DumpRecord => ({
  id: `card/${path}`,
  kind: "asset",
  path,
  status: 200,
  mime: "image/png",
  rawSha256: "aa",
  model: { pack: "!!a.pack", file: "ui\\icon.PNG", sha256: "aa" },
  modelMatch: true,
  sha256: `own-${path}-${JSON.stringify(extra)}`,
  ...extra,
});
const ORACLE: DumpRecord[] = [
  asset("ui\\icon.png"),
  asset("ui\\card.png", { rawSha256: "cc", model: { pack: "vanilla.pack", file: "ui\\card.png", sha256: "cc" } }),
  asset("ui\\missing.png", { status: 404, rawSha256: undefined, model: null, mime: null }),
  asset("ui\\mask.dds", {
    rgbaSha256: "rgba1",
    width: 4,
    height: 4,
    pngSha256: "png-ts",
    rawSha256: "dd",
    model: null,
    modelMatch: null,
  }),
  { id: "prewarm/g", kind: "prewarm", resolved: ["b", "a"], resolvedSorted: ["a", "b"], success: true, sha256: "x" },
  {
    id: "details/u",
    kind: "details",
    success: true,
    icons: { "ui\\icon.png": "whmm://unit-asset/<session>/x" },
    sha256: "y",
  },
];

describe("compareAssetDumps", () => {
  it("finds the winner of a path from the pack list the way the session does", () => {
    expect(uvWinner(PACKS, "ui\\icon.png")).toEqual({ packPath: "C:\\mods\\!!a.pack", fileName: "ui\\icon.PNG" });
    // a mod's `.webp` beats a vanilla `.png`; an extension-less path resolves through the candidates
    expect(uvWinner(PACKS, "UI/Only_B.png")).toEqual({ packPath: "C:\\mods\\b.pack", fileName: "ui\\only_b.webp" });
    expect(uvWinner(PACKS, "ui\\card")?.packPath).toBe("C:\\data\\vanilla.pack");
    expect(uvWinner(PACKS, "ui\\missing.png")).toBeUndefined();
  });

  it("accepts two equal dumps and ignores the information-only fields", () => {
    const actual = ORACLE.map((record) => ({ ...record, sha256: "different", logged: "x", timings: { a: 1 } }));
    const result = compareAssetDumps(ORACLE, actual, { packs: PACKS });
    expect(result).toMatchObject({
      ok: true,
      compared: 6,
      identical: 6,
      expected: [],
      unexpected: [],
      missing: [],
      extra: [],
    });
  });

  it("reports D-PNG and D-RESOLVED-ORDER as expected, not as differences", () => {
    const actual = ORACLE.map((record) =>
      record.id === "card/ui\\mask.dds"
        ? { ...record, pngSha256: "png-rust" }
        : record.kind === "prewarm"
          ? { ...record, resolved: ["a", "b"] }
          : record,
    );
    const result = compareAssetDumps(ORACLE, actual);
    expect(result.ok).toBe(true);
    expect(result.expected.map((item) => `${item.id}:${item.decision}`).toSorted()).toEqual([
      "card/ui\\mask.dds:D-PNG",
      "prewarm/g:D-RESOLVED-ORDER",
    ]);
    // decoded pixels still count
    const wrong = ORACLE.map((record) => (record.rgbaSha256 ? { ...record, rgbaSha256: "other" } : record));
    expect(compareAssetDumps(ORACLE, wrong).unexpected.map((item) => item.id)).toEqual(["card/ui\\mask.dds"]);
  });

  it("allows D-UNREADABLE only for an oracle failure that names a damaged pack", () => {
    const oracle: DumpRecord[] = [
      {
        id: "card/a",
        kind: "asset",
        path: "a",
        status: 500,
        logged: "Failed to serve asset: Invalid pack C:\\mods\\z_damaged.pack: x",
        sha256: "1",
      },
      {
        id: "details/u",
        kind: "details",
        success: false,
        error: "Invalid pack C:\\mods\\z_damaged.pack: x",
        sha256: "2",
      },
      {
        id: "card/b",
        kind: "asset",
        path: "b",
        status: 500,
        logged: "Failed to serve asset: Truncated DDS data",
        sha256: "3",
      },
    ];
    const actual: DumpRecord[] = [
      { id: "card/a", kind: "asset", path: "a", status: 404, sha256: "1" },
      { id: "details/u", kind: "details", success: true, icons: {}, sha256: "2" },
      { id: "card/b", kind: "asset", path: "b", status: 200, sha256: "3" },
    ];
    const result = compareAssetDumps(oracle, actual, { unreadable: ["z_damaged.pack"] });
    expect(result.expected.map((item) => `${item.id}:${item.decision}`)).toEqual([
      "card/a:D-UNREADABLE",
      "details/u:D-UNREADABLE",
    ]);
    expect(result.unexpected.map((item) => item.id)).toEqual(["card/b"]);
    expect(compareAssetDumps(oracle, actual).unexpected).toHaveLength(3);
  });

  it("never lets a D-PRIORITY violation, a changed answer or a missing or extra record through", () => {
    const actual: DumpRecord[] = [
      // served the second mod's bytes: the first sorted mod's file hashes to `aa`
      asset("ui\\icon.png", { rawSha256: "bb" }),
      // a changed answer
      asset("ui\\card.png", { rawSha256: "cc", status: 404 }),
      // no `ui\missing.png`, an extra record instead
      asset("ui\\extra.png"),
      ORACLE[3],
      ORACLE[4],
      ORACLE[5],
    ];
    const result = compareAssetDumps(ORACLE, actual);
    expect(result.ok).toBe(false);
    expect(result.unexpected.map((item) => item.id).toSorted()).toEqual(["card/ui\\card.png", "card/ui\\icon.png"]);
    expect(result.unexpected.find((item) => item.id === "card/ui\\icon.png")?.reason).toMatch(/^D-PRIORITY/);
    expect(result.missing).toEqual(["card/ui\\missing.png"]);
    expect(result.extra).toEqual(["card/ui\\extra.png"]);
  });

  it("recomputes the winner from the pack list and rejects a model that names another pack", () => {
    const wrongModel = ORACLE.map((record) =>
      record.id === "card/ui\\icon.png"
        ? { ...record, model: { pack: "b.pack", file: "ui\\icon.png", sha256: "aa" } }
        : record,
    );
    const result = compareAssetDumps(wrongModel, wrongModel, { packs: PACKS });
    expect(result.ok).toBe(false);
    expect(result.unexpected[0]?.reason).toMatch(/recomputed from the pack list/);
  });
});
