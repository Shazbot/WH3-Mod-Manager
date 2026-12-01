import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as nodePath from "node:path";

/**
 * Inputs and helpers for the codec goldens (`test/fixtures/nativeCodecGoldens.json`). The goldens were produced with
 * the npm LZ4 (2.x) and zstd (7.0.0) packages (the npm codecs the Rust addon replaced) before those packages were removed
 * in N2d; every input here is deterministic so the hashes stay comparable. The generator no longer exists.
 */

export const sha16 = (data: Uint8Array | string): string =>
  createHash("sha256").update(data).digest("hex").slice(0, 16);
export const sha64 = (data: Uint8Array | string): string => createHash("sha256").update(data).digest("hex");

/** mulberry32. */
export const seededRandom = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

/** Incompressible deterministic bytes. */
export const detRandom = (seed: number, length: number): Buffer => {
  const random = seededRandom(seed);
  const out = Buffer.alloc(length);
  for (let i = 0; i < length; i += 4) {
    const word = Math.floor(random() * 4294967296);
    for (let k = 0; k < 4 && i + k < length; k++) out[i + k] = (word >>> (k * 8)) & 0xff;
  }
  return out;
};

/** Compressible text-like data. */
export const textual = (length: number, salt = 0): Buffer => {
  const words = ["unit", "ability", "effect", "armour", "campaign", "faction", "agent", "ritual"];
  let out = "";
  let n = salt;
  while (out.length < length) {
    n = (n * 1103515245 + 12345) & 0x7fffffff;
    out += `${words[n % words.length]}_${n % 97} `;
  }
  return Buffer.from(out.slice(0, length));
};

export const halfRandom = (length: number, seed = 1): Buffer =>
  Buffer.concat([textual(length / 2), detRandom(seed, length / 2)]);

/** The 300 seeded frame inputs (sizes straddle the LZ4 block and zstd boundaries). */
export const seededFrameInputs = function* (): Generator<Buffer> {
  const random = seededRandom(0xc0ffee);
  const sizes = [0, 1, 2, 65535, 65536, 65537, 131071, 131072, 131073, 4 * 1024 * 1024 + 1];
  while (sizes.length < 300) sizes.push(Math.floor(random() ** 3 * 200_000));
  for (const size of sizes) {
    const data = Buffer.alloc(size);
    const compressibility = random();
    for (let p = 0; p < size;) {
      const run = 1 + Math.floor(random() * 600);
      const mode = random();
      for (let k = 0; k < run && p < size; k++, p++) {
        data[p] = mode < compressibility ? 0x41 + (p % 7) : Math.floor(random() * 256);
      }
    }
    yield data;
  }
};

/** Inputs of the codec size / zstd differential cases. */
export const codecInputs = (): Buffer[] => [
  Buffer.alloc(0),
  Buffer.from([7]),
  textual(10_000, 9),
  detRandom(2, 70_000),
  textual(5 * 1024 * 1024, 10),
  halfRandom(1_000_000, 3),
  Buffer.alloc(300_000, 0x41),
  Buffer.concat([Buffer.alloc(200_000, 1), detRandom(4, 50_000), textual(150_000, 12)]),
];

export interface NativeCodecGoldens {
  /** [size, lz4Len, lz4Sha16, zstdLen, zstdSha16] per seeded input, zstd at level 3 (ZSTD_COMPRESSION_LEVEL). */
  seededFrames: Array<[number, number, string, number, string]>;
  /** `<level>`: [len, sha16] per `codecInputs()` entry; `default` is the call without a level (3). */
  zstdCompress: Record<string, Array<[number, string]>>;
  /** LZ4 frame [len, sha16] per `codecInputs()` entry. */
  lz4Compress: Array<[number, string]>;
  /** Decompress outcomes of derived frames: label -> `ok:<len>:<sha16>` or `err:<message>`. */
  zstdDecompress: Record<string, string>;
  /** Whole-pack outputs and analysis results: label -> sha256 / json. */
  packs: Record<string, string>;
  /** decompressPackedPayload differential cases: label -> `<input sha16>|ok:<len>:<sha16>` or `<input sha16>|err`. */
  m1: Record<string, string>;
  analysis: Record<string, string>;
}

export const readCodecGoldens = (): NativeCodecGoldens =>
  JSON.parse(fs.readFileSync(nodePath.join(__dirname, "..", "fixtures", "nativeCodecGoldens.json"), "utf8"));

/** Hand-built frame without a content size: raw block, window descriptor 0x58. */
export const noContentSizeFrame = (payload: Buffer): Buffer => {
  const header = Buffer.alloc(3);
  header.writeUIntLE((payload.length << 3) | 1, 0, 3);
  return Buffer.concat([Buffer.from([0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x58]), header, payload]);
};

/** Frames the decompressor is checked against, built with the given zstd compressor. */
export const zstdDecompressCases = async (
  compress: (data: Buffer, level?: number) => Promise<Buffer>,
): Promise<Record<string, Buffer>> => {
  const inputs = codecInputs();
  const cases: Record<string, Buffer> = {};
  for (const level of [1, 3, 19]) {
    for (const index of [0, 1, 2, 3, 6, 7]) cases[`level${level}-in${index}`] = await compress(inputs[index], level);
  }
  cases["level1-in4-5MiB"] = await compress(inputs[4], 1);
  cases["default-in2"] = await compress(inputs[2]);
  for (const size of [131071, 131072, 131073, 262144, 262145]) {
    cases[`boundary-${size}`] = await compress(Buffer.alloc(size, 7), 3);
  }
  const a = await compress(inputs[2], 3);
  const b = await compress(inputs[7], 1);
  const empty = await compress(Buffer.alloc(0), 3);
  cases["concat-2"] = Buffer.concat([a, b]);
  cases["concat-3-empty-middle"] = Buffer.concat([a, empty, b]);
  cases["concat-boundary"] = Buffer.concat([cases["boundary-131072"], b]);
  cases["nosize-raw"] = noContentSizeFrame(textual(5000, 4));
  cases["nosize-empty"] = noContentSizeFrame(Buffer.alloc(0));
  cases["nosize-concat"] = Buffer.concat([
    noContentSizeFrame(textual(300, 5)),
    a,
    noContentSizeFrame(Buffer.from("tail")),
  ]);
  const skippable = Buffer.concat([Buffer.from([0x50, 0x2a, 0x4d, 0x18, 3, 0, 0, 0]), Buffer.from([1, 2, 3])]);
  cases["skippable-only"] = skippable;
  cases["skippable-then-frame"] = Buffer.concat([skippable, a]);
  cases["truncated-half"] = a.subarray(0, Math.floor(a.length / 2));
  cases["truncated-minus-1"] = a.subarray(0, a.length - 1);
  cases["truncated-header"] = a.subarray(0, 3);
  cases["truncated-big"] = cases["level1-in4-5MiB"].subarray(0, Math.floor(cases["level1-in4-5MiB"].length * 0.6));
  cases["trailing-zeros"] = Buffer.concat([a, Buffer.alloc(4)]);
  cases["trailing-garbage"] = Buffer.concat([a, detRandom(9, 20)]);
  cases["empty"] = Buffer.alloc(0);
  cases["garbage"] = detRandom(10, 64);
  cases["one-byte"] = Buffer.from([0x28]);
  const flipped = Buffer.from(a);
  flipped[Math.floor(a.length / 2)] ^= 0x55;
  cases["bitflip-mid"] = flipped;
  const flippedHeader = Buffer.from(a);
  flippedHeader[4] ^= 0xff;
  cases["bitflip-header"] = flippedHeader;
  return cases;
};

export const outcomeOf = async (run: () => Promise<Buffer>): Promise<string> => {
  try {
    const value = await run();
    return `ok:${value.length}:${sha16(value)}`;
  } catch (error) {
    return `err:${error instanceof Error ? error.message : String(error)}`;
  }
};
