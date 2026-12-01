import * as fs from "node:fs";
import * as nodePath from "node:path";
import type { CompressionAnalysisResult } from "../../src/compressionAnalysis/types";
import { detRandom, halfRandom, textual } from "./codecGoldens";

export interface TestPackEntry {
  name: string;
  data: Buffer;
  compressed?: boolean;
}

export const makePFH5Pack = (entries: TestPackEntry[]): Buffer => {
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

export const writePack = (directory: string, name: string, entries: TestPackEntry[]): string => {
  const packPath = nodePath.join(directory, name);
  fs.writeFileSync(packPath, makePFH5Pack(entries));
  return packPath;
};

export const csv = "extension,total_files,NONE_count,NONE_percent\n.nonext,5,5,100";

/** Entries of the analysis tests (bench). Deterministic: the goldens hash the analysis of exactly these bytes. */
export const benchEntries = (): TestPackEntry[] => [
  { name: "text/a.txt", data: textual(50 * 1024, 1) },
  { name: "text/b.txt", data: textual(2 * 1024 * 1024, 2) },
  { name: "random/c.bin", data: detRandom(11, 300 * 1024) },
  { name: "random/border.bin", data: detRandom(12, 4096) },
  { name: "mixed/d.bin", data: halfRandom(128 * 1024, 13) },
  { name: "tiny/e.txt", data: textual(1024, 3) },
  { name: "models/good.rigid_model_v2", data: textual(300 * 1024, 4) },
  { name: "models/bad.rigid_model_v2", data: detRandom(14, 300 * 1024) },
  { name: "models/small.rigid_model_v2", data: textual(100 * 1024, 5) },
  { name: "sound/x.wem", data: textual(20 * 1024, 6) },
  { name: "none/y.nonext", data: textual(20 * 1024, 7) },
  {
    name: "packed/z.txt",
    data: Buffer.concat([Buffer.from([0x04, 0x22, 0x4d, 0x18]), detRandom(15, 5000)]),
    compressed: true,
  },
  { name: "text/f.txt", data: textual(80 * 1024, 8) },
];

/** Entries of the compressor tests. */
export const compressEntries = (): TestPackEntry[] => [
  { name: "text/a.txt", data: textual(50 * 1024, 1) },
  { name: "text/b.txt", data: textual(2 * 1024 * 1024, 2) },
  { name: "random/c.bin", data: detRandom(21, 300 * 1024) },
  { name: "mixed/d.bin", data: halfRandom(128 * 1024, 22) },
  { name: "tiny/e.txt", data: textual(1024, 3) },
  { name: "models/good.rigid_model_v2", data: textual(300 * 1024, 4) },
  { name: "models/bad.rigid_model_v2", data: detRandom(23, 300 * 1024) },
  { name: "sound/x.wem", data: textual(20 * 1024, 6) },
  {
    name: "packed/z.txt",
    data: Buffer.concat([Buffer.from([0x04, 0x22, 0x4d, 0x18]), detRandom(24, 5000)]),
    compressed: true,
  },
  { name: "text/f.txt", data: textual(80 * 1024, 8) },
  { name: "text/g.txt", data: textual(400 * 1024, 9) },
  { name: "models/good2.rigid_model_v2", data: textual(200 * 1024, 10) },
  { name: "text/h.txt", data: textual(60 * 1024, 11) },
];

/** Entries above LARGE_FILE_SAMPLE_THRESHOLD_BYTES so the sample + second-round path runs. */
export const largeEntries = (threshold: number): TestPackEntry[] => {
  const big = threshold + 4096;
  const compressible = Buffer.alloc(big);
  textual(1 << 20, 11).copy(compressible);
  for (let at = 1 << 20; at < big; at += 1 << 20) compressible.copyWithin(at, 0, Math.min(1 << 20, big - at));
  return [
    { name: "big/compressible.bin", data: compressible },
    { name: "big/random.bin", data: detRandom(31, big) },
    { name: "small/a.txt", data: textual(64 * 1024, 12) },
  ];
};

/** The analysis as JSON with the pack path replaced (it differs per temp directory). */
export const normalizeAnalysis = (result: CompressionAnalysisResult, packPath: string): string => {
  const json = JSON.stringify(result);
  return json.split(JSON.stringify(packPath).slice(1, -1)).join("<pack>");
};
