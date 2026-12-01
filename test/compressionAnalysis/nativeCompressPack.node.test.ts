import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { analyzeCompressionPacks, clearCompressionAnalysisCacheForTests } from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack, type CompressPackOptions } from "../../src/compressionAnalysis/compressor";
import { ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import type { CompressPackResponse } from "../../src/compressionAnalysis/types";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { readCodecGoldens, seededFrameInputs, sha16, sha64, textual } from "../helpers/codecGoldens";
import {
  compressEntries,
  csv,
  makePFH5Pack,
  writePack as writePackTo,
  type TestPackEntry,
} from "../helpers/compressionPacks";
import { createNativeSeamCodecs, createStubCodecs } from "./seamCodecs";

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

const writePack = (directory: string, name: string, entries: TestPackEntry[]): string =>
  writePackTo(directory, name, entries);

const mixedEntries = compressEntries;

const noPath = (response: CompressPackResponse) => {
  const { packPath: _packPath, ...rest } = response as CompressPackResponse & { packPath?: string };
  return rest;
};

/** Injected codecs force the sequential TypeScript loop. */
const tsOptions = (): CompressPackOptions => ({ codecs: createNativeSeamCodecs() });
const goldens = readCodecGoldens();

const analyze = async (packPath: string) => {
  clearCompressionAnalysisCacheForTests();
  const result = await analyzeCompressionPacks([packPath], { vanillaCsv: csv });
  return result.packs[0];
};

describe.skipIf(!binding)("native compressPayload frames", () => {
  it("is byte-identical to the frozen the npm LZ4 and zstd packages output for seeded inputs", async () => {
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
      // Frozen: the pack and response the npm codecs produced.
      expect(sha64(fs.readFileSync(nativeOut))).toBe(goldens.packs[`rigid=${includeRigid}`]);
      expect(sha64(JSON.stringify(noPath(nativeResponse)))).toBe(goldens.packs[`rigid=${includeRigid} response`]);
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
    const response = await compressAnalyzedPack(packPath, analysis, directory, true, {
      outputPath: output,
      nativeCompress,
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    process.off("unhandledRejection", onUnhandled);
    expect(response).toEqual({
      success: false,
      backupPath: undefined,
      error: "t/b.txt: compression round trip was not byte-identical",
    });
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
    expect(sha64(results[0].bytes)).toBe(goldens.packs["in place"]);
    expect(sha64(JSON.stringify(noPath(results[0].response)))).toBe(goldens.packs["in place response"]);
  });
});

describe("compressAnalyzedPack without the native addon", () => {
  it("throws the clear requireNativeBinding error under WHMM_NATIVE=off", async () => {
    const directory = makeTempDir();
    const packPath = writePack(directory, "off.pack", mixedEntries());
    // Analyse through the seam with addon-independent codecs so this test also runs under WHMM_NATIVE=off.
    clearCompressionAnalysisCacheForTests();
    const analysis = (await analyzeCompressionPacks([packPath], { vanillaCsv: csv, codecs: createStubCodecs() }))
      .packs[0];
    const env = process.env;
    const previous = env.WHMM_NATIVE;
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    try {
      await expect(
        compressAnalyzedPack(packPath, analysis, directory, true, {
          outputPath: nodePath.join(directory, "off-out.pack"),
        }),
      ).rejects.toThrow(/Pack compression needs the WHMM native addon/);
    } finally {
      if (previous === undefined) delete env.WHMM_NATIVE;
      else env.WHMM_NATIVE = previous;
      resetNativeBindingForTests();
    }
  });
});
