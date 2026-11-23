import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { createNativeBackend } from "../../src/backend/native";
import { BackendCommandError } from "../../src/backend/client";
import { checksumBytes } from "../../src/vanillaDbCache/checksum";
import { buildVanillaDbCacheExactNative } from "../../src/vanillaDbCache/exactBuild";
import {
  decodeVanillaDbCacheHeader,
  decodeVanillaDbCacheMetaBlock,
  type VanillaDbCacheIdentity,
} from "../../src/vanillaDbCache/format";
import { VANILLA_DB_CACHE_HEADER_BYTES } from "../../src/vanillaDbCache/format";
import { indexExactVanillaLocPackSet } from "../../src/vanillaLocCache/exactSource";
import { buildVanillaLocCacheBytesNative } from "../../src/vanillaLocCache/nativeBuild";
import { buildVanillaLocCacheBytes } from "../helpers/tsVanillaCacheBuilders";
import {
  buildTs,
  field,
  flipAt,
  identity,
  locEntries,
  manyStringRows,
  nonFiniteTables,
  patchColumn,
  reassemble,
  richTables,
  table,
} from "../helpers/vanillaCacheReaderFixtures";
import {
  buildDbTables,
  dbDefinitions,
  dbIdentity,
  prepareDbInput,
  ASTRAL,
  BMP_HIGH,
} from "../helpers/vanillaDbCacheFixtures";
import { writeLocPacks } from "../helpers/vanillaLocCacheFixtures";
import { schemaJson } from "../helpers/vanillaCacheSynthetic";
import {
  commands,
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

afterEach(() => {
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-cache-readers-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

let counter = 0;
const writeFile = (bytes: Uint8Array): string => {
  const file = nodePath.join(directory, `cache-${counter++}.bin`);
  fs.writeFileSync(file, bytes);
  return file;
};

// ------------------------------------------------------------------------------------------ DB fixtures

const compareDb = async (bytes: Uint8Array, id?: VanillaDbCacheIdentity): Promise<DbDump> => {
  const file = writeFile(bytes);
  const ts = wellFormed(dumpTsDb(file, id));
  const rust = await dumpRustDb(file, id);
  expect(firstDifference(rust, ts)).toBeUndefined();
  return ts;
};

const compareLoc = async (bytes: Uint8Array): Promise<LocDump> => {
  const file = writeFile(bytes);
  const ts = wellFormed(dumpTsLoc(file));
  const rust = await dumpRustLoc(file, { getKeys: Object.keys(ts.gets ?? {}) });
  expect(firstDifference(rust, ts)).toBeUndefined();
  return ts;
};

describe.skipIf(!binding)("Rust vanilla DB cache reader against the TypeScript reader", () => {
  it("reads a cache built by the native builder (every table, column and typed row)", async () => {
    const input = await prepareDbInput(directory);
    const built = await buildVanillaDbCacheExactNative(binding!, {
      ...input,
      nativeSchema: binding!.NativeSchema.fromJson(schemaJson(dbDefinitions)),
    });
    const dump = await compareDb(built.bytes, dbIdentity);
    expect(dump.status).toBe("ready");
    expect(Object.keys(dump.tables!).length).toBeGreaterThan(5);
    // The numeric table holds NaN payloads, infinities and -0 on purpose: typed rows are an error on both sides.
    const numeric = dump.tables!["db\\numeric_tables\\data__"];
    expect(Object.keys(numeric.typed)).toEqual(["error"]);
    const pool = dump.tables!["db\\pool_tables\\data__"];
    expect(Object.keys(pool.typed)).toEqual(["ok"]);
  });

  it("reads every field type, including I64 extremes, f32-widened values, -0 and non-ASCII strings", async () => {
    const dump = await compareDb(buildTs(richTables()));
    const typed = dump.tables!["db\\every_type_tables\\data__"].typed;
    expect(typed).toHaveProperty("ok");
    const rows = (typed as { ok: Array<Record<string, unknown>> }).ok;
    expect(rows[0].ratio).toBe(Math.fround(0.1));
    expect(Object.is(rows[1].precise, -0)).toBe(true);
    expect(rows[1].optional).toBeNull();
    expect(rows[2].optional).toBe("");
    expect(rows[3].big).toBe("-1");
    expect(rows[4].key).toBe("café😀");
    expect(rows[1].big).toBe("-9223372036854775808");
    // forward slashes in the stored path are kept as written
    expect(dump.tablePaths).toContain("db/forward_tables/data__");
  });

  it("agrees on the errors typed rows raise (non-finite numbers, bad booleans) and still serves the rest", async () => {
    const dump = await compareDb(buildTs(nonFiniteTables()));
    const messages = Object.fromEntries(
      Object.entries(dump.tables!).map(([path, t]) => [path, "error" in t.typed ? t.typed.error : "ok"]),
    );
    expect(messages["db\\nan_tables\\data__"]).toBe("Non-finite numeric value NaN in column v");
    expect(messages["db\\inf_tables\\data__"]).toBe("Non-finite numeric value Infinity in column v");
    expect(messages["db\\ninf_tables\\data__"]).toBe("Non-finite numeric value -Infinity in column v");
    expect(messages["db\\bad_bool_tables\\data__"]).toBe("Invalid Boolean value 7 in column v");
    expect(messages["db\\good_after_tables\\data__"]).toBe("ok");
    // The numeric column API reports non-finite values as null on both sides.
    expect(dump.tables!["db\\nan_tables\\data__"].columns.v.numbers).toEqual({ ok: [1, null] });
  });

  it("matches table paths like normalizePackFilePathKey", async () => {
    const file = writeFile(buildTs(richTables()));
    const c = commands();
    try {
      await c.vanillaDbCacheOpen({ path: file });
      for (const variant of [
        "DB\\EVERY_TYPE_TABLES\\DATA__",
        "db/every_type_tables/data__",
        "\\db\\every_type_tables\\data__",
      ]) {
        const info = await c.vanillaDbCacheTableMeta({ path: file, table: variant });
        expect(info?.packedFilePath).toBe("db\\every_type_tables\\data__");
        expect(await c.vanillaDbCacheTypedRows({ path: file, table: variant })).not.toBeNull();
      }
      expect(await c.vanillaDbCacheTableMeta({ path: file, table: "db\\nope_tables\\data__" })).toBeNull();
      expect(await c.vanillaDbCacheTypedRows({ path: file, table: "db\\nope_tables\\data__" })).toBeNull();
      // wrong kind, unknown column
      const base = { path: file, table: "db\\every_type_tables\\data__" };
      expect(await c.vanillaDbCacheColumn({ ...base, column: "count", kind: "strings" })).toBeNull();
      expect(await c.vanillaDbCacheColumn({ ...base, column: "key", kind: "numbers" })).toBeNull();
      expect(await c.vanillaDbCacheColumn({ ...base, column: "key", kind: "i64Strings" })).toBeNull();
      expect(await c.vanillaDbCacheColumn({ ...base, column: "nope", kind: "numbers" })).toBeNull();
      // I64 as numbers goes through Number()
      const big = await c.vanillaDbCacheColumn({ ...base, column: "big", kind: "numbers" });
      expect(big).toEqual({
        kind: "numbers",
        values: [9223372036854775807, -9223372036854775808, 0, -1, 4611686018427387904],
      });
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });

  describe("accepts, misses and integrity failures", () => {
    const good = () => buildTs(richTables());

    it("agrees on identity checks", async () => {
      const bytes = good();
      expect((await compareDb(bytes, identity)).status).toBe("ready");
      expect((await compareDb(bytes)).status).toBe("ready");
      for (const stale of [
        { ...identity, schemaHash: "changed" },
        { ...identity, dbPackMtimeMs: 999 },
        { ...identity, dbPackSize: 1 },
        { ...identity, game: "wh2" },
        { ...identity, dbPackPath: "other" },
        { ...identity, sourceFormat: "packCore-exact" },
        { ...identity, dbPackIno: "1" },
        { ...identity, dbPackMtimeNs: "1" },
      ]) {
        expect((await compareDb(bytes, stale)).status).toBe("miss");
      }
    });

    it("agrees on files that are not usable caches", async () => {
      const bytes = good();
      const header = decodeVanillaDbCacheHeader(bytes)!;
      const oldVersion = bytes.slice();
      oldVersion[4] = 3;
      const cases: Record<string, Uint8Array> = {
        empty: new Uint8Array(0),
        zeros: new Uint8Array(64),
        text: new TextEncoder().encode("not a cache at all"),
        headerOnly: bytes.slice(0, 12),
        truncatedMeta: bytes.slice(0, 12 + Math.floor(header.metaJsonLength / 2)),
        truncatedPayload: bytes.slice(0, bytes.length - 1),
        oldVersion,
        wrongMagic: flipAt(bytes, 0),
        hugeMetaLength: (() => {
          const out = bytes.slice();
          new DataView(out.buffer).setUint32(8, 0xffffffff, true);
          return out;
        })(),
        garbageMeta: flipAt(bytes, 12 + 20),
      };
      for (const [name, data] of Object.entries(cases)) {
        const dump = await compareDb(data);
        expect(dump.status, name).toBe("miss");
      }
    });

    it("agrees on damaged metadata that still inflates", async () => {
      const bytes = good();
      const edited: Record<string, Uint8Array> = {
        duplicatePath: reassemble(bytes, (meta) => {
          meta.tables[1].packedFilePath = meta.tables[0].packedFilePath.toUpperCase().replace(/\\/g, "/");
        }),
        payloadBytesMismatch: reassemble(bytes, (meta) => void (meta.payloadBytes += 1)),
        extraPayloadClaimed: reassemble(bytes, (meta) => void (meta.tables[0].columns[0].length += 4)),
        poolCountMismatch: reassemble(bytes, (meta) => void (meta.pool.count += 64)),
        missingChunkChecksum: reassemble(bytes, (meta) => void meta.pool.chunkChecksums.pop()),
      };
      for (const [name, data] of Object.entries(edited)) {
        const dump = await compareDb(data);
        expect(dump.status, name).toBe("miss");
      }
    });

    it("agrees on gzip header oddities of the metadata block", async () => {
      const bytes = good();
      const at = VANILLA_DB_CACHE_HEADER_BYTES; // the gzip member starts here
      const variants: Record<string, [number, number]> = {
        mtime: [at + 4, 0x7f],
        xfl: [at + 8, 0x02],
        os: [at + 9, 0x03],
        reservedFlag: [at + 3, 0x20],
        extraFlag: [at + 3, 0x04],
        nameFlag: [at + 3, 0x08],
        commentFlag: [at + 3, 0x10],
        headerCrcFlag: [at + 3, 0x02],
        textFlag: [at + 3, 0x01],
        method: [at + 2, 0x07],
        magic: [at + 1, 0x8c],
      };
      const verdicts: Record<string, string> = {};
      for (const [name, [index, bits]] of Object.entries(variants)) {
        const data = bytes.slice();
        data[index] |= bits;
        verdicts[name] = (await compareDb(data)).status;
      }
      // Unchanged flag bytes keep the file readable; real header damage is a miss.
      expect(verdicts.mtime).toBe("ready");
      expect(verdicts.magic).toBe("miss");
    });

    it("names the damaged block when a lazy read fails its checksum", async () => {
      const bytes = good();
      const header = decodeVanillaDbCacheHeader(bytes)!;
      const payloadStart = VANILLA_DB_CACHE_HEADER_BYTES + header.metaJsonLength;
      const meta = decodeVanillaDbCacheMetaBlock(bytes.subarray(VANILLA_DB_CACHE_HEADER_BYTES, payloadStart))!;
      const every = meta.tables.find((t) => t.packedFilePath === "db\\every_type_tables\\data__")!;
      const column = (name: string) => every.columns.find((c) => c.name === name)!;

      const damaged: Record<string, [Uint8Array, string]> = {
        numeric: [flipAt(bytes, payloadStart + column("count").offset), "db\\every_type_tables\\data__:count"],
        i64: [flipAt(bytes, payloadStart + column("big").offset + 4), "db\\every_type_tables\\data__:big"],
        dictionary: [flipAt(bytes, payloadStart + column("key").offset), "db\\every_type_tables\\data__:key"],
        presence: [
          flipAt(bytes, payloadStart + column("optional").presentOffset! + 1),
          "db\\every_type_tables\\data__:optional:presence",
        ],
        poolChunk: [flipAt(bytes, payloadStart + meta.pool.offset + 3), "string pool chunk 0"],
      };
      for (const [name, [data, block]] of Object.entries(damaged)) {
        const dump = await compareDb(data);
        expect(dump.status, name).toBe("ready");
        const messages = JSON.stringify(dump.tables);
        expect(messages, name).toContain(`vanilla DB cache block failed its checksum: ${block.replace(/\\/g, "\\\\")}`);
      }
      // Checkpoint damage is inside the open try block of the reader: a miss, not an integrity error.
      expect((await compareDb(flipAt(bytes, payloadStart + meta.pool.checkpointsOffset))).status).toBe("miss");
    });

    it("agrees on blocks that pass their checksum but do not decode", async () => {
      const bytes = good();
      const every = "db\\every_type_tables\\data__";
      const edited: Record<string, Uint8Array> = {
        unknownEncoding: patchColumn(bytes, every, "count", (column) => void (column[1] = 9)),
        rowCountClaimsOne: patchColumn(bytes, every, "small", (column) => void (column[0] = 1)),
        notADictionary: patchColumn(bytes, every, "key", (column) => void (column[1] = 0)),
        presenceNotZeroOne: reassemble(bytes, (meta, payload) => {
          const column = meta.tables
            .find((t) => t.packedFilePath === every)!
            .columns.find((c) => c.name === "optional")!;
          const slice = payload.subarray(column.presentOffset!, column.presentOffset! + column.presentLength!);
          // The presence column is bit packed from a minimum of 0; make it 2 so the values read 2 and 3.
          new DataView(slice.buffer, slice.byteOffset, slice.byteLength).setFloat64(2, 2, true);
          column.presentChecksum = checksumBytes(slice);
        }),
        i64WrongCount: patchColumn(bytes, every, "big", (column) => void (column[0] = 9)),
      };
      for (const [name, data] of Object.entries(edited)) {
        const dump = await compareDb(data);
        expect(dump.status, name).toBe("ready");
      }
      const typed = async (name: string) => JSON.stringify((await compareDb(edited[name])).tables![every].typed);
      expect(await typed("rowCountClaimsOne")).toContain("Numeric column small has 1 rows; expected 5");
      expect(await typed("presenceNotZeroOne")).toMatch(
        /Invalid OptionalStringU8 presence byte [23] in column optional/,
      );
      expect(await typed("unknownEncoding")).toContain("Unknown numeric column encoding: 9");
      expect(await typed("notADictionary")).toContain("Expected a dictionary column, got encoding 0");
      expect(await typed("i64WrongCount")).toContain("Invalid I64 column length");
    });

    it("agrees on an empty cache and a cache of empty tables", async () => {
      expect((await compareDb(buildTs([]))).status).toBe("ready");
      const dump = await compareDb(buildTs([table("db\\only_empty_tables\\data__", [field("id", "I32")], [])]));
      expect(dump.tables!["db\\only_empty_tables\\data__"].typed).toEqual({ ok: [] });
    });
  });

  it("serves a table whose strings sit across many pool chunks without reading the rest", async () => {
    const dump = await compareDb(
      buildTs([
        table(
          "db\\wide_tables\\data__",
          [field("s", "StringU16")],
          manyStringRows(5000).map((r) => [r[0]]),
        ),
      ]),
    );
    expect((dump.summary as { poolCount: number }).poolCount).toBe(5001);
  });
});

// ------------------------------------------------------------------------------------------ LOC fixtures

describe.skipIf(!binding)("Rust vanilla loc cache reader against the TypeScript reader", () => {
  it("reads a cache built by the native builder", async () => {
    const packSet = indexExactVanillaLocPackSet(await writeLocPacks(directory), "wh3", "gui");
    const bytes = await buildVanillaLocCacheBytesNative(binding!, packSet);
    const dump = await compareLoc(bytes);
    expect(dump.status).toBe("ready");
    expect(dump.complete).toBe(true);
    expect(dump.gets!["shared_key"]).toEqual({ ok: "override" });
    expect(dump.gets![`astral_${ASTRAL}`]).toEqual({ ok: "" });
    expect(dump.gets![""]).toEqual({ ok: null });
  });

  it("agrees on every key, including non-ASCII and surrogate keys, and on provenance", async () => {
    const dump = await compareLoc(buildVanillaLocCacheBytes(locEntries()));
    expect(dump.count).toBe(locEntries().length - 2); // one shared key, one empty key
    expect(dump.gets![BMP_HIGH]).toEqual({ ok: "bmp alone" });
    expect(dump.gets![ASTRAL]).toEqual({ ok: "astral alone" });
    expect(dump.gets!["bom_value"]).toEqual({ ok: "\uFEFFbom first" });
    expect(dump.gets!["with\u0000nul"]).toEqual({ ok: "nul" });
    // UTF-16 order: U+FF61 sorts after the surrogate pair is NOT the case; the pair (D83D) sorts before U+E000..U+FFFF
    const keys = dump.entries!.map((e) => e.key);
    const utf16 = [...keys].sort();
    expect(keys).toEqual(utf16);
    expect(keys.indexOf(ASTRAL)).toBeLessThan(keys.indexOf(BMP_HIGH));
    expect(dump.complete).toBe(true);
  });

  it("agrees on incomplete provenance, empty caches and caches without sources", async () => {
    expect(
      (
        await compareLoc(
          buildVanillaLocCacheBytes([
            ["a", "x"],
            ["b", "y"],
          ]),
        )
      ).complete,
    ).toBe(false);
    expect(
      (
        await compareLoc(
          buildVanillaLocCacheBytes([
            ["a", "x", "s"],
            ["b", "y", "s", 1],
          ]),
        )
      ).complete,
    ).toBe(false);
    expect((await compareLoc(buildVanillaLocCacheBytes([["a", "x", "s", 0]]))).complete).toBe(true);
    const empty = await compareLoc(buildVanillaLocCacheBytes([]));
    expect(empty).toMatchObject({ status: "ready", count: 0, complete: true, entries: [] });
  });

  it("agrees on files that are not usable caches", async () => {
    const bytes = buildVanillaLocCacheBytes(locEntries());
    const oldVersion = bytes.slice();
    oldVersion[4] = 3;
    const cases: Record<string, Uint8Array> = {
      empty: new Uint8Array(0),
      short: bytes.slice(0, 35),
      zeros: new Uint8Array(100),
      text: new TextEncoder().encode("not a cache at all, definitely not a loc cache of any version"),
      truncated: bytes.slice(0, bytes.length - 1),
      truncatedHalf: bytes.slice(0, bytes.length >> 1),
      oldVersion,
      wrongMagic: flipAt(bytes, 1),
    };
    for (const [name, data] of Object.entries(cases)) {
      expect((await compareLoc(data)).status, name).toBe("miss");
    }
  });

  it("pages entries consistently and rejects nothing at the boundaries", async () => {
    const file = writeFile(buildVanillaLocCacheBytes(locEntries()));
    const c = commands();
    try {
      const open = await c.vanillaLocCacheOpen({ path: file });
      expect(open).toMatchObject({ status: "ready", count: 712 });
      const all = await c.vanillaLocCacheEntries({ path: file, offset: 0, limit: 100000 });
      expect(all.entries).toHaveLength(712);
      const pages: typeof all.entries = [];
      for (let offset = 0; offset < 712; offset += 100) {
        pages.push(...(await c.vanillaLocCacheEntries({ path: file, offset, limit: 100 })).entries);
      }
      expect(pages).toEqual(all.entries);
      expect((await c.vanillaLocCacheEntries({ path: file, offset: 712, limit: 10 })).entries).toEqual([]);
      expect((await c.vanillaLocCacheEntries({ path: file, offset: 4294967295, limit: 4294967295 })).entries).toEqual(
        [],
      );
      expect((await c.vanillaLocCacheEntries({ path: file, offset: 0, limit: 0 })).entries).toEqual([]);
      expect(await c.vanillaLocCacheGet({ path: file, keys: [] })).toEqual({ values: [] });
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });
});

// ------------------------------------------------------------------------------------------ registry

describe.skipIf(!binding)("reader registry through the addon", () => {
  // Rewritten in place: Windows refuses to rename over a file that any handle holds open (Node's own handles
  // included), so a reader that is still open sees the file change under it, like a TypeScript reader would.
  const publish = (target: string, bytes: Uint8Array) => fs.writeFileSync(target, bytes);

  it("releases the file on close so a publisher can rename over it", async () => {
    const file = nodePath.join(directory, "renamed.bin");
    fs.writeFileSync(file, buildVanillaLocCacheBytes([["a", "one"]]));
    const c = commands();
    await c.vanillaLocCacheOpen({ path: file });
    expect(await c.vanillaLocCacheGet({ path: file, keys: ["a"] })).toEqual({ values: ["one"] });
    await c.vanillaCacheClose({ path: file });
    const staging = `${file}.tmp`;
    fs.writeFileSync(staging, buildVanillaLocCacheBytes([["a", "uno"]]));
    fs.renameSync(staging, file);
    expect(await c.vanillaLocCacheGet({ path: file, keys: ["a"] })).toEqual({ values: ["uno"] });
    await c.vanillaCacheClose({ path: file });
  });

  it("reopens a changed loc cache and reports a replacement that is not a cache", async () => {
    const file = nodePath.join(directory, "published.bin");
    publish(
      file,
      buildVanillaLocCacheBytes([
        ["a", "one"],
        ["b", "two"],
      ]),
    );
    const c = commands();
    try {
      expect(await c.vanillaLocCacheOpen({ path: file })).toMatchObject({ status: "ready", count: 2 });
      expect(await c.vanillaLocCacheGet({ path: file, keys: ["a"] })).toEqual({ values: ["one"] });
      publish(
        file,
        buildVanillaLocCacheBytes([
          ["a", "uno"],
          ["b", "dos"],
          ["c", "tres"],
        ]),
      );
      expect(await c.vanillaLocCacheGet({ path: file, keys: ["a", "c"] })).toEqual({ values: ["uno", "tres"] });
      expect(await c.vanillaLocCacheOpen({ path: file })).toMatchObject({ status: "ready", count: 3 });
      // Replaced by something that is not a cache: open reports a miss, reads are CACHE_MISS.
      publish(file, new TextEncoder().encode("garbage garbage garbage garbage garbage garbage"));
      expect(await c.vanillaLocCacheOpen({ path: file })).toMatchObject({ status: "miss" });
      await expect(c.vanillaLocCacheGet({ path: file, keys: ["a"] })).rejects.toMatchObject({ code: "CACHE_MISS" });
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });

  it("reopens a DB cache with the identity it was opened with when the file is replaced", async () => {
    const file = nodePath.join(directory, "db.bin");
    publish(file, buildTs(richTables()));
    const c = commands();
    try {
      const opened = await c.vanillaDbCacheOpen({ path: file, identity });
      expect(opened).toMatchObject({ status: "ready", tableCount: 5, schemaHash: "abc123" });
      // Same path, same identity, different content: still current, new table list.
      publish(file, buildTs(nonFiniteTables()));
      expect((await c.vanillaDbCacheTablePaths({ path: file })).paths).toHaveLength(5);
      expect((await c.vanillaDbCacheTablePaths({ path: file })).paths).toContain("db\\nan_tables\\data__");
      // Replaced by a cache with another identity: the stored identity no longer matches -> CACHE_MISS.
      publish(file, buildTs(richTables(), { ...identity, schemaHash: "new" }));
      await expect(c.vanillaDbCacheTablePaths({ path: file })).rejects.toMatchObject({ code: "CACHE_MISS" });
      // A fresh open without an identity accepts it.
      expect(await c.vanillaDbCacheOpen({ path: file })).toMatchObject({ status: "ready", schemaHash: "new" });
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });

  it("reports integrity failures as CACHE_INTEGRITY and decode failures as CACHE_INVALID", async () => {
    const bytes = buildTs(richTables());
    const damaged = flipAt(bytes, bytes.length - 3);
    const file = writeFile(damaged);
    const c = commands();
    try {
      expect(await c.vanillaDbCacheOpen({ path: file })).toMatchObject({ status: "ready" });
      const results = await Promise.allSettled(
        (await c.vanillaDbCacheTablePaths({ path: file })).paths.map((table) =>
          c.vanillaDbCacheTypedRows({ path: file, table }),
        ),
      );
      const codes = results.map((r) => (r.status === "rejected" ? (r.reason as BackendCommandError).code : "ok"));
      expect(codes).toContain("CACHE_INTEGRITY");
      const nan = writeFile(buildTs(nonFiniteTables()));
      await c.vanillaDbCacheOpen({ path: nan });
      await expect(c.vanillaDbCacheTypedRows({ path: nan, table: "db\\nan_tables\\data__" })).rejects.toMatchObject({
        code: "CACHE_INVALID",
      });
      await c.vanillaCacheClose({ path: nan });
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });

  it("closes explicitly and reports whether anything was open", async () => {
    const file = writeFile(buildVanillaLocCacheBytes([["a", "x"]]));
    const c = commands();
    expect(await c.vanillaCacheClose({ path: file })).toEqual({ closed: false });
    await c.vanillaLocCacheOpen({ path: file });
    expect(await c.vanillaCacheClose({ path: file })).toEqual({ closed: true });
    expect(await c.vanillaCacheClose({ path: file })).toEqual({ closed: false });
  });

  it("serves concurrent reads from several callers", async () => {
    const file = writeFile(buildTs(richTables()));
    const c = commands();
    try {
      await c.vanillaDbCacheOpen({ path: file });
      const results = await Promise.all(
        Array.from({ length: 16 }, () =>
          c.vanillaDbCacheTypedRows({ path: file, table: "db\\many_strings_tables\\data__" }),
        ),
      );
      for (const r of results) expect(r).toEqual(results[0]);
      expect(results[0]!.rowCount).toBe(300);
    } finally {
      await c.vanillaCacheClose({ path: file });
    }
  });
});

describe("Rust cache readers without the addon", () => {
  it("fail with the clear addon error under WHMM_NATIVE=off", () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(() =>
      createNativeBackend(
        () => {},
        () => {},
      ),
    ).toThrow(/The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/);
  });
});
