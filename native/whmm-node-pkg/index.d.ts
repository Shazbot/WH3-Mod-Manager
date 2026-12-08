export class CancelToken {
  constructor();
  cancel(): void;
  get cancelled(): boolean;
}
export function nativeVersion(): string;
export function echoBuffer(buf: Buffer): Buffer;
export function sleepTask(ms: number, token: CancelToken): Promise<boolean>;
/** Test hook: always throws a JS error from a Rust panic. */
export function panicForTest(): string;
export function decompressPackedPayloadSync(buf: Buffer, maxOutputBytes: number): Buffer;
export function decompressPackedPayloadAsync(buf: Buffer, maxOutputBytes: number): Promise<Buffer>;
/** M8: frame identical to the former npm LZ4 / zstd packages output, round trip verified. Rejects with `WHMM_ROUND_TRIP_MISMATCH` on mismatch. */
export function compressPayload(buf: Buffer, codec: "LZ4" | "ZSTD", zstdLevel: number): Promise<Buffer>;
/** One zstd frame, byte-identical to the former the npm zstd package `compress(buf, level)` (libzstd 1.5.6). */
export function zstdCompress(buf: Buffer, level: number): Promise<Buffer>;
/** Decodes every frame (no content size, concatenated frames); truncated input returns the partial output. */
export function zstdDecompress(buf: Buffer): Promise<Buffer>;
/** Read-only pack handle (M2). Throws `Pack reader is closed for <path>` after `close()`. */
export class NativePackReader {
  static open(path: string, game: string, maxIndexBytes?: number): NativePackReader;
  static openAsync(path: string, game: string, maxIndexBytes?: number): Promise<NativePackReader>;
  get entryCount(): number;
  get fileSize(): number;
  /** Plain object shaped like the TypeScript `CorePack` (see src/packCore/types.ts). */
  toCorePack(): object;
  /** Compact index metadata, built on the async worker pool. */
  metadataBufferAsync(): Promise<Buffer>;
  readRaw(index: number): Buffer;
  readPayload(index: number, maxLogicalPayloadBytes?: number): Promise<Buffer>;
  readPayloadAt(
    name: string,
    startPos: number,
    fileSize: number,
    isCompressed: boolean,
    maxLogicalPayloadBytes?: number,
  ): Promise<Buffer>;
  close(): void;
}
export interface BenchJobInput {
  id: number;
  offset: number;
  length: number;
  codecs: "LZ4" | "LZ4+ZSTD";
}
export interface BenchOptionsInput {
  threads?: number;
  byteBudget?: number;
  zstdLevel: number;
}
export interface CodecBenchOutcome {
  /** Codec frame length, without the 4 byte pack header. */
  compressedLen?: number;
  error?: string;
}
export interface BenchJobOutput {
  id: number;
  readError?: string;
  lz4?: CodecBenchOutcome;
  zstd?: CodecBenchOutcome;
}
/** Parallel codec benchmark of byte ranges (M3). Rejects (`Compression benchmark canceled`) when `token` is cancelled. */
export function benchmarkCompressionRanges(
  packPath: string,
  jobs: BenchJobInput[],
  options: BenchOptionsInput,
  onProgress?: (completed: number, total: number, lastJobId: number) => void,
  token?: CancelToken,
): Promise<BenchJobOutput[]>;
/** Schema owned by Rust (M4), loaded from `schema_<game>.json.zst`. */
export class NativeSchema {
  static load(path: string): NativeSchema;
  /** Schema from raw (uncompressed) JSON. */
  static fromJson(json: string): NativeSchema;
  tableNames(): string[];
  /** Version numbers, newest first; null for an unknown table. */
  versions(table: string): number[] | null;
  /** `loadPackedTable` selection: exact `version`, or the version 0 entry when omitted. null when none. */
  selectVersion(table: string, version?: number | null): number | null;
}
/** Returns a JSON string shaped like TS `ParsedDbTable` (see docs/NATIVE.md for the value encodings). */
export function parseDbTableJson(buf: Buffer, schemaJson: string): string;
export function parseDbTableWithSchemaJson(
  buf: Buffer,
  schema: NativeSchema,
  table: string,
  version?: number | null,
  label?: string | null,
): string;
/** Async GUI partial parse; keeps complete rows, partial raw cells, and the first parse failure. */
export function parseDbTableGuiPartialJson(
  buf: Buffer,
  schema: NativeSchema,
  table: string,
  label?: string | null,
): Promise<string>;
export function parseLocTableJson(buf: Buffer): string;
/** Async GUI partial LOC parse; keeps complete rows, partial raw cells, and the first parse failure. */
export function parseLocTableGuiPartialJson(buf: Buffer): Promise<string>;
/** `patchesJson` is `JSON.stringify([{ rowIndex, fieldIndex, value }])`. */
export function rewriteDbTableNative(buf: Buffer, schemaJson: string, patchesJson: string): Buffer;
export function rewriteDbTableWithSchema(
  buf: Buffer,
  schema: NativeSchema,
  table: string,
  version: number | null | undefined,
  patchesJson: string,
): Buffer;
export function rewriteLocTableNative(buf: Buffer, patchesJson: string): Buffer;
/** S4a: from-scratch DB table from `{ schema, rows, preamble?, guid?, version?, tableFlag? }` JSON. */
export function encodeDbTableNative(tableJson: string): Buffer;
/** S4a: from-scratch LOC table from `{ rows: [[key, text, tooltip]] }` JSON. */
export function encodeLocTableNative(tableJson: string): Buffer;
/** S4a parity hook: GUI parse (Latin-1 fallback) then GUI serialize. */
export function reencodeDbTableGuiNative(buf: Buffer, schemaJson: string): Buffer;
export function reencodeLocTableGuiNative(buf: Buffer): Buffer;
export interface PackAdditionInput {
  name: string;
  bytes: Buffer;
  isCompressed: boolean;
  fileNameHash?: number | null;
}
export interface PackWriteOptionsInput {
  replaceDuplicates?: boolean | null;
  removedFileNames?: string[] | null;
  dependencyPacks?: string[] | null;
  /** "mod" or "movie". */
  packType?: string | null;
  maxIndexBytes?: number | null;
}
/** `rewritePackFromIndex`: writes `outputPath` directly. */
export function rewritePackNative(
  outputPath: string,
  sourcePackPath: string,
  game: string,
  additions: PackAdditionInput[],
  options?: PackWriteOptionsInput | null,
): void;
/** `writePack` (GUI save): new sorted pack, or temp file + rename append when `sourcePackPath` is set. */
export function writePackNative(
  path: string,
  game: string,
  sourcePackPath: string | null | undefined,
  additions: PackAdditionInput[],
  options?: PackWriteOptionsInput | null,
): void;
/** Benchmark hook: parse in Rust and return only the cell count. */
export function countDbTableCellsWithSchema(buf: Buffer, schema: NativeSchema, table: string): number;
/** Vanilla DB cache (M6): one db.pack entry, already ordered by TypeScript (ICU collation). */
export interface VanillaDbEntryInput {
  /** Index into the pack's entries. */
  index: number;
  name: string;
  /** `parseDBTablePath(name).dbName`. */
  dbName: string;
}
export interface VanillaDbBuildOutput {
  /** `{ payloadBytes, pool, tables }`: `VanillaDbCacheMeta` without the identity fields. */
  metaJson: string;
  /** Everything after the gzipped metadata block (pool, checkpoints, columns). */
  payload: Buffer;
  skipped: Array<{ packedFilePath: string; reason: string }>;
  tableCount: number;
}
/** Rejects with `Vanilla DB cache build canceled` when `token` is cancelled. */
export function buildVanillaDbCacheNative(
  dbPackPath: string,
  game: string,
  orderedEntries: VanillaDbEntryInput[],
  schema: NativeSchema,
  threads?: number,
  token?: CancelToken,
): Promise<VanillaDbBuildOutput>;
export interface VanillaLocPackInput {
  path: string;
  /** Loc entry names in read order. */
  entries: string[];
}
/** Builds the whole `WLCC` file. Rejects with `Vanilla loc cache build canceled` when `token` is cancelled. */
export function buildVanillaLocCacheNative(
  game: string,
  packs: VanillaLocPackInput[],
  threads?: number,
  token?: CancelToken,
): Promise<{ bytes: Buffer; count: number }>;
export interface XmlFileInput {
  /** `vmd`, `wsmodel`, `material` or `xml`. */
  kind: string;
  text: string;
}
export interface XmlCheckError {
  code: string;
  msg: string;
  line: number;
  col?: number;
}
export interface XmlCheckOutput {
  values?: string[];
  error?: XmlCheckError;
}
/** Port of the parsing/validation in `appendToFileChecksRegistry` (fast-xml-parser 4.5.7). Parallel; sync. */
export function checkXmlFiles(files: XmlFileInput[]): XmlCheckOutput[];
/** Lua 5.2 syntax verdict. `line` is 1-based, `col` 0-based UTF-16 units (luaparse convention); `message` has no `[line:col]` prefix. */
export type LuaCheckOutput = { ok: true } | { ok: false; line: number; col: number; message: string };
/** Lua 5.2 syntax check (full_moon) of each text, in parallel; sync. Not used by production code yet (S1a). */
export function checkLuaFiles(texts: string[]): LuaCheckOutput[];
export interface EsfMobileDependentsReport {
  beliefsRemoved: number;
  mapsRemoved: number;
}
/** Report of `removeFactionsFromStartposFile`: the fields of the TS `RemoveFactionsFromStartposReport`. */
export interface EsfRemoveFactionsReport {
  requested: string[];
  removedKeys: string[];
  absentKeys: string[];
  factionsBefore: number;
  factionsAfter: number;
  charactersRemoved: number;
  mobilesRemoved: number;
  unitsRemoved: number;
  postsRemoved: number;
  mobileDependents: EsfMobileDependentsReport;
  relationshipsRemoved: number;
  pairsRemoved: number;
  indexedLists: Record<string, number>;
  factionIdFieldsRemapped: number;
  stancesRemoved: number;
  managersRemoved: number;
  inactiveTargetsWithoutManager: number[];
  historicalMapsRemoved: number;
  beliefsRemoved: number;
  familyRemoved: number;
  namesRemoved: number;
  componentsRemoved: number;
  mobileReferencesRemoved: number;
  dependentReferencesRemoved: number;
  ownershipRowsRemoved: number;
  regionReferencesTransferred: number;
  regionOwnerIdsRemapped: number;
  provinceOwnerIdsRemapped: number;
  factionKeyedRows: { removed: number; remapped: number };
  caiSettlementReferences: {
    ownersRemapped: number;
    garrisonReferencesCleared: number;
    regionGroupArraysRemapped: number;
  };
  caiMilitaryForceBuildingSlotsRemoved: number;
  caiTechnologiesRemoved: number;
  transfers: Record<string, string>;
  keptRegionOwners: string[];
}
/**
 * `removeFactionsFromStartpos` (M9): reads `inputPath`, writes `outputPath`, no large buffer crosses into JS.
 * Rejects with the TypeScript error text. `transfers` is read in JavaScript key order.
 */
export function removeFactionsFromStartposFile(
  inputPath: string,
  outputPath: string,
  keys: string[],
  options: { keepRegionOwners: boolean; transfers?: Record<string, string> },
): Promise<EsfRemoveFactionsReport>;
export interface EsfRoundTripResult {
  wasCompressed: boolean;
  recordCount: number;
  innerBytes: number;
  outerBytes: number;
}
/** Test hook: open, rebuild the tree unchanged, write the inner file and the repacked outer file. */
export function roundTripEsfFile(
  inputPath: string,
  innerOutputPath: string,
  outerOutputPath: string,
): Promise<EsfRoundTripResult>;
/**
 * `extractCampaignState` (M10): reads a campaign save or startpos and resolves with the state
 * (`{ campaignKey, regions, faction_to_chars, warnings }`) as JSON text. `resourceBySlotTemplateJson` is the JSON of the
 * worker's slot template -> resource map; omit it when unavailable (the state then carries the matching warning).
 */
export function readCampaignStateFile(path: string, resourceBySlotTemplateJson?: string | null): Promise<string>;
/**
 * `applyCampaignEdits` (M10): reads `inputPath`, applies the `CampaignEdits` JSON, verifies, repacks and writes
 * `outputPath` (the unchanged input when no edit applied). Resolves with `{"applied":[...],"skipped":[...]}` as JSON text.
 */
export function applyCampaignEditsFile(inputPath: string, outputPath: string, editsJson: string): Promise<string>;
/**
 * The Rust backend (F1, `whmm-backend`). `onEvent` and `onLog` are weak, non-blocking callbacks. `command` resolves
 * with the result JSON and rejects with an Error whose message is the JSON of `{ code, message }`.
 */
export class NativeBackend {
  constructor(
    onEvent: (name: string, payloadJson: string) => void,
    onLog: (level: string, target: string, message: string) => void,
  );
  command(name: string, argsJson: string, requestId?: string | null): Promise<string>;
  commandWithBuffers(
    name: string,
    argsJson: string,
    buffers: Uint8Array[],
    requestId?: string | null,
  ): Promise<{ json: string; buffers: Uint8Array[] }>;
  cancel(requestId: string): void;
  commandNames(): string[];
}
