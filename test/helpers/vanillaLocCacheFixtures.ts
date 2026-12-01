import { createMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { locTable, writePack } from "./vanillaCacheSynthetic";

/** Synthetic local_*.pack inputs shared by the native LOC cache build test and the golden generator. */

export const ASTRAL = "\u{1F600}";
export const BMP_HIGH = "\uFF61";

const manyRows = (prefix: string, count: number) =>
  Array.from(
    { length: count },
    (_, i) => [`${prefix}_prefix_${String(Math.floor(i / 3)).padStart(4, "0")}_${i}`, `v${i}`] as const,
  );

export const writeLocPacks = async (directory: string, extraEntries: Array<{ name: string; buffer: Buffer }> = []) => {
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
    {
      name: "text\\db\\a_second.loc",
      buffer: locTable([
        ["shared_key", "second wins in-pack order"],
        ["only_second", "x"],
      ]),
    },
    { name: "text\\db\\empty.loc", buffer: locTable([]) },
    { name: "text\\notes.txt", buffer: Buffer.from("not a loc") },
    ...extraEntries,
  ]);
  const second = await writePack(directory, "local_de.pack", [
    {
      name: "text\\db\\z_override.loc",
      buffer: locTable([
        ["shared_key", "override"],
        ["only_first", "overridden"],
        [`astral_${ASTRAL}`, ""],
        ["new_key", "n"],
      ]),
    },
  ]);
  return [first, second];
};

/**
 * A path-independent dump of a built loc cache: every entry with its source label made relative to the
 * pack directory. The raw bytes embed the (temp) pack path in the source labels, so they cannot be pinned
 * by a portable hash; this dump pins keys, values, provenance and rows instead.
 */
export const dumpLocCache = (bytes: Uint8Array, directory: string): string => {
  const reader = openVanillaLocCache(createMemorySource(bytes));
  if (!reader) throw new Error("expected the loc cache to open");
  try {
    const entries: Array<[string, string, string | null, number | null]> = [];
    reader.forEachEntry((key, value, _rank, sourceLabel, rowIndex) => {
      entries.push([key, value, sourceLabel?.split(directory).join("<dir>") ?? null, rowIndex ?? null]);
    });
    return JSON.stringify({ count: reader.count, entries });
  } finally {
    reader.close();
  }
};
