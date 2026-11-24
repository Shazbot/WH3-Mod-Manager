// Differential harness for the Rust `global_search` command (S2a): runs the TypeScript `runGlobalSearch` and the Rust
// command on the same request and the same files and compares everything but `elapsedMs`.
//
// The test file must mock `electron` and `electron-is-dev` BEFORE importing this module: it loads the real
// `readPack` / `forEachPackedFileBuffer` of `src/packFileSerializer`, like the IPC handler does.
import { mkdirSync, writeFileSync } from "node:fs";
import * as path from "node:path";
import { createHeadlessCommands, cancelHeadlessRequest, onHeadlessBackendEvent } from "../../src/backend/headless";
import type { GlobalSearchArgs, GlobalSearchProgressEvent, GlobalSearchResultsEvent } from "../../src/backend/bindings";
import { runGlobalSearch, type GlobalSearchRunDeps } from "../../src/globalSearch/run";
import { resolveSearchTargets, type GlobalSearchCatalog } from "../../src/globalSearch/plan";
import type { GlobalSearchProgress, GlobalSearchRequest, GlobalSearchResponse, GlobalSearchResult } from "../../src/globalSearch/types";
import { compress } from "../../src/native/zstd";
import { getPackViewData, forEachPackedFileBuffer, getDBVersion, readPack } from "../../src/packFileSerializer";
import getPackTableData from "../../src/utility/frontend/packDataHandling";
import type { Pack } from "../../src/packFileTypes";
import { DBNameToDBVersions } from "../../src/schema";
import appData from "../../src/appData";
import type { DBVersion } from "../../src/packFileTypes";
import { searchVanillaDbCache } from "../../src/vanillaDbCache/search";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import { openVanillaLocCache } from "../../src/vanillaLocCache/read";
import { decodeVanillaPackIndex } from "../../src/vanillaPackIndex/format";

export interface SearchWorld {
  root: string;
  /** `schema_wh3.json.zst` for the Rust command. */
  schemaPath: string;
  vanillaPackPaths: string[];
  /** Files the Rust command reads; the same bytes are served to the TypeScript readers from memory. */
  wdbc?: { path: string; bytes: Uint8Array };
  wlcc?: { path: string; bytes: Uint8Array };
  wvpi?: { path: string; bytes: Buffer };
  /** Every pack a request may name, for the catalog. */
  mods: string[];
}

/** Installs `definitions` as the game's schema for the TypeScript readers and writes the zst file for Rust. */
export const installSchema = async (root: string, definitions: Record<string, DBVersion[]>): Promise<string> => {
  appData.currentGame = "wh3";
  for (const [name, versions] of Object.entries(definitions)) DBNameToDBVersions.wh3[name] = versions;
  mkdirSync(root, { recursive: true });
  const file = path.join(root, "schema_wh3.json.zst");
  writeFileSync(file, await compress(Buffer.from(JSON.stringify({ definitions }), "utf8")));
  return file;
};

export const writeWorldFile = (root: string, name: string, bytes: Uint8Array): string => {
  const file = path.join(root, name);
  mkdirSync(path.dirname(file), { recursive: true });
  writeFileSync(file, bytes);
  return file;
};

const catalogOf = (world: SearchWorld): GlobalSearchCatalog => ({
  allMods: world.mods.map((p) => ({ path: p, name: path.basename(p) })),
  openPacks: world.mods.map((p) => ({ path: p, name: path.basename(p) })),
});

export interface TsRun {
  response: GlobalSearchResponse;
  batches: GlobalSearchResult[][];
  progress: GlobalSearchProgress[];
}

/** The IPC handler's `forEachPackLocEntry`, with the same composition (`getPackViewData` + `getPackTableData`). */
const forEachPackLocEntry: GlobalSearchRunDeps["forEachPackLocEntry"] = (pack, visit) => {
  const locPackedFiles = Object.values(pack.packedFiles).filter((packedFile) => packedFile.name.endsWith(".loc"));
  const packViewData = getPackViewData(pack, undefined, true);
  if (!packViewData) return;
  for (const packedFile of locPackedFiles) {
    const data = getPackTableData(packedFile.name, packViewData);
    if (!data) continue;
    let fileRowIndex = 0;
    for (const rows of Object.values(data)) {
      for (const row of rows) {
        const rowIndex = fileRowIndex++;
        const locKey = row[0] as string;
        if (locKey && (visit as (k: string, v: string, f: string, r: number) => boolean | void)(locKey, row[1] as string, packedFile.name, rowIndex) === false) return;
      }
    }
  }
};

/**
 * `readPack` as the IPC handler calls it. The real `readPack` never sets `tableSchema` on a parsed table, so a
 * production DB search of a pack finds nothing ("N DB table(s) skipped (no schema)"). `withTableSchema` sets it the way
 * `getPackViewData` does, which is what the engine was written against and what Rust implements.
 */
export const readPackWithSchema = async (packPath: string, options: Parameters<GlobalSearchRunDeps["readPackRegistered"]>[1], withTableSchema: boolean): Promise<Pack> => {
  const pack = await readPack(packPath, options);
  if (withTableSchema) {
    for (const packedFile of pack.packedFiles) {
      if (packedFile.schemaFields && !packedFile.name.endsWith(".loc")) packedFile.tableSchema = getDBVersion(packedFile);
    }
  }
  return pack;
};

export interface TsOptions {
  isCanceled?: () => boolean;
  withTableSchema?: boolean;
  onProgress?: (progress: GlobalSearchProgress) => void;
}

export const runTs = async (world: SearchWorld, request: GlobalSearchRequest, options: TsOptions = {}): Promise<TsRun> => {
  const batches: GlobalSearchResult[][] = [];
  const progress: GlobalSearchProgress[] = [];
  const dbReader = world.wdbc ? openVanillaDbCache(createMemorySource(world.wdbc.bytes)) : undefined;
  const deps: GlobalSearchRunDeps = {
    getVanillaPackIndex: async () => (world.wvpi ? decodeVanillaPackIndex(world.wvpi.bytes) : undefined),
    getVanillaPackPathsInLoadOrder: () => world.vanillaPackPaths,
    searchVanillaDb: async (searchOptions) => (dbReader ? searchVanillaDbCache(dbReader, searchOptions) : undefined),
    getVanillaLocReader: async () => (world.wlcc ? openVanillaLocCache(createMemorySource(world.wlcc.bytes)) : undefined),
    forEachPackedFileBuffer: (packPath, wanted, visit, visitOptions) => forEachPackedFileBuffer(packPath, wanted, visit, visitOptions),
    readPackRegistered: (packPath, readOptions) => readPackWithSchema(packPath, readOptions, options.withTableSchema ?? true),
    forEachPackLocEntry,
    isCanceled: options.isCanceled ?? (() => false),
    report: (p) => {
      progress.push(p);
      options.onProgress?.(p);
    },
    emit: (batch) => batches.push(batch.results),
  };
  const response = await runGlobalSearch(request, catalogOf(world), deps);
  return { response, batches, progress };
};

export interface RustRun {
  response: GlobalSearchResponse;
  batches: GlobalSearchResult[][];
  progress: GlobalSearchProgressEvent[];
}

let nextRequest = 0;

export interface RustOptions {
  /** Called for every progress event; call `cancel()` to cancel the run. */
  onProgress?: (event: GlobalSearchProgressEvent, cancel: () => void) => void;
  extra?: Partial<GlobalSearchArgs>;
}

/** The arguments of the Rust command for a request, with the targets resolved by the real `resolveSearchTargets`. */
export const rustArgs = (world: SearchWorld, request: GlobalSearchRequest, extra: Partial<GlobalSearchArgs> = {}): GlobalSearchArgs => {
  const targets = resolveSearchTargets(request, catalogOf(world));
  return {
    searchId: request.searchId,
    query: request.query,
    caseSensitive: request.caseSensitive,
    regex: request.regex,
    ...(request.locSearchIn ? { locSearchIn: request.locSearchIn } : {}),
    ...(request.maxResults !== undefined ? { maxResults: request.maxResults } : {}),
    ...(request.maxResultsPerTarget !== undefined ? { maxResultsPerTarget: request.maxResultsPerTarget } : {}),
    ...(request.maxResultsPerFile !== undefined ? { maxResultsPerFile: request.maxResultsPerFile } : {}),
    ...(request.maxFileBytes !== undefined ? { maxFileBytes: request.maxFileBytes } : {}),
    targets: targets.map((t) => ({
      kind: t.kind,
      path: t.path ?? null,
      label: t.label,
      kinds: t.kinds,
      hasUnsavedChanges: t.hasUnsavedChanges ?? null,
    })),
    game: "wh3",
    schemaPath: world.schemaPath,
    vanillaDbCachePath: world.wdbc?.path ?? null,
    vanillaLocCachePath: world.wlcc?.path ?? null,
    vanillaPackIndexPath: world.wvpi?.path ?? null,
    vanillaPackPathsInLoadOrder: world.vanillaPackPaths,
    ...extra,
  };
};

export const runRust = async (world: SearchWorld, request: GlobalSearchRequest, options: RustOptions = {}): Promise<RustRun> => {
  const requestId = `gs-test-${process.pid}-${nextRequest++}`;
  const batches: GlobalSearchResult[][] = [];
  const progress: GlobalSearchProgressEvent[] = [];
  const cancel = () => cancelHeadlessRequest(requestId);
  const stop = onHeadlessBackendEvent((name, json) => {
    if (name !== "global_search_progress" && name !== "global_search_results") return;
    const payload = JSON.parse(json) as GlobalSearchProgressEvent & GlobalSearchResultsEvent;
    if (payload.requestId !== requestId) return;
    if (name === "global_search_results") batches.push(payload.results as unknown as GlobalSearchResult[]);
    else {
      progress.push(payload);
      options.onProgress?.(payload, cancel);
    }
  });
  try {
    const response = (await createHeadlessCommands().globalSearch(rustArgs(world, request, options.extra), requestId)) as unknown as GlobalSearchResponse;
    // events and the promise travel on separate queues: give the last events a turn
    await new Promise((resolve) => setTimeout(resolve, 20));
    return { response, batches, progress };
  } finally {
    stop();
  }
};

const wellFormed = <T>(value: T): T => {
  if (typeof value === "string") return value.toWellFormed() as T;
  if (Array.isArray(value)) return value.map(wellFormed) as T;
  if (value && typeof value === "object") {
    return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, wellFormed(v)])) as T;
  }
  return value;
};

/** The wire form of a TypeScript response: JSON round trip (drops `undefined`) and lone surrogates as U+FFFD. */
export const wire = (response: GlobalSearchResponse): Omit<GlobalSearchResponse, "elapsedMs"> => {
  const { elapsedMs: _elapsed, ...rest } = wellFormed(JSON.parse(JSON.stringify(response)) as GlobalSearchResponse);
  return rest;
};

export const flatten = (batches: GlobalSearchResult[][]): GlobalSearchResult[] => wellFormed(batches.flat());
