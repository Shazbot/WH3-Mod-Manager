import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { createHash } from "node:crypto";
import { afterEach, describe, expect, it } from "vitest";
import {
  analyzeCompressionPacks,
  type CompressionCodecs,
} from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack } from "../../src/compressionAnalysis/compressor";
import {
  getCompressionEligibilityThreshold,
  LARGE_FILE_SAMPLE_BYTES,
  LARGE_FILE_SAMPLE_THRESHOLD_BYTES,
  RIGID_MODEL_V2_MINIMUM_BYTES,
} from "../../src/compressionAnalysis/policy";
import { makePFH5Pack, writePack, type TestPackEntry } from "../helpers/compressionPacks";
import type { CompressionMethod } from "../../src/compressionAnalysis/types";
import { getNativeBinding } from "../../src/native/loader";

const fixture = JSON.parse(
  fs.readFileSync(nodePath.join(__dirname, "../fixtures/s21CompressionDecisionGolden.json"), "utf8"),
) as {
  eligibilityBands: { bytes: number; maximumRatioPercent: number | null }[];
  rigidModelMinimumBytes: number;
  largeFileSampleThresholdBytes: number;
  largeFileSampleBytes: number;
  decisions: { fileName: string; status: string; skipReason: string | null; selectedCodec?: string }[];
  counts: Record<string, number>;
  compressedPackSha256: string;
};
const roots: string[] = [];

const binding = getNativeBinding();

afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

describe.skipIf(!binding)("S21 frozen TypeScript analysis decisions", () => {
  it("keeps size bands, large-file sample sizes and rigid-model minimum pinned", async () => {
    expect(fixture.eligibilityBands.map(({ bytes }) => [bytes, getCompressionEligibilityThreshold(bytes) ?? null]))
      .toEqual(fixture.eligibilityBands.map(({ bytes, maximumRatioPercent }) => [bytes, maximumRatioPercent]));
    expect(RIGID_MODEL_V2_MINIMUM_BYTES).toBe(fixture.rigidModelMinimumBytes);
    expect(LARGE_FILE_SAMPLE_THRESHOLD_BYTES).toBe(fixture.largeFileSampleThresholdBytes);
    expect(LARGE_FILE_SAMPLE_BYTES).toBe(fixture.largeFileSampleBytes);

    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-analysis-"));
    roots.push(root);
    const entries: TestPackEntry[] = [
      { name: "already.foo", data: Buffer.from([0x04, 0x22, 0x4d, 0x18, ...new Array(12).fill(0)]), compressed: true },
      { name: "audio\\song.wem", data: Buffer.alloc(8192) },
      { name: "audio\\song.bnk", data: Buffer.alloc(8192) },
      { name: "video\\clip.ca_vp8", data: Buffer.alloc(8192) },
      { name: "reserved.rpfm_reserved", data: Buffer.alloc(8192) },
      { name: "vanilla.van", data: Buffer.alloc(8192) },
      { name: "small.foo", data: Buffer.alloc(4095) },
      { name: "tiny.rigid_model_v2", data: Buffer.alloc(fixture.rigidModelMinimumBytes - 1) },
      { name: "accepted.foo", data: Buffer.alloc(8192) },
    ];
    const packPath = writePack(root, "decisions.pack", entries);
    const records = new Map<string, { extension: string; totalFiles: number; counts: Record<CompressionMethod, number>; percentages: Record<CompressionMethod, number> }>([
      [".van", { extension: ".van", totalFiles: 1, counts: { NONE: 1, LZ4: 0, ZSTD: 0, UNKNOWN: 0 }, percentages: { NONE: 100, LZ4: 0, ZSTD: 0, UNKNOWN: 0 } }],
      [".foo", { extension: ".foo", totalFiles: 1, counts: { NONE: 0, LZ4: 1, ZSTD: 0, UNKNOWN: 0 }, percentages: { NONE: 0, LZ4: 100, ZSTD: 0, UNKNOWN: 0 } }],
    ]);
    const result = await analyzeCompressionPacks([packPath], { vanillaRecords: records });
    const pack = result.packs[0];
    expect(pack.fileResults.map(({ fileName, status, skipReason, selectedCodec }) => ({
      fileName,
      status,
      skipReason: skipReason ?? null,
      ...(selectedCodec ? { selectedCodec } : {}),
    }))).toEqual(fixture.decisions);
    expect({
      fileCount: pack.fileCount,
      testedCount: pack.testedCount,
      skippedCount: pack.skippedCount,
      acceptedCount: pack.acceptedCount,
      errorCount: pack.errorCount,
    }).toEqual(fixture.counts);

    const outputPath = nodePath.join(root, "compressed.pack");
    const compressed = await compressAnalyzedPack(packPath, pack, root, false, { outputPath });
    expect(compressed.success).toBe(true);
    const hash = createHash("sha256").update(fs.readFileSync(outputPath)).digest("hex");
    expect(hash).toBe(fixture.compressedPackSha256);
  });

  it("samples oversized files and does not report exact projected savings", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-large-"));
    roots.push(root);
    const packPath = writePack(root, "large.pack", [{
      name: "large.foo",
      data: Buffer.alloc(LARGE_FILE_SAMPLE_THRESHOLD_BYTES + 1),
    }]);
    const noGain = async (data: Buffer) => Buffer.from(data);
    const codecs: CompressionCodecs = {
      lz4Compress: noGain,
      lz4Decompress: noGain,
      zstdCompress: noGain,
      zstdDecompress: noGain,
    };
    const result = await analyzeCompressionPacks([packPath], { codecs, vanillaRecords: new Map() });
    const file = result.packs[0].fileResults[0];
    expect(file.status).toBe("sampled-rejected");
    expect(file.savingsBytes).toBeUndefined();
    expect(result.packs[0].sampledRejectedCount).toBe(1);
  }, 30_000);
});
