import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding } from "../../src/native/loader";
import { buildVanillaLocCacheBytes } from "../../src/vanillaLocCache/build";
import { indexExactVanillaLocPackSet, readExactVanillaLocEntries } from "../../src/vanillaLocCache/exactSource";
import { buildVanillaLocCacheBytesNative, buildVanillaLocCacheExact } from "../../src/vanillaLocCache/nativeBuild";
import { createMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { locTable, writePack } from "../helpers/vanillaCacheSynthetic";

const binding = getNativeBinding();

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-native-loccache-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

const ASTRAL = "\u{1F600}";
const BMP_HIGH = "\uFF61";

const manyRows = (prefix: string, count: number) =>
  Array.from({ length: count }, (_, i) => [`${prefix}_prefix_${String(Math.floor(i / 3)).padStart(4, "0")}_${i}`, `v${i}`] as const);

const writePacks = async (extraEntries: Array<{ name: string; buffer: Buffer }> = []) => {
  const first = await writePack(directory, "local_en.pack", [
    {
      name: "text\\db\\b_first.loc",
      buffer: locTable([
        ["shared_key", "first"],
        ["only_first", ""],
        ["", "dropped: empty key"],
        ["unicode_ключ_日本", "値 ✓ ñ"],
        [`astral_${ASTRAL}`, "astral"],
        [`bmp_${BMP_HIGH}`, "bmp"],
        ...manyRows("many", 200),
      ]),
    },
    { name: "text\\db\\a_second.loc", buffer: locTable([["shared_key", "second wins in-pack order"], ["only_second", "x"]]) },
    { name: "text\\db\\empty.loc", buffer: locTable([]) },
    { name: "text\\notes.txt", buffer: Buffer.from("not a loc") },
    ...extraEntries,
  ]);
  const second = await writePack(directory, "local_de.pack", [
    {
      name: "text\\db\\z_override.loc",
      buffer: locTable([["shared_key", "override"], ["only_first", "overridden"], [`astral_${ASTRAL}`, ""], ["new_key", "n"]]),
    },
  ]);
  return [first, second];
};

describe.skipIf(!binding)("native vanilla LOC cache build", () => {
  for (const order of ["gui", "packIndex"] as const) {
    it(`is byte-identical to the TypeScript build (${order} order)`, async () => {
      const packSet = indexExactVanillaLocPackSet(await writePacks(), "wh3", order);
      const entries = await readExactVanillaLocEntries(packSet);
      const expected = buildVanillaLocCacheBytes(entries);
      const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
      expect(Buffer.from(actual).equals(Buffer.from(expected))).toBe(true);

      const reader = openVanillaLocCache(createMemorySource(actual));
      expect(reader).toBeDefined();
      const reference = openVanillaLocCache(createMemorySource(expected))!;
      for (const key of ["shared_key", "only_first", "only_second", "new_key", "unicode_ключ_日本", `astral_${ASTRAL}`, `bmp_${BMP_HIGH}`, "many_prefix_0001_4", ""]) {
        expect(reader!.get(key)).toEqual(reference.get(key));
      }
      expect(reader!.get("shared_key")).toBe("override");
      expect(reader!.get("only_second")).toBe("x");
      reader!.close();
      reference.close();
    });
  }

  it("handles an empty pack set and packs without loc entries", async () => {
    const empty = await writePack(directory, "empty.pack", [{ name: "text\\x.txt", buffer: Buffer.from("x") }]);
    const packSet = indexExactVanillaLocPackSet([empty], "wh3", "gui");
    const expected = buildVanillaLocCacheBytes(await readExactVanillaLocEntries(packSet));
    const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
    expect(Buffer.from(actual).equals(Buffer.from(expected))).toBe(true);
    const none = indexExactVanillaLocPackSet([], "wh3", "gui");
    const noneActual = await buildVanillaLocCacheBytesNative(binding!, none);
    expect(Buffer.from(noneActual).equals(Buffer.from(buildVanillaLocCacheBytes([])))).toBe(true);
  });

  it("falls back to TypeScript for a lone surrogate, and honours off and compare modes", async () => {
    const packs = await writePacks([{ name: "text\\db\\surrogate.loc", buffer: locTable([["lone", [0xd800]]]) }]);
    const packSet = indexExactVanillaLocPackSet(packs, "wh3", "gui");
    const readEntries = () => readExactVanillaLocEntries(packSet);
    const runtime = { binding, readEntries, isCancelled: () => false };
    const warn = console.warn;
    console.warn = () => undefined;
    try {
      await expect(buildVanillaLocCacheExact(packSet, { ...runtime, mode: "on" })).rejects.toThrow(
        "Vanilla loc cache strings must contain well-formed UTF-16",
      );
    } finally {
      console.warn = warn;
    }

    const good = indexExactVanillaLocPackSet(await writePacks(), "wh3", "gui");
    const goodRuntime = { binding, readEntries: () => readExactVanillaLocEntries(good), isCancelled: () => false };
    const expected = buildVanillaLocCacheBytes(await readExactVanillaLocEntries(good));
    const warnings: unknown[][] = [];
    console.warn = (...args: unknown[]) => void warnings.push(args);
    try {
      for (const mode of ["on", "off", "compare"] as const) {
        const bytes = await buildVanillaLocCacheExact(good, { ...goodRuntime, mode });
        expect(Buffer.from(bytes!).equals(Buffer.from(expected))).toBe(true);
      }
      // Without a pack set only TypeScript can build.
      const withoutPackSet = await buildVanillaLocCacheExact(undefined, { ...goodRuntime, mode: "on" });
      expect(Buffer.from(withoutPackSet!).equals(Buffer.from(expected))).toBe(true);
      expect(warnings).toEqual([]);
    } finally {
      console.warn = warn;
    }
  });

  it("rejects when cancelled", async () => {
    const packSet = indexExactVanillaLocPackSet(await writePacks(), "wh3", "gui");
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(buildVanillaLocCacheBytesNative(binding!, packSet, token)).rejects.toThrow(/canceled/);
    const cancelled = await buildVanillaLocCacheExact(packSet, {
      binding,
      mode: "on",
      readEntries: () => readExactVanillaLocEntries(packSet),
      isCancelled: () => true,
    });
    expect(cancelled).toBeUndefined();
  });
});
