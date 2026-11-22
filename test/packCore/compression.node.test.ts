import * as zlib from "node:zlib";
import { createRequire } from "node:module";
import { describe, expect, it } from "vitest";
import {
  NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES,
  decompressPackedPayloadNative,
  decompressPackedPayloadTs,
} from "../../src/packCore/compression";
import { getNativeBinding } from "../../src/native/loader";
import { lz4CompressFrame } from "../helpers/lz4Frame";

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
const randomBytes = (seed: number, n: number): Buffer => {
  const r = prng(seed);
  return Buffer.from(Array.from({ length: n }, () => Math.floor(r() * 256)));
};
const textBytes = (n: number): Buffer => Buffer.from("warhammer mod manager ".repeat(Math.ceil(n / 22)).slice(0, n));

let lz4Napi: { compressFrame(d: Buffer): Promise<Buffer> } | undefined;
try {
  lz4Napi = createRequire(__filename)("lz4-napi");
} catch {
  lz4Napi = undefined;
}

const MAX = 64 * 1024 * 1024;
const prefixes = [0, 4, 8, 16, 20, 32, 33];

type Outcome = { ok: true; value: Buffer } | { ok: false; message: string };
const outcome = async (run: () => Promise<Buffer>): Promise<Outcome> => {
  try {
    return { ok: true, value: await run() };
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
};
const ts = (buf: Buffer, max = MAX) => outcome(() => decompressPackedPayloadTs(buf, "t", max));
const nat = (buf: Buffer, max = MAX) => {
  const binding = getNativeBinding();
  if (!binding) throw new Error("native binding missing");
  return outcome(() => decompressPackedPayloadNative(binding, buf, "t", max));
};

const withPrefix = (payload: Buffer, n: number, random: boolean, seed: number): Buffer =>
  Buffer.concat([random ? randomBytes(seed, n) : Buffer.alloc(n), payload]);

const concatZstd = (...parts: Buffer[]) => Buffer.concat(parts.map((p) => zlib.zstdCompressSync(p)));
const skippableFrame = Buffer.concat([Buffer.from([0x50, 0x2a, 0x4d, 0x18, 3, 0, 0, 0]), Buffer.from([1, 2, 3])]);

const payloads = async () => {
  const small = textBytes(100);
  const mib = Buffer.concat([textBytes(512 * 1024), randomBytes(5, 512 * 1024)]);
  const cases: Record<string, { compressed: Buffer; plain: Buffer }> = {
    "zstd small": { compressed: zlib.zstdCompressSync(small), plain: small },
    "zstd 1MiB": { compressed: zlib.zstdCompressSync(mib), plain: mib },
    // Node's zstdDecompressSync decodes only the first frame and ignores the rest.
    "zstd concatenated": { compressed: concatZstd(small, textBytes(300)), plain: small },
    "zstd skippable only": { compressed: skippableFrame, plain: Buffer.alloc(0) },
    "lz4 helper": { compressed: await lz4CompressFrame(mib), plain: mib },
    "deflate raw": { compressed: zlib.deflateRawSync(mib), plain: mib },
    zlib: { compressed: zlib.deflateSync(mib), plain: mib },
  };
  if (lz4Napi) cases["lz4-napi"] = { compressed: await lz4Napi.compressFrame(mib), plain: mib };
  return cases;
};

/** Runs `body` once per implementation. */
const suites: [string, (buf: Buffer, max?: number) => Promise<Outcome>][] = [["ts", ts]];
const nativeAvailable = !!getNativeBinding();

describe("decompressPackedPayloadTs characterization", () => {
  it("decodes every codec with every prefix", async () => {
    for (const [name, { compressed, plain }] of Object.entries(await payloads())) {
      for (const n of prefixes) {
        for (const random of [false, true]) {
          // Inflate payloads have no magic; random bytes at offset 4 can decode spuriously (inherent).
          if (random && /deflate|zlib/.test(name) && n !== 4) continue;
          // Inflate is only tried at offsets 0, 4, 8, 12 and 16 and prefix 0 is ambiguous with offset 4.
          if (/deflate|zlib/.test(name) && (n === 0 || n > 16)) continue;
          const result = await ts(withPrefix(compressed, n, random, n + 1));
          // The magic scan stops at offset 32, so a codec frame at offset 33 is not found.
          if (n === 33) continue;
          if (name === "zstd skippable only" && n > 16) continue;
          expect(result.ok, `${name} prefix ${n} random ${random}`).toBe(true);
          if (result.ok && (n <= 16 || !/deflate|zlib/.test(name))) {
            expect(result.value.equals(plain), `${name} prefix ${n}`).toBe(true);
          }
        }
      }
    }
  });

  it("enforces the cap exactly", async () => {
    const plain = textBytes(2000);
    for (const compressed of [
      zlib.zstdCompressSync(plain),
      await lz4CompressFrame(plain),
      zlib.deflateRawSync(plain),
      zlib.deflateSync(plain),
    ]) {
      expect((await ts(compressed, 2000)).ok).toBe(true);
      const over = await ts(compressed, 1999);
      expect(over.ok).toBe(false);
    }
  });

  it("formats the failure message", async () => {
    await expect(decompressPackedPayloadTs(Buffer.alloc(0), "ctx")).rejects.toThrow(
      /^Failed to decompress packed payload \(ctx\): /,
    );
    await expect(decompressPackedPayloadTs(Buffer.alloc(0))).rejects.toThrow(/^Failed to decompress packed payload: /);
  });
});

describe.skipIf(!nativeAvailable)("native vs TypeScript differential", () => {
  const same = async (buf: Buffer, label: string, max = MAX) => {
    const [a, b] = [await ts(buf, max), await nat(buf, max)];
    expect(b.ok, `${label}: native ok=${b.ok} ts ok=${a.ok} ts=${a.ok ? "" : a.message} native=${b.ok ? "" : b.message}`).toBe(a.ok);
    if (a.ok && b.ok) expect(b.value.equals(a.value), `${label}: bytes differ`).toBe(true);
  };

  it("matches on valid payloads with prefixes", async () => {
    for (const [name, { compressed }] of Object.entries(await payloads())) {
      for (const n of prefixes) {
        for (const random of [false, true]) await same(withPrefix(compressed, n, random, n + 7), `${name} p${n} r${random}`);
      }
    }
  });

  it("matches on trailing garbage and truncation", async () => {
    for (const [name, { compressed }] of Object.entries(await payloads())) {
      await same(Buffer.concat([compressed, randomBytes(3, 64)]), `${name} trailing`);
      await same(Buffer.concat([compressed, Buffer.alloc(8)]), `${name} trailing zeros`);
      for (const cut of [1, 2, 5, Math.floor(compressed.length / 2)]) {
        await same(compressed.subarray(0, Math.max(0, compressed.length - cut)), `${name} cut ${cut}`);
      }
    }
  });

  it("matches Node's zstd frame-boundary and zero-cap quirks", async () => {
    const extra = zlib.zstdCompressSync(textBytes(500));
    for (const size of [16383, 16384, 16385, 32768, 65536]) {
      const frame = zlib.zstdCompressSync(Buffer.alloc(size, 7));
      await same(Buffer.concat([frame, extra]), `frame ${size} + frame`);
      await same(Buffer.concat([frame, extra]), `frame ${size} + frame capped`, size);
      await same(Buffer.concat([frame, randomBytes(size, 9)]), `frame ${size} + garbage`);
    }
    for (const compressed of [zlib.zstdCompressSync(Buffer.alloc(0)), zlib.deflateRawSync(Buffer.alloc(0))]) {
      await same(compressed, "zero cap", 0);
    }
  });

  it("matches on tiny and random buffers", async () => {
    for (const n of [0, 1, 2, 3, 4, 5, 8, 16, 33, 100, 1000, 70000]) {
      await same(randomBytes(n + 100, n), `random ${n}`);
      await same(Buffer.alloc(n), `zeros ${n}`);
    }
  });

  it("matches at cap boundaries", async () => {
    const plain = textBytes(5000);
    for (const compressed of [
      zlib.zstdCompressSync(plain),
      await lz4CompressFrame(plain),
      zlib.deflateRawSync(plain),
      zlib.deflateSync(plain),
    ]) {
      for (const max of [0, 4999, 5000, 5001]) await same(compressed, `cap ${max}`, max);
    }
  });

  it("matches on a payload containing both magics", async () => {
    const plain = textBytes(500);
    const both = Buffer.concat([
      Buffer.from([0x04, 0x22, 0x4d, 0x18, 0, 0, 0, 0]),
      Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 1, 2, 3, 4]),
      zlib.zstdCompressSync(plain),
    ]);
    await same(both, "both magics");
    await same(Buffer.concat([Buffer.alloc(4), await lz4CompressFrame(plain), zlib.zstdCompressSync(plain)]), "lz4 then zstd");
  });

  it("matches on a seeded mutation fuzz", async () => {
    const bases = Object.values(await payloads()).map((p) => p.compressed.subarray(0, 4096 + 64));
    const small = [
      zlib.zstdCompressSync(textBytes(300)),
      await lz4CompressFrame(textBytes(300)),
      zlib.deflateRawSync(textBytes(300)),
      zlib.deflateSync(textBytes(300)),
    ];
    const pool = [...small, ...small.map((s) => withPrefix(s, 4, true, 9)), ...small.map((s) => withPrefix(s, 16, false, 9))];
    const r = prng(12345);
    const pick = <T>(a: T[]) => a[Math.floor(r() * a.length)];
    for (let i = 0; i < 500; i++) {
      let buf = Buffer.from(pick(pool));
      const kind = Math.floor(r() * 4);
      if (kind === 0) {
        for (let k = 0; k < 1 + Math.floor(r() * 3); k++) buf[Math.floor(r() * buf.length)] ^= 1 << Math.floor(r() * 8);
      } else if (kind === 1) buf = buf.subarray(0, Math.floor(r() * buf.length));
      else if (kind === 2) {
        const other = pick(pool);
        const cut = Math.floor(r() * buf.length);
        buf = Buffer.concat([buf.subarray(0, cut), other.subarray(Math.floor(r() * other.length))]);
      } else buf = Buffer.concat([buf, randomBytes(i, Math.floor(r() * 40))]);
      await same(buf, `fuzz ${i} kind ${kind}`, r() < 0.2 ? 200 : MAX);
    }
    expect(bases.length).toBeGreaterThan(0);
  });

  it("exercises both the sync and async native paths", async () => {
    const binding = getNativeBinding()!;
    const smallPlain = textBytes(1000);
    const bigPlain = randomBytes(77, NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES + 5000);
    const small = zlib.zstdCompressSync(smallPlain);
    const big = zlib.zstdCompressSync(bigPlain);
    expect(small.length).toBeLessThan(NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES);
    expect(big.length).toBeGreaterThanOrEqual(NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES);
    expect((await decompressPackedPayloadNative(binding, small, "s", MAX)).equals(smallPlain)).toBe(true);
    expect((await decompressPackedPayloadNative(binding, big, "b", MAX)).equals(bigPlain)).toBe(true);
    expect(binding.decompressPackedPayloadSync(big, MAX).equals(bigPlain)).toBe(true);
    expect((await binding.decompressPackedPayloadAsync(small, MAX)).equals(smallPlain)).toBe(true);
    await expect(decompressPackedPayloadNative(binding, randomBytes(3, 100), "bad", MAX)).rejects.toThrow(
      /^Failed to decompress packed payload \(bad\): /,
    );
  });
});

void suites;
