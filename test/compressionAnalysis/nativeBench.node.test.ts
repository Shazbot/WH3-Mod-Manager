import { randomBytes } from "node:crypto";
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  analyzeCompressionPacks,
  clearCompressionAnalysisCacheForTests,
  createDefaultCompressionCodecs,
  type CompressionAnalysisOptions,
} from "../../src/compressionAnalysis/analyzer";
import { LARGE_FILE_SAMPLE_THRESHOLD_BYTES, ZSTD_COMPRESSION_LEVEL } from "../../src/compressionAnalysis/policy";
import type { CompressionAnalysisProgress, CompressionAnalysisResult } from "../../src/compressionAnalysis/types";
import { getNativeBinding } from "../../src/native/loader";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
const tempDirectories: string[] = [];

beforeEach(() => clearCompressionAnalysisCacheForTests());
afterEach(() => {
  for (const directory of tempDirectories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});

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

const writePack = (name: string, entries: TestPackEntry[]): string => {
  const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-native-bench-"));
  tempDirectories.push(directory);
  const packPath = nodePath.join(directory, name);
  fs.writeFileSync(packPath, makePFH5Pack(entries));
  return packPath;
};

/** Injecting getPackSize keeps the analyzer on the sequential TypeScript path. */
const tsOptions: CompressionAnalysisOptions = { getPackSize: async (packPath) => (await fs.promises.stat(packPath)).size };
const csv = "extension,total_files,NONE_count,NONE_percent\n.nonext,5,5,100";

/** Compressible text-like data. */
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
  { name: "random/border.bin", data: randomBytes(4096) },
  { name: "mixed/d.bin", data: halfRandom(128 * 1024) },
  { name: "tiny/e.txt", data: textual(1024, 3) },
  { name: "models/good.rigid_model_v2", data: textual(300 * 1024, 4) },
  { name: "models/bad.rigid_model_v2", data: randomBytes(300 * 1024) },
  { name: "models/small.rigid_model_v2", data: textual(100 * 1024, 5) },
  { name: "sound/x.wem", data: textual(20 * 1024, 6) },
  { name: "none/y.nonext", data: textual(20 * 1024, 7) },
  { name: "packed/z.txt", data: Buffer.concat([Buffer.from([0x04, 0x22, 0x4d, 0x18]), randomBytes(5000)]), compressed: true },
  { name: "text/f.txt", data: textual(80 * 1024, 8) },
];

const strip = (result: CompressionAnalysisResult) => JSON.parse(JSON.stringify(result)) as CompressionAnalysisResult;

describe.skipIf(!binding)("native compression benchmark", () => {
  it("LZ4 and zstd sizes match the JS codecs for assorted inputs", async () => {
    const codecs = createDefaultCompressionCodecs();
    const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-native-bench-"));
    tempDirectories.push(directory);
    const inputs = [
      Buffer.from([7]),
      textual(10_000, 9),
      randomBytes(70_000),
      textual(5 * 1024 * 1024, 10),
      halfRandom(1_000_000),
      Buffer.alloc(300_000, 0x41),
    ];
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
    for (const [i, data] of inputs.entries()) {
      const lz4 = (await codecs.lz4Compress(data)).length;
      const zstd = (await codecs.zstdCompress(data)).length;
      if (results[i].lz4?.compressedLen !== lz4) mismatches.push(`lz4 #${i}: native ${results[i].lz4?.compressedLen} js ${lz4}`);
      if (results[i].zstd?.compressedLen !== zstd) mismatches.push(`zstd #${i}: native ${results[i].zstd?.compressedLen} js ${zstd}`);
    }
    expect(mismatches).toEqual([]);
  });

  it("matches the TypeScript analysis for a mixed pack", async () => {
    const packPath = writePack("mixed.pack", mixedEntries());
    const ts = await analyzeCompressionPacks([packPath], { ...tsOptions, vanillaCsv: csv });
    clearCompressionAnalysisCacheForTests();
    const events: CompressionAnalysisProgress[] = [];
    const native = await analyzeCompressionPacks([packPath], { vanillaCsv: csv, onProgress: (e) => events.push(e) });
    expect(ts.status).toBe("completed");
    expect(strip(native)).toEqual(strip(ts));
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

  it("matches the TypeScript analysis with a single worker thread", async () => {
    const packPath = writePack("threads.pack", mixedEntries());
    const ts = await analyzeCompressionPacks([packPath], { ...tsOptions, vanillaCsv: csv });
    clearCompressionAnalysisCacheForTests();
    const previous = env.WHMM_NATIVE_THREADS;
    env.WHMM_NATIVE_THREADS = "1";
    try {
      const native = await analyzeCompressionPacks([packPath], { vanillaCsv: csv });
      expect(strip(native)).toEqual(strip(ts));
    } finally {
      if (previous === undefined) delete env.WHMM_NATIVE_THREADS;
      else env.WHMM_NATIVE_THREADS = previous;
    }
  });

  it("compare mode returns the TypeScript result without reporting mismatches", async () => {
    const packPath = writePack("compare.pack", mixedEntries());
    const ts = await analyzeCompressionPacks([packPath], { ...tsOptions, vanillaCsv: csv });
    clearCompressionAnalysisCacheForTests();
    const previous = env.WHMM_NATIVE;
    env.WHMM_NATIVE = "compare";
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    try {
      const compared = await analyzeCompressionPacks([packPath], { vanillaCsv: csv });
      expect(strip(compared)).toEqual(strip(ts));
      expect(warn).not.toHaveBeenCalled();
    } finally {
      warn.mockRestore();
      if (previous === undefined) delete env.WHMM_NATIVE;
      else env.WHMM_NATIVE = previous;
    }
  });

  it("handles large files through samples and a second round", async () => {
    const big = LARGE_FILE_SAMPLE_THRESHOLD_BYTES + 4096;
    const compressible = Buffer.alloc(big);
    textual(1 << 20, 11).copy(compressible);
    for (let at = 1 << 20; at < big; at += 1 << 20) compressible.copyWithin(at, 0, Math.min(1 << 20, big - at));
    const packPath = writePack("large.pack", [
      { name: "big/compressible.bin", data: compressible },
      { name: "big/random.bin", data: randomBytes(big) },
      { name: "small/a.txt", data: textual(64 * 1024, 12) },
    ]);
    const ts = await analyzeCompressionPacks([packPath], { ...tsOptions, vanillaRecords: new Map() });
    clearCompressionAnalysisCacheForTests();
    const native = await analyzeCompressionPacks([packPath], { vanillaRecords: new Map() });
    expect(strip(native)).toEqual(strip(ts));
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
