import { describe, expect, it } from "vitest";

import {
  VANILLA_DB_CACHE_VERSION,
  decodeVanillaDbCacheHeader,
  decodeVanillaDbCacheMeta,
  decodeVanillaDbCacheMetaBlock,
  encodeVanillaDbCacheHeader,
  encodeVanillaDbCacheMeta,
  encodeVanillaDbCacheMetaBlock,
  isVanillaDbCacheCurrent,
} from "../../src/vanillaDbCache/format";
import type { VanillaDbCacheMeta } from "../../src/vanillaDbCache/format";

const identity = {
  game: "wh3",
  dbPackPath: "K:\\game\\data\\db.pack",
  dbPackSize: 123,
  dbPackMtimeMs: 456,
  schemaHash: "abc123",
};

describe("cache header", () => {
  it("round trips", () => {
    const decoded = decodeVanillaDbCacheHeader(encodeVanillaDbCacheHeader(4321));

    expect(decoded).toEqual({ formatVersion: VANILLA_DB_CACHE_VERSION, metaJsonLength: 4321 });
  });

  it("rejects bytes that are not a cache, rather than throwing", () => {
    expect(decodeVanillaDbCacheHeader(new Uint8Array(0))).toBeUndefined();
    expect(decodeVanillaDbCacheHeader(new Uint8Array(4))).toBeUndefined();
    expect(decodeVanillaDbCacheHeader(new Uint8Array(32))).toBeUndefined();
    expect(decodeVanillaDbCacheHeader(new TextEncoder().encode("NOPE and then some"))).toBeUndefined();
  });

  it("rejects a cache written by a different format version", () => {
    const bytes = encodeVanillaDbCacheHeader(10);
    new DataView(bytes.buffer).setUint32(4, VANILLA_DB_CACHE_VERSION + 1, true);

    expect(decodeVanillaDbCacheHeader(bytes)).toBeUndefined();
  });

  it("rejects v3 caches so their Number-narrowed I64 columns are rebuilt", () => {
    const bytes = encodeVanillaDbCacheHeader(10);
    new DataView(bytes.buffer).setUint32(4, 3, true);

    expect(decodeVanillaDbCacheHeader(bytes)).toBeUndefined();
  });
});

describe("compact metadata", () => {
  const meta: VanillaDbCacheMeta = {
    game: "wh3",
    payloadBytes: 0,
    dbPackPath: "p",
    dbPackSize: 1,
    dbPackMtimeMs: 2,
    schemaHash: "h",
    pool: {
      offset: 0,
      length: 100,
      count: 7,
      checkpointsOffset: 100,
      checkpointsLength: 8,
      checksum: 11,
      checkpointsChecksum: 12,
      chunkChecksums: [13],
    },
    tables: [
      {
        packedFilePath: "db\\a_tables\\data__",
        dbName: "a_tables",
        rowCount: 3,
        schemaVersion: 2,
        packedFileVersion: 2,
        guid: "g-1",
        columns: [
          {
            name: "key",
            fieldType: "StringU8",
            isKey: true,
            offset: 108,
            length: 20,
            checksum: 21,
            probeChecksum: 21,
          },
          {
            name: "note",
            fieldType: "OptionalStringU8",
            offset: 128,
            length: 30,
            checksum: 22,
            probeChecksum: 22,
            presentOffset: 158,
            presentLength: 5,
            presentChecksum: 23,
          },
        ],
      },
      {
        packedFilePath: "db\\b_tables\\data__",
        dbName: "b_tables",
        rowCount: 1,
        schemaVersion: 1,
        columns: [{ name: "cost", fieldType: "I32", offset: 163, length: 12, checksum: 24 }],
      },
    ],
  };
  // Everything the payload holds, which is what the decoder rebuilds offsets against.
  meta.payloadBytes = 100 + 8 + 20 + 30 + 5 + 12;

  it("round trips, deriving every offset from the order things were written in", () => {
    expect(decodeVanillaDbCacheMeta(encodeVanillaDbCacheMeta(meta))).toEqual(meta);
  });

  it("is much smaller than the obvious encoding", () => {
    // The reason for the exercise: 1.2 MB of repeated key names over the real table set.
    expect(encodeVanillaDbCacheMeta(meta).length).toBeLessThan(JSON.stringify(meta).length / 2);
  });

  it("refuses metadata whose lengths do not add up to the payload", () => {
    // A mismatch means the reader and the builder disagree about the layout. Every read after it
    // would return some other column's bytes, so this has to be a hard miss.
    const drifted = encodeVanillaDbCacheMeta({ ...meta, payloadBytes: meta.payloadBytes + 1 });

    expect(decodeVanillaDbCacheMeta(drifted)).toBeUndefined();
  });

  it("refuses malformed metadata rather than throwing", () => {
    expect(decodeVanillaDbCacheMeta("not json")).toBeUndefined();
    expect(decodeVanillaDbCacheMeta("{}")).toBeUndefined();
    expect(decodeVanillaDbCacheMeta('{"tables":[]}')).toBeUndefined();
  });

  it("keeps isKey off the columns that are not keys", () => {
    const decoded = decodeVanillaDbCacheMeta(encodeVanillaDbCacheMeta(meta))!;

    expect(decoded.tables[0].columns[0].isKey).toBe(true);
    expect(Object.prototype.hasOwnProperty.call(decoded.tables[0].columns[1], "isKey")).toBe(false);
  });

  it("round trips through the compressed block it is actually stored in", () => {
    expect(decodeVanillaDbCacheMetaBlock(encodeVanillaDbCacheMetaBlock(meta))).toEqual(meta);
  });

  it("stores the block smaller than the JSON it holds", () => {
    expect(encodeVanillaDbCacheMetaBlock(meta).length).toBeLessThan(encodeVanillaDbCacheMeta(meta).length);
  });

  it("reads a damaged block as a miss rather than throwing", () => {
    // Corrupt after the gzip header, so it gets past the magic and fails on the inflate.
    const block = encodeVanillaDbCacheMetaBlock(meta);
    block[block.length - 5] ^= 0xff;

    expect(decodeVanillaDbCacheMetaBlock(block)).toBeUndefined();
    expect(decodeVanillaDbCacheMetaBlock(new Uint8Array([1, 2, 3, 4]))).toBeUndefined();
    expect(decodeVanillaDbCacheMetaBlock(new Uint8Array(0))).toBeUndefined();
  });

  it("leaves an absent packed file version and guid absent", () => {
    const decoded = decodeVanillaDbCacheMeta(encodeVanillaDbCacheMeta(meta))!;

    expect(Object.prototype.hasOwnProperty.call(decoded.tables[1], "packedFileVersion")).toBe(false);
    expect(Object.prototype.hasOwnProperty.call(decoded.tables[1], "guid")).toBe(false);
  });
});

describe("cache identity", () => {
  const meta = { ...identity } as VanillaDbCacheMeta;

  it("accepts a cache built from the same inputs", () => {
    expect(isVanillaDbCacheCurrent(meta, identity)).toBe(true);
  });

  it("rejects a moved pack, a patched game, a different game and a changed schema", () => {
    expect(isVanillaDbCacheCurrent(meta, { ...identity, dbPackPath: "D:\\data\\db.pack" })).toBe(false);
    expect(isVanillaDbCacheCurrent(meta, { ...identity, dbPackSize: 999 })).toBe(false);
    expect(isVanillaDbCacheCurrent(meta, { ...identity, dbPackMtimeMs: 999 })).toBe(false);
    expect(isVanillaDbCacheCurrent(meta, { ...identity, game: "wh2" })).toBe(false);
    expect(isVanillaDbCacheCurrent(meta, { ...identity, schemaHash: "different" })).toBe(false);
  });
});
