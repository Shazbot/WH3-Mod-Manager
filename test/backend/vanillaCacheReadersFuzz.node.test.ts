import { afterAll, beforeAll, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding } from "../../src/native/loader";
import { getVanillaLocCacheSections, readVanillaLocCacheHeader } from "../../src/vanillaLocCache/format";
import { buildVanillaLocCacheBytes } from "../helpers/tsVanillaCacheBuilders";
import { buildTs, locEntries, nonFiniteTables, richTables } from "../helpers/vanillaCacheReaderFixtures";
import {
  coarse,
  dumpRustDb,
  dumpRustLoc,
  dumpTsDb,
  dumpTsLoc,
  firstDifference,
  wellFormed,
  type DbDump,
  type LocDump,
} from "../helpers/vanillaCacheParity";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
/** 150 per format by default; `WHMM_FUZZ_ITERATIONS=3000` for a long soak. */
const iterations = Number(env.WHMM_FUZZ_ITERATIONS ?? 150);

/** mulberry32: a seeded PRNG so a failing mutation can be replayed. */
const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

/** One random truncation, or 1 to 3 byte flips; a third of the flips land in the first 64 bytes (headers). */
const mutate = (bytes: Uint8Array, random: () => number, label: string): { data: Uint8Array; description: string } => {
  if (random() < 0.15) {
    const length = Math.floor(random() * bytes.length);
    return { data: bytes.slice(0, length), description: `${label} truncate to ${length}` };
  }
  const data = bytes.slice();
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
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-cache-fuzz-"));
});
afterAll(() => fs.rmSync(directory, { recursive: true, force: true }));

const write = (name: string, bytes: Uint8Array) => {
  const file = nodePath.join(directory, name);
  fs.writeFileSync(file, bytes);
  return file;
};

const tally = (dump: DbDump | LocDump, counts: Record<string, number>) => {
  counts[dump.status] = (counts[dump.status] ?? 0) + 1;
  if ("tables" in dump && dump.tables) {
    for (const table of Object.values(dump.tables)) {
      for (const kind of ["integrity", "error", "ok"] as const) {
        if (kind in table.typed) counts[`typed:${kind}`] = (counts[`typed:${kind}`] ?? 0) + 1;
      }
    }
  }
};

describe.skipIf(!binding)("seeded mutation fuzz: Rust and TypeScript readers agree", () => {
  it("WDBC: mutated files agree on miss, integrity error, decode error and data", { timeout: 1_800_000 }, async () => {
    const bases = [
      buildTs(richTables(), { game: "wh3", dbPackPath: "p", dbPackSize: 1, dbPackMtimeMs: 2, schemaHash: "h" }),
      buildTs(nonFiniteTables()),
    ];
    const random = prng(0xdbc0de);
    const counts: Record<string, number> = {};
    for (let i = 0; i < iterations; i++) {
      const base = bases[i % bases.length];
      const { data, description } = mutate(base, random, `db#${i}`);
      const file = write(`db-${i}.bin`, data);
      const ts = coarse(wellFormed(dumpTsDb(file, undefined, { source: "memory", bytes: data })));
      const rust = coarse(await dumpRustDb(file));
      expect(firstDifference(rust, ts), description).toBeUndefined();
      tally(ts, counts);
    }
    // The mutations must actually exercise every verdict.
    expect(counts.miss).toBeGreaterThan(iterations / 15);
    expect(counts.ready).toBeGreaterThan(iterations / 15);
    expect(counts["typed:integrity"]).toBeGreaterThan(iterations / 15);
    expect(counts["typed:ok"]).toBeGreaterThan(iterations / 15);
    console.log("WDBC fuzz verdicts", JSON.stringify(counts));
  });

  it("WLCC: mutated files agree on miss, counts, provenance, lookups and entries", { timeout: 1_800_000 }, async () => {
    const base = buildVanillaLocCacheBytes(locEntries());
    const random = prng(0x10cc);
    const counts: Record<string, number> = {};
    let skipped = 0;
    for (let i = 0; i < iterations; i++) {
      const { data, description } = mutate(base, random, `loc#${i}`);
      // TypeScript walks `sourceCount` labels at open: a flipped high byte there means billions of iterations.
      if (data.length >= 36 && new DataView(data.buffer, data.byteOffset).getUint32(32, true) > 200_000) {
        skipped++;
        continue;
      }
      // Entry values are only comparable when the value offsets are ascending and inside the file: TypeScript reads
      // `forEachEntry` in batches, so damaged offsets give batch-relative garbage that `get` does not.
      let entryValues = true;
      const header = readVanillaLocCacheHeader(data);
      if (header) {
        const sections = getVanillaLocCacheSections(header);
        if (data.length >= sections.requiredSize) {
          const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
          let previous = 0;
          for (let r = 0; r <= header.count; r++) {
            const offset = view.getUint32(sections.valueOffsetsOffset + r * 4, true);
            if (offset < previous || sections.valueBlobOffset + offset > data.length) entryValues = false;
            previous = offset;
          }
        }
      }
      const file = write(`loc-${i}.bin`, data);
      const ts = wellFormed(dumpTsLoc(file, { source: "memory", bytes: data, entryValues }));
      if (ts.status === "throw") {
        // TypeScript threw while opening damaged data: Rust must not accept what TypeScript cannot open.
        const rust = await dumpRustLoc(file, { entryValues });
        expect(rust.status, description).not.toBe("ready");
        continue;
      }
      const rust = await dumpRustLoc(file, { entryValues, getKeys: Object.keys(ts.gets ?? {}) });
      expect(firstDifference(rust, ts), description).toBeUndefined();
      tally(ts, counts);
    }
    expect(counts.miss).toBeGreaterThan(iterations / 15);
    expect(counts.ready).toBeGreaterThan(iterations / 5);
    console.log("WLCC fuzz verdicts", JSON.stringify({ ...counts, skippedSourceCount: skipped }));
  });
});
