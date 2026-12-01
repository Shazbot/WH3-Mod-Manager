import type { CorePack, CorePackEntry, PackGame } from "../packCore";
import { requireNativeBinding } from "../native/loader";
import type { NativeBinding, NativeCancelToken, NativeSchemaHandle } from "../native/loader";
import { parseDBTablePath } from "../utility/packFileHelpers";
import { collator } from "../utility/packFileSorting";
import { assembleVanillaDbCacheBytes, createVanillaDbCacheMeta, type BuildVanillaDbCacheResult } from "./build";
import type { VanillaDbCacheIdentity, VanillaDbCacheMeta } from "./format";

/**
 * The exact-source build of the vanilla DB cache: db.pack entries in, cache file bytes out. Rust reads,
 * decodes and encodes the tables (there is no TypeScript fallback); TypeScript keeps the framing (the
 * gzipped metadata block and header) and the collation order.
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
  /**
   * Path and table name to store for an entry (default: the entry name and its `parseDBTablePath` name).
   * Rust still reads the entry by index and real name.
   */
  describeEntry?: (entry: CorePackEntry) => { path: string; dbName: string };
}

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
  const { game, dbPackPath, pack, entries, identity, nativeSchema, describeEntry } = input;
  const indexByEntry = new Map<CorePackEntry, number>();
  pack.entries.forEach((entry, index) => indexByEntry.set(entry, index));
  const result = await binding.buildVanillaDbCacheNative(
    dbPackPath,
    game,
    entries.map((entry) => ({
      index: indexByEntry.get(entry) as number,
      name: entry.name,
      dbName: describeEntry?.(entry).dbName ?? parseDBTablePath(entry.name)?.dbName ?? entry.name,
    })),
    nativeSchema,
    undefined,
    token,
  );
  onParsed?.();
  const built = JSON.parse(result.metaJson) as Pick<VanillaDbCacheMeta, "payloadBytes" | "pool" | "tables">;
  if (describeEntry) {
    const pathByName = new Map(entries.map((entry) => [entry.name, describeEntry(entry).path]));
    for (const table of built.tables)
      table.packedFilePath = pathByName.get(table.packedFilePath) ?? table.packedFilePath;
    for (const item of result.skipped) item.packedFilePath = pathByName.get(item.packedFilePath) ?? item.packedFilePath;
  }
  const meta = createVanillaDbCacheMeta(identity, built);
  return { bytes: assembleVanillaDbCacheBytes(meta, [result.payload]), meta, skipped: result.skipped };
};

export interface ExactBuildRuntime {
  /** Cheap check: false when the build was superseded. */
  isCurrent(): boolean;
  /** Polled while Rust runs: false when db.pack or the schema changed. */
  isSourceStillCurrent(): boolean;
  /** Runs once the tables are decoded, before the framing. */
  onParsed?(): void;
  /** The schema Rust decodes with: `NativeSchema.load(path)` or `NativeSchema.fromJson(json)`. */
  loadSchema(binding: NativeBinding): NativeSchemaHandle;
  /** Poll interval for cancellation while Rust runs. */
  pollMs?: number;
}

const NATIVE_CANCEL_POLL_MS = 100;

/**
 * Builds the cache file bytes in Rust; throws the `requireNativeBinding` error when the addon is
 * unavailable (or `WHMM_NATIVE=off`) and rethrows native failures. Undefined means the build was cancelled.
 */
export const buildVanillaDbCacheExact = async (
  input: ExactBuildInput,
  runtime: ExactBuildRuntime,
): Promise<BuildVanillaDbCacheResult | undefined> => {
  const binding = requireNativeBinding("The vanilla DB cache build");
  const cancelled = () => !runtime.isCurrent() || !runtime.isSourceStillCurrent();
  const token = new binding.CancelToken();
  const timer = setInterval(() => {
    if (cancelled()) token.cancel();
  }, runtime.pollMs ?? NATIVE_CANCEL_POLL_MS);
  try {
    const nativeSchema = runtime.loadSchema(binding);
    const built = await buildVanillaDbCacheExactNative(binding, { ...input, nativeSchema }, token, runtime.onParsed);
    return cancelled() ? undefined : built;
  } catch (error) {
    if (cancelled()) return undefined;
    throw error;
  } finally {
    clearInterval(timer);
  }
};
