import { createHeadlessCommands } from "../../src/backend/headless";
import { BackendCommandError } from "../../src/backend/client";
import type { VanillaDbCacheIdentity } from "../../src/vanillaDbCache/format";
import {
  VanillaDbCacheIntegrityError,
  createFileSource,
  createMemorySource,
  openVanillaDbCache,
  type VanillaDbCacheSource,
} from "../../src/vanillaDbCache/read";
import { createFileSource as createLocFileSource, openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { VANILLA_LOC_UNKNOWN_ROW_INDEX } from "../../src/vanillaLocCache/format";

/**
 * Side-by-side readers for the vanilla caches: the TypeScript readers (`src/vanillaDbCache/read.ts`,
 * `src/vanillaLocCache/read.ts`) and the Rust ones through the real addon (`vanilla_*_cache_*` commands, headless
 * transport). Both produce the same plain `Dump`, so a test compares them with `firstDifference`.
 */

export type Outcome<T> = { ok: T } | { integrity: string } | { error: string };

export const tsOutcome = <T>(fn: () => T): Outcome<T> => {
  try {
    return { ok: fn() };
  } catch (error) {
    if (error instanceof VanillaDbCacheIntegrityError) return { integrity: error.message };
    return { error: (error as Error).message };
  }
};

export const rustOutcome = async <T>(fn: () => Promise<T>): Promise<Outcome<T>> => {
  try {
    return { ok: await fn() };
  } catch (error) {
    if (error instanceof BackendCommandError) {
      if (error.code === "CACHE_INTEGRITY") return { integrity: error.message };
      if (error.code === "CACHE_INVALID") return { error: error.message };
    }
    throw error;
  }
};

/** First place two values differ (strict: `Object.is` on numbers, so -0 and 0 differ), or undefined. */
export const firstDifference = (a: unknown, b: unknown, path = "$"): string | undefined => {
  if (typeof a === "number" && typeof b === "number") return Object.is(a, b) ? undefined : `${path}: ${a} !== ${b}`;
  if (a === b) return undefined;
  if (typeof a !== typeof b || a === null || b === null || typeof a !== "object") {
    return `${path}: ${JSON.stringify(a)?.slice(0, 80)} !== ${JSON.stringify(b)?.slice(0, 80)}`;
  }
  if (Array.isArray(a) !== Array.isArray(b)) return `${path}: array vs object`;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return `${path}: length ${a.length} !== ${b.length}`;
    for (let i = 0; i < a.length; i++) {
      const d = firstDifference(a[i], b[i], `${path}[${i}]`);
      if (d) return d;
    }
    return undefined;
  }
  const ao = a as Record<string, unknown>;
  const bo = b as Record<string, unknown>;
  const keys = new Set([...Object.keys(ao), ...Object.keys(bo)]);
  for (const key of keys) {
    if (!(key in ao) || !(key in bo)) return `${path}.${key}: present on one side only`;
    const d = firstDifference(ao[key], bo[key], `${path}.${key}`);
    if (d) return d;
  }
  return undefined;
};

/** Lone surrogates cannot cross JSON; the Rust side writes U+FFFD, so compare well-formed strings. */
export const wellFormed = <T>(value: T): T => {
  if (typeof value === "string") return value.toWellFormed() as T;
  if (Array.isArray(value)) return value.map(wellFormed) as T;
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k.toWellFormed(), wellFormed(v)])) as T;
  }
  return value;
};

/** Reduces `{ error: message }` to `{ error: true }` where only the verdict class is comparable (fuzzing). */
export const coarse = <T>(value: T): T => {
  if (Array.isArray(value)) return value.map(coarse) as T;
  if (value && typeof value === "object") {
    const entries = Object.entries(value as Record<string, unknown>).map(([k, v]) =>
      k === "error" && typeof v === "string" ? [k, true] : [k, coarse(v)],
    );
    return Object.fromEntries(entries) as T;
  }
  return value;
};

export const commands = () => createHeadlessCommands();

// -------------------------------------------------------------------------------------------------- DB

export interface ColumnDump {
  strings: Outcome<string[] | null>;
  numbers: Outcome<(number | null)[] | null>;
  i64: Outcome<string[] | null>;
}

export interface TableDump {
  meta: unknown;
  typed: Outcome<Array<Record<string, unknown>> | null>;
  columns: Record<string, ColumnDump>;
}

export interface DbDump {
  status: "ready" | "miss";
  summary?: unknown;
  tablePaths?: string[];
  tables?: Record<string, TableDump>;
}

const nul = <T>(value: T | undefined): T | null => (value === undefined ? null : value);

export type TsSourceKind = "file" | "memory";

const tsDbSource = (file: string, bytes: Uint8Array | undefined, kind: TsSourceKind): VanillaDbCacheSource =>
  kind === "memory" ? createMemorySource(bytes!) : createFileSource(file);

export const dumpTsDb = (
  file: string,
  identity?: VanillaDbCacheIdentity,
  options: { source?: TsSourceKind; bytes?: Uint8Array } = {},
): DbDump => {
  const source = tsDbSource(file, options.bytes, options.source ?? "file");
  const reader = openVanillaDbCache(source, identity);
  if (!reader) {
    source.close(); // openVanillaDbCache leaves the source to the caller on a miss
    return { status: "miss" };
  }
  try {
    const meta = reader.meta;
    const tables: Record<string, TableDump> = {};
    for (const path of reader.listTablePaths()) {
      const table = reader.getTableMeta(path)!;
      const columns: Record<string, ColumnDump> = {};
      for (const column of table.columns) {
        // Duplicate column names: the first wins in every reader lookup.
        if (column.name in columns) continue;
        columns[column.name] = {
          strings: tsOutcome(() => nul(reader.getColumnStrings(path, column.name))),
          numbers: tsOutcome(() => {
            const values = reader.getColumnNumbers(path, column.name);
            return values ? Array.from(values, (v) => (Number.isFinite(v) ? v : null)) : null;
          }),
          i64: tsOutcome(() => nul(reader.getColumnI64Strings(path, column.name))),
        };
      }
      tables[path] = {
        meta: {
          packedFilePath: table.packedFilePath,
          dbName: table.dbName,
          rowCount: table.rowCount,
          schemaVersion: table.schemaVersion,
          packedFileVersion: nul(table.packedFileVersion),
          guid: nul(table.guid),
          columns: table.columns.map((c) => ({ name: c.name, fieldType: c.fieldType, isKey: !!c.isKey })),
        },
        typed: tsOutcome(() => nul(reader.getTypedTableRows(path))) as TableDump["typed"],
        columns,
      };
    }
    return {
      status: "ready",
      summary: {
        tableCount: meta.tables.length,
        columnCount: meta.tables.reduce((n, t) => n + t.columns.length, 0),
        rowTotal: meta.tables.reduce((n, t) => n + t.rowCount, 0),
        poolCount: meta.pool.count,
        payloadBytes: meta.payloadBytes,
        game: nul(meta.game),
        schemaHash: nul(meta.schemaHash),
        dbPackPath: nul(meta.dbPackPath),
        dbPackSize: nul(meta.dbPackSize),
        dbPackMtimeMs: nul(meta.dbPackMtimeMs),
        dbPackMtimeNs: nul(meta.dbPackMtimeNs),
        dbPackCtimeNs: nul(meta.dbPackCtimeNs),
        dbPackDev: nul(meta.dbPackDev),
        dbPackIno: nul(meta.dbPackIno),
        sourceFormat: nul(meta.sourceFormat),
        decoderRevision: nul(meta.decoderRevision),
      },
      tablePaths: reader.listTablePaths(),
      tables,
    };
  } finally {
    reader.close();
  }
};

export interface RustDbOptions {
  /** Skip the per-column commands (large real caches). */
  columns?: boolean;
}

export const dumpRustDb = async (
  file: string,
  identity?: VanillaDbCacheIdentity,
  options: RustDbOptions = {},
): Promise<DbDump> => {
  const c = commands();
  try {
    const opened = await c.vanillaDbCacheOpen({ path: file, identity });
    if (opened.status === "miss") return { status: "miss" };
    const { status: _status, ...summary } = opened;
    const { paths } = await c.vanillaDbCacheTablePaths({ path: file });
    const tables: Record<string, TableDump> = {};
    for (const table of paths) {
      const info = (await c.vanillaDbCacheTableMeta({ path: file, table }))!;
      const columns: Record<string, ColumnDump> = {};
      for (const column of options.columns === false ? [] : info.columns) {
        if (column.name in columns) continue;
        const args = { path: file, table, column: column.name };
        const take = async <T>(kind: "strings" | "numbers" | "i64Strings", pick: (v: never) => T) =>
          rustOutcome(async () => {
            const result = await c.vanillaDbCacheColumn({ ...args, kind });
            return result ? pick(result.values as never) : null;
          }) as Promise<Outcome<T | null>>;
        columns[column.name] = {
          strings: (await take("strings", (v) => v)) as ColumnDump["strings"],
          numbers: (await take("numbers", (v) => v)) as ColumnDump["numbers"],
          i64: (await take("i64Strings", (v) => v)) as ColumnDump["i64"],
        };
      }
      const typed = await rustOutcome(async () => {
        const rows = await c.vanillaDbCacheTypedRows({ path: file, table });
        if (!rows) return null;
        if (rows.rowCount !== rows.rows.length) throw new Error("rowCount does not match rows");
        return rows.rows as Array<Record<string, unknown>>;
      });
      tables[table] = {
        meta: { ...info, columns: info.columns },
        typed: typed as TableDump["typed"],
        columns,
      };
    }
    return { status: "ready", summary, tablePaths: paths, tables };
  } finally {
    await c.vanillaCacheClose({ path: file });
  }
};

/** TS dump with the column commands skipped to match `columns: false`. */
export const stripColumns = (dump: DbDump): DbDump =>
  dump.tables
    ? { ...dump, tables: Object.fromEntries(Object.entries(dump.tables).map(([k, t]) => [k, { ...t, columns: {} }])) }
    : dump;

// -------------------------------------------------------------------------------------------------- LOC

export interface LocEntryDump {
  key: string;
  value: string;
  rank: number;
  sourceLabel: string | null;
  rowIndex: number;
}

export interface LocDump {
  status: "ready" | "miss" | "throw";
  count?: number;
  complete?: boolean;
  entries?: LocEntryDump[];
  gets?: Record<string, Outcome<string | null>>;
}

/** Keys to look up besides the cache's own: absent, prefix, suffix and ordering probes (well formed only). */
export const locProbes = (keys: readonly string[]): string[] => {
  const probes = new Set<string>(["", " ", "zzzz", "\u0000", "￿", "\u{10FFFF}", "｡", "\u{1F600}", "a"]);
  for (const key of keys.slice(0, 400)) {
    probes.add(`${key}!`);
    probes.add(`${key}\u0000`);
    probes.add(Array.from(key).slice(0, -1).join(""));
  }
  return [...probes];
};

export const dumpTsLoc = (
  file: string,
  options: { bytes?: Uint8Array; source?: TsSourceKind; entryValues?: boolean; extraKeys?: string[] } = {},
): LocDump => {
  let reader;
  try {
    reader = openVanillaLocCache(
      options.source === "memory" ? createMemorySource(options.bytes!) : createLocFileSource(file),
    );
  } catch {
    return { status: "throw" };
  }
  if (!reader) return { status: "miss" };
  try {
    const entries: LocEntryDump[] = [];
    reader.forEachEntry((key, value, rank, sourceLabel, rowIndex) => {
      entries.push({
        key,
        value: options.entryValues === false ? "" : value,
        rank,
        sourceLabel: nul(sourceLabel),
        rowIndex: rowIndex ?? VANILLA_LOC_UNKNOWN_ROW_INDEX,
      });
    });
    const gets: Record<string, Outcome<string | null>> = {};
    for (const key of [
      ...entries.map((e) => e.key.toWellFormed()),
      ...locProbes(entries.map((e) => e.key.toWellFormed())),
      ...(options.extraKeys ?? []),
    ]) {
      gets[key] = tsOutcome(() => nul(reader.get(key)));
    }
    return { status: "ready", count: reader.count, complete: reader.hasCompleteProvenance, entries, gets };
  } finally {
    reader.close();
  }
};

export const dumpRustLoc = async (
  file: string,
  options: { entryValues?: boolean; getKeys?: string[] } = {},
): Promise<LocDump> => {
  const c = commands();
  try {
    const opened = await c.vanillaLocCacheOpen({ path: file });
    if (opened.status === "miss") return { status: "miss" };
    const entries: LocEntryDump[] = [];
    for (let offset = 0; offset < opened.count;) {
      const page = await c.vanillaLocCacheEntries({ path: file, offset, limit: 20000 });
      if (page.entries.length === 0) break;
      for (const e of page.entries) {
        entries.push({ ...e, value: options.entryValues === false ? "" : e.value });
      }
      offset += page.entries.length;
    }
    const keys = options.getKeys ?? [...entries.map((e) => e.key), ...locProbes(entries.map((e) => e.key))];
    const gets: Record<string, Outcome<string | null>> = {};
    for (let i = 0; i < keys.length; i += 5000) {
      const chunk = keys.slice(i, i + 5000);
      const { values } = await c.vanillaLocCacheGet({ path: file, keys: chunk });
      chunk.forEach((key, index) => (gets[key] = { ok: values[index] }));
    }
    return { status: "ready", count: opened.count, complete: opened.hasCompleteProvenance, entries, gets };
  } finally {
    await c.vanillaCacheClose({ path: file });
  }
};
