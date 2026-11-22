import { parseDbTable, readDbTablePreamble, readPayload, type CorePack, type CorePackEntry } from "../packCore";
import type { PackGame } from "../packCore";
import type { NativeBinding, NativeCancelToken, NativeMode, NativeSchemaHandle } from "../native/loader";
import type { DBVersion } from "../packFileTypes";
import { parseDBTablePath, resolveParsedDBVersion } from "../utility/packFileHelpers";
import { collator } from "../utility/packFileSorting";
import {
  assembleVanillaDbCacheBytes,
  buildVanillaDbCacheFromTables,
  createVanillaDbCacheMeta,
  type BuildVanillaDbCacheResult,
  type VanillaDbCacheBuildTable,
} from "./build";
import { isEncodableCellType } from "./cellFields";
import type { VanillaDbCacheIdentity, VanillaDbCacheMeta } from "./format";

/**
 * The exact-source build of the vanilla DB cache: db.pack entries in, cache file bytes out. It has a
 * TypeScript implementation (the reference) and a Rust one that returns the content while TypeScript
 * keeps the framing (the gzipped metadata block and header) and the collation order.
 */

export type VanillaDbSkipped = BuildVanillaDbCacheResult["skipped"];

/** Table files of the pack in the order the cache stores them (ICU collation, so it stays in TypeScript). */
export const selectVanillaDbTableEntries = (pack: CorePack): CorePackEntry[] =>
  pack.entries
    .filter((entry) => parseDBTablePath(entry.name) != undefined)
    .sort((first, second) => collator.compare(first.name, second.name));

export interface ExactBuildInput {
  game: PackGame;
  dbPackPath: string;
  pack: CorePack;
  /** From `selectVanillaDbTableEntries`. */
  entries: readonly CorePackEntry[];
  identity: VanillaDbCacheIdentity;
}

/** Undefined when `isCurrent` turned false part way. `onParsed` runs once the tables are decoded. */
export const buildVanillaDbCacheExactTs = async (
  input: ExactBuildInput & { dbVersionsForGame: Record<string, DBVersion[]> },
  isCurrent: () => boolean = () => true,
  onParsed?: () => void,
): Promise<BuildVanillaDbCacheResult | undefined> => {
  const { game, pack, entries, identity, dbVersionsForGame } = input;
  const tables: VanillaDbCacheBuildTable[] = [];
  const skippedDuringParse: VanillaDbSkipped = [];
  for (const entry of entries) {
    if (!isCurrent()) return undefined;
    const parsedPath = parseDBTablePath(entry.name);
    if (!parsedPath) continue;
    try {
      const payload = await readPayload(pack, entry, { game });
      if (!isCurrent()) return undefined;
      const preamble = readDbTablePreamble(payload);
      const schema = resolveParsedDBVersion(preamble.version, dbVersionsForGame[parsedPath.dbName]);
      if (!schema) {
        skippedDuringParse.push({ packedFilePath: entry.name, reason: "no matching schema" });
        continue;
      }
      const unsupported = schema.fields.find((field) => !isEncodableCellType(field.field_type));
      if (unsupported) {
        skippedDuringParse.push({
          packedFilePath: entry.name,
          reason: `unsupported field type ${unsupported.field_type}`,
        });
        continue;
      }
      const parsed = parseDbTable(payload, schema, { game });
      tables.push({
        packedFilePath: entry.name,
        schema: parsed.schema,
        rows: parsed.rows.map((row) => row.cells.map((cell) => cell.fields)),
        packedFileVersion: parsed.preamble.version,
        guid: parsed.preamble.guid,
      });
    } catch (error) {
      skippedDuringParse.push({
        packedFilePath: entry.name,
        reason: error instanceof Error ? `parse failed: ${error.message}` : "parse failed",
      });
    }
  }
  if (!isCurrent()) return undefined;

  onParsed?.();
  const built = buildVanillaDbCacheFromTables(tables, identity);
  return { ...built, skipped: [...skippedDuringParse, ...built.skipped] };
};

/**
 * Rust does the pack reads, table decoding and column encoding. `token` is cancelled by the caller;
 * a cancelled build rejects. `onParsed` runs when Rust returns, before the framing.
 */
export const buildVanillaDbCacheExactNative = async (
  binding: Pick<NativeBinding, "buildVanillaDbCacheNative">,
  input: ExactBuildInput & { nativeSchema: NativeSchemaHandle },
  token?: NativeCancelToken,
  onParsed?: () => void,
): Promise<BuildVanillaDbCacheResult> => {
  const { game, dbPackPath, pack, entries, identity, nativeSchema } = input;
  const indexByEntry = new Map<CorePackEntry, number>();
  pack.entries.forEach((entry, index) => indexByEntry.set(entry, index));
  const result = await binding.buildVanillaDbCacheNative(
    dbPackPath,
    game,
    entries.map((entry) => ({
      index: indexByEntry.get(entry) as number,
      name: entry.name,
      dbName: parseDBTablePath(entry.name)?.dbName ?? entry.name,
    })),
    nativeSchema,
    undefined,
    token,
  );
  onParsed?.();
  const built = JSON.parse(result.metaJson) as Pick<VanillaDbCacheMeta, "payloadBytes" | "pool" | "tables">;
  const meta = createVanillaDbCacheMeta(identity, built);
  return { bytes: assembleVanillaDbCacheBytes(meta, [result.payload]), meta, skipped: result.skipped };
};

export interface ExactBuildRuntime {
  /** Cheap check between tables: false when the build was superseded. */
  isCurrent(): boolean;
  /** Checked after parsing, and polled while Rust runs: false when db.pack or the schema changed. */
  isSourceStillCurrent(): boolean;
  /** `parsing` is reported by the caller; this runs once the tables are decoded. */
  onParsed?(): void;
  mode: NativeMode;
  binding: NativeBinding | undefined;
  getDbVersions(): Promise<Record<string, DBVersion[]>>;
  /** `schema_<game>.json.zst`, loaded by Rust. */
  schemaPath: string;
  /** Poll interval for cancellation while Rust runs. */
  pollMs?: number;
}

const NATIVE_CANCEL_POLL_MS = 100;

/**
 * Builds the cache file bytes: Rust when a binding is present and the mode is not `off`, else (and on
 * any native failure) TypeScript. `compare` builds both, warns on a difference and returns the
 * TypeScript result. Undefined means the build was cancelled.
 */
export const buildVanillaDbCacheExact = async (
  input: ExactBuildInput,
  runtime: ExactBuildRuntime,
): Promise<BuildVanillaDbCacheResult | undefined> => {
  const { binding, mode } = runtime;
  const cancelled = () => !runtime.isCurrent() || !runtime.isSourceStillCurrent();

  const runTs = async () => {
    const built = await buildVanillaDbCacheExactTs(
      { ...input, dbVersionsForGame: await runtime.getDbVersions() },
      runtime.isCurrent,
      runtime.onParsed,
    );
    return built && !runtime.isSourceStillCurrent() ? undefined : built;
  };

  type NativeOutcome = { built: BuildVanillaDbCacheResult } | { cancelled: true } | { error: unknown };
  const runNative = async (): Promise<NativeOutcome> => {
    if (!binding || mode === "off") return { error: new Error("native binding unavailable") };
    const token = new binding.CancelToken();
    const timer = setInterval(() => {
      if (cancelled()) token.cancel();
    }, runtime.pollMs ?? NATIVE_CANCEL_POLL_MS);
    try {
      const nativeSchema = binding.NativeSchema.load(runtime.schemaPath);
      const built = await buildVanillaDbCacheExactNative(
        binding,
        { ...input, nativeSchema },
        token,
        mode === "compare" ? undefined : runtime.onParsed,
      );
      return { built };
    } catch (error) {
      return cancelled() ? { cancelled: true } : { error };
    } finally {
      clearInterval(timer);
    }
  };

  if (binding && mode === "on") {
    const outcome = await runNative();
    if ("built" in outcome) return cancelled() ? undefined : outcome.built;
    if ("cancelled" in outcome) return undefined;
    console.warn("vanilla db cache: native build failed, using the TypeScript build", outcome.error);
  }

  const tsResult = await runTs();
  if (tsResult && binding && mode === "compare") {
    const outcome = await runNative();
    if ("built" in outcome) {
      const difference = describeByteDifference(tsResult.bytes, outcome.built.bytes);
      if (difference) {
        console.warn(
          `vanilla db cache: native build differs from TypeScript at byte ${difference.offset}` +
            ` (TypeScript ${difference.expectedLength} bytes, native ${difference.actualLength} bytes)`,
        );
      }
      if (JSON.stringify(tsResult.skipped) !== JSON.stringify(outcome.built.skipped)) {
        console.warn("vanilla db cache: native build skipped different tables than TypeScript");
      }
    } else if ("error" in outcome) {
      console.warn("vanilla db cache: native build failed in compare mode", outcome.error);
    }
  }
  return tsResult;
};

/** First differing offset and the lengths, or undefined when the bytes are identical. */
export const describeByteDifference = (
  expected: Uint8Array,
  actual: Uint8Array,
): { offset: number; expectedLength: number; actualLength: number } | undefined => {
  const limit = Math.min(expected.length, actual.length);
  let offset = 0;
  while (offset < limit && expected[offset] === actual[offset]) offset++;
  if (offset === limit && expected.length === actual.length) return undefined;
  return { offset, expectedLength: expected.length, actualLength: actual.length };
};
