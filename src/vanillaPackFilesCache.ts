import { compress as zstdCompress, decompress as zstdDecompress } from "./native/zstd";
import { app } from "electron";
import * as fs from "fs";
import * as nodePath from "path";
import { getNativeBinding } from "./native/loader";
import { createMainCommands } from "./backend/main";
import type { Commands } from "./backend/client";

import type { PackHeader, PackedFile } from "./packFileTypes";
import {
  decodeVanillaPackFilesCacheRecord,
  decodeVanillaPackFilesCache,
  encodeVanillaPackFilesCache,
  indexVanillaPackFilesCache,
  VANILLA_PACK_FILES_CACHE_VERSION,
  type CachedVanillaPackIndex,
  type VanillaCachedPackHeader,
  type VanillaCachedPackedFile,
  type VanillaPackFilesCache,
  type VanillaPackFilesCacheEntry,
  type VanillaPackFilesCacheMetadataEntry,
  type VanillaPackFilesCacheRecord,
} from "./vanillaPackFilesCacheFormat";
import { getVanillaPackPathsInLoadOrder } from "./utility/vanillaPackPaths";

export type {
  CachedVanillaPackIndex,
  VanillaCachedPackedFile,
  VanillaPackFilesCache,
  VanillaPackFilesCacheEntry,
} from "./vanillaPackFilesCacheFormat";

/** Bumped when the on-disk representation changes. Older cache files are disposable and ignored. */
const CACHE_VERSION = VANILLA_PACK_FILES_CACHE_VERSION;
const CACHE_FILE_NAME = "vanilla-pack-files-cache.bin";
const CACHE_COMPRESSION_LEVEL = 1;

let vanillaPackFilesCache: VanillaPackFilesCache | null = null;
let vanillaPackFilesCacheMetadata: Map<string, VanillaPackFilesCacheMetadataEntry> | null = null;
let cacheLoadPromise: Promise<VanillaPackFilesCache> | undefined;
interface LazyVanillaPackFilesCache {
  bytes: Buffer;
  records: Map<string, VanillaPackFilesCacheRecord>;
  recordsByNormalizedPath: Map<string, VanillaPackFilesCacheRecord>;
  decodedEntries: Map<string, VanillaPackFilesCacheEntry | null>;
}
let vanillaPackFilesCacheIndex: LazyVanillaPackFilesCache | null | undefined;
let cacheIndexLoadPromise: Promise<LazyVanillaPackFilesCache | null> | undefined;
let cacheWriteTimer: ReturnType<typeof setTimeout> | undefined;
let cacheWritePromise: Promise<void> = Promise.resolve();
let dirtyRevision = 0;
let pendingHydratedUpdates = 0;
type CacheFileStamp = { size: number; mtimeMs: number };
let loadedCacheFileStamp: CacheFileStamp | null | undefined;

/** Benchmark-only override keeps the pre-Rust writer measurable with the real addon and zstd loaded. */
const forceTypeScriptWriterForBenchmark = (): boolean =>
  process.env.NODE_ENV === "test" && process.env.WHMM_S9_BENCH_WVFC_ENGINE === "typescript";

export const shouldUseVanillaPackFilesCacheWriter = (): boolean =>
  !getNativeBinding() || forceTypeScriptWriterForBenchmark();

const getCacheFileStamp = async (): Promise<CacheFileStamp | null> => {
  const cacheFilePath = getCacheFilePath();
  if (!cacheFilePath) return null;
  try {
    const stat = await fs.promises.stat(cacheFilePath);
    return { size: stat.size, mtimeMs: stat.mtimeMs };
  } catch {
    return null;
  }
};

const sameCacheFileStamp = (a: CacheFileStamp | null | undefined, b: CacheFileStamp | null): boolean =>
  a === b || (!!a && !!b && a.size === b.size && a.mtimeMs === b.mtimeMs);

/** Rust may atomically replace WVFC while this process holds a decoded copy. */
const refreshNativeCacheMemory = async (): Promise<void> => {
  if (shouldUseVanillaPackFilesCacheWriter() || loadedCacheFileStamp === undefined) return;
  const currentStamp = await getCacheFileStamp();
  if (sameCacheFileStamp(loadedCacheFileStamp, currentStamp)) return;
  vanillaPackFilesCache = null;
  vanillaPackFilesCacheMetadata = null;
  vanillaPackFilesCacheIndex = undefined;
  loadedCacheFileStamp = currentStamp;
};

const emptyCache = (): VanillaPackFilesCache => ({ version: CACHE_VERSION, entries: {} });

const getUserDataPath = (): string | undefined => {
  try {
    return app.getPath("userData");
  } catch {
    return undefined;
  }
};

const getCacheFilePath = (): string | undefined => {
  const userDataPath = getUserDataPath();
  return userDataPath ? nodePath.join(userDataPath, CACHE_FILE_NAME) : undefined;
};

/** The path is passed to the out-of-process asset host so it can share this cache. */
export const getVanillaPackFilesCachePath = (): string | undefined => getCacheFilePath();

/** Rust WVFC reader used by addon-on `readPack`; cache misses fall through to the live Rust pack reader. */
export const getCurrentVanillaPackIndexNative = async (packPath: string): Promise<CachedVanillaPackIndex | undefined> => {
  if (shouldUseVanillaPackFilesCacheWriter() || !isCurrentGameVanillaPackPath(packPath)) return undefined;
  const cachePath = getCacheFilePath();
  if (!cachePath) return undefined;
  let stat: fs.Stats;
  try {
    stat = await fs.promises.stat(packPath);
  } catch {
    return undefined;
  }
  try {
    const record = await createMainCommands().vanillaPackFilesCachePack({ path: cachePath, packPath });
    if (
      record.kind !== "expanded" ||
      record.size !== stat.size ||
      record.lastChangedLocal !== stat.mtimeMs ||
      !Number.isSafeInteger(record.size) ||
      record.size! < 0 ||
      !Number.isSafeInteger(record.packFileCount) ||
      record.packFileCount < 0 ||
      !Array.isArray(record.packedFiles) ||
      !Array.isArray(record.dependencyPacks)
    ) {
      return undefined;
    }
    const packedFiles: VanillaCachedPackedFile[] = [];
    for (const packedFile of record.packedFiles) {
      if (
        !Number.isSafeInteger(packedFile.fileSize) ||
        packedFile.fileSize < 0 ||
        !Number.isSafeInteger(packedFile.startPos) ||
        packedFile.startPos! < 0 ||
        !Number.isSafeInteger(packedFile.startPos! + packedFile.fileSize) ||
        packedFile.startPos! + packedFile.fileSize > stat.size
      ) {
        return undefined;
      }
      packedFiles.push({
        name: packedFile.name,
        file_size: packedFile.fileSize,
        start_pos: packedFile.startPos!,
        is_compressed: packedFile.isCompressed === true,
      });
    }
    if (packedFiles.length !== record.packFileCount || !areValidCachedPackedFiles(packedFiles)) return undefined;
    const packHeader: PackHeader = {
      header: Buffer.from(record.header),
      byteMask: record.byteMask,
      refFileCount: record.refFileCount,
      pack_file_index_size: record.packFileIndexSize,
      pack_file_count: record.packFileCount,
      header_buffer: Buffer.from(record.headerBuffer),
    };
    if (!isValidCachedHeader(encodeHeader(packHeader))) return undefined;
    return {
      size: stat.size,
      lastChangedLocal: stat.mtimeMs,
      packedFiles,
      packHeader,
      dependencyPacks: [...record.dependencyPacks],
    };
  } catch {
    return undefined;
  }
};

const normalizeCachePath = (packPath: string): string => {
  try {
    return nodePath.resolve(packPath).toLowerCase();
  } catch {
    return packPath.replaceAll("/", "\\").toLowerCase();
  }
};

const metadataFromCache = (cache: VanillaPackFilesCache): Map<string, VanillaPackFilesCacheMetadataEntry> =>
  new Map(
    Object.entries(cache.entries).map(([packPath, entry]) => [
      normalizeCachePath(packPath),
      {
        size: entry.size,
        lastChangedLocal: entry.lastChangedLocal,
        hasExpandedIndex:
          Array.isArray(entry.packedFiles) && !!entry.packHeader && Array.isArray(entry.dependencyPacks),
      },
    ]),
  );

const loadVanillaPackFilesCacheIndex = async (): Promise<LazyVanillaPackFilesCache | null> => {
  if (vanillaPackFilesCache) return null;
  if (vanillaPackFilesCacheIndex !== undefined) return vanillaPackFilesCacheIndex;
  if (cacheIndexLoadPromise) return cacheIndexLoadPromise;

  const loadPromise = (async (): Promise<LazyVanillaPackFilesCache | null> => {
    const cacheFilePath = getCacheFilePath();
    if (!cacheFilePath) return null;
    const nativeWriter = !shouldUseVanillaPackFilesCacheWriter();

    for (let attempt = 0; attempt < (nativeWriter ? 2 : 1); attempt++) {
      const before = nativeWriter ? await getCacheFileStamp() : null;
      try {
        const compressed = await fs.promises.readFile(cacheFilePath);
        const bytes = Buffer.from(await zstdDecompress(compressed));
        const records = indexVanillaPackFilesCache(bytes);
        const after = nativeWriter ? await getCacheFileStamp() : null;
        if (nativeWriter && !sameCacheFileStamp(before, after)) continue;
        loadedCacheFileStamp = nativeWriter ? after : null;
        if (!records) return null;
        const recordsByNormalizedPath = new Map<string, VanillaPackFilesCacheRecord>();
        for (const record of records.values()) {
          const normalizedPath = normalizeCachePath(record.packPath);
          if (!recordsByNormalizedPath.has(normalizedPath)) recordsByNormalizedPath.set(normalizedPath, record);
        }
        return { bytes, records, recordsByNormalizedPath, decodedEntries: new Map() };
      } catch {
        const after = nativeWriter ? await getCacheFileStamp() : null;
        if (nativeWriter && !sameCacheFileStamp(before, after)) continue;
        loadedCacheFileStamp = nativeWriter ? after : null;
        return null;
      }
    }
    // The cache changed during both reads. Do not retain bytes that might belong to the replaced file.
    loadedCacheFileStamp = undefined;
    return null;
  })();
  cacheIndexLoadPromise = loadPromise;
  try {
    const loaded = await loadPromise;
    if (loadedCacheFileStamp === undefined) {
      vanillaPackFilesCacheIndex = undefined;
      return null;
    }
    vanillaPackFilesCacheIndex = loaded;
    return loaded;
  } finally {
    if (cacheIndexLoadPromise === loadPromise) cacheIndexLoadPromise = undefined;
  }
};

const loadVanillaPackFilesCacheMetadata = async (): Promise<Map<string, VanillaPackFilesCacheMetadataEntry>> => {
  if (vanillaPackFilesCache) {
    vanillaPackFilesCacheMetadata ??= metadataFromCache(vanillaPackFilesCache);
    return vanillaPackFilesCacheMetadata;
  }
  if (vanillaPackFilesCacheMetadata) return vanillaPackFilesCacheMetadata;
  const index = await loadVanillaPackFilesCacheIndex();
  if (vanillaPackFilesCache) {
    vanillaPackFilesCacheMetadata ??= metadataFromCache(vanillaPackFilesCache);
    return vanillaPackFilesCacheMetadata;
  }
  if (vanillaPackFilesCacheMetadata) return vanillaPackFilesCacheMetadata;
  vanillaPackFilesCacheMetadata = index
    ? new Map(
        [...index.records.values()].map((record) => [
          normalizeCachePath(record.packPath),
          {
            size: record.size,
            lastChangedLocal: record.lastChangedLocal,
            hasExpandedIndex: record.hasExpandedIndex,
          },
        ]),
      )
    : new Map<string, VanillaPackFilesCacheMetadataEntry>();
  return vanillaPackFilesCacheMetadata;
};

const findEntry = (
  cache: VanillaPackFilesCache,
  packPath: string,
): [string, VanillaPackFilesCacheEntry] | undefined => {
  const direct = cache.entries[packPath];
  if (direct) return [packPath, direct];

  const normalizedPath = normalizeCachePath(packPath);
  const matchingEntry = Object.entries(cache.entries).find(
    ([cachedPath]) => normalizeCachePath(cachedPath) === normalizedPath,
  );
  return matchingEntry;
};

const isCacheEntry = (value: unknown): value is VanillaPackFilesCacheEntry => {
  if (!value || typeof value !== "object") return false;
  const entry = value as Partial<VanillaPackFilesCacheEntry>;
  const hasExpandedIndex =
    Array.isArray(entry.packedFiles) &&
    !!entry.packHeader &&
    typeof entry.packHeader === "object" &&
    Array.isArray(entry.dependencyPacks);
  const hasNamesOnlyIndex =
    Array.isArray(entry.packedFileNames) && entry.packedFileNames.every((name) => typeof name === "string");
  return (
    typeof entry.size === "number" &&
    typeof entry.lastChangedLocal === "number" &&
    (hasExpandedIndex || hasNamesOnlyIndex)
  );
};

/** Loads the versioned cache. A pre-versioned cache is deliberately treated as empty. */
export const loadVanillaPackFilesCache = async (): Promise<VanillaPackFilesCache> => {
  if (!shouldUseVanillaPackFilesCacheWriter()) await refreshNativeCacheMemory();
  if (vanillaPackFilesCache) return vanillaPackFilesCache;
  if (cacheLoadPromise) return cacheLoadPromise;

  cacheLoadPromise = (async () => {
    const index = await loadVanillaPackFilesCacheIndex();
    if (!index) {
      const empty = emptyCache();
      if (loadedCacheFileStamp !== undefined) {
        vanillaPackFilesCache = empty;
        vanillaPackFilesCacheMetadata = metadataFromCache(empty);
      }
      return vanillaPackFilesCache ?? empty;
    }

    try {
      const parsed = decodeVanillaPackFilesCache(index.bytes);
      if (!parsed) {
        vanillaPackFilesCache = emptyCache();
        vanillaPackFilesCacheMetadata = metadataFromCache(vanillaPackFilesCache);
        vanillaPackFilesCacheIndex = null;
        return vanillaPackFilesCache;
      }

      const entries = Object.fromEntries(
        Object.entries(parsed.entries).filter(([, entry]) => isCacheEntry(entry)),
      ) as Record<string, VanillaPackFilesCacheEntry>;
      vanillaPackFilesCache = { version: CACHE_VERSION, entries };
      vanillaPackFilesCacheMetadata = metadataFromCache(vanillaPackFilesCache);
      // Once the complete cache is hydrated, retain only its decoded entries.
      vanillaPackFilesCacheIndex = null;
    } catch {
      vanillaPackFilesCache = emptyCache();
      vanillaPackFilesCacheMetadata = metadataFromCache(vanillaPackFilesCache);
      vanillaPackFilesCacheIndex = null;
    }
    return vanillaPackFilesCache;
  })();

  try {
    return await cacheLoadPromise;
  } finally {
    cacheLoadPromise = undefined;
  }
};

const writeCacheNow = async (): Promise<void> => {
  // A pure lazy read does not make the cache dirty. Mutations hydrate the full
  // cache before applying their update, so a pending write always has a complete view.
  const cache = vanillaPackFilesCache;
  if (!cache) return;
  const revision = dirtyRevision;
  const cacheFilePath = getCacheFilePath();
  if (!cacheFilePath) return;

  const temporaryPath = `${cacheFilePath}.building`;
  try {
    await fs.promises.mkdir(nodePath.dirname(cacheFilePath), { recursive: true });
    const binary = encodeVanillaPackFilesCache(cache);
    const compressed = await zstdCompress(binary, CACHE_COMPRESSION_LEVEL);
    await fs.promises.writeFile(temporaryPath, compressed);
    await fs.promises.rename(temporaryPath, cacheFilePath);
    if (cache === vanillaPackFilesCache && revision === dirtyRevision) dirtyRevision = 0;
  } catch (error) {
    console.error("Failed to save vanilla pack files cache:", error);
    try {
      await fs.promises.rm(temporaryPath, { force: true });
    } catch {
      // The cache is disposable; leave the next write to try again.
    }
  }
};

const queueCacheWrite = (): void => {
  if (cacheWriteTimer) return;
  cacheWriteTimer = setTimeout(() => {
    cacheWriteTimer = undefined;
    cacheWritePromise = cacheWritePromise.then(writeCacheNow);
  }, 100);
};

/** Flushes pending cache updates. Most pack reads use the debounced write path. */
export const saveVanillaPackFilesCache = async (): Promise<void> => {
  if (!shouldUseVanillaPackFilesCacheWriter()) return;
  // If a vanilla index update is still hydrating the cache, let it apply before
  // the write is queued. With only lazy reads, this remains a no-op.
  if (cacheLoadPromise) await cacheLoadPromise;
  if (cacheWriteTimer) {
    clearTimeout(cacheWriteTimer);
    cacheWriteTimer = undefined;
  }
  cacheWritePromise = cacheWritePromise.then(writeCacheNow);
  await cacheWritePromise;
};

/** Drop clean cache-owned references without invalidating readers or forcing a disk write. */
export const releasePackFileCachesAfterLaunch = (): void => {
  if (dirtyRevision || pendingHydratedUpdates || cacheLoadPromise || cacheIndexLoadPromise) return;
  vanillaPackFilesCache = null;
  vanillaPackFilesCacheIndex = undefined;
  vanillaPackFilesCacheMetadata = null;
};

/** The host/manager cache is restricted to packs named by the current game manifest. */
export const isCurrentGameVanillaPackPath = (packPath: string): boolean => {
  const normalizedTarget = normalizeCachePath(packPath);
  return getVanillaPackPathsInLoadOrder().some(
    (vanillaPackPath) => normalizeCachePath(vanillaPackPath) === normalizedTarget,
  );
};

const encodeHeader = (packHeader: PackHeader): VanillaCachedPackHeader => ({
  header: Buffer.from(packHeader.header),
  byteMask: packHeader.byteMask,
  refFileCount: packHeader.refFileCount,
  pack_file_index_size: packHeader.pack_file_index_size,
  pack_file_count: packHeader.pack_file_count,
  header_buffer: Buffer.from(packHeader.header_buffer),
});

const isValidCachedHeader = (packHeader: VanillaCachedPackHeader): boolean =>
  Buffer.isBuffer(packHeader.header) &&
  Buffer.isBuffer(packHeader.header_buffer) &&
  typeof packHeader.byteMask === "number" &&
  typeof packHeader.refFileCount === "number" &&
  typeof packHeader.pack_file_index_size === "number" &&
  typeof packHeader.pack_file_count === "number";

const decodeHeader = (packHeader: VanillaCachedPackHeader): PackHeader | undefined => {
  if (!isValidCachedHeader(packHeader)) return undefined;

  return {
    header: Buffer.from(packHeader.header),
    byteMask: packHeader.byteMask,
    refFileCount: packHeader.refFileCount,
    pack_file_index_size: packHeader.pack_file_index_size,
    pack_file_count: packHeader.pack_file_count,
    header_buffer: Buffer.from(packHeader.header_buffer),
  };
};

const areValidCachedPackedFiles = (packedFiles: VanillaCachedPackedFile[]): boolean =>
  !packedFiles.some(
    (packedFile) =>
      !packedFile ||
      typeof packedFile.name !== "string" ||
      typeof packedFile.file_size !== "number" ||
      typeof packedFile.start_pos !== "number" ||
      typeof packedFile.is_compressed !== "boolean",
  );

const decodePackedFiles = (packedFiles: VanillaCachedPackedFile[]): PackedFile[] | undefined => {
  if (!areValidCachedPackedFiles(packedFiles)) return undefined;
  return packedFiles.map((packedFile) => ({ ...packedFile }));
};

export const getCachedVanillaPackIndexFromEntry = (
  entry: VanillaPackFilesCacheEntry | undefined,
): CachedVanillaPackIndex | undefined => {
  if (!entry || !isCacheEntry(entry)) return undefined;
  if (!entry.packedFiles || !entry.packHeader || !entry.dependencyPacks) return undefined;
  const packedFiles = decodePackedFiles(entry.packedFiles);
  const packHeader = decodeHeader(entry.packHeader);
  if (!packedFiles || !packHeader) return undefined;
  return {
    size: entry.size,
    lastChangedLocal: entry.lastChangedLocal,
    packedFiles,
    packHeader,
    dependencyPacks: [...entry.dependencyPacks],
  };
};

const hasValidExpandedIndex = (entry: VanillaPackFilesCacheEntry | undefined): boolean =>
  !!entry &&
  isCacheEntry(entry) &&
  !!entry.packedFiles &&
  !!entry.packHeader &&
  !!entry.dependencyPacks &&
  areValidCachedPackedFiles(entry.packedFiles) &&
  isValidCachedHeader(entry.packHeader);

export const getVanillaPackFilesCacheEntry = (
  cache: VanillaPackFilesCache,
  packPath: string,
): VanillaPackFilesCacheEntry | undefined => findEntry(cache, packPath)?.[1];

/** Returns a current, expanded entry or undefined for a stale/missing/non-vanilla pack. */
export const getCurrentVanillaPackFilesCacheEntry = async (
  packPath: string,
): Promise<VanillaPackFilesCacheEntry | undefined> => {
  if (!isCurrentGameVanillaPackPath(packPath)) return undefined;
  await refreshNativeCacheMemory();

  let stat: fs.Stats;
  try {
    stat = await fs.promises.stat(packPath);
  } catch {
    return undefined;
  }

  const entry = await getCacheEntryForPack(packPath);
  if (!entry || entry.size !== stat.size || entry.lastChangedLocal !== stat.mtimeMs) return undefined;
  return hasValidExpandedIndex(entry) ? entry : undefined;
};

const getCacheEntryForPack = async (packPath: string): Promise<VanillaPackFilesCacheEntry | undefined> => {
  if (vanillaPackFilesCache) return getVanillaPackFilesCacheEntry(vanillaPackFilesCache, packPath);

  const index = await loadVanillaPackFilesCacheIndex();
  if (vanillaPackFilesCache) return getVanillaPackFilesCacheEntry(vanillaPackFilesCache, packPath);
  if (!index) return undefined;

  const normalizedPath = normalizeCachePath(packPath);
  const record = index.records.get(packPath) ?? index.recordsByNormalizedPath.get(normalizedPath);
  if (!record) return undefined;
  const cached = index.decodedEntries.get(record.packPath);
  if (cached !== undefined) return cached ?? undefined;

  const entry = decodeVanillaPackFilesCacheRecord(index.bytes, record);
  index.decodedEntries.set(record.packPath, entry ?? null);
  return entry;
};

/**
 * Lightweight freshness check used before starting WH3AssetHost. Unlike
 * getCurrentVanillaPackIndex(), this does not clone every packed-file entry
 * merely to determine whether a current expanded index is already cached.
 */
export const hasCurrentVanillaPackIndex = async (packPath: string): Promise<boolean> => {
  if (!isCurrentGameVanillaPackPath(packPath)) return false;
  await refreshNativeCacheMemory();

  let stat: fs.Stats;
  try {
    stat = await fs.promises.stat(packPath);
  } catch {
    return false;
  }

  const metadata = await loadVanillaPackFilesCacheMetadata();
  const entry = metadata.get(normalizeCachePath(packPath));
  return !!entry && entry.size === stat.size && entry.lastChangedLocal === stat.mtimeMs && entry.hasExpandedIndex;
};

export const getCurrentVanillaPackIndex = async (packPath: string): Promise<CachedVanillaPackIndex | undefined> => {
  if (!shouldUseVanillaPackFilesCacheWriter()) return getCurrentVanillaPackIndexNative(packPath);
  const entry = await getCurrentVanillaPackFilesCacheEntry(packPath);
  return getCachedVanillaPackIndexFromEntry(entry);
};

const createCacheEntry = (
  size: number,
  lastChangedLocal: number,
  packedFiles: readonly PackedFile[],
  packHeader: PackHeader,
  dependencyPacks: readonly string[],
): VanillaPackFilesCacheEntry => ({
  size,
  lastChangedLocal,
  packedFiles: packedFiles.map(({ name, file_size, start_pos, is_compressed }) => ({
    name,
    file_size,
    start_pos,
    is_compressed: is_compressed === true,
  })),
  packHeader: encodeHeader(packHeader),
  dependencyPacks: [...dependencyPacks],
});

/** Records only pack-index data; payload buffers and parsed table fields never enter the cache. */
export const rememberVanillaPackIndex = (
  packPath: string,
  size: number,
  lastChangedLocal: number,
  packedFiles: readonly PackedFile[],
  packHeader: PackHeader,
  dependencyPacks: readonly string[],
): void => {
  if (!shouldUseVanillaPackFilesCacheWriter()) return;
  if (!isCurrentGameVanillaPackPath(packPath)) return;
  const cacheEntry = createCacheEntry(size, lastChangedLocal, packedFiles, packHeader, dependencyPacks);
  const cacheKey = nodePath.resolve(packPath);

  const apply = (cache: VanillaPackFilesCache): void => {
    dirtyRevision++;
    cache.entries[cacheKey] = cacheEntry;
    vanillaPackFilesCacheMetadata?.set(normalizeCachePath(cacheKey), {
      size,
      lastChangedLocal,
      hasExpandedIndex: true,
    });
    queueCacheWrite();
  };

  if (vanillaPackFilesCache) {
    apply(vanillaPackFilesCache);
    return;
  }

  pendingHydratedUpdates++;
  void loadVanillaPackFilesCache()
    .then(apply)
    .catch((error) => {
      console.error("Failed to update vanilla pack files cache:", error);
    })
    .finally(() => {
      pendingHydratedUpdates--;
    });
};
