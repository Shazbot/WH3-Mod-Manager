import { mkdirSync, mkdtempSync, rmSync, truncateSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as zlib from "node:zlib";
import { afterAll, describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { openNativePackReader, readPackIndexNative, readPackIndexMetadataNativeAsync } from "../../src/packCore/nativePackReader";
import { readPackIndex, readPayload, readRawPayload } from "../../src/packCore/packFile";
import {
  packGameSupportsCompression,
  packGameToHeader,
  packGames,
  type PackGame,
} from "../../src/packCore/gameContext";
import type { CorePack } from "../../src/packCore/types";
import { lz4CompressFrame } from "../helpers/lz4Frame";

const tempRoot = mkdtempSync(path.join(os.tmpdir(), "whmm-pack-reader-"));
afterAll(() => rmSync(tempRoot, { recursive: true, force: true }));

/** mulberry32: small deterministic PRNG. */
const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

interface BuildEntry {
  name: Buffer | string;
  payload: Buffer;
  compressed?: boolean;
  hash?: number;
}
interface BuildOptions {
  game?: PackGame;
  mask?: number;
  deps?: (Buffer | string)[];
  entries?: BuildEntry[];
  trailing?: Buffer;
}

const bytes = (value: Buffer | string) => (typeof value === "string" ? Buffer.from(value, "utf8") : value);

/** Builds a pack byte-for-byte, allowing names and dependencies that writeRawPack would reject. */
const buildPack = ({
  game = "wh3",
  mask = 3,
  deps = [],
  entries = [],
  trailing = Buffer.alloc(0),
}: BuildOptions = {}) => {
  const hasHash = (mask & 0x40) !== 0;
  const depBytes = Buffer.concat(deps.flatMap((d) => [bytes(d), Buffer.from([0])]));
  const index = Buffer.concat(
    entries.flatMap((e) => {
      const head = Buffer.alloc(4 + (hasHash ? 4 : 0) + (packGameSupportsCompression[game] ? 1 : 0));
      let at = head.writeInt32LE(e.payload.length, 0);
      if (hasHash) at = head.writeUInt32LE(e.hash ?? 0, at);
      if (packGameSupportsCompression[game]) head.writeUInt8(e.compressed ? 1 : 0, at);
      return [head, bytes(e.name), Buffer.from([0])];
    }),
  );
  const header = Buffer.alloc(28);
  header.write(packGameToHeader[game], 0, "ascii");
  header.writeInt32LE(mask, 4);
  header.writeInt32LE(deps.length, 8);
  header.writeInt32LE(depBytes.length, 12);
  header.writeInt32LE(entries.length, 16);
  header.writeInt32LE(index.length, 20);
  Buffer.from([0xff, 0xff, 0xff, 0x7f]).copy(header, 24);
  return Buffer.concat([header, depBytes, index, ...entries.map((e) => e.payload), trailing]);
};

let counter = 0;
const writePack = (data: Buffer) => {
  const file = path.join(tempRoot, `p${counter++}.pack`);
  writeFileSync(file, data);
  return file;
};

type Outcome<T> = { ok: true; value: T } | { ok: false; message: string };
const outcome = <T>(run: () => T): Outcome<T> => {
  try {
    return { ok: true, value: run() };
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
};
const asyncOutcome = async <T>(run: () => Promise<T>): Promise<Outcome<T>> => {
  try {
    return { ok: true, value: await run() };
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
};

const compareIndex = (file: string, game: PackGame, maxIndexBytes?: number) => {
  const context = { game, ...(maxIndexBytes === undefined ? {} : { maxIndexBytes }) };
  const ts = outcome(() => readPackIndex(file, context));
  const native = outcome(() => readPackIndexNative(file, context) as CorePack);
  expect(native).toEqual(ts);
  return ts;
};

const text = (n: number) => Buffer.from("warhammer mod manager ".repeat(Math.ceil(n / 22)).slice(0, n));

const nativeAvailable = !!getNativeBinding();

describe.skipIf(!nativeAvailable)("native pack reader vs readPackIndex", () => {
  const sampleEntries = async (): Promise<BuildEntry[]> => [
    { name: "plain.bin", payload: Buffer.from([1, 2, 3]) },
    { name: "db\\zstd.bin", payload: zlib.zstdCompressSync(text(5000)), compressed: true, hash: 0xdeadbeef },
    { name: "lz4.bin", payload: await lz4CompressFrame(text(3000)), compressed: true, hash: 7 },
    { name: "zlib.bin", payload: zlib.deflateSync(text(900)), compressed: true, hash: 0 },
    { name: "empty.bin", payload: Buffer.alloc(0) },
  ];

  for (const game of packGames) {
    for (const mask of [3, 0x43]) {
      it(`matches for ${game} mask 0x${mask.toString(16)} with payloads`, async () => {
        const compress = packGameSupportsCompression[game];
        const entries = (await sampleEntries()).map((e) => ({ ...e, compressed: compress && e.compressed }));
        const file = writePack(
          buildPack({ game, mask, deps: ["a.pack", "bé.pack"], entries, trailing: Buffer.from([1, 2, 3, 4]) }),
        );
        const ts = compareIndex(file, game);
        expect(ts.ok).toBe(true);
        const pack = (ts as { value: CorePack }).value;
        expect(pack.entries.some((e) => "file_name_hash" in e)).toBe((mask & 0x40) !== 0);

        const reader = openNativePackReader(file, { game })!;
        expect(reader.entryCount).toBe(pack.entries.length);
        expect(reader.fileSize).toBe(pack.fileSize);
        for (let i = 0; i < pack.entries.length; i++) {
          expect(reader.readRaw(i)).toEqual(readRawPayload(pack, pack.entries[i]));
          const expected = await asyncOutcome(() => readPayload(pack, pack.entries[i]));
          expect(await asyncOutcome(() => reader.readPayload(i))).toEqual(expected);
        }
        reader.close();
      });
    }
  }

  it("matches for zero entries, no dependencies and trailing bytes only", () => {
    for (const trailing of [Buffer.alloc(0), Buffer.from("tail")]) {
      expect(compareIndex(writePack(buildPack({ trailing })), "wh3").ok).toBe(true);
    }
  });

  it("decodes non-ASCII and invalid UTF-8 names and dependencies identically", () => {
    const names: Buffer[] = [
      Buffer.from("text\\café\\日本語.txt", "utf8"),
      Buffer.from("emoji\\\u{1f600}.bin", "utf8"),
      Buffer.from([0x61, 0xff, 0x62]),
      Buffer.from([0xc3]),
      Buffer.from([0xc0, 0xaf, 0x41]),
      Buffer.from([0xed, 0xa0, 0x80, 0x41]),
      Buffer.from([0xf0, 0x9f, 0x98]),
      Buffer.from([0xf4, 0x90, 0x80, 0x80]),
      Buffer.from([0xef, 0xbb, 0xbf, 0x42]),
      Buffer.from([0xe2, 0x82]),
      Buffer.from([0x80, 0x80, 0x80]),
    ];
    for (const mask of [3, 0x43]) {
      const entries = names.map((name, i) => ({ name, payload: Buffer.from([i]), hash: i }));
      const file = writePack(buildPack({ mask, entries, deps: [Buffer.from([0xff, 0xfe]), "ok.pack"] }));
      const result = compareIndex(file, "wh3");
      expect(result.ok).toBe(true);
    }
  });

  it("resolves the path like path.resolve", () => {
    const file = writePack(buildPack());
    const sub = path.join(tempRoot, "sub");
    mkdirSync(sub, { recursive: true });
    for (const given of [
      file,
      file.replace(/\\/g, "/"),
      path.join(sub, "..", path.basename(file)),
      `${sub}\\..\\${path.basename(file)}`,
    ]) {
      const ts = outcome(() => readPackIndex(given, { game: "wh3" }));
      const native = outcome(() => readPackIndexNative(given, { game: "wh3" }) as CorePack);
      expect(native).toEqual(ts);
      expect((ts as { value: CorePack }).value.path).toBe(path.resolve(given));
    }
  });

  it("opens asynchronously", async () => {
    const file = writePack(buildPack({ entries: [{ name: "a", payload: Buffer.from([5]) }] }));
    const tsIndex = readPackIndex(file, { game: "wh3" });
    const nativeIndex = await readPackIndexMetadataNativeAsync(file, { game: "wh3" });
    expect(nativeIndex?.fileSize).toBe(tsIndex.fileSize);
    expect(nativeIndex?.header).toMatchObject({
      signature: tsIndex.header.signature,
      byteMask: tsIndex.header.byteMask,
      refFileCount: tsIndex.header.refFileCount,
      dependencyIndexSize: tsIndex.header.dependencyIndexSize,
      fileCount: tsIndex.header.fileCount,
      fileIndexSize: tsIndex.header.fileIndexSize,
      headerBuffer: tsIndex.header.headerBuffer,
    });
    expect(nativeIndex?.dependencies).toEqual(tsIndex.dependencies);
    expect(nativeIndex?.entries).toEqual(tsIndex.entries);
    const reader = await getNativeBinding()!.NativePackReader.openAsync(file, "wh3");
    expect(reader.entryCount).toBe(1);
    expect(await reader.readPayload(0)).toEqual(Buffer.from([5]));
    const entry = readPackIndex(file, { game: "wh3" }).entries[0];
    expect(await reader.readPayloadAt(entry.name, entry.start_pos, entry.file_size, entry.is_compressed)).toEqual(
      Buffer.from([5]),
    );
    await expect(reader.readPayloadAt("missing", entry.start_pos, entry.file_size, entry.is_compressed)).rejects.toThrow(
      /Pack entry metadata not found/,
    );
    reader.close();
    await expect(getNativeBinding()!.NativePackReader.openAsync(file, "wh2", 0)).rejects.toThrow(/index/);
  });

  describe("explicit failures", () => {
    const base = async () => buildPack({ deps: ["d.pack"], entries: [{ name: "x", payload: Buffer.from([1, 2]) }] });
    const patch = (buf: Buffer, at: number, value: number) => {
      const copy = Buffer.from(buf);
      copy.writeInt32LE(value, at);
      return copy;
    };
    const cases: [string, (b: Buffer) => Buffer, string, PackGame?, number?][] = [
      ["truncated header", (b) => b.subarray(0, 10), "header is truncated (10 bytes)"],
      ["wrong signature", (b) => b, "does not match game attila", "attila"],
      ["negative reference count", (b) => patch(b, 8, -1), "reference count is negative (-1)"],
      ["negative dependency size", (b) => patch(b, 12, -5), "dependency index size is negative (-5)"],
      ["negative file count", (b) => patch(b, 16, -2), "file count is negative (-2)"],
      ["negative index size", (b) => patch(b, 20, -9), "file index size is negative (-9)"],
      ["huge index section", (b) => patch(b, 20, 0x7fffffff), "index section exceeds configured"],
      ["huge dependency section", (b) => patch(b, 12, 0x7fffffff), "index section exceeds configured"],
      ["combined limit", (b) => b, "combined indexes exceed configured 8", "wh3", 8],
      ["index beyond file", (b) => patch(b, 20, 5000), "beyond file size"],
      ["file count too large", (b) => patch(b, 16, 99), "cannot fit in"],
      ["short payload", (b) => b.subarray(0, b.length - 1), "payload for entry 0 ends at"],
      [
        "unterminated dependency",
        (b) => Buffer.concat([b.subarray(0, 34), Buffer.from("z"), b.subarray(35)]),
        "not null terminated",
      ],
      [
        "bad compression flag",
        (b) => Buffer.concat([b.subarray(0, 39), Buffer.from([2]), b.subarray(40)]),
        "Invalid packed-file compression flag 2 at 4",
      ],
      [
        "unterminated name",
        (b) => Buffer.concat([b.subarray(0, 41), Buffer.from("q"), b.subarray(42)]),
        "could not parse packed-file index entry 0",
      ],
      ["negative entry size", (b) => patch(b, 35, -1), "negative payload size"],
      ["empty name", (b) => Buffer.concat([b.subarray(0, 40), Buffer.from([0]), b.subarray(41)]), "empty filename"],
      [
        "unclaimed index bytes",
        (b) => Buffer.concat([patch(b, 20, 10).subarray(0, 42), Buffer.from([0, 0, 0]), b.subarray(42)]),
        "unclaimed trailing bytes",
      ],
      ["trailing limit", (b) => Buffer.concat([b, Buffer.alloc(30)]), "trailing data exceeds configured 20", "wh3", 20],
    ];
    for (const [name, mutate, fragment, game = "wh3", max] of cases) {
      it(`${name}: same message`, async () => {
        const result = compareIndex(writePack(mutate(await base())), game, max);
        expect(result.ok).toBe(false);
        expect((result as { message: string }).message).toContain(fragment);
      });
    }

    it("accepts a signature whose bytes differ only in the high bit (ascii decoding strips it)", async () => {
      const data = await base();
      data[0] |= 0x80;
      expect(compareIndex(writePack(data), "wh3").ok).toBe(true);
    });

    it("missing file and invalid limits", () => {
      const missing = path.join(tempRoot, "missing.pack");
      const ts = outcome(() => readPackIndex(missing, { game: "wh3" }));
      const native = outcome(() => readPackIndexNative(missing, { game: "wh3" }));
      expect(native).toEqual(ts);
      for (const bad of [-1, 1.5, NaN, Infinity]) {
        const context = { game: "wh3" as const, maxIndexBytes: bad };
        expect(outcome(() => readPackIndexNative(missing, context))).toEqual(
          outcome(() => readPackIndex(missing, context)),
        );
      }
    });
  });

  it("agrees with TypeScript on seeded mutations", async () => {
    const entries = await sampleEntries();
    const bases = [
      {
        game: "wh3" as const,
        data: buildPack({ mask: 0x43, deps: ["a.pack", "b.pack"], entries, trailing: Buffer.from("tail") }),
      },
      { game: "wh3" as const, data: buildPack({ entries: entries.slice(0, 2) }) },
      {
        game: "attila" as const,
        data: buildPack({ game: "attila", entries: entries.map((e) => ({ ...e, compressed: false })) }),
      },
      { game: "shogun2" as const, data: buildPack({ game: "shogun2", deps: ["x"], entries: entries.slice(0, 1) }) },
    ];
    const random = prng(0xc0ffee);
    const pick = (n: number) => Math.floor(random() * n);
    let accepted = 0;
    for (let i = 0; i < 300; i++) {
      const { game, data } = bases[i % bases.length];
      let copy = Buffer.from(data);
      const kind = pick(5);
      const indexEnd = 28 + copy.readInt32LE(12) + copy.readInt32LE(20);
      if (kind === 0) copy = copy.subarray(0, pick(copy.length + 1));
      else if (kind === 1) for (let n = 0; n <= pick(3); n++) copy[pick(28)] ^= 1 << pick(8);
      else if (kind === 2)
        for (let n = 0; n <= pick(3); n++) copy[28 + pick(Math.max(1, indexEnd - 28))] ^= 1 << pick(8);
      else if (kind === 3) {
        const field = [8, 12, 16, 20][pick(4)];
        const values = [0x7fffffff, -1, 0x10000, copy.readInt32LE(field) + 1 + pick(5), 0];
        copy.writeInt32LE(values[pick(values.length)], field);
      } else {
        copy = Buffer.concat([copy, Buffer.alloc(pick(20), pick(256))]);
        copy[28 + pick(Math.max(1, indexEnd - 28))] = pick(256);
      }
      const max = pick(4) === 0 ? 64 : undefined;
      if (compareIndex(writePack(copy), game, max).ok) accepted++;
    }
    expect(accepted).toBeGreaterThan(0);
  });

  describe("reader behaviour", () => {
    it("rejects every call after close with the TS wording", async () => {
      const file = writePack(buildPack({ entries: [{ name: "a", payload: Buffer.from([1]) }] }));
      const reader = openNativePackReader(file, { game: "wh3" })!;
      reader.close();
      reader.close();
      const message = `Pack reader is closed for ${path.resolve(file)}`;
      expect(() => reader.readRaw(0)).toThrow(message);
      expect(() => reader.toCorePack()).toThrow(message);
      expect(() => reader.entryCount).toThrow(message);
      expect(() => reader.fileSize).toThrow(message);
      expect(() => reader.readPayload(0)).toThrow(message);
    });

    it("validates entry index and payload limits like TS", async () => {
      const file = writePack(
        buildPack({
          entries: [
            { name: "a", payload: Buffer.from([1, 2, 3, 4]) },
            { name: "z", payload: zlib.zstdCompressSync(text(500)), compressed: true },
          ],
        }),
      );
      const pack = readPackIndex(file, { game: "wh3" });
      const reader = openNativePackReader(file, { game: "wh3" })!;
      expect(() => reader.readRaw(5)).toThrow(/Invalid entry index 5/);
      for (const max of [0, 3, 100, 500, 1000, undefined]) {
        for (let i = 0; i < 2; i++) {
          const expected = await asyncOutcome(() =>
            readPayload(pack, pack.entries[i], { game: "wh3", maxLogicalPayloadBytes: max }),
          );
          const actual = await asyncOutcome(() => reader.readPayload(i, max));
          expect(actual).toEqual(expected);
        }
      }
      for (const bad of [-1, 2.5, NaN]) {
        const expected = await asyncOutcome(() =>
          readPayload(pack, pack.entries[0], { game: "wh3", maxLogicalPayloadBytes: bad }),
        );
        expect(await asyncOutcome(async () => reader.readPayload(0, bad))).toEqual(expected);
      }
      reader.close();
    });

    it("garbage compressed payloads fail with the same message", async () => {
      const file = writePack(
        buildPack({
          entries: [{ name: "g.bin", payload: Buffer.from("not compressed at all, honest"), compressed: true }],
        }),
      );
      const pack = readPackIndex(file, { game: "wh3" });
      const reader = openNativePackReader(file, { game: "wh3" })!;
      expect(await asyncOutcome(() => reader.readPayload(0))).toEqual(
        await asyncOutcome(() => readPayload(pack, pack.entries[0])),
      );
      reader.close();
    });

    it("reports a short read when the file shrinks after open", async () => {
      const file = writePack(buildPack({ entries: [{ name: "a", payload: Buffer.alloc(100, 7) }] }));
      const pack = readPackIndex(file, { game: "wh3" });
      const reader = openNativePackReader(file, { game: "wh3" })!;
      truncateSync(file, pack.entries[0].start_pos + 40);
      const expected = outcome(() => readRawPayload(pack, pack.entries[0]));
      expect(expected.ok).toBe(false);
      expect(outcome(() => reader.readRaw(0))).toEqual(expected);
      expect(await asyncOutcome(() => reader.readPayload(0))).toEqual(expected);
      reader.close();
    });

    it("allows the file to be deleted while open (Windows share flags)", () => {
      const file = writePack(buildPack({ entries: [{ name: "a", payload: Buffer.from([1]) }] }));
      const reader = openNativePackReader(file, { game: "wh3" })!;
      rmSync(file);
      expect(reader.entryCount).toBe(1);
      reader.close();
    });

    it("serves concurrent reads from one handle", async () => {
      const entries = Array.from({ length: 20 }, (_, i) => ({ name: `f${i}`, payload: Buffer.alloc(300 + i, i) }));
      const file = writePack(buildPack({ entries }));
      const reader = openNativePackReader(file, { game: "wh3" })!;
      const results = await Promise.all(entries.map((_, i) => reader.readPayload(i)));
      results.forEach((buf, i) => expect(buf).toEqual(entries[i].payload));
      reader.close();
    });
  });
});

describe("without the native binding", () => {
  it("readPackIndexNative returns undefined when the binding is unavailable", () => {
    if (nativeAvailable) return;
    expect(readPackIndexNative("x", { game: "wh3" })).toBeUndefined();
    expect(openNativePackReader("x", { game: "wh3" })).toBeUndefined();
  });
});
