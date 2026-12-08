// No electron import: shared by the Electron main process and the headless CLI/MCP.
import * as fs from "node:fs";
import * as nodePath from "node:path";
import { createRequire } from "node:module";
import type { CorePack } from "../packCore/types";

export type NativeMode = "off" | "on";

export interface NativePackAdditionInput {
  name: string;
  bytes: Buffer;
  isCompressed: boolean;
  fileNameHash?: number | null;
}

export interface NativePackWriteOptions {
  replaceDuplicates?: boolean | null;
  removedFileNames?: string[] | null;
  dependencyPacks?: string[] | null;
  packType?: "mod" | "movie" | null;
  maxIndexBytes?: number | null;
}

export interface NativeCancelToken {
  cancel(): void;
  readonly cancelled: boolean;
}

/** The Rust backend (F1). Mirrors `NativeBackend` in whmm-node; `command` rejects with the JSON of `CommandError`. */
export interface NativeBackendHandle {
  command(name: string, argsJson: string, requestId?: string | null): Promise<string>;
  commandWithBuffers(
    name: string,
    argsJson: string,
    buffers: Uint8Array[],
    requestId?: string | null,
  ): Promise<{ json: string; buffers: Uint8Array[] }>;
  cancel(requestId: string): void;
  commandNames(): string[];
  /** Drops the models and open readers; the backend stays usable. For tests and benchmarks. */
  releaseMemory?(): void;
}

export interface NativeBackendClass {
  new (
    onEvent: (name: string, payloadJson: string) => void,
    onLog: (level: string, target: string, message: string) => void,
  ): NativeBackendHandle;
}

export interface NativeDataLinkOutcome {
  ok: boolean;
  reason?: string | null;
  code?: string | null;
  message?: string | null;
}

export interface NativeGameLogReadTailResult {
  text: string;
  offset: number;
}

/** Rust-owned read-only pack handle (M2). Mirrors `NativePackReader` in whmm-node. */
export interface NativePackReaderHandle {
  readonly entryCount: number;
  readonly fileSize: number;
  toCorePack(): CorePack;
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

export interface NativeBenchJob {
  id: number;
  offset: number;
  length: number;
  codecs: "LZ4" | "LZ4+ZSTD";
}

export interface NativeBenchOptions {
  threads?: number;
  byteBudget?: number;
  zstdLevel: number;
}

export interface NativeBenchOutcome {
  /** Codec frame length without the 4 byte pack header. */
  compressedLen?: number;
  error?: string;
}

export interface NativeBenchResult {
  id: number;
  readError?: string;
  lz4?: NativeBenchOutcome;
  zstd?: NativeBenchOutcome;
}

export interface NativePackReaderClass {
  open(path: string, game: string, maxIndexBytes?: number): NativePackReaderHandle;
  openAsync(path: string, game: string, maxIndexBytes?: number): Promise<NativePackReaderHandle>;
}

/** Rust-owned schema (M4). Mirrors `NativeSchema` in whmm-node. */
export interface NativeSchemaHandle {
  tableNames(): string[];
  versions(table: string): number[] | null;
  selectVersion(table: string, version?: number | null): number | null;
}

export interface NativeVanillaDbBuildResult {
  /** `VanillaDbCacheMeta` without the identity fields. */
  metaJson: string;
  payload: Buffer;
  skipped: Array<{ packedFilePath: string; reason: string }>;
  tableCount: number;
}

export interface NativeXmlFileInput {
  kind: string;
  text: string;
}
export type NativeLuaCheckResult = { ok: true } | { ok: false; line: number; col: number; message: string };

export interface NativeXmlCheckResult {
  values?: string[];
  error?: { code: string; msg: string; line: number; col?: number };
}

/** Shape of the TS `RemoveFactionsFromStartposReport` (`removeFactions` result plus `keptRegionOwners`). */
export interface NativeRemoveFactionsReport {
  requested: string[];
  removedKeys: string[];
  absentKeys: string[];
  factionsBefore: number;
  factionsAfter: number;
  charactersRemoved: number;
  mobilesRemoved: number;
  unitsRemoved: number;
  postsRemoved: number;
  mobileDependents: { beliefsRemoved: number; mapsRemoved: number };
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

export interface NativeEsfRoundTrip {
  wasCompressed: boolean;
  recordCount: number;
  innerBytes: number;
  outerBytes: number;
}

export interface NativeBinding {
  nativeVersion(): string;
  /** Main-process-only async tail read. Bypasses the generic backend JSON result envelope. */
  gameLogReadTail(pathUnits: number[], offset: number): Promise<NativeGameLogReadTailResult>;
  echoBuffer(buf: Buffer): Buffer;
  sleepTask(ms: number, token: NativeCancelToken): Promise<boolean>;
  panicForTest(): string;
  decompressPackedPayloadSync(buf: Buffer, maxOutputBytes: number): Buffer;
  decompressPackedPayloadAsync(buf: Buffer, maxOutputBytes: number): Promise<Buffer>;
  compressPayload(buf: Buffer, codec: "LZ4" | "ZSTD", zstdLevel: number): Promise<Buffer>;
  zstdCompress(buf: Buffer, level: number): Promise<Buffer>;
  zstdDecompress(buf: Buffer): Promise<Buffer>;
  benchmarkCompressionRanges(
    packPath: string,
    jobs: NativeBenchJob[],
    options: NativeBenchOptions,
    onProgress?: (completed: number, total: number, lastJobId: number) => void,
    token?: NativeCancelToken,
  ): Promise<NativeBenchResult[]>;
  NativeSchema: {
    load(path: string): NativeSchemaHandle;
    fromJson(json: string): NativeSchemaHandle;
  };
  buildVanillaDbCacheNative(
    dbPackPath: string,
    game: string,
    orderedEntries: Array<{ index: number; name: string; dbName: string }>,
    schema: NativeSchemaHandle,
    threads?: number,
    token?: NativeCancelToken,
  ): Promise<NativeVanillaDbBuildResult>;
  buildVanillaLocCacheNative(
    game: string,
    packs: Array<{ path: string; entries: string[] }>,
    threads?: number,
    token?: NativeCancelToken,
  ): Promise<{ bytes: Buffer; count: number }>;
  parseDbTableJson(buf: Buffer, schemaJson: string): string;
  parseDbTableWithSchemaJson(
    buf: Buffer,
    schema: NativeSchemaHandle,
    table: string,
    version?: number | null,
    label?: string | null,
  ): string;
  parseDbTableGuiPartialJson(
    buf: Buffer,
    schema: NativeSchemaHandle,
    table: string,
    label?: string | null,
  ): Promise<string>;
  parseLocTableJson(buf: Buffer): string;
  parseLocTableGuiPartialJson(buf: Buffer): Promise<string>;
  rewriteDbTableNative(buf: Buffer, schemaJson: string, patchesJson: string): Buffer;
  rewriteDbTableWithSchema(
    buf: Buffer,
    schema: NativeSchemaHandle,
    table: string,
    version: number | null | undefined,
    patchesJson: string,
  ): Buffer;
  rewriteLocTableNative(buf: Buffer, patchesJson: string): Buffer;
  countDbTableCellsWithSchema(buf: Buffer, schema: NativeSchemaHandle, table: string): number;
  encodeDbTableNative(tableJson: string): Buffer;
  encodeLocTableNative(tableJson: string): Buffer;
  reencodeDbTableGuiNative(buf: Buffer, schemaJson: string): Buffer;
  reencodeLocTableGuiNative(buf: Buffer): Buffer;
  rewritePackNative(
    outputPath: string,
    sourcePackPath: string,
    game: string,
    additions: NativePackAdditionInput[],
    options?: NativePackWriteOptions | null,
  ): void;
  writePackNative(
    path: string,
    game: string,
    sourcePackPath: string | null | undefined,
    additions: NativePackAdditionInput[],
    options?: NativePackWriteOptions | null,
  ): void;
  /** Synchronous on purpose (C3); `ok:false` with `reason` is a refusal, with `code`/`message` the unlink failed. */
  removeDataLinkPointingAt(dataFolderUnits: number[], deletedPackPathUnits: number[]): NativeDataLinkOutcome;
  checkXmlFiles(files: NativeXmlFileInput[]): NativeXmlCheckResult[];
  checkLuaFiles(texts: string[]): NativeLuaCheckResult[];
  removeFactionsFromStartposFile(
    inputPath: string,
    outputPath: string,
    keys: string[],
    options: { keepRegionOwners: boolean; transfers?: Record<string, string> },
  ): Promise<NativeRemoveFactionsReport>;
  roundTripEsfFile(inputPath: string, innerOutputPath: string, outerOutputPath: string): Promise<NativeEsfRoundTrip>;
  readCampaignStateFile(path: string, resourceBySlotTemplateJson?: string | null): Promise<string>;
  applyCampaignEditsFile(inputPath: string, outputPath: string, editsJson: string): Promise<string>;
  CancelToken: new () => NativeCancelToken;
  NativePackReader: NativePackReaderClass;
  NativeBackend: NativeBackendClass;
}

// Same rule as native/whmm-node-pkg/platform.cjs: whmm_node.<platform>-<arch>-<abi>.node.
const NATIVE_ABI: Record<string, string | undefined> = {
  win32: "msvc",
  linux: "gnu",
};
const NATIVE_ABI_NAME = NATIVE_ABI[process.platform];
const FILE_NAME = NATIVE_ABI_NAME ? `whmm_node.${process.platform}-${process.arch}-${NATIVE_ABI_NAME}.node` : undefined;

declare const __non_webpack_require__: NodeJS.Require | undefined;

// Not written as `process.env.X`: the vitest transform inlines that form, which would freeze the mode.
const env = process.env;

export const getNativeMode = (): NativeMode => {
  const value = env.WHMM_NATIVE?.trim().toLowerCase();
  return value === "off" ? value : "on";
};

/** `WHMM_NATIVE_THREADS`: worker threads for the Rust compression benchmark; unset means the Rust default. */
export const getNativeBenchThreads = (): number | undefined => {
  const value = Number.parseInt(env.WHMM_NATIVE_THREADS ?? "", 10);
  return Number.isInteger(value) && value > 0 ? value : undefined;
};

export const getNativeCandidates = (): string[] => {
  const configured = env.WHMM_NATIVE_PATH?.trim();
  const file = FILE_NAME;
  return [
    configured,
    // Next to the bundle: .webpack/main/native, headless/cli/native
    file && nodePath.join(__dirname, "native", file),
    // Packaged CLI (headless/native) and dist/native, one level above the bundle
    file && nodePath.join(__dirname, "..", "native", file),
    // Development: repo checkout (src/native -> repo root, or dist/cli -> repo root)
    file && nodePath.join(__dirname, "..", "..", "native", "whmm-node-pkg", file),
    file && nodePath.join(process.cwd(), "native", "whmm-node-pkg", file),
  ].filter((candidate): candidate is string => !!candidate);
};

const loadModule = (file: string): unknown => {
  // Must not be bundled by webpack/esbuild.
  const req: NodeJS.Require =
    typeof __non_webpack_require__ === "function" ? __non_webpack_require__ : createRequire(__filename);
  return req(file);
};

let memo: { binding: NativeBinding | undefined; reason?: string; path?: string } | undefined;

const load = () => {
  if (memo) return memo;
  if (getNativeMode() === "off")
    return (memo = {
      binding: undefined,
      reason: "disabled by WHMM_NATIVE=off",
    });
  const candidates = getNativeCandidates();
  if (!candidates.length) {
    const reason = `no native addon is built for ${process.platform}-${process.arch}`;
    console.warn(`[native] unavailable: ${reason}`);
    return (memo = { binding: undefined, reason });
  }
  const found = candidates.find((candidate) => fs.existsSync(candidate));
  if (!found) {
    const reason = `binary not found (checked ${candidates.join(" | ")})`;
    console.warn(`[native] unavailable: ${reason}`);
    return (memo = { binding: undefined, reason });
  }
  try {
    return (memo = {
      binding: loadModule(found) as NativeBinding,
      path: found,
    });
  } catch (error) {
    const reason = `failed to load ${found}: ${error instanceof Error ? error.message : String(error)}`;
    console.warn(`[native] unavailable: ${reason}`);
    return (memo = { binding: undefined, reason });
  }
};

/** Memoised. undefined means the addon is unavailable (slices that still have a TypeScript fallback use it then). */
export const getNativeBinding = (): NativeBinding | undefined => load().binding;

export const getNativeUnavailableReason = (): string | undefined => load().reason;

/**
 * For slices without a TypeScript fallback: the binding, or an error naming the feature and why the addon is missing
 * (including `WHMM_NATIVE=off`).
 */
export const requireNativeBinding = (feature: string): NativeBinding => {
  const binding = load().binding;
  if (binding) return binding;
  throw new Error(
    `${feature} needs the WHMM native addon, which is unavailable: ${load().reason ?? "unknown reason"}. Run yarn build:native.`,
  );
};
export const getNativePath = (): string | undefined => load().path;

/** Test hook. */
export const resetNativeBindingForTests = (): void => {
  memo = undefined;
};
