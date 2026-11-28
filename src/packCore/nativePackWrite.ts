// Typed wrappers over the Rust pack writer and from-scratch DB/LOC encoders (S4a). Main/tooling only; no production
// caller yet. They are the parity surface against `rewritePackFromIndex` / `serializePackFileDataToBuffer`.
import type { DBVersion } from "../packFileTypes";
import {
  getNativeBinding,
  type NativePackAdditionInput,
  type NativePackWriteOptions,
} from "../native/loader";
import type { NativeCellValue } from "./nativeDbCodec";
import type { PackGame } from "./gameContext";

export type { NativePackAdditionInput, NativePackWriteOptions };

const schemaJson = (schema: DBVersion) => ({
  version: schema.version,
  fields: schema.fields.map(({ name, field_type, is_key }) => ({ name, field_type, is_key })),
});

export interface NativeDbEncodeInput {
  schema: DBVersion;
  /** One array of cell values per row (the patch value encodings). */
  rows: NativeCellValue[][];
  /** Verbatim bytes before the row count; wins over guid/version/tableFlag. */
  preamble?: Buffer;
  guid?: string;
  version?: number;
  tableFlag?: number;
}

/** From-scratch DB table; `undefined` without a binding. */
export const encodeDbTableNative = (input: NativeDbEncodeInput): Buffer | undefined =>
  getNativeBinding()?.encodeDbTableNative(
    JSON.stringify({
      schema: schemaJson(input.schema),
      rows: input.rows,
      ...(input.preamble ? { preamble: input.preamble.toString("base64") } : {}),
      ...(input.guid === undefined ? {} : { guid: input.guid }),
      ...(input.version === undefined ? {} : { version: input.version }),
      ...(input.tableFlag === undefined ? {} : { tableFlag: input.tableFlag }),
    }),
  );

/** From-scratch LOC table from `[key, text, tooltip]` rows. */
export const encodeLocTableNative = (rows: NativeCellValue[][]): Buffer | undefined =>
  getNativeBinding()?.encodeLocTableNative(JSON.stringify({ rows }));

/** GUI parse then GUI serialize in Rust (parity hook). */
export const reencodeDbTableGuiNative = (buffer: Buffer, schema: DBVersion): Buffer | undefined =>
  getNativeBinding()?.reencodeDbTableGuiNative(buffer, JSON.stringify(schemaJson(schema)));

export const reencodeLocTableGuiNative = (buffer: Buffer): Buffer | undefined =>
  getNativeBinding()?.reencodeLocTableGuiNative(buffer);

/** `rewritePackFromIndex` in Rust: writes `outputPath` directly. Returns false without a binding. */
export const rewritePackNative = (
  outputPath: string,
  sourcePackPath: string,
  game: PackGame,
  additions: readonly NativePackAdditionInput[],
  options?: NativePackWriteOptions,
): boolean => {
  const binding = getNativeBinding();
  if (!binding) return false;
  binding.rewritePackNative(outputPath, sourcePackPath, game, [...additions], options ?? null);
  return true;
};

/** `writePack` (GUI save) in Rust. Returns false without a binding. */
export const writePackNative = (
  path: string,
  game: PackGame,
  sourcePackPath: string | undefined,
  additions: readonly NativePackAdditionInput[],
  options?: NativePackWriteOptions,
): boolean => {
  const binding = getNativeBinding();
  if (!binding) return false;
  binding.writePackNative(path, game, sourcePackPath, [...additions], options ?? null);
  return true;
};
