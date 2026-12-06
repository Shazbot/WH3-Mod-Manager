import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { createVanillaDbCacheMeta } from "../../src/vanillaDbCache/build";
import {
  VanillaDbCacheIdentity,
  VanillaDbCacheMeta,
  decodeVanillaDbCacheMetaBlock,
  encodeVanillaDbCacheMeta,
  encodeVanillaDbCacheMetaBlock,
} from "../../src/vanillaDbCache/format";
import { buildCacheIdentityKey } from "../../src/vanillaDbCache/rebuildPolicy";

/**
 * TypeScript-produced compact metadata JSON and identity keys. The Rust framing (`whmm-core`
 * `vanilla_db_cache/frame.rs`) must print the same text byte for byte; the gzip bytes may differ.
 * Regenerate only with WHMM_WRITE_CACHE_GOLDENS=1.
 */
const goldenPath = path.join(
  __dirname,
  "..",
  "fixtures",
  "vanillaDbCacheFrameGolden.json",
);

type Built = Pick<VanillaDbCacheMeta, "payloadBytes" | "pool" | "tables">;

const pool = (chunkChecksums: number[]): Built["pool"] => ({
  offset: 0,
  length: 40,
  count: 7,
  checkpointsOffset: 40,
  checkpointsLength: 4,
  checksum: 305419896,
  checkpointsChecksum: 2166136261,
  chunkChecksums,
});

const sampleTables: Built["tables"] = [
  {
    packedFilePath: "db\\main_units_tables\\data__",
    dbName: "main_units_tables",
    rowCount: 3,
    schemaVersion: 7,
    packedFileVersion: 1,
    guid: 'ab"c\\d\u0001\u00e9\u2028',
    columns: [
      {
        name: "key",
        fieldType: "StringU8",
        isKey: true,
        offset: 44,
        length: 10,
        checksum: 11,
        probeChecksum: 12,
      },
      { name: "count", fieldType: "I32", offset: 54, length: 9, checksum: 13 },
      {
        name: "opt",
        fieldType: "OptionalStringU8",
        offset: 63,
        length: 8,
        checksum: 14,
        probeChecksum: 15,
        presentOffset: 71,
        presentLength: 5,
        presentChecksum: 16,
      },
      {
        name: "flag",
        fieldType: "OptionalStringU8",
        offset: 76,
        length: 8,
        checksum: 17,
        presentOffset: 84,
        presentLength: 6,
        presentChecksum: 18,
      },
    ],
  },
  {
    packedFilePath: "unusedtables\\copy_tables\\data__",
    dbName: "copy_tables",
    rowCount: 0,
    schemaVersion: 0,
    columns: [
      {
        name: "big",
        fieldType: "I64",
        offset: 90,
        length: 4,
        checksum: 4294967295,
      },
      {
        name: "text",
        fieldType: "StringU16",
        offset: 94,
        length: 6,
        checksum: 19,
        probeChecksum: 20,
      },
      {
        name: "real",
        fieldType: "F32",
        isKey: true,
        offset: 100,
        length: 5,
        checksum: 21,
      },
    ],
  },
  {
    packedFilePath: "text\\db\\mod.loc",
    dbName: "db",
    rowCount: 2,
    schemaVersion: 1,
    columns: [],
  },
];

const cases: Array<{
  name: string;
  identity: VanillaDbCacheIdentity;
  built: Built;
}> = [
  {
    name: "full identity with a fractional mtime",
    identity: {
      game: "wh3",
      dbPackPath:
        "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\db.pack",
      dbPackSize: 123456789,
      dbPackMtimeMs: 1700000000123.4568,
      dbPackMtimeNs: "1700000000123456789",
      dbPackCtimeNs: "1700000001000000000",
      dbPackDev: "2882400001",
      dbPackIno: "281474976710656",
      schemaHash: "da39a3ee5e6b4b0d3255bfef95601890afd80709",
      sourceFormat: "packCore-exact",
      decoderRevision: "packCore-db-v2",
    },
    built: { payloadBytes: 105, pool: pool([1, 2, 3]), tables: sampleTables },
  },
  {
    name: "minimal identity",
    identity: {
      game: "wh2",
      dbPackPath: "/x/db.pack",
      dbPackSize: 1,
      dbPackMtimeMs: 2,
      schemaHash: "ff",
    },
    built: { payloadBytes: 44, pool: pool([]), tables: [] },
  },
  {
    name: "whole-number and large mtime",
    identity: {
      game: "wh3",
      dbPackPath: "C:\\d\\db.pack",
      dbPackSize: 9007199254740991,
      dbPackMtimeMs: 1.5e21,
      dbPackMtimeNs: "0",
      schemaHash: "00",
      sourceFormat: "packCore-exact",
    },
    built: {
      payloadBytes: 59,
      pool: pool([4294967295]),
      tables: sampleTables.slice(1, 2),
    },
  },
];

const compute = () =>
  cases.map(({ name, identity, built }) => {
    const meta = createVanillaDbCacheMeta(identity, structuredClone(built));
    const compactJson = encodeVanillaDbCacheMeta(meta);
    // The gzipped block must decode back to the same compact metadata (offsets are derived from lengths).
    expect(
      decodeVanillaDbCacheMetaBlock(encodeVanillaDbCacheMetaBlock(meta))
        ?.payloadBytes,
    ).toBe(built.payloadBytes);
    return {
      name,
      identity,
      built,
      compactJson,
      identityKey: buildCacheIdentityKey(identity),
    };
  });

describe("vanilla DB cache metadata framing golden", () => {
  it("matches the checked-in TypeScript output", () => {
    const actual = compute();
    if (process.env.WHMM_WRITE_CACHE_GOLDENS === "1") {
      fs.writeFileSync(
        goldenPath,
        `${JSON.stringify({ cases: actual }, null, 2)}\n`,
      );
    }
    const golden = JSON.parse(fs.readFileSync(goldenPath, "utf8")) as {
      cases: unknown;
    };
    expect(actual).toEqual(golden.cases);
  });
});
