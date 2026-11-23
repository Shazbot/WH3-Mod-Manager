import { afterAll, beforeAll, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding } from "../../src/native/loader";
import { firstDifference, wellFormed } from "../helpers/vanillaCacheParity";
import {
  buildFilesCacheBytes,
  buildIndexBytes,
  expandedEntry,
  indexIdentity,
  packedFiles,
  prng,
  probesFor,
} from "../helpers/vanillaPackCacheFixtures";
import {
  dumpRustFilesCache,
  dumpRustIndex,
  dumpTsFilesCache,
  dumpTsIndex,
  writeCompressed,
  type FilesCacheDump,
  type IndexDump,
} from "../helpers/vanillaPackCacheParity";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
/** 150 per format by default; `WHMM_FUZZ_ITERATIONS=3000` for a long soak. */
const iterations = Number(env.WHMM_FUZZ_ITERATIONS ?? 150);

/** One random truncation, or 1 to 3 byte flips; a third of the flips land in the first 64 bytes (headers). */
// `Buffer#slice` is a view, so copy explicitly or every mutation would accumulate in the base.
const mutate = (bytes: Uint8Array, random: () => number, label: string): { data: Uint8Array; description: string } => {
  if (random() < 0.15) {
    const length = Math.floor(random() * bytes.length);
    return { data: new Uint8Array(bytes.subarray(0, length)), description: `${label} truncate to ${length}` };
  }
  const data = new Uint8Array(bytes);
  const flips: string[] = [];
  const count = 1 + Math.floor(random() * 3);
  for (let i = 0; i < count; i++) {
    const position =
      random() < 0.33 ? Math.floor(random() * Math.min(64, data.length)) : Math.floor(random() * data.length);
    const mask = 1 + Math.floor(random() * 255);
    data[position] ^= mask;
    flips.push(`${position}^${mask}`);
  }
  return { data, description: `${label} flip ${flips.join(",")}` };
};

let directory: string;
beforeAll(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-pack-cache-fuzz-"));
});
afterAll(() => fs.rmSync(directory, { recursive: true, force: true }));

// A mutation that makes the TypeScript throw (instead of returning undefined or garbage) cannot be compared: there is
// no verdict to match. None has been seen; the count is asserted to stay zero so a new one is noticed.
const tsGuard = <T>(fn: () => T): T | "threw" => {
  try {
    return fn();
  } catch {
    return "threw";
  }
};

describe.skipIf(!binding)("seeded mutation fuzz: Rust pack readers against the TypeScript ones", () => {
  it("WVPI: byte flips and truncations give the same verdict and the same data", { timeout: 1_800_000 }, async () => {
    const packs = [
      { packName: "data.pack", fileNames: Array.from({ length: 200 }, (_, i) => `db\\t${i % 7}_tables\\Row_${i}`) },
      {
        packName: "b.pack",
        fileNames: ["ui\\Ünï\\a.png", "ui\\ΑΣ\\x", "ui\\\u{1f600}\\y", "db\\t1_tables\\Row_5", "z.txt"],
      },
      { packName: "c.pack", fileNames: Array.from({ length: 150 }, (_, i) => `text\\loc_${i}.loc`) },
    ];
    const base = buildIndexBytes(packs);
    const probes = probesFor(packs, 9, 20);
    probes.trees = probes.trees.slice(0, 12);
    probes.searches = probes.searches.slice(0, 10);
    const random = prng(0x57565049);
    const counts: Record<string, number> = {};
    for (let i = 0; i < iterations; i++) {
      const { data, description } = mutate(base, random, "WVPI");
      const file = await writeCompressed(directory, "fuzz-index.bin", data);
      const ts = tsGuard((): IndexDump => dumpTsIndex(data, probes, i % 5 === 0 ? indexIdentity : undefined));
      if (ts === "threw") {
        counts.tsThrew = (counts.tsThrew ?? 0) + 1;
        continue;
      }
      const rust = await dumpRustIndex(file, probes, i % 5 === 0 ? indexIdentity : undefined);
      const difference = firstDifference(wellFormed(ts), rust);
      if (difference) throw new Error(`${description}: ${difference}`);
      counts[ts.status] = (counts[ts.status] ?? 0) + 1;
    }
    expect(counts.tsThrew ?? 0).toBe(0);
    expect(counts.ready ?? 0).toBeGreaterThan(0);
    console.log(`WVPI fuzz ${iterations}: ${JSON.stringify(counts)}`);
  });

  it("WVFC: byte flips and truncations give the same verdict and the same data", { timeout: 1_800_000 }, async () => {
    const names = Array.from(
      { length: 120 },
      (_, i) => `models\\${i % 9}\\Part_${i}${i % 4 === 0 ? ".wem" : ".rigid"}`,
    ).sort();
    const base = buildFilesCacheBytes({
      version: 4,
      entries: {
        "C:\\g\\data.pack": expandedEntry(packedFiles(names, 40)),
        "C:\\g\\ü.pack": expandedEntry(packedFiles(["é\\a", "\u{1f600}b", "\u{1f600}c"], 5), {
          dependencyPacks: ["x.pack"],
        }),
        "C:\\m\\legacy.pack": { size: 7, lastChangedLocal: 1.5, packedFileNames: ["a", "ab", "abc\u{1f600}", "b"] },
        "C:\\g\\empty.pack": expandedEntry([], { size: 0 }),
      },
    });
    const random = prng(0x57564643);
    const counts: Record<string, number> = {};
    for (let i = 0; i < iterations; i++) {
      const { data, description } = mutate(base, random, "WVFC");
      const file = await writeCompressed(directory, "fuzz-files.bin", data);
      const ts = tsGuard((): FilesCacheDump => dumpTsFilesCache(data));
      if (ts === "threw") {
        counts.tsThrew = (counts.tsThrew ?? 0) + 1;
        continue;
      }
      const rust = await dumpRustFilesCache(file);
      const difference = firstDifference(wellFormed(ts), rust);
      if (difference) throw new Error(`${description}: ${difference}`);
      counts[ts.status] = (counts[ts.status] ?? 0) + 1;
      if (ts.records?.includes("invalid")) counts.invalidRecord = (counts.invalidRecord ?? 0) + 1;
    }
    expect(counts.tsThrew ?? 0).toBe(0);
    expect(counts.ready ?? 0).toBeGreaterThan(0);
    console.log(`WVFC fuzz ${iterations}: ${JSON.stringify(counts)}`);
  });
});
