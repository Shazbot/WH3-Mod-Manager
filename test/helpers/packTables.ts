/**
 * Table helpers of the tests: loading a packed DB or LOC table as the tools do (whose messages the native codec must
 * give), and building the cells of a row. From the Node pack tools, which the Rust program replaced.
 */
import path from "node:path";
import type { DBField, DBVersion, Field } from "../../src/packFileTypes";
import { parseDbTable, parseLocTable, readDbTablePreamble, type ParsedDbTable } from "../../src/packCore";
import { parseDBTablePath, resolveParsedDBVersion } from "../../src/utility/packFileHelpers";
import { normalizePackFilePath } from "../../src/utility/packFilePathUtils";

export type JsonCell = string | number | boolean | null;

export interface LoadedTable {
  packedPath: string;
  parsed: ParsedDbTable;
  isLoc: boolean;
}

type TableSchemaProvider = (game: "wh3") => Promise<Record<string, DBVersion[]>>;

/** Validates and canonicalizes a packed-file path, independent of the host OS separator. */
export const normalizeInternalPackPath = (value: string): string => {
  if (
    !value ||
    value.includes("\0") ||
    path.posix.isAbsolute(value) ||
    path.win32.isAbsolute(value) ||
    /^[a-zA-Z]:/.test(value)
  ) {
    throw new Error(`Invalid packed-file path: ${JSON.stringify(value)}`);
  }
  const normalized = normalizePackFilePath(value);
  const segments = normalized.split("\\");
  if (segments.some((segment) => segment === "..")) {
    throw new Error(`Packed-file path cannot contain parent segments: ${value}`);
  }
  const safeSegments = segments.filter((segment) => segment !== "" && segment !== ".");
  if (safeSegments.length === 0) throw new Error("Packed-file path cannot be empty");
  return safeSegments.join("\\");
};

const defaultJsonValue = (field: DBField): JsonCell | undefined => {
  const value = field.default_value;
  switch (field.field_type) {
    case "Boolean":
      if (value === "true" || value === "1") return true;
      if (value === "false" || value === "0") return false;
      return undefined;
    case "OptionalStringU8":
      return value === "" ? null : value;
    case "StringU8":
    case "StringU16":
      return value;
    case "I64":
      return /^-?\d+$/.test(value) ? value : undefined;
    case "I16":
    case "I32":
    case "ColourRGB":
    case "F32":
    case "F64": {
      if (value.trim() === "") return undefined;
      const number = Number(value);
      return Number.isFinite(number) ? number : undefined;
    }
  }
};

const validateCellValue = (field: DBField, value: unknown): JsonCell => {
  switch (field.field_type) {
    case "Boolean":
      if (typeof value !== "boolean") break;
      return value;
    case "OptionalStringU8":
      if (value === null) return null;
      if (typeof value === "string") return validateStringU8(field, value);
      break;
    case "StringU8":
      if (typeof value === "string") return validateStringU8(field, value);
      break;
    case "StringU16":
      if (typeof value === "string") return value;
      break;
    case "I64":
      if (typeof value === "string" && /^-?(0|[1-9]\d*)$/.test(value)) {
        const integer = BigInt(value);
        if (integer >= -(1n << 63n) && integer <= (1n << 63n) - 1n) return integer.toString(10);
      }
      break;
    case "I16":
      if (typeof value === "number" && Number.isInteger(value) && value >= -32768 && value <= 32767) return value;
      break;
    case "I32":
    case "ColourRGB":
      if (typeof value === "number" && Number.isInteger(value) && value >= -2147483648 && value <= 2147483647)
        return value;
      break;
    case "F32":
      if (typeof value === "number" && Number.isFinite(value) && Number.isFinite(Math.fround(value))) return value;
      break;
    case "F64":
      if (typeof value === "number" && Number.isFinite(value)) return value;
      break;
  }
  throw new Error(`Value for field ${field.name} does not match ${field.field_type}`);
};

const validateStringU8 = (field: DBField, value: string): string => {
  if (Buffer.byteLength(value, "utf8") > 0xffff) {
    throw new Error(`Field ${field.name} requires a UTF-8 StringU8 value of at most 65535 bytes`);
  }
  return value;
};

const fieldsFromJsonValue = (field: DBField, rawValue: unknown, allowDefault = false): Field[] => {
  let value = rawValue;
  if (value === undefined && allowDefault) value = defaultJsonValue(field);
  if (value === undefined) {
    throw new Error(`Missing required value for field ${field.name}`);
  }
  const validated = validateCellValue(field, value);
  switch (field.field_type) {
    case "Boolean":
      return [{ type: "UInt8", val: (validated as boolean) ? 1 : 0 }];
    case "OptionalStringU8":
      return validated === null
        ? [{ type: "Int8", val: 0 }]
        : [
            { type: "Int8", val: 1 },
            { type: "Int16", val: Buffer.byteLength(validated as string, "utf8") },
            { type: "String", val: validated as string },
          ];
    case "StringU8":
      return [
        { type: "Int16", val: Buffer.byteLength(validated as string, "utf8") },
        { type: "String", val: validated as string },
      ];
    case "StringU16":
      if (Buffer.byteLength(validated as string, "utf8") > 0xffff) {
        throw new Error(`Field ${field.name} exceeds the StringU16 length limit`);
      }
      return [{ type: "String", val: validated as string }];
    case "I64":
      return [{ type: "I64", val: validated as string }];
    case "I16":
      return [{ type: "I16", val: validated as number }];
    case "I32":
    case "ColourRGB":
      return [{ type: "I32", val: validated as number }];
    case "F32":
      return [{ type: "F32", val: validated as number }];
    case "F64":
      return [{ type: "F64", val: validated as number }];
  }
};

export const loadPackedTable = async (
  packedPathInput: string,
  buffer: Buffer,
  schemaProvider: TableSchemaProvider,
): Promise<LoadedTable> => {
  const packedPath = normalizeInternalPackPath(packedPathInput);
  if (packedPath.toLowerCase().endsWith(".loc")) {
    try {
      return { packedPath, parsed: parseLocTable(buffer), isLoc: true };
    } catch (error) {
      throw new Error(`Invalid LOC table ${packedPath}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  const parsedPath = parseDBTablePath(packedPath.toLowerCase());
  if (!parsedPath || parsedPath.dbName.toLowerCase() === "db" || parsedPath.dbName === "") {
    throw new Error(`Packed path is not a DB table or LOC file: ${packedPath}`);
  }
  const schemaMap = await schemaProvider("wh3");
  if (Object.keys(schemaMap).length === 0) {
    throw new Error("Bundled WH3 DB schema is unavailable");
  }
  const versions = schemaMap[parsedPath.dbName];
  if (!versions || versions.length === 0) {
    throw new Error(`No bundled schema exists for table ${parsedPath.dbName}`);
  }
  let preamble: ReturnType<typeof readDbTablePreamble>;
  try {
    preamble = readDbTablePreamble(buffer);
  } catch (error) {
    throw new Error(`Invalid DB preamble ${packedPath}: ${error instanceof Error ? error.message : String(error)}`);
  }
  const schema =
    preamble.version === undefined
      ? resolveParsedDBVersion(undefined, versions)
      : versions.find((candidate) => candidate.version === preamble.version);
  if (!schema) {
    throw new Error(preamble.version === undefined
        ? `No compatible unversioned schema exists for table ${parsedPath.dbName}`
        : `No exact supported schema version ${preamble.version} exists for table ${parsedPath.dbName}`);
  }
  try {
    return { packedPath, parsed: parseDbTable(buffer, schema, { game: "wh3" }), isLoc: false };
  } catch (error) {
    throw new Error(`Invalid DB table ${packedPath}: ${error instanceof Error ? error.message : String(error)}`);
  }
};

export const makeRowFields = (schema: DBVersion, row: Record<string, unknown>, allowDefaults: boolean): Field[][] => {
  const knownNames = new Set(schema.fields.map((field) => field.name));
  const unknown = Object.keys(row).filter((key) => !knownNames.has(key));
  if (unknown.length > 0)
    throw new Error(`Unknown table field(s): ${unknown.join(", ")}`);
  return schema.fields.map((field) => fieldsFromJsonValue(field, row[field.name], allowDefaults));
};
