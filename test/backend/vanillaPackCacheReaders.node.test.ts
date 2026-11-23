import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding } from "../../src/native/loader";
import { BackendCommandError } from "../../src/backend/client";
import { compress } from "../../src/native/zstd";
import { indexVanillaPackFilesCache } from "../../src/vanillaPackFilesCacheFormat";
import type { VanillaPackIndexIdentity } from "../../src/vanillaPackIndex/format";
import { firstDifference, wellFormed } from "../helpers/vanillaCacheParity";
import {
  buildFilesCacheBytes,
  buildIndexBytes,
  expandedEntry,
  indexIdentity,
  packedFiles,
  probesFor,
  syntheticFilesCache,
  syntheticPacks,
} from "../helpers/vanillaPackCacheFixtures";
import {
  commands,
  dumpRustFilesCache,
  dumpRustIndex,
  dumpTsFilesCache,
  dumpTsIndex,
  writeCompressed,
  type IndexProbes,
} from "../helpers/vanillaPackCacheParity";

const binding = getNativeBinding();

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-pack-cache-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

const smallProbes: IndexProbes = probesFor([{ packName: "a.pack", fileNames: ["ui\\a.png", "db\\t\\x"] }], 3, 5);

/** TypeScript and Rust agree on a WVPI (raw bytes for TS, the zstd file for Rust). */
const compareIndex = async (raw: Uint8Array, probes: IndexProbes, identity?: VanillaPackIndexIdentity) => {
  const file = await writeCompressed(directory, "index.bin", raw);
  const ts = dumpTsIndex(raw, probes, identity);
  const rust = await dumpRustIndex(file, probes, identity);
  expect(firstDifference(wellFormed(ts), rust)).toBeUndefined();
  return ts;
};

const compareFilesCache = async (raw: Uint8Array, options: { records?: boolean } = {}) => {
  const file = await writeCompressed(directory, "files.bin", raw);
  const ts = dumpTsFilesCache(raw, options);
  const rust = await dumpRustFilesCache(file, options);
  expect(firstDifference(wellFormed(ts), rust)).toBeUndefined();
  return ts;
};

const patch32 = (bytes: Uint8Array, offset: number, value: number): Buffer => {
  const copy = Buffer.from(bytes);
  copy.writeUInt32LE(value, offset);
  return copy;
};

describe.skipIf(!binding)("Rust vanilla pack index reader against the TypeScript reader", () => {
  it("answers every query like the TypeScript code on edge-case and generated packs", async () => {
    const packs = syntheticPacks();
    const ts = await compareIndex(buildIndexBytes(packs), probesFor(packs, 1));
    expect(ts.status).toBe("ready");
    // the probes are not trivial
    expect((ts.under as unknown[][])[0].length).toBeGreaterThan(3000);
    expect((ts.searches as Array<{ truncated: boolean }>).some((s) => s.truncated)).toBe(true);
    expect((ts.trees as Array<{ hasMore: boolean }>).some((t) => t.hasMore)).toBe(true);
  });

  it("agrees across several seeds of generated probes", async () => {
    const packs = syntheticPacks();
    const raw = buildIndexBytes(packs);
    for (const seed of [2, 3, 4]) await compareIndex(raw, probesFor(packs, seed, 150));
  });

  it("agrees on indexes with no files, no packs, and a single path", async () => {
    await compareIndex(buildIndexBytes([]), smallProbes);
    await compareIndex(buildIndexBytes([{ packName: "empty.pack", fileNames: [] }]), smallProbes);
    await compareIndex(buildIndexBytes([{ packName: "one.pack", fileNames: ["Only/One.txt"] }]), smallProbes);
  });

  it("agrees on identity checks", async () => {
    const raw = buildIndexBytes(syntheticPacks());
    const variants: VanillaPackIndexIdentity[] = [
      indexIdentity,
      { ...indexIdentity, game: "wh2" },
      { ...indexIdentity, dataFolder: "c:\\games\\wh3\\data" },
      { ...indexIdentity, manifestSize: 12346 },
      { ...indexIdentity, manifestMtimeMs: 1700000000000.5 },
      { ...indexIdentity, packCount: 6 },
    ];
    const statuses = [];
    for (const identity of variants) statuses.push((await compareIndex(raw, smallProbes, identity)).status);
    expect(statuses).toEqual(["ready", "miss", "miss", "miss", "miss", "miss"]);
  });

  it("agrees on identities that are not objects or lack fields", async () => {
    const packs = [{ packName: "a.pack", fileNames: ["a", "b"] }];
    for (const identity of [null, 7, "text", [], { game: 5, dataFolder: null, manifestSize: "1" }, {}]) {
      const raw = buildIndexBytes(packs, identity as unknown as VanillaPackIndexIdentity);
      const without = await compareIndex(raw, smallProbes);
      expect(without.status).toBe("ready");
      expect((await compareIndex(raw, smallProbes, indexIdentity)).status).toBe("miss");
    }
  });

  it("agrees on files that are not usable indexes", async () => {
    const good = buildIndexBytes([{ packName: "a.pack", fileNames: ["a", "ab", "b"] }]);
    const cases: Record<string, Uint8Array> = {
      empty: Buffer.alloc(0),
      "shorter than header": good.subarray(0, 31),
      "header only": good.subarray(0, 32),
      "foreign magic": patch32(good, 0, 0x57564650),
      "old version": patch32(good, 4, 1),
      "future version": patch32(good, 4, 3),
      "identity too long": patch32(good, 8, 1e6),
      "count too high": patch32(good, 12, 4),
      "count too low": patch32(good, 12, 2),
      "block length too long": patch32(good, 16, good.length),
      "odd checkpoint region": patch32(good, 20, 5),
      "odd pack id region": patch32(good, 24, 5),
      "pack id region too short": patch32(good, 24, 4),
      "pack names too long": patch32(good, 28, 999),
      "pack names empty": patch32(good, 28, 0),
      "trailing bytes": Buffer.concat([good, Buffer.from([1, 2, 3])]),
      "last byte missing": good.subarray(0, good.length - 1),
      "identity broken": Buffer.concat([
        good.subarray(0, 32),
        Buffer.from("{nope".padEnd(good.readUInt32LE(8), "x")),
        good.subarray(32 + good.readUInt32LE(8)),
      ]),
    };
    // a BOM before the identity JSON makes JSON.parse fail: rebuild the file with it
    const identityText = Buffer.from(JSON.stringify(indexIdentity), "utf8");
    const bom = Buffer.from("\ufeff", "utf8");
    cases["identity bom"] = Buffer.concat([
      patch32(good, 8, identityText.length + bom.length).subarray(0, 32),
      bom,
      good.subarray(32),
    ]);
    const verdicts: Record<string, string> = {};
    for (const [name, raw] of Object.entries(cases)) verdicts[name] = (await compareIndex(raw, smallProbes)).status;
    expect(verdicts["trailing bytes"]).toBe("ready");
    expect(verdicts["pack names empty"]).toBe("ready");
    expect(verdicts["identity bom"]).toBe("miss");
    expect(verdicts["count too low"]).toBe("miss");
    expect(verdicts["old version"]).toBe("miss");
  });

  it("agrees on damaged blocks that still open (garbage in, the same garbage out)", { timeout: 120_000 }, async () => {
    const packs = syntheticPacks();
    const raw = buildIndexBytes(packs);
    const probes = probesFor(packs, 5, 40);
    const identityLength = raw.readUInt32LE(8);
    const blockStart = 32 + identityLength;
    const blockLength = raw.readUInt32LE(16);
    for (const at of [blockStart, blockStart + 3, blockStart + 1000, blockStart + Math.floor(blockLength / 2)]) {
      const copy = Buffer.from(raw);
      copy[at] ^= 0x15;
      await compareIndex(copy, probes);
    }
    // damaged checkpoints and pack ids
    const checkpointStart = blockStart + blockLength;
    for (const at of [checkpointStart, checkpointStart + 5]) {
      const copy = Buffer.from(raw);
      copy[at] ^= 0x03;
      await compareIndex(copy, probes);
    }
    const packIdStart = checkpointStart + raw.readUInt32LE(20);
    const copy = Buffer.from(raw);
    copy.writeUInt16LE(60000, packIdStart + 6); // names no pack
    await compareIndex(copy, probes);
  });

  it("misses, never errors, for a file that is not zstd or does not exist", async () => {
    const c = commands();
    const raw = nodePath.join(directory, "raw.bin");
    fs.writeFileSync(raw, buildIndexBytes(syntheticPacks())); // the right bytes, but not compressed
    expect((await c.vanillaPackIndexOpen({ path: raw })).status).toBe("miss");
    expect((await c.vanillaPackFilesCacheOpen({ path: raw })).status).toBe("miss");
    const gone = nodePath.join(directory, "missing.bin");
    expect((await c.vanillaPackIndexOpen({ path: gone })).status).toBe("miss");
    expect((await c.vanillaPackFilesCacheOpen({ path: gone })).status).toBe("miss");
    await expect(c.vanillaPackIndexFind({ path: gone, files: ["a"] })).rejects.toMatchObject({ code: "CACHE_MISS" });
    await expect(c.vanillaPackFilesCachePack({ path: gone, packPath: "a" })).rejects.toMatchObject({
      code: "CACHE_MISS",
    });
  });

  it("serves reads for a path never opened, reopens a rebuilt file and releases it on close", async () => {
    const c = commands();
    const file = await writeCompressed(
      directory,
      "index.bin",
      buildIndexBytes([{ packName: "a.pack", fileNames: ["x"] }]),
    );
    expect((await c.vanillaPackIndexFind({ path: file, files: ["X", "y"] })).packs).toEqual(["a.pack", null]);
    // rebuilt with another file: the next read sees it, no explicit open needed
    await writeCompressed(directory, "index.bin", buildIndexBytes([{ packName: "b.pack", fileNames: ["x", "y"] }]));
    expect((await c.vanillaPackIndexFind({ path: file, files: ["X", "y"] })).packs).toEqual(["b.pack", "b.pack"]);
    // the reader holds no file handle: replacing the file by rename works while it is open
    const next = await writeCompressed(
      directory,
      "next.bin",
      buildIndexBytes([{ packName: "c.pack", fileNames: ["x"] }]),
    );
    fs.renameSync(next, file);
    expect((await c.vanillaPackIndexFind({ path: file, files: ["x"] })).packs).toEqual(["c.pack"]);
    expect(await c.vanillaCacheClose({ path: file })).toEqual({ closed: true });
    expect(await c.vanillaCacheClose({ path: file })).toEqual({ closed: false });
  });
});

describe.skipIf(!binding)("Rust vanilla pack files cache reader against the TypeScript reader", () => {
  it("reads every record shape like the TypeScript code", async () => {
    const ts = await compareFilesCache(buildFilesCacheBytes());
    expect(ts.status).toBe("ready");
    expect(ts.packs).toHaveLength(10);
    expect(ts.validation).toMatchObject({ valid: true, entryCount: 10 });
    expect(ts.records!.every((r) => r !== "invalid")).toBe(true);
  });

  it("agrees on an empty cache and on one entry", async () => {
    expect((await compareFilesCache(buildFilesCacheBytes({ version: 4, entries: {} }))).packs).toEqual([]);
    await compareFilesCache(
      buildFilesCacheBytes({ version: 4, entries: { only: expandedEntry(packedFiles(["a"], 0)) } }),
    );
  });

  it("agrees on files that are not usable caches", async () => {
    const good = buildFilesCacheBytes();
    const cases: Record<string, Uint8Array> = {
      empty: Buffer.alloc(0),
      "magic only": good.subarray(0, 4),
      "no entry count": good.subarray(0, 8),
      "old json": Buffer.from('{"version":2}', "utf8"),
      "foreign magic": Buffer.concat([Buffer.from("WVPI"), good.subarray(4)]),
      "old version": patch32(good, 4, 3),
      "too many entries": patch32(good, 8, 100_001),
      "more entries than records": patch32(good, 8, 11),
      "fewer entries than records": patch32(good, 8, 9),
      "trailing byte": Buffer.concat([good, Buffer.from([0])]),
      "last byte missing": good.subarray(0, good.length - 1),
      "invalid kind": Buffer.concat([good.subarray(0, 12), Buffer.from([3]), good.subarray(13)]),
      "kind zero": Buffer.concat([good.subarray(0, 12), Buffer.from([0]), good.subarray(13)]),
      "record longer than the file": patch32(good, 13, good.length),
      "record shorter than its contents": patch32(good, 13, 5),
    };
    for (const cut of [20, 100, Math.floor(good.length / 2), good.length - 5])
      cases[`cut at ${cut}`] = good.subarray(0, cut);
    for (const [name, raw] of Object.entries(cases)) {
      const ts = await compareFilesCache(raw);
      if (name === "old version" || name === "foreign magic") expect(ts.status).toBe("miss");
    }
  });

  it("agrees on records that are damaged inside while the directory is intact", async () => {
    const good = buildFilesCacheBytes();
    const directoryOf = indexVanillaPackFilesCache(Buffer.from(good))!;
    const records = [...directoryOf.values()];
    const expanded = records.find((r) => r.packPath.endsWith("data.pack"))!;
    const names = records.find((r) => r.packPath.endsWith("legacy.pack"))!;
    const damaged: Record<string, Buffer> = {};
    const flipLast = (record: { dataOffset: number; dataLength: number }, mask: number) => {
      const copy = Buffer.from(good);
      copy[record.dataOffset + record.dataLength - 1] ^= mask;
      return copy;
    };
    damaged["compression flag 2"] = (() => {
      const copy = Buffer.from(good);
      copy[expanded.dataOffset + expanded.dataLength - 1] = 2;
      return copy;
    })();
    damaged["compression flag flipped"] = flipLast(expanded, 1);
    damaged["names last byte"] = flipLast(names, 0x20);
    damaged["extra byte inside record"] = (() => {
      // grow the record by one byte without moving anything else: the next record becomes garbage
      const copy = Buffer.from(good);
      copy.writeUInt32LE(expanded.dataLength + 1, expanded.dataOffset - 4);
      return copy;
    })();
    const legacyPath = Buffer.from("C:\\mods\\legacy.pack");
    const nameCountAt = names.dataOffset + 4 + legacyPath.length + 16;
    damaged["names count raised"] = patch32(good, nameCountAt, 5_000_001);
    damaged["names count raised a little"] = patch32(good, nameCountAt, 99);
    damaged["names count lowered"] = patch32(good, nameCountAt, 1);
    damaged["prefix longer than previous"] = patch32(good, nameCountAt + 4, 9);
    // the directory carries size and mtime that the record decode compares: change the path text instead
    damaged["path text changed"] = (() => {
      const copy = Buffer.from(good);
      copy[names.dataOffset + 4 + 3] ^= 1;
      return copy;
    })();
    for (const [name, raw] of Object.entries(damaged)) {
      const ts = await compareFilesCache(raw);
      if (name === "compression flag 2") {
        expect(ts.records).toContain("invalid");
        expect(ts.validation!.valid).toBe(false);
      }
    }
  });

  it("agrees on a repeated pack path (the Map keeps the first position and the last record)", async () => {
    const cache = {
      version: 4 as const,
      entries: {
        a: { size: 1, lastChangedLocal: 1, packedFileNames: ["x"] },
        b: { size: 2, lastChangedLocal: 2, packedFileNames: ["y"] },
        c: { size: 3, lastChangedLocal: 3, packedFileNames: ["zz"] },
      },
    };
    const raw = buildFilesCacheBytes(cache);
    const third = [...indexVanillaPackFilesCache(Buffer.from(raw))!.values()][2];
    const copy = Buffer.from(raw);
    copy[third.dataOffset + 4] = "a".charCodeAt(0);
    const ts = await compareFilesCache(copy);
    expect(ts.packs!.map((p) => p.packPath)).toEqual(["a", "b"]);
    expect(ts.packs![0].size).toBe(3);
  });

  it("finds a pack by exact path first and by a case and slash insensitive path second", async () => {
    const c = commands();
    const file = await writeCompressed(directory, "files.bin", buildFilesCacheBytes());
    const exact = await c.vanillaPackFilesCachePack({ path: file, packPath: "C:\\game\\data\\data.pack" });
    const loose = await c.vanillaPackFilesCachePack({ path: file, packPath: "c:/GAME/data/DATA.pack" });
    expect(loose).toEqual(exact);
    await expect(
      c.vanillaPackFilesCachePack({ path: file, packPath: "C:\\game\\data\\nope.pack" }),
    ).rejects.toMatchObject({
      code: "CACHE_MISS",
    });
    await c.vanillaCacheClose({ path: file });
  });

  it("reports an undecodable record as CACHE_INVALID without failing the others", async () => {
    const c = commands();
    const good = buildFilesCacheBytes();
    const record = [...indexVanillaPackFilesCache(Buffer.from(good))!.values()].find((r) =>
      r.packPath.endsWith("\\data.pack"),
    )!;
    const copy = Buffer.from(good);
    copy[record.dataOffset + record.dataLength - 1] = 7;
    const file = await writeCompressed(directory, "files.bin", copy);
    const error = await c.vanillaPackFilesCachePack({ path: file, packPath: record.packPath }).catch((e) => e);
    expect(error).toBeInstanceOf(BackendCommandError);
    expect(error.code).toBe("CACHE_INVALID");
    expect((await c.vanillaPackFilesCachePack({ path: file, packPath: "C:\\mods\\legacy.pack" })).kind).toBe(
      "namesOnly",
    );
    expect((await c.vanillaPackFilesCacheValidate({ path: file })).valid).toBe(false);
    await c.vanillaCacheClose({ path: file });
  });

  it("is the format WH3AssetHost reads: the bytes are the TypeScript encoder's, unchanged by the reader", async () => {
    const raw = buildFilesCacheBytes();
    const file = await writeCompressed(directory, "files.bin", raw);
    const before = fs.readFileSync(file);
    await dumpRustFilesCache(file);
    expect(Buffer.compare(fs.readFileSync(file), before)).toBe(0);
    expect(Buffer.compare(Buffer.from(await compress(raw, 1)), before)).toBe(0);
    expect(raw.subarray(0, 4).toString("ascii")).toBe("WVFC");
    expect(raw.readUInt32LE(4)).toBe(4);
    const data = syntheticFilesCache().entries["C:\\game\\data\\data.pack"];
    expect(data.packedFiles).toHaveLength(9);
  });
});
