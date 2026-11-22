import * as fs from "fs";
import * as nodePath from "path";
import { writeRawPack, type RawPackWriteMetadata } from "../../src/packCore";
import type { DBVersion, SCHEMA_FIELD_TYPE } from "../../src/packFileTypes";

/** Raw byte builders for synthetic DB and LOC tables. */
export const metadata: RawPackWriteMetadata = {
  game: "wh3",
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};

export const u16 = (v: number) => {
  const b = Buffer.alloc(2);
  b.writeUInt16LE(v);
  return b;
};
export const i16 = (v: number) => {
  const b = Buffer.alloc(2);
  b.writeInt16LE(v);
  return b;
};
export const i32 = (v: number) => {
  const b = Buffer.alloc(4);
  b.writeInt32LE(v);
  return b;
};
export const i64 = (v: bigint) => {
  const b = Buffer.alloc(8);
  b.writeBigInt64LE(v);
  return b;
};
export const f32 = (v: number) => {
  const b = Buffer.alloc(4);
  b.writeFloatLE(v);
  return b;
};
export const f32Bits = (bits: number) => {
  const b = Buffer.alloc(4);
  b.writeUInt32LE(bits);
  return b;
};
export const f64 = (v: number) => {
  const b = Buffer.alloc(8);
  b.writeDoubleLE(v);
  return b;
};
export const f64Bits = (bits: bigint) => {
  const b = Buffer.alloc(8);
  b.writeBigUInt64LE(bits);
  return b;
};
export const s8 = (s: string) => {
  const d = Buffer.from(s, "utf8");
  return Buffer.concat([u16(d.length), d]);
};
export const opt = (s: string | null) => (s === null ? Buffer.from([0]) : Buffer.concat([Buffer.from([1]), s8(s)]));
/** StringU16 from UTF-16 code units (a string, or raw units for lone surrogates). */
export const s16 = (value: string | number[]) => {
  const units =
    typeof value === "string" ? Array.from({ length: value.length }, (_, i) => value.charCodeAt(i)) : value;
  return Buffer.concat([u16(units.length), ...units.map(u16)]);
};
export const bool = (v: boolean) => Buffer.from([v ? 1 : 0]);

const VERSION_MARKER = Buffer.from([0xfc, 0xfd, 0xfe, 0xff]);
const GUID_MARKER = Buffer.from([0xfd, 0xfe, 0xfc, 0xff]);
export const guidBlock = (guid: string) => {
  const data = Buffer.from(guid, "utf16le");
  // The preamble stores the length in UTF-16 units and decodes the bytes as UTF-8, so keep it ASCII-safe.
  return Buffer.concat([GUID_MARKER, i16(data.length / 2), data]);
};
export const versionBlock = (v: number) => Buffer.concat([VERSION_MARKER, i32(v)]);

export const dbTable = (opts: { head?: Buffer[]; rows: Buffer[][]; count?: number }) =>
  Buffer.concat([
    ...(opts.head ?? []),
    Buffer.from([1]),
    i32(opts.count ?? opts.rows.length),
    ...opts.rows.map((row) => Buffer.concat(row)),
  ]);

export const locPreamble = Buffer.from([255, 254, 76, 79, 67, 0, 1, 0, 0, 0]);
export const locTable = (rows: ReadonlyArray<readonly [key: string | number[], value: string | number[]]>) =>
  Buffer.concat([
    locPreamble,
    i32(rows.length),
    ...rows.map(([key, value]) => Buffer.concat([s16(key), s16(value), Buffer.from([0])])),
  ]);

export const schemaVersion = (version: number, fields: Array<[string, SCHEMA_FIELD_TYPE, boolean?]>): DBVersion =>
  ({
    version,
    fields: fields.map(([name, field_type, is_key]) => ({
      name,
      field_type,
      is_key: !!is_key,
      default_value: "",
      is_filename: false,
      is_reference: null,
    })),
  }) as DBVersion;

export const schemaJson = (definitions: Record<string, DBVersion[]>) => JSON.stringify({ definitions });

export const writePack = async (
  directory: string,
  fileName: string,
  entries: Array<{ name: string; buffer: Buffer }>,
): Promise<string> => {
  const packPath = nodePath.join(directory, fileName);
  fs.mkdirSync(directory, { recursive: true });
  await writeRawPack(packPath, entries, metadata);
  return packPath;
};
