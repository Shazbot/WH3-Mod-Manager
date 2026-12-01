import * as zlib from "node:zlib";
import { afterEach, describe, expect, it } from "vitest";
import {
  NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES,
  UnsupportedPackCodecError,
  decompressPackedPayload,
} from "../../src/packCore/compression";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { readCodecGoldens, sha16 } from "../helpers/codecGoldens";
import {
  MAX,
  differentialCases,
  payloads,
  prefixes,
  randomBytes,
  textBytes,
  withPrefix,
} from "../helpers/decompressCases";
import { lz4CompressFrame } from "../helpers/lz4Frame";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();

afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

type Outcome = { ok: true; value: Buffer } | { ok: false; message: string };
const run = async (buf: Buffer, max = MAX): Promise<Outcome> => {
  try {
    return { ok: true, value: await decompressPackedPayload(buf, "t", max) };
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
};

describe.skipIf(!binding)("decompressPackedPayload characterization", () => {
  it("decodes every codec with every prefix", async () => {
    for (const [name, { compressed, plain }] of Object.entries(await payloads(binding!))) {
      for (const n of prefixes) {
        for (const random of [false, true]) {
          // Inflate payloads have no magic; random bytes at offset 4 can decode spuriously (inherent).
          if (random && /deflate|zlib/.test(name) && n !== 4) continue;
          // Inflate is only tried at offsets 0, 4, 8, 12 and 16 and prefix 0 is ambiguous with offset 4.
          if (/deflate|zlib/.test(name) && (n === 0 || n > 16)) continue;
          const result = await run(withPrefix(compressed, n, random, n + 1));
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
      expect((await run(compressed, 2000)).ok).toBe(true);
      expect((await run(compressed, 1999)).ok).toBe(false);
    }
  });

  it("formats the failure message", async () => {
    await expect(decompressPackedPayload(Buffer.alloc(0), "ctx")).rejects.toThrow(
      /^Failed to decompress packed payload \(ctx\): /,
    );
    await expect(decompressPackedPayload(Buffer.alloc(0))).rejects.toThrow(/^Failed to decompress packed payload: /);
    await expect(decompressPackedPayload(Buffer.alloc(0), "ctx", -1)).rejects.toThrow(
      /maxOutputBytes must be a non-negative safe integer/,
    );
  });

  it("exercises both the sync and async native paths", async () => {
    const smallPlain = textBytes(1000);
    const bigPlain = randomBytes(77, NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES + 5000);
    const small = zlib.zstdCompressSync(smallPlain);
    const big = zlib.zstdCompressSync(bigPlain);
    expect(small.length).toBeLessThan(NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES);
    expect(big.length).toBeGreaterThanOrEqual(NATIVE_DECOMPRESS_SYNC_THRESHOLD_BYTES);
    expect((await decompressPackedPayload(small, "s", MAX)).equals(smallPlain)).toBe(true);
    expect((await decompressPackedPayload(big, "b", MAX)).equals(bigPlain)).toBe(true);
    expect(binding!.decompressPackedPayloadSync(big, MAX).equals(bigPlain)).toBe(true);
    expect((await binding!.decompressPackedPayloadAsync(small, MAX)).equals(smallPlain)).toBe(true);
    await expect(decompressPackedPayload(randomBytes(3, 100), "bad", MAX)).rejects.toThrow(
      /^Failed to decompress packed payload \(bad\): /,
    );
  });
});

/**
 * The goldens are the outcomes the TypeScript reference (zlib + the npm LZ4 package, retired in N2d) produced for the same inputs;
 * the native result was checked equal to it when they were frozen. Each entry is keyed by the input's hash: a different
 * Node/zlib build produces other compressed bytes for the generated frames, and those cases are skipped, not failed.
 */
describe.skipIf(!binding)("native decompression matches the frozen TypeScript reference", () => {
  it("agrees on valid payloads, truncation, quirks, caps and a seeded mutation fuzz", async () => {
    const goldens = readCodecGoldens().m1;
    const cases = await differentialCases(binding!);
    expect(cases.map((c) => c.label)).toEqual(Object.keys(goldens));
    const mismatches: string[] = [];
    let compared = 0;
    for (const { label, buf, max } of cases) {
      const [inputHash, expected] = goldens[label].split("|");
      if (inputHash !== sha16(buf)) continue;
      compared++;
      const result = await run(buf, max);
      const actual = result.ok ? `ok:${result.value.length}:${sha16(result.value)}` : "err";
      if (actual !== expected) mismatches.push(`${label}: expected ${expected} got ${actual}`);
    }
    expect(mismatches).toEqual([]);
    // The frames not produced by zlib (lz4 helper, native LZ4, hand-made) always compare.
    expect(compared).toBeGreaterThan(cases.length / 4);
  });
});

describe("decompressPackedPayload without the native addon", () => {
  it("rejects with an UnsupportedPackCodecError naming the addon under WHMM_NATIVE=off", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    const error = await decompressPackedPayload(Buffer.from([1, 2, 3, 4, 5, 6]), "ctx").catch((e: unknown) => e);
    expect(error).toBeInstanceOf(UnsupportedPackCodecError);
    expect((error as UnsupportedPackCodecError).code).toBe("UNSUPPORTED_CODEC");
    expect((error as Error).message).toMatch(/Pack payload decompression needs the WHMM native addon/);
  });
});
