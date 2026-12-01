import { randomBytes } from "node:crypto";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  analyzeCompressionPacks,
  clearCompressionAnalysisCacheForTests,
  type CompressionAnalysisOptions,
} from "../../src/compressionAnalysis/analyzer";
import { LARGE_FILE_SAMPLE_THRESHOLD_BYTES, ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import type { CompressionAnalysisProgress, CompressionAnalysisResult } from "../../src/compressionAnalysis/types";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { codecInputs, readCodecGoldens, sha64 } from "../helpers/codecGoldens";
import {
  benchEntries,
  csv,
  largeEntries,
  normalizeAnalysis,
  writePack as writePackTo,
  type TestPackEntry,
} from "../helpers/compressionPacks";
import { createNativeSeamCodecs } from "./seamCodecs";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
const tempDirectories: string[] = [];

beforeEach(() => clearCompressionAnalysisCacheForTests());
afterEach(() => {
  for (const directory of tempDirectories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});

const tsOptions = (): CompressionAnalysisOptions => ({
  codecs: createNativeSeamCodecs(),
  getPackSize: async (packPath) => (await fs.promises.stat(packPath)).size,
});
const writePack = (name: string, entries: TestPackEntry[]): string => {
  const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-native-bench-"));
  tempDirectories.push(directory);
  return writePackTo(directory, name, entries);
};

const goldens = readCodecGoldens();
const normalized = (result: CompressionAnalysisResult, packPath: string) => normalizeAnalysis(result, packPath);

describe.skipIf(!binding)("native compression benchmark", () => {
  it("LZ4 and zstd sizes match the frozen npm codec output for assorted inputs", async () => {
    const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-native-bench-"));
    tempDirectories.push(directory);
    // The empty input has no byte range to read.
    const inputs = codecInputs().slice(1);
    const file = nodePath.join(directory, "inputs.bin");
    fs.writeFileSync(file, Buffer.concat(inputs));
    let offset = 0;
    const jobs = inputs.map((data, id) => {
      const job = { id, offset, length: data.length, codecs: "LZ4+ZSTD" as const };
      offset += data.length;
      return job;
    });
    const results = await binding!.benchmarkCompressionRanges(file, jobs, { zstdLevel: ZSTD_COMPRESSION_LEVEL });
    const mismatches: string[] = [];
    for (const [i] of inputs.entries()) {
      const lz4 = goldens.lz4Compress[i + 1][0];
      const zstd = goldens.zstdCompress[String(ZSTD_COMPRESSION_LEVEL)][i + 1][0];
      if (results[i].lz4?.compressedLen !== lz4)
        mismatches.push(`lz4 #${i}: native ${results[i].lz4?.compressedLen} npm ${lz4}`);
      if (results[i].zstd?.compressedLen !== zstd)
        mismatches.push(`zstd #${i}: native ${results[i].zstd?.compressedLen} npm ${zstd}`);
    }
    expect(mismatches).toEqual([]);
  });

  it("matches the frozen analysis and the sequential loop for a mixed pack", async () => {
    const packPath = writePack("mixed.pack", benchEntries());
    const ts = await analyzeCompressionPacks([packPath], { ...tsOptions(), vanillaCsv: csv });
    clearCompressionAnalysisCacheForTests();
    const events: CompressionAnalysisProgress[] = [];
    const native = await analyzeCompressionPacks([packPath], { vanillaCsv: csv, onProgress: (e) => events.push(e) });
    expect(ts.status).toBe("completed");
    expect(normalized(native, packPath)).toBe(normalized(ts, packPath));
    expect(sha64(normalized(native, packPath))).toBe(goldens.analysis.mixed);
    const statuses = native.packs[0].fileResults.map((f) => `${f.fileName}:${f.status}:${f.skipReason ?? ""}`);
    expect(statuses).toContain("text/b.txt:accepted:");
    expect(statuses).toContain("models/bad.rigid_model_v2:skipped:compressionThresholdNotMet");
    expect(statuses).toContain("packed/z.txt:skipped:alreadyCompressed");
    expect(statuses).toContain("sound/x.wem:skipped:guardrailNeverCompress");
    // Progress: per-file events during the native rounds, then the unchanged final pack event.
    const fileEvents = events.filter((e) => e.phase === "file");
    expect(fileEvents.length).toBeGreaterThan(0);
    const packEvents = events.filter((e) => e.phase === "pack" && e.fileCount !== undefined);
    expect(packEvents).toHaveLength(1);
    expect(events.indexOf(packEvents[0])).toBeGreaterThan(events.findIndex((e) => e.phase === "file"));
  });

  it("gives the frozen analysis with a single worker thread", async () => {
    const packPath = writePack("mixed.pack", benchEntries());
    const previous = env.WHMM_NATIVE_THREADS;
    env.WHMM_NATIVE_THREADS = "1";
    try {
      const native = await analyzeCompressionPacks([packPath], { vanillaCsv: csv });
      expect(sha64(normalized(native, packPath))).toBe(goldens.analysis.mixed);
    } finally {
      if (previous === undefined) delete env.WHMM_NATIVE_THREADS;
      else env.WHMM_NATIVE_THREADS = previous;
    }
  });

  it("handles large files through samples and a second round", async () => {
    const packPath = writePack("large.pack", largeEntries(LARGE_FILE_SAMPLE_THRESHOLD_BYTES));
    const native = await analyzeCompressionPacks([packPath], { vanillaRecords: new Map() });
    expect(sha64(normalized(native, packPath))).toBe(goldens.analysis.large);
    const byName = Object.fromEntries(native.packs[0].fileResults.map((f) => [f.fileName, f]));
    expect(byName["big/compressible.bin"].status).toBe("accepted");
    expect(byName["big/random.bin"].status).toBe("sampled-rejected");
  }, 120_000);

  it("cancels the analysis while native rounds are running", async () => {
    const entries = Array.from({ length: 100 }, (_, i) => ({ name: `r/${i}.bin`, data: randomBytes(256 * 1024) }));
    const packPath = writePack("cancel.pack", entries);
    let canceled = false;
    let eventsAfterResult = 0;
    let settled = false;
    const result = await analyzeCompressionPacks([packPath], {
      vanillaRecords: new Map(),
      isCanceled: () => canceled,
      onProgress: (event) => {
        if (settled) eventsAfterResult++;
        if (event.phase === "file") canceled = true;
      },
    });
    settled = true;
    expect(result.status).toBe("canceled");
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(eventsAfterResult).toBe(0);
  });

  it("stops native work soon after the token is cancelled", async () => {
    const packPath = writePack("stop.pack", [{ name: "a.bin", data: randomBytes(1024 * 1024) }]);
    const jobs = Array.from({ length: 4000 }, (_, id) => ({
      id,
      offset: 0,
      length: 1024 * 1024,
      codecs: "LZ4+ZSTD" as const,
    }));
    const token = new binding!.CancelToken();
    let lastCompleted = 0;
    let cancelledAt = 0;
    let settledAt = 0;
    const started = Date.now();
    const run = binding!.benchmarkCompressionRanges(
      packPath,
      jobs,
      { zstdLevel: ZSTD_COMPRESSION_LEVEL },
      (completed) => {
        lastCompleted = completed;
        if (!cancelledAt) {
          cancelledAt = Date.now();
          token.cancel();
        }
      },
      token,
    );
    await expect(run).rejects.toThrow(/canceled/i);
    settledAt = Date.now();
    const completedAtSettle = lastCompleted;
    expect(settledAt - cancelledAt).toBeLessThan(1000);
    expect(completedAtSettle).toBeLessThan(jobs.length);
    expect(settledAt - started).toBeLessThan(10_000);
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(lastCompleted).toBe(completedAtSettle);
  }, 60_000);

  it("rejects with a cancel error when the token is already cancelled", async () => {
    const packPath = writePack("pre.pack", [{ name: "a.bin", data: randomBytes(100_000) }]);
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(
      binding!.benchmarkCompressionRanges(
        packPath,
        [{ id: 0, offset: 0, length: 100_000, codecs: "LZ4" }],
        { zstdLevel: ZSTD_COMPRESSION_LEVEL },
        undefined,
        token,
      ),
    ).rejects.toThrow(/canceled/i);
  });

  it("reports read errors per job", async () => {
    const packPath = writePack("short.pack", [{ name: "a.bin", data: randomBytes(10_000) }]);
    const size = fs.statSync(packPath).size;
    const results = await binding!.benchmarkCompressionRanges(
      packPath,
      [
        { id: 0, offset: size - 10, length: 100, codecs: "LZ4" },
        { id: 1, offset: 0, length: 1000, codecs: "LZ4+ZSTD" },
      ],
      { zstdLevel: ZSTD_COMPRESSION_LEVEL },
    );
    expect(results[0].readError).toMatch(/short read/);
    expect(results[1].readError).toBeUndefined();
    expect(results[1].lz4?.compressedLen).toBeGreaterThan(0);
  });
});

describe("compression analysis without the native addon", () => {
  it("throws the clear requireNativeBinding error under WHMM_NATIVE=off", async () => {
    const packPath = writePack("off.pack", benchEntries().slice(0, 1));
    const previous = env.WHMM_NATIVE;
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    try {
      await expect(analyzeCompressionPacks([packPath], { vanillaCsv: csv })).rejects.toThrow(
        /Compression analysis needs the WHMM native addon/,
      );
    } finally {
      if (previous === undefined) delete env.WHMM_NATIVE;
      else env.WHMM_NATIVE = previous;
      resetNativeBindingForTests();
    }
  });
});
