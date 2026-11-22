import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";
import { compress } from "@mongodb-js/zstd";

import { readPackIndex } from "../../src/packCore";
import { getNativeBinding } from "../../src/native/loader";
import {
  buildVanillaDbCacheExact,
  buildVanillaDbCacheExactNative,
  buildVanillaDbCacheExactTs,
  describeByteDifference,
  selectVanillaDbTableEntries,
  type ExactBuildInput,
} from "../../src/vanillaDbCache/exactBuild";
import { VANILLA_DB_CACHE_DECODER_REVISION, VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT } from "../../src/vanillaDbCache/format";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import {
  bool,
  dbTable,
  f32,
  f32Bits,
  f64,
  f64Bits,
  guidBlock,
  i16,
  i32,
  i64,
  opt,
  s16,
  s8,
  schemaJson,
  schemaVersion,
  versionBlock,
  writePack,
} from "../helpers/vanillaCacheSynthetic";
import type { DBVersion } from "../../src/packFileTypes";

const binding = getNativeBinding();

const identity = {
  game: "wh3",
  dbPackPath: "K:\\game\\data\\db.pack",
  dbPackSize: 123,
  dbPackMtimeMs: 456.5,
  dbPackMtimeNs: "456500000",
  schemaHash: "abc123",
  sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
  decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
};

const ASTRAL = "\u{1F600}"; // UTF-16 D83D DE00: sorts before U+FF61 in UTF-16, after it in UTF-8
const BMP_HIGH = "\uFF61";

const definitions: Record<string, DBVersion[]> = {
  every_type_tables: [
    schemaVersion(0, [
      ["key", "StringU8", true],
      ["wide", "StringU16"],
      ["optional", "OptionalStringU8"],
      ["flag", "Boolean"],
      ["colour", "ColourRGB"],
      ["small", "I16"],
      ["count", "I32"],
      ["big", "I64"],
      ["ratio", "F32"],
      ["precise", "F64"],
    ]),
  ],
  numeric_tables: [
    schemaVersion(0, [
      ["bitpacked", "I32"],
      ["wide32", "I32"],
      ["fractions", "F32"],
      ["doubles", "F64"],
      ["integers_f64", "F64"],
      ["constant", "I16"],
      ["specials", "F32"],
      ["nan_payloads", "F64"],
      ["minus_zero", "F64"],
      ["flag", "Boolean"],
    ]),
  ],
  pool_tables: [schemaVersion(0, [["name", "StringU16", true], ["few", "StringU8"], ["opt", "OptionalStringU8"]])],
  versioned_tables: [schemaVersion(3, [["id", "I32", true], ["extra", "StringU8"]]), schemaVersion(0, [["id", "I32", true]])],
  guid_tables: [schemaVersion(0, [["id", "I32", true]])],
  empty_tables: [schemaVersion(0, [["id", "I32", true], ["name", "StringU8"]])],
  strict_tables: [schemaVersion(0, [["id", "I32"]])],
  unsupported_tables: [schemaVersion(0, [["id", "I32"], ["maybe", "OptionalI32" as never]])],
  surrogate_tables: [schemaVersion(0, [["name", "StringU16"]])],
  unused_tables: [],
};

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-native-dbcache-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

const buildTables = (): Array<{ name: string; buffer: Buffer }> => {
  const random = prng(7);
  const t = (name: string, buffer: Buffer) => ({ name, buffer });

  const everyType = dbTable({
    rows: [
      [s8("alpha"), s16("wide"), opt("x"), bool(true), i32(-5), i16(-300), i32(7), i64(9223372036854775807n), f32(1.5), f64(0.1)],
      [s8(""), s16(""), opt(null), bool(false), i32(0), i16(32767), i32(-2147483648), i64(-9223372036854775808n), f32(-0), f64(NaN)],
      [s8("alpha"), s16(ASTRAL), opt(""), bool(true), i32(2147483647), i16(0), i32(0), i64(0n), f32(NaN), f64(Infinity)],
      [s8("\uFEFFbom"), s16(BMP_HIGH), opt(ASTRAL), bool(false), i32(1), i16(1), i32(1), i64(-1n), f32(1e30), f64(-Infinity)],
    ],
  });

  const rows = 300;
  const numericRows = Array.from({ length: rows }, (_, i) => [
    i32(1000 + (i % 37)),
    i32(i % 2 === 0 ? -2147483648 : 2147483647),
    f32(Math.fround(random() * 100)),
    f64(random() * 100),
    f64(i % 3 === 0 ? 1e300 : i * 1e15),
    i16(42),
    f32Bits(i === 5 ? 0x7f800000 : i === 6 ? 0xff800000 : i === 7 ? 0x7f800001 : i === 8 ? 0xffc00001 : 0x3f800000 + i),
    f64Bits(i % 2 === 0 ? 0x7ff8000000000001n : 0xfff8000000000000n),
    f64(i % 2 === 0 ? -0 : 0),
    bool(i % 2 === 1),
  ]);
  // An F64 column with an f32-exact fraction, one with integers beyond 32 bits of span.
  const numeric = dbTable({ rows: numericRows });

  // Pool stress: strings sharing long prefixes across checkpoints of 64, empty, astral vs U+E000-FFFF.
  const poolRows: Buffer[][] = [];
  for (let i = 0; i < 400; i++) {
    const shared = `wh_main_pool_prefix_${String(Math.floor(i / 3)).padStart(4, "0")}`;
    const name = i % 50 === 0 ? `${shared}${ASTRAL}` : i % 51 === 0 ? `${shared}${BMP_HIGH}` : `${shared}_${i}`;
    poolRows.push([s16(name), s8(["red", "green", "blue"][i % 3]), opt(i % 4 === 0 ? null : i % 4 === 1 ? "" : `opt_${i % 7}`)]);
  }
  poolRows.push([s16(ASTRAL), s8(BMP_HIGH), opt(ASTRAL)], [s16(BMP_HIGH), s8(ASTRAL), opt(BMP_HIGH)]);
  poolRows.push([s16("\u{10FFFF}"), s8("\uE000"), opt("\uD7FF")]);
  const pool = dbTable({ rows: poolRows });

  // A wide dictionary (more distinct ids than the probe prefix holds).
  const manyRows = Array.from({ length: 3000 }, (_, i) => [s16(`key_${(i * 7919) % 3000}`), s8("same"), opt(null)]);
  const many = dbTable({ rows: manyRows });

  return [
    t("db\\every_type_tables\\data__", everyType),
    t("db\\numeric_tables\\data__", numeric),
    t("db\\pool_tables\\data__", pool),
    t("db\\pool_tables\\many__", many),
    t("db\\versioned_tables\\v3__", dbTable({ head: [versionBlock(3)], rows: [[i32(1), s8("a")], [i32(2), s8("b")]] })),
    t("db\\versioned_tables\\v0__", dbTable({ rows: [[i32(1)]] })),
    t("db\\versioned_tables\\v9__", dbTable({ head: [versionBlock(9)], rows: [[i32(1)]] })),
    t("db\\versioned_tables\\vneg__", dbTable({ head: [versionBlock(-1)], rows: [[i32(1)]] })),
    t("db\\guid_tables\\data__", dbTable({ head: [guidBlock("abcd-guid"), versionBlock(0)], rows: [[i32(1)], [i32(2)]] })),
    t("db\\guid_tables\\guidonly__", dbTable({ head: [guidBlock("zz")], rows: [] })),
    t("db\\empty_tables\\data__", dbTable({ rows: [] })),
    t("db\\strict_tables\\truncated__", dbTable({ rows: [[i32(1)]], count: 5 })),
    t("db\\strict_tables\\badpreamble__", Buffer.from([1, 2])),
    t("db\\strict_tables\\trailing__", Buffer.concat([dbTable({ rows: [[i32(1)]] }), Buffer.from([9, 9, 9])])),
    t("db\\missing_tables\\data__", dbTable({ rows: [] })),
    t("db\\unused_tables\\data__", dbTable({ rows: [] })),
    t("db\\unsupported_tables\\data__", dbTable({ rows: [] })),
    t("db\\surrogate_tables\\bad__", dbTable({ rows: [[s16([0xd800])], [s16("fine")]] })),
    t("db\\surrogate_tables\\good__", dbTable({ rows: [[s16("fine")]] })),
    t("text\\db\\a.loc", Buffer.from([255, 254, 76, 79, 67, 0, 1, 0, 0, 0, 0, 0, 0, 0])),
    t("scripts\\not_a_table.lua", Buffer.from("x")),
  ];
};

const readerRows = (bytes: Uint8Array) => {
  const reader = openVanillaDbCache(createMemorySource(bytes), identity);
  if (!reader) throw new Error("expected the cache to open");
  try {
    return reader.listTablePaths().map((path) => ({
      path,
      meta: reader.getTableMeta(path),
      rows: reader.getTableRows(path),
      // The typed view rejects non-finite numbers, which the numeric tables hold on purpose.
      typed: (() => {
        try {
          return reader.getTypedTableRows(path);
        } catch (error) {
          return (error as Error).message;
        }
      })(),
    }));
  } finally {
    reader.close();
  }
};

const prepare = async (entries = buildTables()): Promise<ExactBuildInput> => {
  const dbPackPath = await writePack(directory, "db.pack", entries);
  const pack = readPackIndex(dbPackPath, { game: "wh3" });
  return { game: "wh3", dbPackPath, pack, entries: selectVanillaDbTableEntries(pack), identity };
};

describe.skipIf(!binding)("native vanilla DB cache build", () => {
  it("is byte-identical to the TypeScript build, with the same skipped list", async () => {
    const input = await prepare();
    const ts = await buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions });
    const native = await buildVanillaDbCacheExactNative(binding!, {
      ...input,
      nativeSchema: binding!.NativeSchema.fromJson(schemaJson(definitions)),
    });
    expect(ts).toBeDefined();
    const diffAt = describeByteDifference(ts!.bytes, native.bytes);
    expect(diffAt).toBeUndefined();
    expect(Buffer.from(native.bytes).equals(Buffer.from(ts!.bytes))).toBe(true);
    expect(native.skipped).toEqual(ts!.skipped);
    expect(native.meta).toEqual(ts!.meta);

    const reasons = Object.fromEntries(ts!.skipped.map((s) => [s.packedFilePath, s.reason]));
    expect(reasons["db\\missing_tables\\data__"]).toBe("no matching schema");
    expect(reasons["db\\unused_tables\\data__"]).toBe("no matching schema");
    expect(reasons["db\\versioned_tables\\v9__"]).toBe("no matching schema");
    expect(reasons["db\\unsupported_tables\\data__"]).toBe("unsupported field type OptionalI32");
    expect(reasons["db\\surrogate_tables\\bad__"]).toBe("string contains an unpaired UTF-16 surrogate");
    expect(reasons["db\\strict_tables\\truncated__"]).toMatch(/^parse failed: /);
    expect(reasons["db\\strict_tables\\badpreamble__"]).toMatch(/^parse failed: /);
    expect(reasons["db\\strict_tables\\trailing__"]).toBeUndefined();
    expect(reasons["db\\versioned_tables\\vneg__"]).toMatch(/^parse failed: DB table declares version -1/);
    // Parse skips come first, then builder skips.
    expect(ts!.skipped[ts!.skipped.length - 1].packedFilePath).toBe("db\\surrogate_tables\\bad__");
    // Tables with GUID and version preambles, and empty ones, are stored.
    expect(native.meta.tables.map((table) => table.packedFilePath)).toEqual(
      expect.arrayContaining([
        "db\\guid_tables\\data__",
        "db\\guid_tables\\guidonly__",
        "db\\empty_tables\\data__",
        "db\\versioned_tables\\v3__",
      ]),
    );
  });

  it("opens in the TypeScript reader with identical rows", async () => {
    const input = await prepare();
    const ts = await buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions });
    const native = await buildVanillaDbCacheExactNative(binding!, {
      ...input,
      nativeSchema: binding!.NativeSchema.fromJson(schemaJson(definitions)),
    });
    const tsRows = readerRows(ts!.bytes);
    const nativeRows = readerRows(native.bytes);
    expect(nativeRows.length).toBeGreaterThan(8);
    expect(nativeRows).toEqual(tsRows);
    const every = nativeRows.find((table) => table.path === "db\\every_type_tables\\data__")!;
    const pool = nativeRows.find((table) => table.path === "db\\pool_tables\\data__")!;
    expect(Array.isArray(pool.typed)).toBe(true);
    expect(every.typed).toMatch(/Non-finite numeric value NaN/);
  });

  it("selects every numeric encoding and keeps NaN, infinities and -0 identical", async () => {
    const input = await prepare();
    const ts = await buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions });
    const native = await buildVanillaDbCacheExactNative(binding!, {
      ...input,
      nativeSchema: binding!.NativeSchema.fromJson(schemaJson(definitions)),
    });
    const table = native.meta.tables.find((t) => t.packedFilePath === "db\\numeric_tables\\data__")!;
    const payload = Buffer.from(native.bytes);
    const base = payload.length - native.meta.payloadBytes;
    expect(ts!.meta.payloadBytes).toBe(native.meta.payloadBytes);
    const encodings = table.columns.map((column) => {
      const bytes = payload.subarray(base + column.offset, base + column.offset + column.length);
      let position = 0;
      while (bytes[position] & 0x80) position++;
      return bytes[position + 1];
    });
    // 0 bit-packed, 1 float32, 2 float64
    expect(new Set(encodings)).toEqual(new Set([0, 1, 2]));
    expect(Buffer.from(ts!.bytes).equals(payload)).toBe(true);
  });

  it("matches in compare mode and falls back to the TypeScript build when native fails", async () => {
    const input = await prepare();
    const runtime = {
      isCurrent: () => true,
      isSourceStillCurrent: () => true,
      getDbVersions: async () => definitions,
      schemaPath: nodePath.join(directory, "schema.json"),
    };
    fs.writeFileSync(runtime.schemaPath, await compress(Buffer.from(schemaJson(definitions)), 3));
    const brokenSchemaPath = nodePath.join(directory, "broken-schema.json.zst");
    fs.writeFileSync(brokenSchemaPath, "not zstd");
    const reference = await buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions });

    const warnings: unknown[][] = [];
    const originalWarn = console.warn;
    console.warn = (...args: unknown[]) => void warnings.push(args);
    try {
      // A schema file that is not zstd makes the native schema load fail, so TypeScript answers.
      const fallback = await buildVanillaDbCacheExact(input, {
        ...runtime,
        schemaPath: brokenSchemaPath,
        mode: "on",
        binding,
      });
      expect(Buffer.from(fallback!.bytes).equals(Buffer.from(reference!.bytes))).toBe(true);
      expect(warnings.some((args) => String(args[0]).includes("native build failed"))).toBe(true);

      warnings.length = 0;
      const compared = await buildVanillaDbCacheExact(input, { ...runtime, mode: "compare", binding });
      expect(Buffer.from(compared!.bytes).equals(Buffer.from(reference!.bytes))).toBe(true);
      expect(warnings.some((args) => String(args[0]).includes("differs"))).toBe(false);
      expect(warnings.some((args) => String(args[0]).includes("failed"))).toBe(false);

      warnings.length = 0;
      const native = await buildVanillaDbCacheExact(input, { ...runtime, mode: "on", binding });
      expect(Buffer.from(native!.bytes).equals(Buffer.from(reference!.bytes))).toBe(true);
      expect(warnings).toEqual([]);

      const off = await buildVanillaDbCacheExact(input, { ...runtime, mode: "off", binding });
      expect(Buffer.from(off!.bytes).equals(Buffer.from(reference!.bytes))).toBe(true);
    } finally {
      console.warn = originalWarn;
    }
  });

  it("reports a cancelled build and a duplicate table path like TypeScript", async () => {
    const input = await prepare();
    const nativeSchema = binding!.NativeSchema.fromJson(schemaJson(definitions));
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(buildVanillaDbCacheExactNative(binding!, { ...input, nativeSchema }, token)).rejects.toThrow(
      /canceled/,
    );

    const duplicates = await prepare([
      { name: "db\\pool_tables\\Same__", buffer: dbTable({ rows: [[s16("a"), s8("b"), opt(null)]] }) },
      { name: "db\\pool_tables\\same__", buffer: dbTable({ rows: [[s16("a"), s8("b"), opt(null)]] }) },
    ]);
    const message = /^Duplicate normalized DB table path: db\\pool_tables\\[sS]ame__$/;
    const tsError = await buildVanillaDbCacheExactTs({ ...duplicates, dbVersionsForGame: definitions }).catch(
      (error: Error) => error,
    );
    const nativeError = await buildVanillaDbCacheExactNative(binding!, { ...duplicates, nativeSchema }).catch(
      (error: Error) => error,
    );
    expect(tsError).toBeInstanceOf(Error);
    expect((tsError as Error).message).toMatch(message);
    expect((nativeError as Error).message).toBe((tsError as Error).message);
  });
});

describe("TypeScript exact build reference", () => {
  it("orders entries with the collator and skips non-table files", async () => {
    const input = await prepare();
    const names = input.entries.map((entry) => entry.name);
    expect(names).not.toContain("scripts\\not_a_table.lua");
    expect(names).toContain("text\\db\\a.loc");
    expect(describeByteDifference(new Uint8Array([1, 2]), new Uint8Array([1, 3]))).toEqual({
      offset: 1,
      expectedLength: 2,
      actualLength: 2,
    });
    expect(describeByteDifference(new Uint8Array([1]), new Uint8Array([1, 2]))?.offset).toBe(1);
  });
});
