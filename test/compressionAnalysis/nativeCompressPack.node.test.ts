import { randomBytes } from "node:crypto";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  analyzeCompressionPacks,
  clearCompressionAnalysisCacheForTests,
} from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack, type CompressPackOptions } from "../../src/compressionAnalysis/compressor";
import { ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import type { CompressPackResponse } from "../../src/compressionAnalysis/types";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { createNpmCodecs } from "./npmCodecs";

const binding = getNativeBinding();
const tempDirectories: string[] = [];

beforeEach(() => clearCompressionAnalysisCacheForTests());
afterEach(() => {
  vi.restoreAllMocks();
  for (const directory of tempDirectories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});

const makeTempDir = (): string => {
  const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-native-compress-"));
  tempDirectories.push(directory);
  return directory;
};

interface TestPackEntry {
  name: string;
  data: Buffer;
  compressed?: boolean;
}

const makePFH5Pack = (entries: TestPackEntry[]): Buffer => {
  const indexParts: Buffer[] = [];
  for (const entry of entries) {
    const size = Buffer.alloc(4);
    size.writeUInt32LE(entry.data.length);
    indexParts.push(size, Buffer.from([entry.compressed ? 1 : 0]), Buffer.from(`${entry.name}\0`, "utf8"));
  }
  const index = Buffer.concat(indexParts);
  const header = Buffer.alloc(28);
  header.write("PFH5", 0, "ascii");
  header.writeUInt32LE(entries.length, 16);
  header.writeUInt32LE(index.length, 20);
  header.writeUInt32LE(0x7fffffff, 24);
  return Buffer.concat([header, index, ...entries.map((entry) => entry.data)]);
};

const writePack = (directory: string, name: string, entries: TestPackEntry[]): string => {
  const packPath = nodePath.join(directory, name);
  fs.writeFileSync(packPath, makePFH5Pack(entries));
  return packPath;
};

const csv = "extension,total_files,NONE_count,NONE_percent\n.nonext,5,5,100";

const textual = (length: number, salt = 0): Buffer => {
  const words = ["unit", "ability", "effect", "armour", "campaign", "faction", "agent", "ritual"];
  let out = "";
  let n = salt;
  while (out.length < length) {
    n = (n * 1103515245 + 12345) & 0x7fffffff;
    out += `${words[n % words.length]}_${n % 97} `;
  }
  return Buffer.from(out.slice(0, length));
};
const halfRandom = (length: number): Buffer => Buffer.concat([textual(length / 2), randomBytes(length / 2)]);

const mixedEntries = (): TestPackEntry[] => [
  { name: "text/a.txt", data: textual(50 * 1024, 1) },
  { name: "text/b.txt", data: textual(2 * 1024 * 1024, 2) },
  { name: "random/c.bin", data: randomBytes(300 * 1024) },
  { name: "mixed/d.bin", data: halfRandom(128 * 1024) },
  { name: "tiny/e.txt", data: textual(1024, 3) },
  { name: "models/good.rigid_model_v2", data: textual(300 * 1024, 4) },
  { name: "models/bad.rigid_model_v2", data: randomBytes(300 * 1024) },
  { name: "sound/x.wem", data: textual(20 * 1024, 6) },
  { name: "packed/z.txt", data: Buffer.concat([Buffer.from([0x04, 0x22, 0x4d, 0x18]), randomBytes(5000)]), compressed: true },
  { name: "text/f.txt", data: textual(80 * 1024, 8) },
  { name: "text/g.txt", data: textual(400 * 1024, 9) },
  { name: "models/good2.rigid_model_v2", data: textual(200 * 1024, 10) },
  { name: "text/h.txt", data: textual(60 * 1024, 11) },
];

const seededRandom = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

const noPath = (response: CompressPackResponse) => {
  const { packPath: _packPath, ...rest } = response as CompressPackResponse & { packPath?: string };
  return rest;
};

/** Injected codecs force the sequential TypeScript loop. */
const tsOptions = (): CompressPackOptions => ({ codecs: createNpmCodecs() });

const analyze = async (packPath: string) => {
  clearCompressionAnalysisCacheForTests();
  const result = await analyzeCompressionPacks([packPath], { vanillaCsv: csv });
  return result.packs[0];
};

describe.skipIf(!binding)("native compressPayload frames", () => {
  it("is byte-identical to lz4-napi and @mongodb-js/zstd for seeded inputs", async () => {
    const codecs = createNpmCodecs();
    const random = seededRandom(0xc0ffee);
    const sizes = [0, 1, 2, 65535, 65536, 65537, 131071, 131072, 131073, 4 * 1024 * 1024 + 1];
    while (sizes.length < 300) sizes.push(Math.floor(random() ** 3 * 200_000));
    const mismatches: string[] = [];
    for (const [i, size] of sizes.entries()) {
      const data = Buffer.alloc(size);
      const compressibility = random();
      for (let p = 0; p < size; ) {
        const run = 1 + Math.floor(random() * 600);
        const mode = random();
        for (let k = 0; k < run && p < size; k++, p++) {
          data[p] = mode < compressibility ? 0x41 + (p % 7) : Math.floor(random() * 256);
        }
      }
      for (const codec of ["LZ4", "ZSTD"] as const) {
        const expected = codec === "LZ4" ? await codecs.lz4Compress(data) : await codecs.zstdCompress(data);
        const actual = await binding!.compressPayload(data, codec, ZSTD_COMPRESSION_LEVEL);
        if (!Buffer.from(expected).equals(actual)) mismatches.push(`#${i} ${codec} size ${size}`);
      }
    }
    expect(mismatches).toEqual([]);
  });
});

describe.skipIf(!binding)("compressAnalyzedPack native pipeline", () => {
  for (const includeRigid of [true, false]) {
    it(`writes byte-identical packs (includeRigidModelV2=${includeRigid})`, async () => {
      const directory = makeTempDir();
      const packPath = writePack(directory, "mixed.pack", mixedEntries());
      const analysis = await analyze(packPath);
      expect(analysis.acceptedCount).toBeGreaterThan(4);
      const nativeOut = nodePath.join(directory, "out-native", "native.pack");
      const tsOut = nodePath.join(directory, "out-ts", "ts.pack");
      const events: number[] = [];
      let nativeCalls = 0;
      const nativeResponse = await compressAnalyzedPack(packPath, analysis, directory, includeRigid, {
        outputPath: nativeOut,
        nativeCompress: (data, codec, level) => {
          nativeCalls++;
          return binding!.compressPayload(data, codec, level);
        },
        onProgress: (p) => events.push(p.fileIndex ?? -1),
      });
      const tsResponse = await compressAnalyzedPack(packPath, analysis, directory, includeRigid, {
        ...tsOptions(),
        outputPath: tsOut,
      });
      expect(nativeResponse.success).toBe(true);
      expect(nativeCalls).toBe(nativeResponse.success ? nativeResponse.compressedFileCount : -1);
      expect(noPath(nativeResponse)).toEqual(noPath(tsResponse));
      expect(fs.readFileSync(nativeOut).equals(fs.readFileSync(tsOut))).toBe(true);
      expect(events).toEqual(Array.from({ length: 14 }, (_, i) => i));
      expect(fs.readdirSync(nodePath.dirname(nativeOut))).toEqual(["native.pack"]);
    });
  }

  it("reports the earliest failing entry and leaves nothing behind", async () => {
    const directory = makeTempDir();
    const entries = [
      { name: "t/a.txt", data: textual(50 * 1024, 1) },
      { name: "t/b.txt", data: textual(51 * 1024, 2) },
      { name: "t/c.txt", data: textual(52 * 1024, 3) },
      { name: "t/d.txt", data: textual(53 * 1024, 4) },
      { name: "t/e.txt", data: textual(54 * 1024, 5) },
    ];
    const packPath = writePack(directory, "err.pack", entries);
    const analysis = await analyze(packPath);
    const output = nodePath.join(directory, "out", "err.pack");
    const nativeCompress: NonNullable<CompressPackOptions["nativeCompress"]> = async (data, codec, level) => {
      if (data.length === 51 * 1024) {
        await new Promise((resolve) => setTimeout(resolve, 150));
        throw new Error("WHMM_ROUND_TRIP_MISMATCH");
      }
      if (data.length === 53 * 1024) throw new Error("WHMM_ROUND_TRIP_MISMATCH");
      return binding!.compressPayload(data, codec, level);
    };
    const unhandled: unknown[] = [];
    const onUnhandled = (reason: unknown) => unhandled.push(reason);
    process.on("unhandledRejection", onUnhandled);
    const response = await compressAnalyzedPack(packPath, analysis, directory, true, { outputPath: output, nativeCompress });
    await new Promise((resolve) => setTimeout(resolve, 50));
    process.off("unhandledRejection", onUnhandled);
    expect(response).toEqual({ success: false, backupPath: undefined, error: "t/b.txt: compression round trip was not byte-identical" });
    expect(unhandled).toEqual([]);
    expect(fs.existsSync(output)).toBe(false);
    expect(fs.readdirSync(nodePath.dirname(output))).toEqual([]);
  });

  it("propagates a native failure instead of falling back", async () => {
    const directory = makeTempDir();
    const packPath = writePack(directory, "fb.pack", mixedEntries());
    const analysis = await analyze(packPath);
    const output = nodePath.join(directory, "o1.pack");
    const response = await compressAnalyzedPack(packPath, analysis, directory, true, {
      outputPath: output,
      nativeCompress: async () => {
        throw new Error("boom");
      },
    });
    expect(response.success).toBe(false);
    expect(response.success ? "" : response.error).toContain("boom");
    expect(fs.existsSync(output)).toBe(false);
    expect(fs.readdirSync(directory).filter((name) => name.includes("whmm-compress"))).toEqual([]);
  });

  it("aborts like the TypeScript path", async () => {
    const directory = makeTempDir();
    const packPath = writePack(directory, "abort.pack", mixedEntries());
    const analysis = await analyze(packPath);
    const run = async (extra: CompressPackOptions, name: string) => {
      const controller = new AbortController();
      const output = nodePath.join(directory, name, "out.pack");
      const error = await compressAnalyzedPack(packPath, analysis, directory, true, {
        ...extra,
        outputPath: output,
        signal: controller.signal,
        onProgress: (p) => {
          if (p.fileIndex === 6) controller.abort();
        },
      }).then(
        () => undefined,
        (e: unknown) => e as Error,
      );
      expect(fs.existsSync(output)).toBe(false);
      expect(fs.readdirSync(nodePath.join(directory, name))).toEqual([]);
      return error;
    };
    const nativeError = await run({}, "n");
    const tsError = await run(tsOptions(), "t");
    expect(nativeError?.name).toBe("AbortError");
    expect(nativeError?.message).toBe(tsError?.message);
  });

  it("matches the TypeScript path in place without a backup", async () => {
    const directory = makeTempDir();
    const original = makePFH5Pack(mixedEntries());
    const results: { bytes: Buffer; response: CompressPackResponse }[] = [];
    for (const name of ["native", "ts"]) {
      const folder = nodePath.join(directory, name);
      fs.mkdirSync(folder);
      const packPath = nodePath.join(folder, "p.pack");
      fs.writeFileSync(packPath, original);
      const analysis = await analyze(packPath);
      const response = await compressAnalyzedPack(packPath, analysis, folder, true, {
        ...(name === "ts" ? tsOptions() : {}),
        createBackup: false,
      });
      expect(fs.readdirSync(folder)).toEqual(["p.pack"]);
      results.push({ bytes: fs.readFileSync(packPath), response });
    }
    expect(results[0].response.success).toBe(true);
    expect(results[0].bytes.equals(results[1].bytes)).toBe(true);
    expect(noPath(results[0].response)).toEqual(noPath(results[1].response));
  });
});

describe("compressAnalyzedPack without the native addon", () => {
  it("throws the clear requireNativeBinding error under WHMM_NATIVE=off", async () => {
    const directory = makeTempDir();
    const packPath = writePack(directory, "off.pack", mixedEntries());
    // Analyse through the seam so this test also runs when the whole suite has WHMM_NATIVE=off.
    clearCompressionAnalysisCacheForTests();
    const analysis = (await analyzeCompressionPacks([packPath], { vanillaCsv: csv, codecs: createNpmCodecs() })).packs[0];
    const env = process.env;
    const previous = env.WHMM_NATIVE;
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    try {
      await expect(
        compressAnalyzedPack(packPath, analysis, directory, true, { outputPath: nodePath.join(directory, "off-out.pack") }),
      ).rejects.toThrow(/Pack compression needs the WHMM native addon/);
    } finally {
      if (previous === undefined) delete env.WHMM_NATIVE;
      else env.WHMM_NATIVE = previous;
      resetNativeBindingForTests();
    }
  });
});
