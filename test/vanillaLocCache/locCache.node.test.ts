import { describe, expect, it } from "vitest";

import { buildVanillaLocCacheBytes, type VanillaLocCacheEntry } from "../helpers/tsVanillaCacheBuilders";
import { readVanillaLocCacheHeader, VANILLA_LOC_CACHE_HEADER_BYTES } from "../../src/vanillaLocCache/format";
import { createMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { VANILLA_LOC_UNKNOWN_ROW_INDEX } from "../../src/vanillaLocCache/format";

const openFrom = (entries: Array<VanillaLocCacheEntry>) => {
  const bytes = buildVanillaLocCacheBytes(entries);
  const reader = openVanillaLocCache(createMemorySource(bytes));
  if (!reader) throw new Error("the reader rejected the builder's own output");
  return { reader, bytes };
};

describe("vanilla loc cache", () => {
  it("round-trips entries regardless of the order they were handed over", () => {
    const { reader } = openFrom([
      ["unit_abilities_tooltip_text_zulu", "Zulu tooltip"],
      ["land_units_onscreen_name_alpha", "Alpha"],
      ["unit_abilities_onscreen_name_alpha", "Alpha Ability"],
    ]);

    expect(reader.count).toBe(3);
    expect(reader.get("land_units_onscreen_name_alpha")).toBe("Alpha");
    expect(reader.get("unit_abilities_onscreen_name_alpha")).toBe("Alpha Ability");
    expect(reader.get("unit_abilities_tooltip_text_zulu")).toBe("Zulu tooltip");
    expect(reader.get("not_present")).toBeUndefined();
  });

  it("keeps empty values distinct from missing keys", () => {
    const { reader } = openFrom([
      ["blanked", ""],
      ["present", "text"],
    ]);

    expect(reader.get("blanked")).toBe("");
    expect(reader.get("missing")).toBeUndefined();
  });

  it("applies last-wins for a key that appears more than once", () => {
    const { reader } = openFrom([
      ["shared", "first"],
      ["other", "kept"],
      ["shared", "second"],
    ]);

    expect(reader.get("shared")).toBe("second");
    expect(reader.get("other")).toBe("kept");
    expect(reader.count).toBe(2);
  });

  it("keeps winning-entry source labels and original row indices", async () => {
    const { reader } = openFrom([
      ["shared", "first", "pack\\first.loc", 7],
      ["without_row", "value", "pack\\legacy.loc"],
      ["shared", "second", "pack\\later.loc", 19],
    ]);

    expect(reader.getEntry("shared")).toEqual({
      value: "second",
      sourceLabel: "pack\\later.loc",
      rowIndex: 19,
    });
    expect(reader.getEntry("without_row")).toEqual({
      value: "value",
      sourceLabel: "pack\\legacy.loc",
      rowIndex: VANILLA_LOC_UNKNOWN_ROW_INDEX,
    });
    const visited: Array<[string, string | undefined, number | undefined]> = [];
    reader.forEachEntry((_key, _value, _rank, sourceLabel, rowIndex) => {
      visited.push([_key, sourceLabel, rowIndex]);
    });
    expect(visited).toContainEqual(["shared", "pack\\later.loc", 19]);
    expect(visited).toContainEqual(["without_row", "pack\\legacy.loc", VANILLA_LOC_UNKNOWN_ROW_INDEX]);

    const asyncVisited: Array<[string, string | undefined, number | undefined]> = [];
    await reader.forEachEntryAsync?.((_key, _value, _rank, sourceLabel, rowIndex) => {
      asyncVisited.push([_key, sourceLabel, rowIndex]);
    });
    expect(asyncVisited).toContainEqual(["shared", "pack\\later.loc", 19]);
    expect(asyncVisited).toContainEqual(["without_row", "pack\\legacy.loc", VANILLA_LOC_UNKNOWN_ROW_INDEX]);
  });

  it("round-trips non-ascii text and keys that straddle a checkpoint boundary", () => {
    // More than one checkpoint interval (64), so lookups cross chunk starts and decode from them.
    const entries = Array.from(
      { length: 200 },
      (_, index) => [`prefix_shared_key_${String(index).padStart(4, "0")}`, `välue ${index} — ✓`] as const,
    );
    const { reader } = openFrom(entries);

    expect(reader.count).toBe(200);
    for (const [key, value] of [entries[0], entries[63], entries[64], entries[128], entries[199]]) {
      expect(reader.get(key)).toBe(value);
    }
  });

  it("preserves leading BOMs in keys, values, and source labels", () => {
    const { reader } = openFrom([
      ["\uFEFFkey_alpha", "\uFEFFvalue alpha", "C:\\game\\local_en.pack\0text\\\uFEFFfirst.loc", 2],
      ["\uFEFFkey_beta", "value \uFEFF beta", "C:\\game\\local_en.pack\0text\\second.loc", 3],
    ]);

    expect(reader.get("\uFEFFkey_alpha")).toBe("\uFEFFvalue alpha");
    expect(reader.getEntry("\uFEFFkey_beta")).toEqual({
      value: "value \uFEFF beta",
      sourceLabel: "C:\\game\\local_en.pack\0text\\second.loc",
      rowIndex: 3,
    });
  });

  it("rejects unpaired UTF-16 surrogates rather than encoding replacement characters", () => {
    expect(() => buildVanillaLocCacheBytes([["key", "bad\ud800"]])).toThrow(/well-formed UTF-16/);
    expect(() => buildVanillaLocCacheBytes([["bad\udc00", "value"]])).toThrow(/well-formed UTF-16/);
  });

  it("reads only the value it was asked for, not the whole blob", () => {
    const entries = Array.from(
      { length: 500 },
      (_, index) => [`key_${String(index).padStart(4, "0")}`, "x".repeat(1000)] as const,
    );
    const bytes = buildVanillaLocCacheBytes(entries);
    const source = createMemorySource(bytes);
    const reader = openVanillaLocCache(source)!;
    const afterOpen = source.bytesRead;

    expect(reader.get("key_0250")).toBe("x".repeat(1000));

    // One value, not the 500 KB blob. The open cost is the key block, which is deliberately resident.
    expect(source.bytesRead - afterOpen).toBe(1000);
    expect(reader.residentBytes).toBeLessThan(bytes.length / 2);
  });

  it("rejects a file that is not this format, and one truncated mid-write", () => {
    const { bytes } = openFrom([["key", "value"]]);

    expect(openVanillaLocCache(createMemorySource(new Uint8Array(4)))).toBeUndefined();
    expect(openVanillaLocCache(createMemorySource(bytes.subarray(0, bytes.length - 1)))).toBeUndefined();

    const wrongMagic = Uint8Array.from(bytes);
    wrongMagic[0] = "X".charCodeAt(0);
    expect(openVanillaLocCache(createMemorySource(wrongMagic))).toBeUndefined();

    const wrongVersion = Uint8Array.from(bytes);
    new DataView(wrongVersion.buffer).setUint32(4, 99, true);
    expect(openVanillaLocCache(createMemorySource(wrongVersion))).toBeUndefined();

    const oldVersion = Uint8Array.from(bytes);
    new DataView(oldVersion.buffer).setUint32(4, 3, true);
    expect(openVanillaLocCache(createMemorySource(oldVersion))).toBeUndefined();
  });

  it("writes a header the reader agrees with", () => {
    const { bytes } = openFrom([
      ["a", "1"],
      ["b", "2"],
    ]);
    const meta = readVanillaLocCacheHeader(bytes.subarray(0, VANILLA_LOC_CACHE_HEADER_BYTES));

    expect(meta).toMatchObject({ count: 2, valueBlobLength: 2 });
  });

  it("holds an empty set without tripping the reader", () => {
    const { reader } = openFrom([]);

    expect(reader.count).toBe(0);
    expect(reader.get("anything")).toBeUndefined();
  });
});
