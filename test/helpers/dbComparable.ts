import type { Field } from "../../src/packFileTypes";
import type { ParsedDbTable } from "../../src/packCore/types";

const val = (field: Field): unknown => {
  const v = field.val;
  if (typeof v === "number" && !Number.isFinite(v)) return String(v);
  if (typeof v === "string" && !v.isWellFormed()) {
    return { u16: Array.from({ length: v.length }, (_, i) => v.charCodeAt(i)) };
  }
  return v;
};

/** TS `ParsedDbTable` in the JSON-able form the Rust codec emits (buffers base64, odd floats and strings encoded). */
export const toComparable = (t: ParsedDbTable) => ({
  preamble: {
    ...(t.preamble.guid === undefined ? {} : { guid: t.preamble.guid }),
    ...(t.preamble.version === undefined ? {} : { version: t.preamble.version }),
    bytes: t.preamble.bytes.toString("base64"),
    rowCount: t.preamble.rowCount,
    rowCountBytes: t.preamble.rowCountBytes.toString("base64"),
    dataPosition: t.preamble.dataPosition,
  },
  schema: {
    version: t.schema.version,
    fields: t.schema.fields.map(({ name, field_type, is_key }) => ({ name, field_type, is_key })),
  },
  rows: t.rows.map((row) => ({
    cells: row.cells.map((cell) => ({
      fieldIndex: cell.fieldIndex,
      fields: cell.fields.map((field) => ({ type: field.type, val: val(field) })),
      bytes: cell.bytes.toString("base64"),
    })),
  })),
  trailingBytes: t.trailingBytes.toString("base64"),
});

/** Strict deep equality (Object.is for numbers, so -0 differs from 0). Returns the first differing path. */
export const firstDifference = (a: unknown, b: unknown, path = "$"): string | undefined => {
  if (typeof a === "number" || typeof b === "number")
    return Object.is(a, b) ? undefined : `${path}: ${String(a)} vs ${String(b)}`;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") {
    return a === b ? undefined : `${path}: ${JSON.stringify(a)} vs ${JSON.stringify(b)}`;
  }
  if (Array.isArray(a) !== Array.isArray(b)) return `${path}: array vs object`;
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  const keys = new Set([...Object.keys(ao), ...Object.keys(bo)]);
  if (Array.isArray(a) && (a as unknown[]).length !== (b as unknown[]).length)
    return `${path}: length ${(a as unknown[]).length} vs ${(b as unknown[]).length}`;
  for (const key of keys) {
    if (!(key in ao) || !(key in bo)) return `${path}.${key}: present on one side only`;
    const diff = firstDifference(ao[key], bo[key], `${path}.${key}`);
    if (diff) return diff;
  }
  return undefined;
};
