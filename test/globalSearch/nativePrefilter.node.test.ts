import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { afterAll, describe, expect, it } from "vitest";

import { scanBytesForMatches } from "../../src/globalSearch/byteScan";
import { createSearchMatcher } from "../../src/globalSearch/matcher";
import { canPrefilterQuery, createNativePackPrefilter } from "../../src/globalSearch/nativePrefilter";
import { runGlobalSearch, type GlobalSearchRunDeps } from "../../src/globalSearch/run";
import { scanTextForMatches } from "../../src/globalSearch/textScan";
import type { GlobalSearchProgress, GlobalSearchRequest, GlobalSearchResult } from "../../src/globalSearch/types";
import { getNativeBinding } from "../../src/native/loader";
import { decodePackedTextBuffer } from "../../src/utility/packFileViewing";
import { createPackFileVisitor } from "../helpers/globalSearchPackVisitor";

const binding = getNativeBinding();
const tempRoot = mkdtempSync(path.join(os.tmpdir(), "whmm-prefilter-"));
afterAll(() => rmSync(tempRoot, { recursive: true, force: true }));

const utf16 = (value: string) => Buffer.from(value, "utf16le");
const bom16 = (value: string, extra: Buffer = Buffer.alloc(0)) =>
  Buffer.concat([Buffer.from([0xff, 0xfe]), utf16(value), extra]);
const bom8 = (value: string) => Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from(value, "utf8")]);
const zstdPayload = (data: Buffer) => {
  const header = Buffer.alloc(4);
  header.writeUInt32LE(data.length, 0);
  return Buffer.concat([header, zlib.zstdCompressSync(data)]);
};

interface TestEntry {
  name: string;
  /** Bytes as the scanners see them (after decompression). */
  logical: Buffer;
  /** Stored bytes; defaults to `logical`. */
  stored?: Buffer;
  compressed?: boolean;
}

const buildPack = (entries: TestEntry[]) => {
  const stored = entries.map((e) => e.stored ?? e.logical);
  const index = Buffer.concat(
    entries.map((e, i) => {
      const head = Buffer.alloc(5);
      head.writeInt32LE(stored[i].length, 0);
      head.writeUInt8(e.compressed ? 1 : 0, 4);
      return Buffer.concat([head, Buffer.from(e.name, "utf8"), Buffer.from([0])]);
    }),
  );
  const header = Buffer.alloc(28);
  header.write("PFH5", 0, "ascii");
  header.writeInt32LE(3, 4);
  header.writeInt32LE(0, 8);
  header.writeInt32LE(0, 12);
  header.writeInt32LE(entries.length, 16);
  header.writeInt32LE(index.length, 20);
  Buffer.from([0xff, 0xff, 0xff, 0x7f]).copy(header, 24);
  return Buffer.concat([header, index, ...stored]);
};

let counter = 0;
const writePack = (entries: TestEntry[]) => {
  const file = path.join(tempRoot, `p${counter++}.pack`);
  writeFileSync(file, buildPack(entries));
  return file;
};

const MAX_FILE_BYTES = 6 * 1024 * 1024;
const CHUNK = 4 * 1024 * 1024;

/** A rigid buffer whose only occurrence of `word` (utf8) straddles the 4 MiB scan window boundary. */
const straddlingRigid = (word: string) => {
  const buf = Buffer.alloc(CHUNK + 4096, 0x41);
  Buffer.from(word, "utf8").copy(buf, CHUNK - 2);
  return buf;
};

const text = (name: string, logical: Buffer, extra: Partial<TestEntry> = {}): TestEntry => ({ name, logical, ...extra });

const buildEntries = (): TestEntry[] => {
  const compressedHit = Buffer.from("compressed Needle line\nsecond");
  const compressedMiss = Buffer.from("compressed clean line");
  return [
    text("scripts\\utf8_hit.lua", Buffer.from("local x = 'Needle'\nreturn x")),
    text("scripts\\utf8_miss.lua", Buffer.from("nothing here")),
    text("scripts/Slash_Name.TXT", Buffer.from("needle upper NEEDLE")),
    text("scripts\\bom8.lua", bom8("Needle after bom")),
    text("scripts\\bom8_miss.lua", bom8("clean after bom")),
    text("ui\\bom16.xml", bom16("Needle in utf16\r\nlong ſ s")),
    text("ui\\bom16_odd.xml", bom16("clean", Buffer.from([0x4e]))),
    text("ui\\bom16_empty.xml", Buffer.from([0xff, 0xfe])),
    text("ui\\fffe_only_hint.json", Buffer.from([0xff])),
    text("ui\\invalid_utf8.txt", Buffer.from([0x61, 0xff, 0x62, 0xc3, 0x28, 0xe2, 0x82])),
    text("ui\\empty.txt", Buffer.alloc(0)),
    text("ui\\kelvin.txt", Buffer.from("K Kelvin and K and ſ long s")),
    text("ui\\dotted.txt", Buffer.from("İstanbul ı dotless")),
    text("ui\\greek.txt", Buffer.from("ΟΔΥΣΣΕΥΣ οδυσσευς ς σ Σ")),
    text("ui\\sharp.txt", Buffer.from("Straße STRASSE")),
    text("ui\\cjk.txt", Buffer.from("日本語 中文字 テキスト")),
    text("ui\\astral.txt", Buffer.from("deseret \u{10428} \u{10400} end")),
    text("ui\\lonesurrogate.txt", bom16("", Buffer.from([0x00, 0xd8, 0x61, 0x00]))),
    text("ui\\bomtext.txt", Buffer.from("ï»¿plain latin1-looking bom")),
    text("ui\\zhit.lua", compressedHit, { compressed: true, stored: zstdPayload(compressedHit) }),
    text("ui\\zmiss.lua", compressedMiss, { compressed: true, stored: zstdPayload(compressedMiss) }),
    text("ui\\corrupt.lua", Buffer.from("n/a"), { compressed: true, stored: Buffer.from([1, 2, 3, 4, 5, 6, 7]) }),
    text("ui\\dup.lua", Buffer.from("Needle dup first")),
    text("ui\\dup.lua", Buffer.from("clean dup second")),
    text("ui\\toolarge.lua", Buffer.concat([Buffer.alloc(MAX_FILE_BYTES + 1, 0x20), Buffer.from("Needle")])),
    text("db\\ignored_tables\\data__", Buffer.from("Needle")),
    text("ui\\picture.dds", Buffer.from("Needle")),
    text("variantmeshes\\rigid_utf8.rigid_model_v2", Buffer.concat([Buffer.from([1, 2, 3]), Buffer.from("xx Needle yy")])),
    text("variantmeshes\\rigid_utf16_even.rigid_model_v2", Buffer.concat([Buffer.from([1, 2, 3, 4]), utf16("xx Needle yy")])),
    text("variantmeshes\\rigid_utf16_odd.rigid_model_v2", Buffer.concat([Buffer.from([1, 2, 3]), utf16("xx Needle yy")])),
    text("variantmeshes\\rigid_miss.rigid_model_v2", Buffer.from([1, 2, 3, 4, 5, 6, 7, 8, 9, 0xff, 0xfe])),
    text("variantmeshes\\rigid_empty.rigid_model_v2", Buffer.alloc(0)),
    text("variantmeshes\\rigid_cjk.rigid_model_v2", Buffer.concat([Buffer.from([9]), Buffer.from("日本語"), utf16("中文字")])),
    text("variantmeshes\\rigid_astral.rigid_model_v2", Buffer.concat([Buffer.from([0]), utf16("\u{10428}")])),
    text("variantmeshes\\rigid_kelvin.rigid_model_v2", Buffer.concat([Buffer.from([0]), utf16("K"), Buffer.from("ſ")])),
    text("variantmeshes\\rigid_straddle.rigid_model_v2", straddlingRigid("Straddle")),
  ];
};

const QUERIES = [
  "needle",
  "Needle",
  "NEEDLE",
  "ſ",
  "s",
  "S",
  "K",
  "k",
  "K",
  "kelvin",
  "İ",
  "i",
  "İ",
  "ı",
  "σ",
  "ς",
  "Σ",
  "ΟΔΥΣΣΕΥΣ",
  "ß",
  "SS",
  "STRASSE",
  "中文",
  "日本語",
  "\u{10428}",
  "\u{10400}",
  "straddle",
  "Straddle",
  "ï»¿",
  "﻿",
  "�",
  "\ud800",
  "dup",
  "clean",
  "zzz-not-present",
  "µ",
  "Μ",
  "ʷ",
];

const scanEntry = (entry: TestEntry, query: string, caseSensitive: boolean) => {
  const matcher = createSearchMatcher(query, { caseSensitive });
  const lower = entry.name.replace(/\//g, "\\").toLowerCase();
  if (lower.endsWith(".rigid_model_v2")) return scanBytesForMatches(entry.logical, matcher).length;
  return scanTextForMatches(decodePackedTextBuffer(entry.logical), matcher).length;
};

const WANTED = (name: string) => {
  const lower = name.replace(/\//g, "\\").toLowerCase();
  return /\.(lua|txt|xml|json|rigid_model_v2)$/.test(lower);
};

describe.skipIf(!binding)("native search pre-filter", () => {
  const entries = buildEntries();
  const names = new Map<string, number>();
  for (const e of entries) names.set(e.name, (names.get(e.name) ?? 0) + 1);
  const uniqueEntries = entries.filter((e) => names.get(e.name) === 1 && !["ui\\corrupt.lua", "ui\\toolarge.lua"].includes(e.name));
  const packPath = writePack(entries);

  it("never claims a file that the TS scanners match (differential)", async () => {
    let claimed = 0;
    let keptMatching = 0;
    let keptClean = 0;
    for (const query of QUERIES) {
      for (const caseSensitive of [false, true]) {
        const result = await binding!.prefilterSearchPack(packPath, {
          game: "wh3",
          query,
          caseSensitive,
          text: true,
          rigid: true,
          maxFileBytes: MAX_FILE_BYTES,
        });
        const noMatch = new Set(result.noMatch);
        const label = `${JSON.stringify(query)} cs=${caseSensitive}`;
        for (const name of ["ui\\dup.lua", "ui\\corrupt.lua", "ui\\toolarge.lua", "db\\ignored_tables\\data__", "ui\\picture.dds"]) {
          expect(noMatch.has(name), `${label}: ${name} must not be claimed`).toBe(false);
        }
        for (const entry of uniqueEntries) {
          const matches = canPrefilterQuery({ query, regex: false }, createSearchMatcher(query, { caseSensitive }))
            ? scanEntry(entry, query, caseSensitive)
            : undefined;
          if (noMatch.has(entry.name)) {
            claimed++;
            expect(scanEntry(entry, query, caseSensitive), `${label}: ${entry.name} was claimed but has matches`).toBe(0);
          } else if (matches !== undefined) {
            if (matches > 0) keptMatching++;
            else keptClean++;
          }
        }
        if (!canPrefilterQuery({ query, regex: false }, createSearchMatcher(query, { caseSensitive }))) {
          expect(result.noMatch, label).toEqual([]);
        }
      }
    }
    console.info(`prefilter differential: claimed ${claimed}, kept matching ${keptMatching}, kept without match ${keptClean}`);
    expect(claimed).toBeGreaterThan(100);
    expect(keptMatching).toBeGreaterThan(50);
  });

  it("counts evaluated and uncertain files", async () => {
    const result = await binding!.prefilterSearchPack(packPath, {
      game: "wh3",
      query: "zzz-not-present",
      caseSensitive: true,
      text: true,
      rigid: true,
      maxFileBytes: MAX_FILE_BYTES,
    });
    // uncertain: duplicate pair, corrupt entry, over the limit.
    expect(result.uncertain).toBe(4);
    expect(result.evaluated).toBe(result.noMatch.length);
    expect(result.noMatch).not.toContain("ui\\dup.lua");
  });

  it("honours kinds and onlyNames", async () => {
    const base = { game: "wh3", query: "zzz-not-present", caseSensitive: true, maxFileBytes: MAX_FILE_BYTES };
    const textOnly = await binding!.prefilterSearchPack(packPath, { ...base, text: true, rigid: false });
    expect(textOnly.noMatch.some((n) => n.endsWith("rigid_model_v2"))).toBe(false);
    expect(textOnly.noMatch).toContain("ui\\bom16.xml");
    const rigidOnly = await binding!.prefilterSearchPack(packPath, { ...base, text: false, rigid: true });
    expect(rigidOnly.noMatch.every((n) => n.endsWith("rigid_model_v2"))).toBe(true);
    const only = await binding!.prefilterSearchPack(packPath, {
      ...base,
      text: true,
      rigid: true,
      onlyNames: ["scripts\\slash_name.txt", "ui\\bom16.xml", "ui\\not_there.lua"],
    });
    expect(only.noMatch.sort()).toEqual(["scripts/Slash_Name.TXT", "ui\\bom16.xml"]);
  });

  it("rejects when the pack cannot be opened and when canceled", async () => {
    await expect(
      binding!.prefilterSearchPack(path.join(tempRoot, "missing.pack"), {
        game: "wh3",
        query: "a",
        caseSensitive: true,
        text: true,
        rigid: true,
        maxFileBytes: 1000,
      }),
    ).rejects.toThrow();
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(
      binding!.prefilterSearchPack(
        packPath,
        { game: "wh3", query: "zzz", caseSensitive: true, text: true, rigid: true, maxFileBytes: MAX_FILE_BYTES },
        token,
      ),
    ).rejects.toThrow(/canceled/);
  });

  it("returns undefined from the wrapper on native errors", async () => {
    const warn = console.warn;
    const warnings: unknown[] = [];
    console.warn = (...args: unknown[]) => void warnings.push(args);
    try {
      const prefilter = createNativePackPrefilter({ game: "wh3", isCanceled: () => false });
      const result = await prefilter(path.join(tempRoot, "missing.pack"), {
        query: "a",
        caseSensitive: true,
        text: true,
        rigid: true,
        maxFileBytes: 10,
      });
      expect(result).toBeUndefined();
      expect(warnings.length).toBeLessThanOrEqual(1);
    } finally {
      console.warn = warn;
    }
  });

  describe("end to end", () => {
    const makeRequest = (query: string, overrides: Partial<GlobalSearchRequest> = {}): GlobalSearchRequest => ({
      searchId: "s1",
      query,
      caseSensitive: false,
      regex: false,
      kinds: { db: false, loc: false, text: true, rigidModel: true },
      sources: [{ kind: "pack", path: packPath }],
      maxFileBytes: MAX_FILE_BYTES,
      ...overrides,
    });

    const run = async (request: GlobalSearchRequest, withPrefilter: boolean, compare = false) => {
      const { visitor, stats } = createPackFileVisitor("wh3");
      const emitted: GlobalSearchResult[][] = [];
      const progress: GlobalSearchProgress[] = [];
      const deps: GlobalSearchRunDeps = {
        getVanillaPackIndex: async () => undefined,
        getVanillaPackPathsInLoadOrder: () => [],
        searchVanillaDb: async () => undefined,
        getVanillaLocReader: async () => undefined,
        forEachPackedFileBuffer: visitor,
        readPackRegistered: async () => {
          throw new Error("unexpected");
        },
        forEachPackLocEntry: () => undefined,
        isCanceled: () => false,
        report: (p) => progress.push(p),
        emit: (batch) => emitted.push(batch.results),
        yieldToEventLoop: async () => undefined,
        ...(withPrefilter
          ? {
              prefilterPackFiles: createNativePackPrefilter({ game: "wh3", isCanceled: () => false }),
              prefilterCompare: compare,
            }
          : {}),
      };
      const response = await runGlobalSearch(request, {}, deps);
      const last = progress[progress.length - 1];
      return { response: { ...response, elapsedMs: 0 }, emitted, last: { ...last, elapsedMs: 0 }, reads: stats.reads };
    };

    it.each(QUERIES.filter((q) => q !== "\ud800"))("matches the TS-only run for %j", async (query) => {
      for (const caseSensitive of [false, true]) {
        const request = makeRequest(query, { caseSensitive });
        const plain = await run(request, false);
        const filtered = await run(request, true);
        expect(filtered.response).toEqual(plain.response);
        expect(filtered.emitted).toEqual(plain.emitted);
        expect(filtered.last).toEqual(plain.last);
        expect(filtered.reads).toBeLessThanOrEqual(plain.reads);
        const compared = await run(request, true, true);
        expect(compared.response).toEqual(plain.response);
        expect(compared.reads).toBe(plain.reads);
      }
    });

    it("skips reads for files without a match and keeps skipped-file reporting", async () => {
      const request = makeRequest("zzz-not-present");
      const plain = await run(request, false);
      const filtered = await run(request, true);
      expect(filtered.response.filesScanned).toBe(plain.response.filesScanned);
      expect(filtered.response.skippedFiles).toEqual(plain.response.skippedFiles);
      expect(filtered.response.skippedFiles.map((s) => s.reason).sort()).toEqual(["tooLarge", "unreadable"]);
      expect(plain.reads).toBeGreaterThan(20);
      expect(filtered.reads).toBe(2); // the duplicate pair is not claimed
    });

    it("does not pre-filter regex queries", async () => {
      const request = makeRequest("n.edle", { regex: true });
      const plain = await run(request, false);
      const filtered = await run(request, true);
      expect(filtered.response).toEqual(plain.response);
      expect(filtered.reads).toBe(plain.reads);
    });

    it("honours result limits and stop semantics identically", async () => {
      const request = makeRequest("needle", { maxResults: 3, maxResultsPerFile: 1 });
      const plain = await run(request, false);
      const filtered = await run(request, true);
      expect(filtered.response).toEqual(plain.response);
      expect(filtered.emitted).toEqual(plain.emitted);
    });
  });
});

describe("prefilter gating", () => {
  it("only accepts plain literal queries", () => {
    const ok = (query: string, regex = false) =>
      canPrefilterQuery({ query, regex }, createSearchMatcher(query, { regex }));
    expect(ok("abc")).toBe(true);
    expect(ok("abc", true)).toBe(false);
    expect(ok("")).toBe(false);
    expect(ok("a﻿b")).toBe(false);
    expect(ok("a�b")).toBe(false);
    expect(ok("x".repeat(513))).toBe(false);
  });
});
