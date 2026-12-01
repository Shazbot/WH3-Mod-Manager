// Typed wrappers over the Rust DB/LOC codec (M4). Not used by production code: parsing in Rust and
// shipping a JSON document across napi is slower than the TypeScript parse (see native/BENCHMARKS.md).
// The Rust consumers (global search, vanilla cache builders) call whmm-core directly.
import type { DBVersion } from "../packFileTypes";
import { getNativeBinding, type NativeSchemaHandle } from "../native/loader";

/** A value as it appears in the JSON encodings: I64 a decimal string, non-finite floats "NaN"/"Infinity"/"-Infinity",
 *  OptionalStringU8 `null` for flag 0, StringU16 a string or `{ u16: codeUnits }`. */
export type NativeCellValue = number | string | null | { u16: number[] };

export interface NativeCellPatch {
  rowIndex: number;
  fieldIndex: number;
  value: NativeCellValue;
}

/** Version selection from a Rust-owned schema, like `loadPackedTable`. */
export interface NativeSchemaSelection {
  nativeSchema: NativeSchemaHandle;
  table: string;
  /** Overrides the preamble version for selection. */
  version?: number;
  /** Packed path: adds the `Invalid DB preamble/table <path>: ` message prefixes. */
  label?: string;
}

export type NativeDbSchema = DBVersion | NativeSchemaSelection;

export interface NativeParsedDbTable {
  preamble: {
    guid?: string;
    version?: number;
    bytes: string;
    rowCount: number;
    rowCountBytes: string;
    dataPosition: number;
  };
  schema: { version: number; fields: { name: string; field_type: string; is_key: boolean }[] };
  rows: { cells: { fieldIndex: number; fields: { type: string; val: unknown }[]; bytes: string }[] }[];
  trailingBytes: string;
}

const isSelection = (schema: NativeDbSchema): schema is NativeSchemaSelection => "nativeSchema" in schema;

const schemaJson = (schema: DBVersion): string =>
  JSON.stringify({
    version: schema.version,
    fields: schema.fields.map(({ name, field_type, is_key }) => ({ name, field_type, is_key })),
  });

export const loadNativeSchema = (path: string): NativeSchemaHandle | undefined =>
  getNativeBinding()?.NativeSchema.load(path);

/** Raw JSON string from Rust; `undefined` without a binding. */
export const parseDbTableNativeJson = (buffer: Buffer, schema: NativeDbSchema): string | undefined => {
  const binding = getNativeBinding();
  if (!binding) return undefined;
  return isSelection(schema)
    ? binding.parseDbTableWithSchemaJson(buffer, schema.nativeSchema, schema.table, schema.version, schema.label)
    : binding.parseDbTableJson(buffer, schemaJson(schema));
};

export const parseDbTableNative = (buffer: Buffer, schema: NativeDbSchema): NativeParsedDbTable | undefined => {
  const json = parseDbTableNativeJson(buffer, schema);
  return json === undefined ? undefined : (JSON.parse(json) as NativeParsedDbTable);
};

export const parseLocTableNative = (buffer: Buffer): NativeParsedDbTable | undefined => {
  const json = getNativeBinding()?.parseLocTableJson(buffer);
  return json === undefined ? undefined : (JSON.parse(json) as NativeParsedDbTable);
};

/** `patchDbTableCells` in Rust. Pass `schema: "loc"` for a LOC table. */
export const patchDbTableCellsNative = (
  buffer: Buffer,
  schema: NativeDbSchema | "loc",
  patches: readonly NativeCellPatch[],
): Buffer | undefined => {
  const binding = getNativeBinding();
  if (!binding) return undefined;
  const patchesJson = JSON.stringify(patches);
  if (schema === "loc") return binding.rewriteLocTableNative(buffer, patchesJson);
  return isSelection(schema)
    ? binding.rewriteDbTableWithSchema(buffer, schema.nativeSchema, schema.table, schema.version, patchesJson)
    : binding.rewriteDbTableNative(buffer, schemaJson(schema), patchesJson);
};
