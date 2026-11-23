import * as fs from "fs";
import * as nodePath from "path";

import { BackendCommandError } from "../../src/backend/client";
import type {
  PathFilter,
  VanillaPackFilesCachePack,
  VanillaPackFilesCacheValidation,
} from "../../src/backend/bindings";
import { compress } from "../../src/native/zstd";
import {
  collectVanillaFilesMatching,
  collectVanillaFilesUnderPrefix,
  collectVanillaPackTreeChildren,
  collectVanillaPackTreeChildrenPageFromFlat,
  decodeVanillaPackIndex,
  findVanillaPackContaining,
  findVanillaPacksUnderPrefix,
  isVanillaPackIndexCurrent,
  normalizeVanillaPackPath,
  searchVanillaPackFileTree,
  type VanillaPackIndex,
  type VanillaPackIndexIdentity,
} from "../../src/vanillaPackIndex/format";
import {
  selectPackPathsToSearch,
  selectVanillaPacksHoldingFiles,
  selectVanillaPacksHoldingTables,
} from "../../src/vanillaPackIndex/select";
import {
  decodeVanillaPackFilesCache,
  decodeVanillaPackFilesCacheRecord,
  indexVanillaPackFilesCache,
  inspectVanillaPackFilesCache,
  type VanillaPackFilesCacheEntry,
} from "../../src/vanillaPackFilesCacheFormat";
import { commands } from "./vanillaCacheParity";

export { commands };

/**
 * Side-by-side readers for the vanilla pack index (WVPI) and the vanilla pack files cache (WVFC): the TypeScript
 * functions of `src/vanillaPackIndex/format.ts`, `select.ts` and `src/vanillaPackFilesCacheFormat.ts` against the Rust
 * `vanilla_pack_index_*` / `vanilla_pack_files_cache_*` commands. Both produce the same plain dump.
 *
 * The TypeScript predicates (`includeFile`, `includeBranch`, `matches`) are rebuilt here from the declarative lists the
 * commands take, with the semantics the command docs state (normalised, empty entries ignored).
 */

export const writeCompressed = async (directory: string, name: string, raw: Uint8Array): Promise<string> => {
  const file = nodePath.join(directory, name);
  fs.writeFileSync(file, await compress(raw, 1));
  return file;
};

// -------------------------------------------------------------------------------------------------- probes

export interface TreeProbe {
  prefix: string;
  offset: number;
  limit: number;
  filter?: PathFilter;
}

export interface SearchProbe {
  query: string;
  maxResults?: number;
  filter?: PathFilter;
}

export interface MatchProbe {
  prefixes?: string[];
  suffixes?: string[];
  fileNames?: string[];
  contains?: string[];
}

export interface IndexProbes {
  files: string[];
  prefixes: string[];
  trees: TreeProbe[];
  searches: SearchProbe[];
  matchings: MatchProbe[];
  /** Run the three `select.ts` helpers with these file paths / prefixes against `packPaths`. */
  select?: { files: string[]; prefixes: string[]; packPaths: string[]; vanillaPackNames: string[] };
}

export interface IndexDump {
  status: "ready" | "miss";
  summary?: unknown;
  find?: Array<string | null>;
  under?: unknown[];
  packsUnder?: string[][];
  trees?: unknown[];
  treesAll?: unknown[];
  searches?: unknown[];
  matchings?: unknown[];
  select?: unknown;
}

const normalisedNonEmpty = (list: string[] | null | undefined) =>
  (list ?? []).filter((s) => s !== "").map(normalizeVanillaPackPath);

const treePredicates = (filter: PathFilter | undefined) => {
  const files = normalisedNonEmpty(filter?.excludeFilePrefixes);
  const branches = normalisedNonEmpty(filter?.excludeBranches);
  return {
    includeFile: (filePath: string) => !files.some((prefix) => filePath.startsWith(prefix)),
    includeBranch: (folderPath: string) => !branches.includes(folderPath),
  };
};

const matcherFor = (probe: MatchProbe) => {
  const prefixes = normalisedNonEmpty(probe.prefixes);
  const suffixes = normalisedNonEmpty(probe.suffixes);
  const names = normalisedNonEmpty(probe.fileNames);
  const contains = normalisedNonEmpty(probe.contains);
  return (filePath: string) =>
    prefixes.some((p) => filePath.startsWith(p)) ||
    suffixes.some((s) => filePath.endsWith(s)) ||
    (names.length > 0 && names.includes(filePath.split("\\").at(-1) as string)) ||
    contains.some((c) => filePath.includes(c));
};

const filesEntries = (map: Map<string, string>) => [...map].map(([path, packName]) => ({ path, packName }));
const orNull = <T>(value: T | undefined): T | null => (value === undefined ? null : value);
const stringOrNull = (value: unknown) => (typeof value === "string" ? value : null);
const numberOrNull = (value: unknown) => (typeof value === "number" ? value : null);
/** The TypeScript omits `nextOffset` (undefined) where the wire omits the key; JSON drops both. */
const viaJson = <T>(value: T): T => JSON.parse(JSON.stringify(value));

/** What `decodeVanillaPackIndex` + `isVanillaPackIndexCurrent` accept; a throwing identity check is "not current". */
export const decodeTsIndex = (raw: Uint8Array, identity?: VanillaPackIndexIdentity): VanillaPackIndex | undefined => {
  const index = decodeVanillaPackIndex(Buffer.from(raw));
  if (!index) return undefined;
  if (!identity) return index;
  try {
    return isVanillaPackIndexCurrent(index, identity) ? index : undefined;
  } catch {
    return undefined;
  }
};

export const dumpTsIndex = (raw: Uint8Array, probes: IndexProbes, identity?: VanillaPackIndexIdentity): IndexDump => {
  const index = decodeTsIndex(raw, identity);
  if (!index) return { status: "miss" };
  const stored = index.identity as unknown as Record<string, unknown> | null;
  return {
    status: "ready",
    summary: {
      fileCount: index.block.count,
      packNames: index.packNames,
      packCount: index.packNames.length,
      identity: {
        game: stringOrNull(stored?.game),
        dataFolder: stringOrNull(stored?.dataFolder),
        manifestSize: numberOrNull(stored?.manifestSize),
        manifestMtimeMs: numberOrNull(stored?.manifestMtimeMs),
        packCount: numberOrNull(stored?.packCount),
      },
    },
    find: probes.files.map((file) => orNull(findVanillaPackContaining(index, file))),
    under: probes.prefixes.map((prefix) => filesEntries(collectVanillaFilesUnderPrefix(index, prefix))),
    packsUnder: probes.prefixes.map((prefix) => findVanillaPacksUnderPrefix(index, prefix)),
    trees: probes.trees.map((t) =>
      viaJson(
        collectVanillaPackTreeChildrenPageFromFlat(
          index,
          t.prefix,
          t.offset,
          t.limit,
          treePredicates(t.filter).includeFile,
          treePredicates(t.filter).includeBranch,
        ),
      ),
    ),
    treesAll: probes.trees.map((t) => ({
      children: collectVanillaPackTreeChildren(
        index,
        t.prefix,
        treePredicates(t.filter).includeFile,
        treePredicates(t.filter).includeBranch,
      ),
    })),
    searches: probes.searches.map((s) =>
      searchVanillaPackFileTree(index, s.query, s.maxResults, treePredicates(s.filter).includeFile),
    ),
    matchings: probes.matchings.map((m) => filesEntries(collectVanillaFilesMatching(index, matcherFor(m)))),
    select: probes.select && {
      holdingFiles: selectVanillaPacksHoldingFiles(index, probes.select.files, probes.select.packPaths),
      toSearch: selectPackPathsToSearch(
        index,
        probes.select.files,
        probes.select.packPaths,
        new Set(probes.select.vanillaPackNames),
      ),
      holdingTables: selectVanillaPacksHoldingTables(index, probes.select.prefixes, probes.select.packPaths),
    },
  };
};

export const dumpRustIndex = async (
  file: string,
  probes: IndexProbes,
  identity?: VanillaPackIndexIdentity,
): Promise<IndexDump> => {
  const c = commands();
  try {
    const opened = await c.vanillaPackIndexOpen({ path: file, identity });
    if (opened.status === "miss") return { status: "miss" };
    const { status: _status, ...summary } = opened;
    const dump: IndexDump = { status: "ready", summary };
    dump.find = (await c.vanillaPackIndexFind({ path: file, files: probes.files })).packs;
    dump.under = [];
    dump.packsUnder = [];
    for (const prefix of probes.prefixes) {
      dump.under.push((await c.vanillaPackIndexFilesUnderPrefix({ path: file, prefix })).files);
      dump.packsUnder.push((await c.vanillaPackIndexPacksUnderPrefix({ path: file, prefix })).packs);
    }
    dump.trees = [];
    dump.treesAll = [];
    for (const t of probes.trees) {
      const args = { path: file, prefix: t.prefix, filter: t.filter };
      dump.trees.push(await c.vanillaPackIndexTreeChildren({ ...args, offset: t.offset, limit: t.limit }));
      dump.treesAll.push(await c.vanillaPackIndexTreeChildrenAll(args));
    }
    dump.searches = [];
    for (const s of probes.searches) {
      dump.searches.push(
        await c.vanillaPackIndexSearch({ path: file, query: s.query, maxResults: s.maxResults, filter: s.filter }),
      );
    }
    dump.matchings = [];
    for (const m of probes.matchings) {
      dump.matchings.push((await c.vanillaPackIndexFilesMatching({ path: file, ...m })).files);
    }
    if (probes.select) {
      const s = probes.select;
      dump.select = {
        holdingFiles: (
          await c.vanillaPackIndexSelectPacksHoldingFiles({ path: file, files: s.files, packPaths: s.packPaths })
        ).packPaths,
        toSearch: (
          await c.vanillaPackIndexSelectPackPathsToSearch({
            path: file,
            files: s.files,
            packPathsByPriority: s.packPaths,
            vanillaPackNames: s.vanillaPackNames,
          })
        ).packPaths,
        holdingTables: (
          await c.vanillaPackIndexSelectPacksHoldingTables({ path: file, prefixes: s.prefixes, packPaths: s.packPaths })
        ).packPaths,
      };
    }
    return dump;
  } finally {
    await c.vanillaCacheClose({ path: file });
  }
};

// -------------------------------------------------------------------------------------------------- WVFC

export interface FilesCacheDump {
  status: "ready" | "miss";
  /** Rust f64 fields are `number | null` on the wire (specta: JSON has no NaN); the TS dump only ever holds numbers. */
  packs?: VanillaPackFilesCachePack[];
  /** Per pack in directory order: the wire record, or "invalid" where TypeScript returns undefined. */
  records?: Array<unknown>;
  validation?: VanillaPackFilesCacheValidation;
}

const recordFromEntry = (packPath: string, entry: VanillaPackFilesCacheEntry) =>
  entry.packHeader
    ? {
        kind: "expanded",
        packPath,
        size: entry.size,
        lastChangedLocal: entry.lastChangedLocal,
        header: [...entry.packHeader.header],
        byteMask: entry.packHeader.byteMask,
        refFileCount: entry.packHeader.refFileCount,
        packFileIndexSize: entry.packHeader.pack_file_index_size,
        packFileCount: entry.packHeader.pack_file_count,
        headerBuffer: [...entry.packHeader.header_buffer],
        dependencyPacks: entry.dependencyPacks,
        packedFiles: entry.packedFiles!.map((f) => ({
          name: f.name,
          fileSize: f.file_size,
          startPos: f.start_pos,
          isCompressed: f.is_compressed,
        })),
      }
    : {
        kind: "namesOnly",
        packPath,
        size: entry.size,
        lastChangedLocal: entry.lastChangedLocal,
        packedFileNames: entry.packedFileNames,
      };

export const dumpTsFilesCache = (raw: Uint8Array, options: { records?: boolean } = {}): FilesCacheDump => {
  const bytes = Buffer.from(raw);
  const directory = indexVanillaPackFilesCache(bytes);
  const inspected = inspectVanillaPackFilesCache(bytes);
  if (!directory || !inspected) return { status: "miss" };
  const full = decodeVanillaPackFilesCache(bytes);
  const entries = full ? Object.values(full.entries) : [];
  const dump: FilesCacheDump = {
    status: "ready",
    packs: [...inspected].map(([packPath, m]) => ({ packPath, ...m })),
    validation: {
      valid: !!full,
      entryCount: entries.length,
      fileCount: entries.reduce((n, e) => n + (e.packedFiles?.length ?? e.packedFileNames?.length ?? 0), 0),
    },
  };
  if (options.records !== false) {
    dump.records = [...directory.values()].map((record) => {
      const entry = decodeVanillaPackFilesCacheRecord(bytes, record);
      return entry ? recordFromEntry(record.packPath, entry) : "invalid";
    });
  }
  return dump;
};

export const dumpRustFilesCache = async (
  file: string,
  options: { records?: boolean } = {},
): Promise<FilesCacheDump> => {
  const c = commands();
  try {
    const opened = await c.vanillaPackFilesCacheOpen({ path: file });
    if (opened.status === "miss") return { status: "miss" };
    const inspected = await c.vanillaPackFilesCacheInspect({ path: file });
    const dump: FilesCacheDump = {
      status: "ready",
      packs: inspected.packs,
      validation: await c.vanillaPackFilesCacheValidate({ path: file }),
    };
    if (JSON.stringify(opened.packs) !== JSON.stringify(inspected.packs)) throw new Error("open and inspect disagree");
    if (options.records !== false) {
      dump.records = [];
      for (const pack of inspected.packs) {
        try {
          dump.records.push(await c.vanillaPackFilesCachePack({ path: file, packPath: pack.packPath }));
        } catch (error) {
          if (error instanceof BackendCommandError && error.code === "CACHE_INVALID") dump.records.push("invalid");
          else throw error;
        }
      }
    }
    return dump;
  } finally {
    await c.vanillaCacheClose({ path: file });
  }
};
