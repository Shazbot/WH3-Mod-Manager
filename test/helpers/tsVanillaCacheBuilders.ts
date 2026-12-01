import { DBVersion, Field, PackedFile, SchemaField } from "../../src/packFileTypes";
import { parseDBTablePath } from "../../src/utility/packFileHelpers";
import { normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";
import {
  isEncodableCellType,
  isStringCellType,
  readI64Cell,
  readNumericCell,
  readOptionalPresentByte,
  readStringCell,
} from "../../src/vanillaDbCache/cellFields";
import { buildFrontCodedBlock } from "../../src/vanillaDbCache/frontCodedBlock";
import { checksumBytes } from "../../src/vanillaDbCache/checksum";
import { isWellFormedUtf16 } from "../../src/vanillaCacheText";
import {
  VANILLA_DB_CACHE_DICTIONARY_PROBE_BYTES,
  type VanillaDbCacheColumnMeta,
  type VanillaDbCacheIdentity,
  type VanillaDbCacheTableMeta,
} from "../../src/vanillaDbCache/format";
import {
  assembleVanillaDbCacheBytes,
  createVanillaDbCacheMeta,
  type BuildVanillaDbCacheResult,
} from "../../src/vanillaDbCache/build";
import {
  getVanillaLocCacheSections,
  VANILLA_LOC_UNKNOWN_ROW_INDEX,
  writeVanillaLocCacheHeader,
  type VanillaLocCacheMeta,
} from "../../src/vanillaLocCache/format";
import { encodeDictionaryColumn, encodeI64Column, encodeNumericColumn } from "./tsColumnEncoders";

/**
 * TEST-ONLY TypeScript builders for the vanilla DB (WDBC) and LOC (WLCC) caches. Production builds both in
 * Rust (docs/NATIVE.md, M6). These generate hand-made reader fixtures (corrupted, odd-typed, legacy GUI
 * shaped) that the Rust builders cannot produce from a pack, and are the source of the frozen goldens in
 * test/fixtures/vanillaCacheGoldens.json. Not imported from src.
 */

const textEncoder = new TextEncoder();

/** Resolves the DBVersion a packed file's rows were parsed with, matching the legacy GUI reader. */
export type ResolveTableSchema = (packedFile: PackedFile) => DBVersion | undefined;

/** Parsed exact rows supplied by packCore, without copying or synthesizing source cell bytes. */
export type VanillaDbCacheBuildCell = readonly Field[];
export type VanillaDbCacheBuildRow = readonly VanillaDbCacheBuildCell[];

export interface VanillaDbCacheBuildTable {
  packedFilePath: string;
  schema: DBVersion;
  rows: readonly VanillaDbCacheBuildRow[];
  packedFileVersion?: number;
  guid?: string;
}

interface PendingColumn {
  name: string;
  fieldType: VanillaDbCacheColumnMeta["fieldType"];
  isKey: boolean;
  payload: Uint8Array;
  presentPayload?: Uint8Array;
}

/** Rows of cells, sliced out of the flat per-cell array the legacy GUI reader produces. */
const chunkIntoRows = (schemaFields: SchemaField[], columnCount: number): SchemaField[][] => {
  if (columnCount <= 0) return [];
  const rowCount = Math.floor(schemaFields.length / columnCount);
  const rows: SchemaField[][] = new Array(rowCount);
  for (let row = 0; row < rowCount; row++) {
    rows[row] = schemaFields.slice(row * columnCount, (row + 1) * columnCount);
  }
  return rows;
};

export const buildVanillaDbCache = (
  packedFiles: readonly PackedFile[],
  resolveTableSchema: ResolveTableSchema,
  identity: VanillaDbCacheIdentity,
): BuildVanillaDbCacheResult => {
  const skipped: BuildVanillaDbCacheResult["skipped"] = [];

  const tables: VanillaDbCacheBuildTable[] = [];
  for (const packedFile of packedFiles) {
    const dbVersion = resolveTableSchema(packedFile);
    if (!dbVersion) {
      skipped.push({ packedFilePath: packedFile.name, reason: "no schema" });
      continue;
    }
    if (!packedFile.schemaFields) {
      skipped.push({ packedFilePath: packedFile.name, reason: "not parsed" });
      continue;
    }
    tables.push({
      packedFilePath: packedFile.name,
      schema: dbVersion,
      rows: chunkIntoRows(packedFile.schemaFields, dbVersion.fields.length).map((row) =>
        row.map((cell) => cell.fields),
      ),
      packedFileVersion: packedFile.version,
      guid: packedFile.guid,
    });
  }

  // A cache built from the old GUI parser must never carry the exact-source proof that production
  // headless reuse requires, even if a caller passes a richer identity object.
  const legacyIdentity = { ...identity, sourceFormat: undefined, decoderRevision: undefined };
  const built = buildVanillaDbCacheFromTables(tables, legacyIdentity);
  return { ...built, skipped: [...skipped, ...built.skipped] };
};

/** Builds from rows already parsed by packCore's shared exact DB decoder. */
export const buildVanillaDbCacheFromTables = (
  inputTables: readonly VanillaDbCacheBuildTable[],
  identity: VanillaDbCacheIdentity,
): BuildVanillaDbCacheResult => {
  const skipped: BuildVanillaDbCacheResult["skipped"] = [];
  const normalizedPaths = new Set<string>();
  for (const table of inputTables) {
    const pathKey = normalizePackFilePathKey(table.packedFilePath);
    if (normalizedPaths.has(pathKey)) {
      throw new Error(`Duplicate normalized DB table path: ${table.packedFilePath}`);
    }
    normalizedPaths.add(pathKey);
  }

  // Every string is collected before any column is encoded: a column stores pool ids, an id is a rank
  // in the sorted pool, and a rank is only final once the pool holds everything.
  const poolValues = new Set<string>([""]);
  const parsedTables: Array<{
    packedFilePath: string;
    packedFileVersion?: number;
    guid?: string;
    dbVersion: DBVersion;
    rows: readonly VanillaDbCacheBuildRow[];
  }> = [];

  for (const table of inputTables) {
    const dbVersion = table.schema;
    const unsupported = dbVersion.fields.find((schemaField) => !isEncodableCellType(schemaField.field_type));
    if (unsupported) {
      skipped.push({
        packedFilePath: table.packedFilePath,
        reason: `unsupported field type ${unsupported.field_type}`,
      });
      continue;
    }

    if (table.rows.some((row) => row.length !== dbVersion.fields.length)) {
      skipped.push({ packedFilePath: table.packedFilePath, reason: "row does not match schema" });
      continue;
    }
    const rows = table.rows;
    const tableStrings: string[] = [];
    let malformedUtf16 = false;
    for (const row of rows) {
      for (let column = 0; column < dbVersion.fields.length; column++) {
        const fieldType = dbVersion.fields[column].field_type;
        if (isStringCellType(fieldType)) {
          const value = readStringCell(fieldType, [...row[column]]);
          if (!isWellFormedUtf16(value)) {
            malformedUtf16 = true;
            break;
          }
          tableStrings.push(value);
        }
      }
      if (malformedUtf16) break;
    }
    if (malformedUtf16) {
      skipped.push({ packedFilePath: table.packedFilePath, reason: "string contains an unpaired UTF-16 surrogate" });
      continue;
    }
    for (const value of tableStrings) poolValues.add(value);
    parsedTables.push({
      packedFilePath: table.packedFilePath,
      packedFileVersion: table.packedFileVersion,
      guid: table.guid,
      dbVersion,
      rows,
    });
  }

  const sortedPoolValues = Array.from(poolValues).sort();
  const pool = buildFrontCodedBlock(sortedPoolValues);
  const poolIdByValue = new Map(sortedPoolValues.map((value, rank) => [value, rank]));

  const poolCheckpointBytes = new Uint8Array(
    pool.checkpoints.buffer,
    pool.checkpoints.byteOffset,
    pool.checkpoints.byteLength,
  );

  // Offsets below are relative to the start of the payload, not the file. The reader adds the header
  // and metadata size, which it already knows - otherwise the offsets would depend on the length of
  // the JSON that contains them, and writing them would change it.
  const sections: Uint8Array[] = [pool.bytes, poolCheckpointBytes];
  let payloadCursor = pool.bytes.length + poolCheckpointBytes.length;

  const tables: VanillaDbCacheTableMeta[] = [];
  for (const { packedFilePath, packedFileVersion, guid, dbVersion, rows } of parsedTables) {
    const columns: PendingColumn[] = [];

    for (let column = 0; column < dbVersion.fields.length; column++) {
      const { name, field_type: fieldType, is_key: isKey } = dbVersion.fields[column];

      if (!isStringCellType(fieldType)) {
        if (fieldType === "I64") {
          columns.push({
            name,
            fieldType,
            isKey,
            payload: encodeI64Column(rows.map((row) => readI64Cell([...row[column]]))),
          });
        } else {
          const values = rows.map((row) => readNumericCell([...row[column]]));
          columns.push({ name, fieldType, isKey, payload: encodeNumericColumn(values) });
        }
        continue;
      }

      const poolIds = rows.map((row) => poolIdByValue.get(readStringCell(fieldType, [...row[column]]))!);
      const payload = encodeDictionaryColumn(poolIds);

      // The presence byte gets its own column: only the byte 1 makes a string present, and any other
      // value has to come back as itself rather than as "absent".
      const presentPayload =
        fieldType === "OptionalStringU8"
          ? encodeNumericColumn(rows.map((row) => readOptionalPresentByte([...row[column]])))
          : undefined;

      columns.push({ name, fieldType, isKey, payload, presentPayload });
    }

    const columnMetas: VanillaDbCacheColumnMeta[] = [];
    for (const column of columns) {
      const meta: VanillaDbCacheColumnMeta = {
        name: column.name,
        fieldType: column.fieldType,
        offset: payloadCursor,
        length: column.payload.length,
        checksum: checksumBytes(column.payload),
      };
      if (isStringCellType(column.fieldType)) {
        meta.probeChecksum = checksumBytes(column.payload.subarray(0, VANILLA_DB_CACHE_DICTIONARY_PROBE_BYTES));
      }
      // Set only when true, so the metadata says what readDBPackedFiles puts on the cell.
      if (column.isKey) meta.isKey = true;
      sections.push(column.payload);
      payloadCursor += column.payload.length;

      if (column.presentPayload) {
        meta.presentOffset = payloadCursor;
        meta.presentLength = column.presentPayload.length;
        meta.presentChecksum = checksumBytes(column.presentPayload);
        sections.push(column.presentPayload);
        payloadCursor += column.presentPayload.length;
      }
      columnMetas.push(meta);
    }

    tables.push({
      packedFilePath,
      dbName: parseDBTablePath(packedFilePath)?.dbName ?? packedFilePath,
      rowCount: rows.length,
      schemaVersion: dbVersion.version,
      packedFileVersion,
      guid,
      columns: columnMetas,
    });
  }

  const meta = createVanillaDbCacheMeta(identity, {
    payloadBytes: payloadCursor,
    pool: {
      offset: 0,
      length: pool.bytes.length,
      count: pool.count,
      checkpointsOffset: pool.bytes.length,
      checkpointsLength: poolCheckpointBytes.length,
      checksum: checksumBytes(pool.bytes),
      checkpointsChecksum: checksumBytes(poolCheckpointBytes),
      chunkChecksums: Array.from(pool.checkpoints, (chunkStart, chunkIndex) => {
        const chunkEnd = pool.checkpoints[chunkIndex + 1] ?? pool.bytes.length;
        return checksumBytes(pool.bytes.subarray(chunkStart, chunkEnd));
      }),
    },
    tables,
  });

  const bytes = assembleVanillaDbCacheBytes(meta, sections);
  return { bytes, meta, skipped };
};

/**
 * Encodes loc entries into the cache layout.
 *
 * Takes entries in pack order and applies last-wins, which is how a later pack has always shadowed
 * an earlier one. Sorting happens here rather than in the caller because ranks in the key block have
 * to agree with the value offsets, and keeping both in one place is what guarantees that.
 */
export type VanillaLocCacheEntry = readonly [key: string, value: string, sourceLabel?: string, rowIndex?: number];

export const buildVanillaLocCacheBytes = (entriesInPackOrder: Iterable<VanillaLocCacheEntry>) => {
  const byKey = new Map<string, { value: string; sourceLabel?: string; rowIndex?: number }>();
  for (const [key, value, sourceLabel, rowIndex] of entriesInPackOrder) {
    if (
      !isWellFormedUtf16(key) ||
      !isWellFormedUtf16(value) ||
      (sourceLabel !== undefined && !isWellFormedUtf16(sourceLabel))
    ) {
      throw new TypeError("Vanilla loc cache strings must contain well-formed UTF-16");
    }
    if (key !== "") byKey.set(key, { value, sourceLabel, rowIndex });
  }

  const keys = Array.from(byKey.keys()).sort();
  const keyBlock = buildFrontCodedBlock(keys);

  const sourceLabels = Array.from(
    new Set(keys.map((key) => byKey.get(key)?.sourceLabel).filter((source): source is string => !!source)),
  ).sort();
  const sourceBlock = buildFrontCodedBlock(sourceLabels);
  const sourceIdByLabel = new Map(sourceLabels.map((source, index) => [source, index]));
  const sourceIds = keys.map((key) => sourceIdByLabel.get(byKey.get(key)?.sourceLabel ?? "") ?? 0xffff);
  const rowIndices = keys.map((key) => {
    const rowIndex = byKey.get(key)?.rowIndex;
    if (rowIndex === undefined) return VANILLA_LOC_UNKNOWN_ROW_INDEX;
    if (!Number.isInteger(rowIndex) || rowIndex < 0 || rowIndex >= VANILLA_LOC_UNKNOWN_ROW_INDEX) {
      throw new RangeError(`Invalid vanilla loc source row index: ${rowIndex}`);
    }
    return rowIndex;
  });
  const encodedSourceBytes = sourceBlock.bytes;

  const encodedValues = keys.map((key) => textEncoder.encode(byKey.get(key)!.value));
  const valueBlobLength = encodedValues.reduce((total, value) => total + value.length, 0);

  const meta: VanillaLocCacheMeta = {
    count: keys.length,
    keyBytesLength: keyBlock.bytes.length,
    checkpointCount: keyBlock.checkpoints.length,
    valueBlobLength,
    sourceBytesLength: encodedSourceBytes.length,
    sourceCheckpointCount: sourceBlock.checkpoints.length,
    sourceCount: sourceLabels.length,
  };
  const sections = getVanillaLocCacheSections(meta);
  const bytes = new Uint8Array(sections.requiredSize);
  bytes.set(writeVanillaLocCacheHeader(meta), 0);
  bytes.set(keyBlock.bytes, sections.keyBytesOffset);

  const view = new DataView(bytes.buffer);
  for (let index = 0; index < keyBlock.checkpoints.length; index++) {
    view.setUint32(sections.checkpointsOffset + index * 4, keyBlock.checkpoints[index], true);
  }

  let valueCursor = 0;
  for (let rank = 0; rank < encodedValues.length; rank++) {
    view.setUint32(sections.valueOffsetsOffset + rank * 4, valueCursor, true);
    bytes.set(encodedValues[rank], sections.valueBlobOffset + valueCursor);
    valueCursor += encodedValues[rank].length;
  }
  view.setUint32(sections.valueOffsetsOffset + encodedValues.length * 4, valueCursor, true);

  bytes.set(encodedSourceBytes, sections.sourceBytesOffset);
  for (let index = 0; index < sourceBlock.checkpoints.length; index++) {
    view.setUint32(sections.sourceCheckpointsOffset + index * 4, sourceBlock.checkpoints[index], true);
  }
  for (let index = 0; index < sourceIds.length; index++) {
    view.setUint16(sections.sourceIdsOffset + index * 2, sourceIds[index], true);
  }
  for (let index = 0; index < rowIndices.length; index++) {
    view.setUint32(sections.rowIndicesOffset + index * 4, rowIndices[index], true);
  }

  return bytes;
};
