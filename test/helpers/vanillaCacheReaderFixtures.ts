import type { DBField, DBVersion, Field } from "../../src/packFileTypes";
import { buildNumericCellFields, buildStringCellFields, isStringCellType } from "../../src/vanillaDbCache/cellFields";
import { checksumBytes } from "../../src/vanillaDbCache/checksum";
import {
  VANILLA_DB_CACHE_DICTIONARY_PROBE_BYTES,
  VANILLA_DB_CACHE_HEADER_BYTES,
  decodeVanillaDbCacheHeader,
  decodeVanillaDbCacheMetaBlock,
  encodeVanillaDbCacheHeader,
  encodeVanillaDbCacheMetaBlock,
  type VanillaDbCacheIdentity,
  type VanillaDbCacheMeta,
} from "../../src/vanillaDbCache/format";
import {
  buildVanillaDbCacheFromTables,
  type VanillaDbCacheBuildTable,
  type VanillaLocCacheEntry,
} from "./tsVanillaCacheBuilders";
import { ASTRAL, BMP_HIGH } from "./vanillaDbCacheFixtures";

/** Hand-made cache fixtures shared by the reader parity and fuzz tests (built with the test-only TS builders). */

export const identity: VanillaDbCacheIdentity = {
  game: "wh3",
  dbPackPath: "K:\\game\\data\\db.pack",
  dbPackSize: 123,
  dbPackMtimeMs: 456,
  schemaHash: "abc123",
};

export const field = (name: string, fieldType: DBField["field_type"], isKey = false): DBField =>
  ({ name, field_type: fieldType, is_key: isKey }) as DBField;

export type Cell = string | number | null;

/** Cells of one column, in the shapes `parseTypeBuffer` produces. */
export const cellFields = (type: DBField["field_type"], value: Cell): Field[] => {
  if (type === "I64") return [{ type: "I64", val: String(value) }];
  if (type === "OptionalStringU8") {
    return value === null ? buildStringCellFields(type, "", 0) : buildStringCellFields(type, String(value), 1);
  }
  if (isStringCellType(type)) return buildStringCellFields(type, String(value), 0);
  return buildNumericCellFields(type, Number(value));
};

export const table = (
  path: string,
  fields: DBField[],
  rows: Cell[][],
  extra: { packedFileVersion?: number; guid?: string } = {},
): VanillaDbCacheBuildTable => ({
  packedFilePath: path,
  schema: { version: 1, fields } as DBVersion,
  rows: rows.map((row) => row.map((value, column) => cellFields(fields[column].field_type, value))),
  ...extra,
});

export const everyTypeFields = [
  field("key", "StringU8", true),
  field("wide", "StringU16"),
  field("optional", "OptionalStringU8"),
  field("flag", "Boolean"),
  field("colour", "ColourRGB"),
  field("small", "I16"),
  field("count", "I32"),
  field("big", "I64"),
  field("ratio", "F32"),
  field("precise", "F64"),
];

export const everyTypeRows: Cell[][] = [
  ["alpha", "wide", "x", 1, -5, -300, 7, "9223372036854775807", Math.fround(0.1), 0.1],
  ["", "", null, 0, 0, 32767, -2147483648, "-9223372036854775808", -0, -0],
  ["alpha", ASTRAL, "", 1, 2147483647, 0, 0, "0", 1e30, 1e300],
  ["\uFEFFbom", BMP_HIGH, ASTRAL, 0, 1, 1, 1, "-1", 2.5, 5e-324],
  ["café😀", "猫", "ñ", 1, 3, 4, 5, "4611686018427387904", -1.5, 123456789.123],
];

export const manyStringRows = (count: number): Cell[][] =>
  Array.from({ length: count }, (_, i) => [
    `wh_main_prefix_${String(Math.floor(i / 3)).padStart(4, "0")}_${i}`,
    i % 40 === 0 ? `${ASTRAL}${i}` : i % 41 === 0 ? `${BMP_HIGH}${i}` : `w${i % 7}`,
    i % 3 === 0 ? null : i % 3 === 1 ? "" : `opt_${i % 11}`,
  ]);

export const richTables = (): VanillaDbCacheBuildTable[] => [
  table("db\\every_type_tables\\data__", everyTypeFields, everyTypeRows, { packedFileVersion: 3, guid: "guid-1" }),
  table(
    "db\\many_strings_tables\\data__",
    [field("name", "StringU8", true), field("wide", "StringU16"), field("opt", "OptionalStringU8")],
    manyStringRows(300),
  ),
  table("db\\empty_tables\\data__", [field("id", "I32", true), field("name", "StringU8")], []),
  table("db/forward_tables/data__", [field("id", "I32", true)], [[1], [2], [3]]),
  table(
    "db\\ints_tables\\data__",
    [field("a", "I32"), field("b", "I32"), field("c", "I16")],
    [
      [-2147483648, 2147483647, 7],
      [0, 0, 7],
      [5, -5, 7],
    ],
  ),
];

export const nonFiniteTables = (): VanillaDbCacheBuildTable[] => [
  table("db\\nan_tables\\data__", [field("v", "F64")], [[1], [Number.NaN]]),
  table("db\\inf_tables\\data__", [field("v", "F64")], [[Number.POSITIVE_INFINITY]]),
  table("db\\ninf_tables\\data__", [field("v", "F32")], [[Number.NEGATIVE_INFINITY]]),
  table("db\\bad_bool_tables\\data__", [field("v", "Boolean")], [[7]]),
  table("db\\good_after_tables\\data__", [field("v", "I32")], [[1]]),
];

export const buildTs = (tables: VanillaDbCacheBuildTable[], id: VanillaDbCacheIdentity = identity) =>
  buildVanillaDbCacheFromTables(tables, id).bytes;

/** Rewrites the metadata block (and anything in the payload the edit touches), keeping the file well framed. */
export const reassemble = (
  bytes: Uint8Array,
  edit: (meta: VanillaDbCacheMeta, payload: Uint8Array) => void,
): Uint8Array => {
  const header = decodeVanillaDbCacheHeader(bytes)!;
  const payloadStart = VANILLA_DB_CACHE_HEADER_BYTES + header.metaJsonLength;
  const meta = decodeVanillaDbCacheMetaBlock(bytes.subarray(VANILLA_DB_CACHE_HEADER_BYTES, payloadStart))!;
  const payload = bytes.slice(payloadStart);
  edit(meta, payload);
  const block = encodeVanillaDbCacheMetaBlock(meta);
  const out = new Uint8Array(VANILLA_DB_CACHE_HEADER_BYTES + block.length + payload.length);
  out.set(encodeVanillaDbCacheHeader(block.length), 0);
  out.set(block, VANILLA_DB_CACHE_HEADER_BYTES);
  out.set(payload, VANILLA_DB_CACHE_HEADER_BYTES + block.length);
  return out;
};

export const payloadStartOf = (bytes: Uint8Array) =>
  VANILLA_DB_CACHE_HEADER_BYTES + decodeVanillaDbCacheHeader(bytes)!.metaJsonLength;

/** Replaces bytes of one column (same length) and fixes its checksums, so the damage is only visible when decoding. */
export const patchColumn = (
  bytes: Uint8Array,
  tablePath: string,
  columnName: string,
  patch: (column: Uint8Array) => void,
) =>
  reassemble(bytes, (meta, payload) => {
    const column = meta.tables.find((t) => t.packedFilePath === tablePath)!.columns.find((c) => c.name === columnName)!;
    const slice = payload.subarray(column.offset, column.offset + column.length);
    patch(slice);
    column.checksum = checksumBytes(slice);
    if (column.probeChecksum !== undefined) {
      column.probeChecksum = checksumBytes(slice.subarray(0, VANILLA_DB_CACHE_DICTIONARY_PROBE_BYTES));
    }
  });

export const flipAt = (bytes: Uint8Array, index: number): Uint8Array => {
  const out = bytes.slice();
  out[index] ^= 0x55;
  return out;
};

export const locEntries = (): VanillaLocCacheEntry[] => {
  const entries: VanillaLocCacheEntry[] = [
    ["shared_key", "first", "pack\0a.loc", 0],
    ["shared_key", "second wins", "pack\0b.loc", 1],
    ["only_first", "", "pack\0a.loc", 2],
    ["unicode_ключ_日本", "値 ✓ ñ", "pack\0a.loc", 3],
    [`astral_${ASTRAL}`, "astral", "pack\0a.loc", 4],
    [`bmp_${BMP_HIGH}`, "bmp", "pack\0b.loc", 5],
    [ASTRAL, "astral alone", "pack\0b.loc", 6],
    [BMP_HIGH, "bmp alone", "pack\0b.loc", 7],
    ["\u{10FFFF}", "max", "pack\0b.loc", 8],
    ["\uE000", "private", "pack\0b.loc", 9],
    ["\uD7FF", "before surrogates", "pack\0b.loc", 10],
    ["with\u0000nul", "nul", "pack\0b.loc", 11],
    ["", "dropped: empty key", "pack\0b.loc", 12],
    ["bom_value", "\uFEFFbom first", "pack\0b.loc", 13],
  ];
  for (let i = 0; i < 700; i++) {
    entries.push([
      `many_prefix_${String(Math.floor(i / 3)).padStart(4, "0")}_${i}`,
      `v${i} ${i % 5 === 0 ? ASTRAL : ""}`,
      `pack\0c${i % 3}.loc`,
      100 + i,
    ]);
  }
  return entries;
};
