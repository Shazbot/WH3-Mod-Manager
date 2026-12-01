import { readPackIndex } from "../../src/packCore";
import { selectVanillaDbTableEntries, type ExactBuildInput } from "../../src/vanillaDbCache/exactBuild";
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
} from "../../src/vanillaDbCache/format";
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
  schemaVersion,
  versionBlock,
  writePack,
} from "./vanillaCacheSynthetic";
import type { DBVersion } from "../../src/packFileTypes";

/** Synthetic db.pack inputs shared by the native DB cache build test and the golden generator. */

export const dbIdentity = {
  game: "wh3",
  dbPackPath: "K:\\game\\data\\db.pack",
  dbPackSize: 123,
  dbPackMtimeMs: 456.5,
  dbPackMtimeNs: "456500000",
  schemaHash: "abc123",
  sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
  decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
};

export const ASTRAL = "\u{1F600}"; // UTF-16 D83D DE00: sorts before U+FF61 in UTF-16, after it in UTF-8
export const BMP_HIGH = "\uFF61";

export const dbDefinitions: Record<string, DBVersion[]> = {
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
  pool_tables: [
    schemaVersion(0, [
      ["name", "StringU16", true],
      ["few", "StringU8"],
      ["opt", "OptionalStringU8"],
    ]),
  ],
  versioned_tables: [
    schemaVersion(3, [
      ["id", "I32", true],
      ["extra", "StringU8"],
    ]),
    schemaVersion(0, [["id", "I32", true]]),
  ],
  guid_tables: [schemaVersion(0, [["id", "I32", true]])],
  empty_tables: [
    schemaVersion(0, [
      ["id", "I32", true],
      ["name", "StringU8"],
    ]),
  ],
  strict_tables: [schemaVersion(0, [["id", "I32"]])],
  unsupported_tables: [
    schemaVersion(0, [
      ["id", "I32"],
      ["maybe", "OptionalI32" as never],
    ]),
  ],
  surrogate_tables: [schemaVersion(0, [["name", "StringU16"]])],
  unused_tables: [],
};

const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

export const buildDbTables = (): Array<{ name: string; buffer: Buffer }> => {
  const random = prng(7);
  const t = (name: string, buffer: Buffer) => ({ name, buffer });

  const everyType = dbTable({
    rows: [
      [
        s8("alpha"),
        s16("wide"),
        opt("x"),
        bool(true),
        i32(-5),
        i16(-300),
        i32(7),
        i64(9223372036854775807n),
        f32(1.5),
        f64(0.1),
      ],
      [
        s8(""),
        s16(""),
        opt(null),
        bool(false),
        i32(0),
        i16(32767),
        i32(-2147483648),
        i64(-9223372036854775808n),
        f32(-0),
        f64(NaN),
      ],
      [
        s8("alpha"),
        s16(ASTRAL),
        opt(""),
        bool(true),
        i32(2147483647),
        i16(0),
        i32(0),
        i64(0n),
        f32(NaN),
        f64(Infinity),
      ],
      [
        s8("\uFEFFbom"),
        s16(BMP_HIGH),
        opt(ASTRAL),
        bool(false),
        i32(1),
        i16(1),
        i32(1),
        i64(-1n),
        f32(1e30),
        f64(-Infinity),
      ],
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
    poolRows.push([
      s16(name),
      s8(["red", "green", "blue"][i % 3]),
      opt(i % 4 === 0 ? null : i % 4 === 1 ? "" : `opt_${i % 7}`),
    ]);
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
    t(
      "db\\versioned_tables\\v3__",
      dbTable({
        head: [versionBlock(3)],
        rows: [
          [i32(1), s8("a")],
          [i32(2), s8("b")],
        ],
      }),
    ),
    t("db\\versioned_tables\\v0__", dbTable({ rows: [[i32(1)]] })),
    t("db\\versioned_tables\\v9__", dbTable({ head: [versionBlock(9)], rows: [[i32(1)]] })),
    t("db\\versioned_tables\\vneg__", dbTable({ head: [versionBlock(-1)], rows: [[i32(1)]] })),
    t(
      "db\\guid_tables\\data__",
      dbTable({ head: [guidBlock("abcd-guid"), versionBlock(0)], rows: [[i32(1)], [i32(2)]] }),
    ),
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

export const prepareDbInput = async (directory: string, entries = buildDbTables()): Promise<ExactBuildInput> => {
  const dbPackPath = await writePack(directory, "db.pack", entries);
  const pack = readPackIndex(dbPackPath, { game: "wh3" });
  return { game: "wh3", dbPackPath, pack, entries: selectVanillaDbTableEntries(pack), identity: dbIdentity };
};
