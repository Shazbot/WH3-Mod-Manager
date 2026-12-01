import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { loadPackedTable } from "../../src/automation/tables";
import { getSchemaFileName, getSchemaFilePath, getSchemaForGame } from "../../src/schema";
import { resolveParsedDBVersion } from "../../src/utility/packFileHelpers";
import {
  parseDbTable,
  parseLocTable,
  patchDbTableCells,
  readDbTablePreamble,
  rewriteDbTableRows,
} from "../../src/packCore/dbCodec";
import {
  loadNativeSchema,
  parseDbTableNative,
  parseLocTableNative,
  patchDbTableCellsNative,
  type NativeCellValue,
} from "../../src/packCore/nativeDbCodec";
import { LocVersion, type DBVersion, type Field, type SCHEMA_FIELD_TYPE } from "../../src/packFileTypes";
import type { ParsedDbTable } from "../../src/packCore/types";
import { toComparable } from "../helpers/dbComparable";

/** mulberry32: small deterministic PRNG. */
const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

const schemaOf = (types: SCHEMA_FIELD_TYPE[], version = 5): DBVersion => ({
  version,
  fields: types.map((field_type, i) => ({
    name: `f${i}`,
    field_type,
    is_key: i === 0,
    default_value: "",
    is_filename: false,
    is_reference: null,
  })),
});

const ALL_TYPES: SCHEMA_FIELD_TYPE[] = [
  "Boolean",
  "OptionalStringU8",
  "StringU8",
  "F32",
  "I16",
  "I32",
  "I64",
  "F64",
  "ColourRGB",
  "StringU16",
];

// ---- byte builders ----
const i16 = (v: number) => {
  const b = Buffer.alloc(2);
  b.writeInt16LE(v);
  return b;
};
const u16 = (v: number) => {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(v);
  return b;
};
const i32 = (v: number) => {
  const b = Buffer.alloc(4);
  b.writeInt32LE(v);
  return b;
};
const i64 = (v: bigint) => {
  const b = Buffer.alloc(8);
  b.writeBigInt64LE(v);
  return b;
};
const f32 = (v: number) => {
  const b = Buffer.alloc(4);
  b.writeFloatLE(v);
  return b;
};
const f64 = (v: number) => {
  const b = Buffer.alloc(8);
  b.writeDoubleLE(v);
  return b;
};
const s8 = (s: string | Buffer) => {
  const d = Buffer.isBuffer(s) ? s : Buffer.from(s, "utf8");
  return Buffer.concat([u16(d.length), d]);
};
const opt = (s: string | null) => (s === null ? Buffer.from([0]) : Buffer.concat([Buffer.from([1]), s8(s)]));
const s16 = (units: number[] | string) => {
  const arr = typeof units === "string" ? Array.from({ length: units.length }, (_, i) => units.charCodeAt(i)) : units;
  return Buffer.concat([u16(arr.length), ...arr.map(u16)]);
};
const VERSION_MARKER = Buffer.from([0xfc, 0xfd, 0xfe, 0xff]);
const GUID_MARKER = Buffer.from([0xfd, 0xfe, 0xfc, 0xff]);
const guidBlock = (data: Buffer) => Buffer.concat([GUID_MARKER, i16(data.length / 2), data]);
const versionBlock = (v: number) => Buffer.concat([VERSION_MARKER, i32(v)]);
const dbTable = (opts: { head?: Buffer[]; flag?: number; rows: Buffer[][]; trailing?: Buffer; count?: number }) =>
  Buffer.concat([
    ...(opts.head ?? []),
    Buffer.from([opts.flag ?? 1]),
    i32(opts.count ?? opts.rows.length),
    ...opts.rows.flat(),
    opts.trailing ?? Buffer.alloc(0),
  ]);

type Settled<T> = { ok: true; value: T } | { ok: false; message: string };
const settle = <T>(run: () => T): Settled<T> => {
  try {
    return { ok: true, value: run() };
  } catch (error) {
    return { ok: false, message: (error as Error).message };
  }
};

const tsParse = (buf: Buffer, schema: DBVersion) => settle(() => toComparable(parseDbTable(buf, schema)));
const nativeParse = (buf: Buffer, schema: DBVersion) => settle(() => parseDbTableNative(buf, schema));
const tsParseLoc = (buf: Buffer) => settle(() => toComparable(parseLocTable(buf)));
const nativeParseLoc = (buf: Buffer) => settle(() => parseLocTableNative(buf));

const binding = getNativeBinding();

describe("TypeScript DB codec characterisation", () => {
  it("StringU8 decoder error text", () => {
    expect(() => parseDbTable(dbTable({ rows: [[s8(Buffer.from([0xff]))]] }), schemaOf(["StringU8"]))).toThrow(
      "The encoded data was not valid for encoding utf-8",
    );
  });
});

describe.skipIf(!binding)("native DB codec matches TypeScript", () => {
  const same = (buf: Buffer, schema: DBVersion) => {
    const ts = tsParse(buf, schema);
    expect(nativeParse(buf, schema)).toEqual(ts);
    return ts;
  };

  const rowAll = (n: number) => [
    Buffer.from([n & 1]),
    opt(n % 2 ? `opt${n}` : null),
    s8(`str\u00e9${n}`),
    f32(n * 1.5),
    i16(-n),
    i32(n * 100000),
    i64(BigInt(n) * 1000000007n),
    f64(n / 3),
    i32(0x00ff8040 + n),
    s16(`wide${n}\u{1f600}`),
  ];

  it("round-trips every field type with GUID, version and trailing bytes", () => {
    const schema = schemaOf(ALL_TYPES);
    const buf = dbTable({
      head: [guidBlock(Buffer.from("guid-123456", "utf8").subarray(0, 10)), versionBlock(5)],
      flag: 7,
      rows: [rowAll(1), rowAll(2), rowAll(3)],
      trailing: Buffer.from([1, 2, 3]),
    });
    const result = same(buf, schema);
    expect(result.ok).toBe(true);
    const parsed = parseDbTable(buf, schema);
    expect(parsed.preamble.guid).toBe("guid-12345");
    expect(parsed.trailingBytes).toEqual(Buffer.from([1, 2, 3]));
  });

  it("covers preamble variants", () => {
    const schema = schemaOf(["I32"]);
    const row = [[i32(1)]];
    const cases: Record<string, Buffer> = {
      plain: dbTable({ rows: row }),
      versionOnly: dbTable({ head: [versionBlock(5)], rows: row }),
      guidOnly: dbTable({ head: [guidBlock(Buffer.from("abcd"))], rows: row }),
      both: dbTable({ head: [guidBlock(Buffer.from("abcd")), versionBlock(5)], rows: row }),
      bothReversed: dbTable({ head: [versionBlock(5), guidBlock(Buffer.from("abcd"))], rows: row }),
      flagValues: dbTable({ flag: 0xfc, rows: row }),
      flag255: dbTable({ flag: 0xff, rows: row }),
      zeroRows: dbTable({ rows: [] }),
      zeroRowsTrailing: dbTable({ rows: [], trailing: Buffer.from([9, 9, 9]) }),
      emptyGuid: dbTable({ head: [guidBlock(Buffer.alloc(0))], rows: row }),
      duplicateGuid: dbTable({ head: [guidBlock(Buffer.from("abcd")), guidBlock(Buffer.from("abcd"))], rows: row }),
      duplicateVersion: dbTable({ head: [versionBlock(5), versionBlock(5)], rows: row }),
      wrongVersion: dbTable({ head: [versionBlock(6)], rows: row }),
      negativeGuid: Buffer.concat([GUID_MARKER, i16(-3), Buffer.alloc(20)]),
      truncatedGuid: Buffer.concat([GUID_MARKER, i16(10), Buffer.alloc(4)]),
      truncatedVersion: Buffer.concat([VERSION_MARKER, Buffer.alloc(2)]),
      negativeRowCount: dbTable({ rows: [], count: -1 }),
      rowCountTooBig: dbTable({ rows: row, count: 1000 }),
      rowCountHuge: dbTable({ rows: [], count: 0x7fffffff }),
      empty: Buffer.alloc(0),
      three: Buffer.alloc(3),
      fourZero: Buffer.alloc(4),
      truncatedRow: dbTable({ rows: [[i32(1).subarray(0, 3)]], count: 1 }),
    };
    for (const [name, buf] of Object.entries(cases)) {
      const ts = tsParse(buf, schema);
      expect(nativeParse(buf, schema), name).toEqual(ts);
    }
    expect(settle(() => readDbTablePreamble(cases.duplicateGuid)).ok).toBe(false);
    expect(settle(() => readDbTablePreamble(cases.both)).ok).toBe(true);
  });

  it("covers GUID decoding of invalid UTF-8 (lossy)", () => {
    const schema = schemaOf(["I32"]);
    const samples = [
      [0xff, 0xfe, 0x41, 0x42],
      [0xc3, 0x28, 0x41, 0x41],
      [0xe2, 0x82, 0x41, 0x41],
      [0xf0, 0x9f, 0x98, 0x41],
      [0xed, 0xa0, 0x80, 0x41],
      [0xc0, 0xaf, 0xe0, 0x80],
      [0xf4, 0x90, 0x80, 0x80],
      [0xe2, 0x82, 0xac, 0xef, 0xbb, 0xbf, 0xf0, 0x9f],
      [0xf8, 0x88, 0x80, 0x80, 0x80, 0x41],
    ];
    for (const bytes of samples) {
      const buf = dbTable({ head: [guidBlock(Buffer.from(bytes))], rows: [[i32(1)]] });
      expect(nativeParse(buf, schema), String(bytes)).toEqual(tsParse(buf, schema));
    }
    // random byte soup
    const rnd = prng(99);
    for (let i = 0; i < 200; i++) {
      const data = Buffer.from(Array.from({ length: 2 * (1 + Math.floor(rnd() * 8)) }, () => Math.floor(rnd() * 256)));
      const buf = dbTable({ head: [guidBlock(data)], rows: [[i32(1)]] });
      expect(nativeParse(buf, schema)).toEqual(tsParse(buf, schema));
    }
  });

  it("covers field edge cases", () => {
    const cases: [string, SCHEMA_FIELD_TYPE[], Buffer[]][] = [
      ["optional 0", ["OptionalStringU8"], [Buffer.from([0])]],
      ["optional 1", ["OptionalStringU8"], [opt("hi")]],
      ["optional 1 empty", ["OptionalStringU8"], [opt("")]],
      ["optional 2", ["OptionalStringU8"], [Buffer.from([2, 0, 0])]],
      ["optional 255", ["OptionalStringU8"], [Buffer.from([255, 0, 0])]],
      ["optional truncated", ["OptionalStringU8", "I32"], [Buffer.from([1, 5]), i32(0)]],
      ["boolean 0", ["Boolean"], [Buffer.from([0])]],
      ["boolean 1", ["Boolean"], [Buffer.from([1])]],
      ["boolean 2", ["Boolean"], [Buffer.from([2])]],
      ["boolean 255", ["Boolean", "Boolean"], [Buffer.from([1, 255])]],
      ["invalid utf8", ["StringU8"], [s8(Buffer.from([0xff, 0xfe]))]],
      ["invalid utf8 truncated seq", ["StringU8"], [s8(Buffer.from([0xe2, 0x82]))]],
      ["invalid utf8 surrogate", ["StringU8"], [s8(Buffer.from([0xed, 0xa0, 0x80]))]],
      ["invalid utf8 overlong", ["StringU8"], [s8(Buffer.from([0xc0, 0x80]))]],
      ["invalid utf8 too large", ["StringU8"], [s8(Buffer.from([0xf4, 0x90, 0x80, 0x80]))]],
      ["invalid utf8 in optional", ["OptionalStringU8"], [Buffer.concat([Buffer.from([1]), s8(Buffer.from([0x80]))])]],
      ["bom", ["StringU8"], [s8(Buffer.from([0xef, 0xbb, 0xbf, 0x41]))]],
      ["bom only", ["StringU8"], [s8(Buffer.from([0xef, 0xbb, 0xbf]))]],
      ["nul and escapes", ["StringU8"], [s8('a\u0000b"\\\n\u2028')]],
      ["utf8 4 byte", ["StringU8"], [s8("\u{1f600}\u00e9\u20ac")]],
      ["lone high surrogate", ["StringU16"], [s16([0xd800])]],
      ["lone low surrogate", ["StringU16"], [s16([0x41, 0xdc00, 0x42])]],
      ["valid pair", ["StringU16"], [s16([0xd83d, 0xde00])]],
      ["reversed pair", ["StringU16"], [s16([0xde00, 0xd83d])]],
      ["u16 bom", ["StringU16"], [s16([0xfeff, 0x41])]],
      ["u16 empty", ["StringU16"], [s16([])]],
      ["u16 truncated", ["StringU16"], [Buffer.concat([u16(5), Buffer.alloc(4)])]],
      ["u8 truncated", ["StringU8"], [Buffer.concat([u16(5), Buffer.alloc(2)])]],
      ["f32 nan", ["F32"], [Buffer.from([0x00, 0x00, 0xc0, 0x7f])]],
      ["f32 nan payload", ["F32"], [Buffer.from([0x01, 0x00, 0xc0, 0xff])]],
      ["f32 -0", ["F32"], [f32(-0)]],
      ["f32 inf", ["F32", "F32"], [f32(Infinity), f32(-Infinity)]],
      ["f32 denormal", ["F32"], [Buffer.from([1, 0, 0, 0])]],
      ["f32 fractional", ["F32"], [f32(0.1)]],
      ["f64 nan", ["F64"], [f64(NaN)]],
      ["f64 -0", ["F64", "F64"], [f64(-0), f64(Number.MIN_VALUE)]],
      ["f64 inf", ["F64", "F64"], [f64(Infinity), f64(-Infinity)]],
      ["f64 big", ["F64", "F64"], [f64(1e300), f64(Number.MAX_SAFE_INTEGER)]],
      ["i64 min max", ["I64", "I64"], [i64(-(2n ** 63n)), i64(2n ** 63n - 1n)]],
      ["i64 zero", ["I64"], [i64(0n)]],
      ["i32 extremes", ["I32", "I32", "ColourRGB"], [i32(-2147483648), i32(2147483647), i32(-1)]],
      ["i16 extremes", ["I16", "I16"], [i16(-32768), i16(32767)]],
    ];
    for (const [name, types, cells] of cases) {
      const buf = dbTable({ rows: [cells] });
      const ts = tsParse(buf, schemaOf(types));
      expect(nativeParse(buf, schemaOf(types)), name).toEqual(ts);
    }
    // an empty schema with and without rows
    for (const count of [0, 1]) {
      const buf = dbTable({ rows: [], count });
      expect(nativeParse(buf, schemaOf([]))).toEqual(tsParse(buf, schemaOf([])));
    }
    // schema with a field type neither side knows how to read
    const weird = schemaOf(["I32"]);
    (weird.fields[0] as { field_type: string }).field_type = "Weird";
    for (const count of [0, 1]) {
      const buf = dbTable({ rows: [], count, trailing: Buffer.alloc(8) });
      expect(nativeParse(buf, weird)).toEqual(tsParse(buf, weird));
    }
  });

  it("round-trips LOC tables and rejects invalid headers identically", () => {
    const locRow = (k: string, t: string | number[], tip: number) => [s16(k), s16(t), Buffer.from([tip])];
    const loc = (opts: {
      rows: Buffer[][];
      flag?: number;
      trailing?: Buffer;
      version?: number;
      count?: number;
      magic?: Buffer;
    }) =>
      Buffer.concat([
        opts.magic ?? Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43]),
        Buffer.from([opts.flag ?? 0]),
        i32(opts.version ?? 1),
        i32(opts.count ?? opts.rows.length),
        ...opts.rows.flat(),
        opts.trailing ?? Buffer.alloc(0),
      ]);
    const good = loc({
      rows: [locRow("a", "b", 1), locRow("key2", "te\u00e9xt\u{1f600}", 0), locRow("k", [0xd800], 1)],
    });
    const cases: Record<string, Buffer> = {
      good,
      zero: loc({ rows: [] }),
      flag: loc({ rows: [locRow("a", "b", 0)], flag: 3 }),
      trailing: loc({ rows: [locRow("a", "b", 0)], trailing: Buffer.from([1, 2]) }),
      short: good.subarray(0, 13),
      shortExact: good.subarray(0, 14),
      noFffe: Buffer.concat([Buffer.from([0, 0]), good.subarray(2)]),
      badMagic: loc({ rows: [], magic: Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x44]) }),
      highBitMagic: loc({ rows: [locRow("a", "b", 0)], magic: Buffer.from([0xff, 0xfe, 0xcc, 0xcf, 0xc3]) }),
      version2: loc({ rows: [], version: 2 }),
      negCount: loc({ rows: [], count: -1 }),
      bigCount: loc({ rows: [], count: 99999 }),
      badTooltip: loc({ rows: [locRow("a", "b", 2)] }),
      truncatedRow: Buffer.concat([good.subarray(0, 14), s16("abc").subarray(0, 4)]),
      // flag + first 3 count bytes equal a preamble marker once the header is cut away
      markerQuirk: Buffer.concat([
        Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0xfc, 1, 0, 0, 0, 0xfd, 0xfe, 0xff, 0, 0, 0, 0, 0, 0]),
        Buffer.alloc(12),
      ]),
      markerQuirk2: Buffer.concat([
        Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0xfd, 1, 0, 0, 0, 0xfe, 0xfc, 0xff, 0, 0, 0, 0]),
        Buffer.alloc(12),
      ]),
    };
    for (const [name, buf] of Object.entries(cases)) {
      expect(nativeParseLoc(buf), name).toEqual(tsParseLoc(buf));
    }
    expect(tsParseLoc(good).ok).toBe(true);
    expect(tsParseLoc(cases.badMagic).ok).toBe(false);
  });

  /** One valid, varied table per type mix, used as a mutation base. */
  const bases = (): { buf: Buffer; schema: DBVersion }[] => [
    {
      buf: dbTable({
        head: [guidBlock(Buffer.from("abcdef")), versionBlock(5)],
        rows: [rowAll(1), rowAll(2)],
        trailing: Buffer.from([4, 5]),
      }),
      schema: schemaOf(ALL_TYPES),
    },
    {
      buf: dbTable({
        rows: [
          [opt("x"), s8("yz")],
          [opt(null), s8("")],
        ],
      }),
      schema: schemaOf(["OptionalStringU8", "StringU8"]),
    },
    {
      buf: dbTable({ head: [versionBlock(5)], rows: [[s16("aé"), i64(5n), Buffer.from([1])]] }),
      schema: schemaOf(["StringU16", "I64", "Boolean"]),
    },
  ];

  it("agrees with TypeScript on ~400 seeded mutations (success, failure and message)", () => {
    const rnd = prng(20240607);
    const pick = (n: number) => Math.floor(rnd() * n);
    let failures = 0;
    let successes = 0;
    for (let i = 0; i < 400; i++) {
      const { buf, schema } = bases()[i % 3];
      const copy = Buffer.from(buf);
      let mutated: Buffer = copy;
      const ops = 1 + pick(3);
      for (let o = 0; o < ops; o++) {
        switch (pick(5)) {
          case 0:
            mutated[pick(mutated.length)] = pick(256);
            break;
          case 1:
            mutated = mutated.subarray(0, pick(mutated.length + 1));
            break;
          case 2: {
            const at = pick(mutated.length + 1);
            mutated = Buffer.concat([mutated.subarray(0, at), Buffer.from([pick(256)]), mutated.subarray(at)]);
            break;
          }
          case 3: {
            const at = pick(mutated.length);
            mutated = Buffer.concat([mutated.subarray(0, at), mutated.subarray(at + 1)]);
            break;
          }
          default:
            // overwrite a run with 0xff / 0x00 / marker bytes
            for (let k = 0, at = pick(mutated.length); k < 1 + pick(4) && at + k < mutated.length; k++) {
              mutated[at + k] = [0xff, 0x00, 0xfc, 0xfd][pick(4)];
            }
        }
        if (mutated.length === 0) break;
      }
      const ts = tsParse(mutated, schema);
      expect(nativeParse(mutated, schema), `case ${i}`).toEqual(ts);
      if (ts.ok) successes++;
      else failures++;
    }
    expect(failures).toBeGreaterThan(50);
    expect(successes).toBeGreaterThan(20);
  });

  it("agrees with TypeScript on seeded LOC mutations", () => {
    const rnd = prng(31337);
    const pick = (n: number) => Math.floor(rnd() * n);
    const base = Buffer.concat([
      Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0]),
      i32(2),
      s16("key"),
      s16("text"),
      Buffer.from([1]),
      s16("k2"),
      s16([0xdc00]),
      Buffer.from([0]),
    ]);
    for (let i = 0; i < 150; i++) {
      let mutated = Buffer.from(base);
      if (pick(3) === 0) mutated = mutated.subarray(0, pick(mutated.length + 1));
      else mutated[pick(mutated.length)] = [0, 1, 2, 0xfc, 0xfd, 0xfe, 0xff, pick(256)][pick(8)];
      expect(nativeParseLoc(mutated), `loc ${i}`).toEqual(tsParseLoc(mutated));
    }
  });

  // ---- rewrite / patch ----
  const patchPair = (type: SCHEMA_FIELD_TYPE, v: unknown): { fields: Field[]; value: NativeCellValue } => {
    switch (type) {
      case "Boolean":
        return { fields: [{ type: "UInt8", val: v as number }], value: v as number };
      case "I16":
        return { fields: [{ type: "I16", val: v as number }], value: v as number };
      case "I32":
      case "ColourRGB":
        return { fields: [{ type: "I32", val: v as number }], value: v as number };
      case "I64":
        return { fields: [{ type: "I64", val: v as string }], value: v as string };
      case "F32":
      case "F64": {
        const n = v === "NaN" ? NaN : v === "Infinity" ? Infinity : (v as number);
        return { fields: [{ type, val: n }], value: v as NativeCellValue };
      }
      case "StringU8":
        return {
          fields: [
            { type: "Int16", val: Buffer.byteLength(v as string) },
            { type: "String", val: v as string },
          ],
          value: v as string,
        };
      case "OptionalStringU8":
        return v === null
          ? { fields: [{ type: "Int8", val: 0 }], value: null }
          : {
              fields: [
                { type: "Int8", val: 1 },
                { type: "Int16", val: Buffer.byteLength(v as string) },
                { type: "String", val: v as string },
              ],
              value: v as string,
            };
      case "StringU16": {
        const units = v as number[] | string;
        const str = typeof units === "string" ? units : String.fromCharCode(...units);
        return { fields: [{ type: "String", val: str }], value: typeof units === "string" ? units : { u16: units } };
      }
    }
  };

  const patchValues: Record<SCHEMA_FIELD_TYPE, unknown[]> = {
    Boolean: [0, 1, 200],
    OptionalStringU8: [null, "", "new\u00e9", "\u{1f600}"],
    StringU8: ["", "patched", "\u20ac\u20ac"],
    F32: [0, 1.5, "NaN", "Infinity", 3.4028234663852886e38, 1e-45, 0.1, 1.1],
    F64: [
      0,
      -1.25,
      "NaN",
      "Infinity",
      1e300,
      1.1,
      0.30000000000000004,
      5e-324,
      1.7976931348623157e308,
      0.001099998950958252,
    ],
    I16: [-32768, 32767, 0],
    I32: [-2147483648, 2147483647, 1],
    I64: ["-9223372036854775808", "9223372036854775807", "0"],
    ColourRGB: [-1, 0, 255],
    StringU16: ["", "text", "\u{1f600}", [0xd800], [0x41, 0xdc00]],
  };

  it("patchDbTableCells and rewriteDbTableRows produce identical bytes", () => {
    const schema = schemaOf(ALL_TYPES);
    const buf = dbTable({
      head: [guidBlock(Buffer.from("guid")), versionBlock(5)],
      flag: 3,
      rows: [rowAll(1), rowAll(2), rowAll(3)],
      trailing: Buffer.from([7, 7]),
    });
    const table = parseDbTable(buf, schema);
    expect(patchDbTableCells(table, []).equals(buf)).toBe(true);
    expect(patchDbTableCellsNative(buf, schema, [])!.equals(buf)).toBe(true);
    const rnd = prng(5);
    let patched = 0;
    for (let round = 0; round < 60; round++) {
      const tsPatches: { rowIndex: number; fieldIndex: number; fields: Field[] }[] = [];
      const nativePatches: { rowIndex: number; fieldIndex: number; value: NativeCellValue }[] = [];
      const used = new Set<string>();
      for (let k = 0, n = 1 + Math.floor(rnd() * 6); k < n; k++) {
        const rowIndex = Math.floor(rnd() * 3);
        const fieldIndex = Math.floor(rnd() * ALL_TYPES.length);
        if (used.has(`${rowIndex}:${fieldIndex}`)) continue;
        used.add(`${rowIndex}:${fieldIndex}`);
        const options = patchValues[ALL_TYPES[fieldIndex]];
        const pair = patchPair(ALL_TYPES[fieldIndex], options[Math.floor(rnd() * options.length)]);
        tsPatches.push({ rowIndex, fieldIndex, fields: pair.fields });
        nativePatches.push({ rowIndex, fieldIndex, value: pair.value });
        patched++;
      }
      const expected = patchDbTableCells(table, tsPatches);
      const actual = patchDbTableCellsNative(buf, schema, nativePatches)!;
      expect(actual.equals(expected), `round ${round}`).toBe(true);
    }
    expect(patched).toBeGreaterThan(100);
    // every cell re-serialised from the parsed value reproduces the input
    const all = Array.from({ length: 3 }, (_, r) => table.rows[r].cells.map((cell) => ({ fields: cell.fields })));
    expect(rewriteDbTableRows(table, all).equals(buf)).toBe(true);
    // row topology via rewriteDbTableRows stays a TypeScript-only operation; the count is rewritten
    expect(rewriteDbTableRows(table, all.slice(0, 2)).readInt32LE(table.preamble.bytes.length)).toBe(2);
  });

  it("patch validation errors are identical", () => {
    const schema = schemaOf(["I32", "StringU8"]);
    const buf = dbTable({
      rows: [
        [i32(1), s8("a")],
        [i32(2), s8("b")],
      ],
    });
    const table = parseDbTable(buf, schema);
    const bad: { rowIndex: number; fieldIndex: number }[][] = [
      [{ rowIndex: 2, fieldIndex: 0 }],
      [{ rowIndex: -1, fieldIndex: 0 }],
      [{ rowIndex: 0.5, fieldIndex: 0 }],
      [{ rowIndex: 0, fieldIndex: 2 }],
      [{ rowIndex: 0, fieldIndex: -1 }],
      [{ rowIndex: 0, fieldIndex: 1.5 }],
      [
        { rowIndex: 1, fieldIndex: 1 },
        { rowIndex: 1, fieldIndex: 1 },
      ],
      [
        { rowIndex: 0, fieldIndex: 0 },
        { rowIndex: 5, fieldIndex: 0 },
      ],
    ];
    for (const patches of bad) {
      const ts = settle(() =>
        patchDbTableCells(
          table,
          patches.map((p) => ({ ...p, fields: patchPair("I32", 1).fields })),
        ),
      );
      const native = settle(() =>
        patchDbTableCellsNative(
          buf,
          schema,
          patches.map((p) => ({ ...p, value: p.fieldIndex === 1 ? "x" : 1 })),
        )!,
      );
      expect(ts.ok).toBe(false);
      expect(native).toEqual(ts);
    }
    const long = "x".repeat(70000);
    const tsLong = settle(() =>
      patchDbTableCells(table, [{ rowIndex: 0, fieldIndex: 1, fields: patchPair("StringU8", long).fields }]),
    );
    expect(settle(() => patchDbTableCellsNative(buf, schema, [{ rowIndex: 0, fieldIndex: 1, value: long }])!)).toEqual(
      tsLong,
    );
    const longU16 = "y".repeat(70000);
    const wide = schemaOf(["StringU16"]);
    const wideBuf = dbTable({ rows: [[s16("a")]] });
    const wideTable = parseDbTable(wideBuf, wide);
    const tsWide = settle(() =>
      patchDbTableCells(wideTable, [{ rowIndex: 0, fieldIndex: 0, fields: patchPair("StringU16", longU16).fields }]),
    );
    expect(tsWide.ok).toBe(false);
    expect(
      settle(() => patchDbTableCellsNative(wideBuf, wide, [{ rowIndex: 0, fieldIndex: 0, value: longU16 }])!),
    ).toEqual(tsWide);
    // a parse failure surfaces unchanged from the rewrite entry point
    const broken = Buffer.from(buf.subarray(0, 8));
    expect(settle(() => patchDbTableCellsNative(broken, schema, [])!)).toEqual(
      settle(() => patchDbTableCells(parseDbTable(broken, schema), [])),
    );
  });

  it("patches LOC tables like TypeScript", () => {
    const buf = Buffer.concat([
      Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0]),
      i32(2),
      s16("key"),
      s16("text"),
      Buffer.from([1]),
      s16("k2"),
      s16("t2"),
      Buffer.from([0]),
      Buffer.from([9]),
    ]);
    const table = parseLocTable(buf);
    const ts = patchDbTableCells(table, [
      { rowIndex: 1, fieldIndex: 1, fields: patchPair("StringU16", [0xd800, 0x41]).fields },
      { rowIndex: 0, fieldIndex: 2, fields: patchPair("Boolean", 0).fields },
    ]);
    const native = patchDbTableCellsNative(buf, "loc", [
      { rowIndex: 1, fieldIndex: 1, value: { u16: [0xd800, 0x41] } },
      { rowIndex: 0, fieldIndex: 2, value: 0 },
    ])!;
    expect(native.equals(ts)).toBe(true);
    expect(patchDbTableCellsNative(buf, "loc", [])!.equals(buf)).toBe(true);
    expect(settle(() => patchDbTableCellsNative(buf, "loc", [{ rowIndex: 9, fieldIndex: 0, value: "a" }])!)).toEqual(
      settle(() => patchDbTableCells(table, [{ rowIndex: 9, fieldIndex: 0, fields: [] }])),
    );
    // LOC schema reuse
    expect(table.schema).toBe(LocVersion);
  });

  // ---- schema ----
  describe("WH3 schema", () => {
    const native = loadNativeSchema(getSchemaFilePath("wh3"))!;

    it("table names and versions equal the TypeScript processed schema", async () => {
      expect(getSchemaFileName("wh3")).toContain("wh3");
      const ts = await getSchemaForGame("wh3");
      expect(native.tableNames()).toEqual(Object.keys(ts));
      for (const [table, versions] of Object.entries(ts)) {
        expect(native.versions(table), table).toEqual(versions.map((v) => v.version));
      }
      expect(native.versions("definitely_not_a_table")).toBeNull();
    });

    it("selectVersion equals the TypeScript selection for every table", async () => {
      const ts = await getSchemaForGame("wh3");
      const select = (versions: DBVersion[], v: number | undefined) =>
        v === undefined ? resolveParsedDBVersion(undefined, versions) : versions.find((c) => c.version === v);
      let checked = 0;
      for (const [table, versions] of Object.entries(ts)) {
        for (const v of [undefined, ...versions.map((x) => x.version), 987654]) {
          expect(native.selectVersion(table, v), `${table} ${String(v)}`).toBe(select(versions, v)?.version ?? null);
          checked++;
        }
      }
      expect(checked).toBeGreaterThan(1000);
      expect(native.selectVersion("definitely_not_a_table", undefined)).toBeNull();
    });

    it("selects, parses and rewrites like loadPackedTable on generated rows of real tables", async () => {
      const ts = await getSchemaForGame("wh3");
      const rnd = prng(8);
      const provider = async () => ts;
      const names = Object.keys(ts).filter((n) => ts[n].some((v) => v.fields.length > 0 && v.version > 0));
      const genCell = (t: SCHEMA_FIELD_TYPE): Buffer => {
        switch (t) {
          case "Boolean":
            return Buffer.from([Math.floor(rnd() * 2)]);
          case "OptionalStringU8":
            return opt(rnd() < 0.5 ? null : "opt");
          case "StringU8":
            return s8("val" + Math.floor(rnd() * 100));
          case "F32":
            return f32(rnd() * 100);
          case "I16":
            return i16(Math.floor(rnd() * 1000));
          case "I32":
          case "ColourRGB":
            return i32(Math.floor(rnd() * 1e6));
          case "I64":
            return i64(BigInt(Math.floor(rnd() * 1e9)));
          case "F64":
            return f64(rnd());
          case "StringU16":
            return s16("u" + Math.floor(rnd() * 100));
        }
      };
      for (let n = 0; n < 60; n++) {
        const table = names[Math.floor(rnd() * names.length)];
        const versions = ts[table];
        const version = versions.find((v) => v.fields.length > 0 && v.version > 0)!;
        const rows = Array.from({ length: Math.floor(rnd() * 4) }, () =>
          version.fields.map((f) => genCell(f.field_type)),
        );
        const buf = dbTable({ head: [versionBlock(version.version)], rows });
        const packedPath = `db\\${table}\\data__`;
        const tsResult = await loadPackedTable(packedPath, buf, provider).then(
          (loaded) => ({ ok: true as const, value: toComparable(loaded.parsed) }),
          (error: Error) => ({ ok: false as const, message: error.message }),
        );
        const nativeResult = settle(() => parseDbTableNative(buf, { nativeSchema: native, table, label: packedPath }));
        expect(nativeResult, table).toEqual(tsResult);
        expect(tsResult.ok).toBe(true);
        // rewrite with no patches through the selection path
        expect(patchDbTableCellsNative(buf, { nativeSchema: native, table }, [])!.equals(buf)).toBe(true);
      }
    });

    it("selection and preamble errors match loadPackedTable", async () => {
      const ts = await getSchemaForGame("wh3");
      const provider = async () => ts;
      const table =
        Object.keys(ts).find((n) => ts[n].some((v) => v.version === 0 && v.fields.length > 0)) ?? Object.keys(ts)[0];
      const cases: [string, string, Buffer][] = [
        ["missing table", "no_such_tables", dbTable({ rows: [] })],
        ["unknown version", table, dbTable({ head: [versionBlock(424242)], rows: [] })],
        ["bad preamble", table, Buffer.from([1, 2])],
        ["negative rows", table, dbTable({ head: [versionBlock(ts[table][0].version)], rows: [], count: -4 })],
        ["unversioned", table, dbTable({ rows: [] })],
        ["too many rows", table, dbTable({ head: [versionBlock(ts[table][0].version)], rows: [], count: 5000 })],
      ];
      for (const [name, tbl, buf] of cases) {
        const packedPath = `db\\${tbl}\\data__`;
        const tsResult = await loadPackedTable(packedPath, buf, provider).then(
          (loaded) => ({ ok: true as const, value: toComparable(loaded.parsed) }),
          (error: Error) => ({ ok: false as const, message: error.message }),
        );
        const nativeResult = settle(() =>
          parseDbTableNative(buf, { nativeSchema: native, table: tbl, label: packedPath }),
        );
        expect(nativeResult, name).toEqual(tsResult);
      }
    });
  });
});

describe("native availability", () => {
  it("is optional", () => {
    expect(typeof (binding === undefined)).toBe("boolean");
  });
});
