import { afterEach, describe, expect, it } from "vitest";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { compress, decompress } from "../../src/native/zstd";
import { ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import {
  codecInputs,
  outcomeOf,
  readCodecGoldens,
  seededFrameInputs,
  sha16,
  zstdDecompressCases,
} from "../helpers/codecGoldens";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
const goldens = readCodecGoldens();

afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

/**
 * The goldens are hashes of what the npm LZ4 (2.x) and zstd (7.0.0) packages produced (frozen in N2d, before those packages
 * were removed), so these tests pin the addon to the npm output byte for byte.
 */
describe.skipIf(!binding)("native codecs match the frozen npm output", () => {
  it("compressPayload frames for 300 seeded inputs", async () => {
    const mismatches: string[] = [];
    let i = 0;
    for (const data of seededFrameInputs()) {
      const [size, lz4Len, lz4Sha, zstdLen, zstdSha] = goldens.seededFrames[i];
      const lz4 = await binding!.compressPayload(data, "LZ4", ZSTD_COMPRESSION_LEVEL);
      const zstd = await binding!.compressPayload(data, "ZSTD", ZSTD_COMPRESSION_LEVEL);
      if (data.length !== size || lz4.length !== lz4Len || sha16(lz4) !== lz4Sha)
        mismatches.push(`#${i} LZ4 size ${size}`);
      if (zstd.length !== zstdLen || sha16(zstd) !== zstdSha) mismatches.push(`#${i} ZSTD size ${size}`);
      i++;
    }
    expect(i).toBe(goldens.seededFrames.length);
    expect(mismatches).toEqual([]);
  });

  it("LZ4 frames of the codec inputs", async () => {
    for (const [i, data] of codecInputs().entries()) {
      const frame = await binding!.compressPayload(data, "LZ4", 3);
      expect([frame.length, sha16(frame)], `input ${i}`).toEqual(goldens.lz4Compress[i]);
    }
  });

  it("zstdCompress at levels 1, 3, 19 and the default", async () => {
    const inputs = codecInputs();
    for (const level of ["1", "3", "19", "default"]) {
      for (const [i, data] of inputs.entries()) {
        const frame = level === "default" ? await compress(data) : await compress(data, Number(level));
        expect([frame.length, sha16(frame)], `level ${level} input ${i}`).toEqual(goldens.zstdCompress[level][i]);
      }
    }
  });

  it("zstdDecompress outcomes (concatenated, no content size, truncated, corrupt)", async () => {
    const cases = await zstdDecompressCases((data, level) => compress(data, level));
    expect(Object.keys(cases)).toEqual(Object.keys(goldens.zstdDecompress));
    for (const [label, buf] of Object.entries(cases)) {
      expect(await outcomeOf(() => decompress(buf)), label).toBe(goldens.zstdDecompress[label]);
    }
  });

  it("round trips and rejects with a prefixed message", async () => {
    for (const data of codecInputs()) {
      expect((await decompress(await compress(data, 1))).equals(data)).toBe(true);
    }
    await expect(decompress(Buffer.from([1, 2, 3, 4, 5]))).rejects.toThrow(/^zstd: Unknown frame descriptor/);
    // Accepts a plain Uint8Array view.
    const view = new Uint8Array(await compress(Buffer.from("hello hello hello")));
    expect(Buffer.from(await decompress(view)).toString()).toBe("hello hello hello");
  });
});

describe("zstd wrapper without the native addon", () => {
  it("rejects with the clear addon error under WHMM_NATIVE=off", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    await expect(compress(Buffer.from("x"))).rejects.toThrow(/zstd compression needs the WHMM native addon/);
    await expect(decompress(Buffer.from("x"))).rejects.toThrow(/zstd decompression needs the WHMM native addon/);
  });
});
