/**
 * Owns the vanilla pack index file: finding it, deciding whether it still applies, building it when
 * it does not, and handing it out.
 *
 * Everything Electron-shaped lives here so `./format` stays pure and testable, matching how the
 * vanilla DB cache is split. Built lazily on the first request and reused from then on.
 *
 * Building costs roughly two seconds and a few hundred megabytes of peak memory, because it has to
 * materialize every vanilla file name once to sort them. Loading the built file costs neither - it
 * never creates a string - which is why this is written to disk rather than rebuilt per session.
 */

import { compress as zstdCompress, decompress as zstdDecompress } from "../native/zstd";
import { app } from "electron";
import * as fs from "fs";
import * as nodePath from "path";

import appData from "../appData";
import { SupportedGames } from "../supportedGames";
import {
  VanillaDbCacheBuildPhase,
  VanillaDbCacheBuildStatus,
  reportVanillaDbCacheBuildProgress,
} from "../vanillaDbCache/progress";
import { createCacheRebuildPolicy } from "../vanillaDbCache/rebuildPolicy";
import type { VanillaPackIndexArg } from "../backend/bindings";
import { getVanillaPackPathsFor } from "../utility/vanillaPackPaths";
import {
  VanillaPackIndex,
  VanillaPackIndexIdentity,
  buildVanillaPackIndex,
  decodeVanillaPackIndex,
  encodeVanillaPackIndex,
  isVanillaPackIndexCurrent,
} from "./format";

/** Matches the level the other caches under userData are written at. */
const CACHE_COMPRESSION_LEVEL = 1;

const cacheFileName = (game: string) => `vanilla-pack-index-${game}.bin`;

/** Where the game's vanilla pack index file lives; it may not exist yet. */
export const getVanillaPackIndexFilePath = (game: string) =>
  nodePath.join(app.getPath("userData"), cacheFileName(game));

const indexByGame = new Map<string, VanillaPackIndex>();
/** In flight builds, so several callers arriving at once do not each parse 260 pack indices. */
const buildsInFlight = new Map<string, Promise<VanillaPackIndex | undefined>>();
/** Stops an index that keeps coming back broken from being rebuilt on every request. */
const rebuildPolicy = createCacheRebuildPolicy();

/**
 * What one request for the index is about. Everything it needs from `appData` is read ONCE, synchronously and cheaply
 * (game, data folder, vanilla pack names), when it is captured; the pack paths and the identity are worked out from that
 * capture, at most once each, the first time they are wanted, and never read `appData`. So a game switch (or a changed
 * pack name list) while the request is in use cannot mix two games: the identity, the build, the save and the confirmed
 * path of one request all belong to the game it was captured for.
 */
export interface VanillaPackIndexRequest {
  readonly game: SupportedGames;
  readonly dataFolder: string | undefined;
  readonly packNames: readonly string[];
  /** The vanilla packs of the capture that exist, in load order. */
  packPaths(): readonly string[];
  /** One manifest stat on the first call. Undefined: no data folder, no packs or no manifest. */
  identity(): VanillaPackIndexIdentity | undefined;
}

/**
 * The request for explicit inputs: what the main-process adapter (`./main`) builds from the capture Rust took of the app
 * state, so the request has the shape the callers and the store use.
 */
export const createVanillaPackIndexRequest = (
  game: SupportedGames,
  dataFolder: string | undefined,
  packNames: readonly string[],
): VanillaPackIndexRequest => {
  let paths: readonly string[] | undefined;
  let identity: { value: VanillaPackIndexIdentity | undefined } | undefined;
  const request: VanillaPackIndexRequest = {
    game,
    dataFolder,
    packNames,
    packPaths: () => (paths ??= [...getVanillaPackPathsFor(game, dataFolder, packNames)]),
    identity: () => {
      if (identity) return identity.value;
      identity = { value: undefined };
      if (!dataFolder) return undefined;
      const packPaths = request.packPaths();
      if (packPaths.length === 0) return undefined;
      try {
        // One stat stands in for all 260 packs: a game update rewrites the manifest that names them.
        const manifestStat = fs.statSync(nodePath.join(dataFolder, "manifest.txt"));
        identity.value = {
          game,
          dataFolder,
          manifestSize: manifestStat.size,
          manifestMtimeMs: manifestStat.mtimeMs,
          packCount: packPaths.length,
        };
      } catch {
        // No manifest: no index can exist.
      }
      return identity.value;
    },
  };
  return request;
};

export const captureVanillaPackIndexRequest = (): VanillaPackIndexRequest => {
  const game = appData.currentGame;
  // Copied: the set may be changed in place later.
  return createVanillaPackIndexRequest(game, appData.gamesToGameFolderPaths[game]?.dataFolder, [
    ...appData.allVanillaPackNames,
  ]);
};

const identityKey = (identity: VanillaPackIndexIdentity): string => JSON.stringify(identity);

let nextBuildId = 0;

/**
 * Reports on the same channel and card the database cache uses; `kind` is what tells them apart.
 *
 * Both builds are lazy, both hold the main process for a couple of seconds, and both want to say
 * "this is happening, it finishes once" - so they share the surface rather than each growing one.
 */
const reportProgress = (
  identity: VanillaPackIndexIdentity,
  buildId: string,
  phase: VanillaDbCacheBuildPhase,
  percent: number,
  status: VanillaDbCacheBuildStatus = "running",
  detail?: string,
): void => {
  reportVanillaDbCacheBuildProgress({
    buildId,
    game: identity.game,
    kind: "packIndex",
    phase,
    percent,
    status,
    detail,
  });
};

/** The file's stamp, or undefined when it is not there. */
const statOf = (path: string): FileStamp | undefined => {
  try {
    const stat = fs.statSync(path);
    return { size: stat.size, mtimeMs: stat.mtimeMs };
  } catch {
    return undefined;
  }
};

interface FileStamp {
  size: number;
  mtimeMs: number;
}

const sameStamp = (a: FileStamp | undefined, b: FileStamp | undefined): boolean =>
  !!a && !!b && a.size === b.size && a.mtimeMs === b.mtimeMs;

/** The index of the file and the stamp the file had before and after it was read (equal: nothing replaced it meanwhile). */
const loadFromDisk = async (
  cacheFilePath: string,
  identity: VanillaPackIndexIdentity,
): Promise<{ index: VanillaPackIndex; stamp: FileStamp | undefined } | undefined> => {
  try {
    const before = statOf(cacheFilePath);
    const compressed = await fs.promises.readFile(cacheFilePath);
    const decoded = decodeVanillaPackIndex(Buffer.from(await zstdDecompress(compressed)));
    if (!decoded || !isVanillaPackIndexCurrent(decoded, identity)) return undefined;
    const after = statOf(cacheFilePath);
    return { index: decoded, stamp: sameStamp(before, after) ? after : undefined };
  } catch {
    // Missing or unreadable is the normal first-run case, not something to report.
    return undefined;
  }
};

/**
 * The stamp of the file the write put in place, or undefined when it failed. A failed write leaves the earlier file
 * untouched (it is renamed into place). The stamp is taken from the finished `.building` file BEFORE the rename: the
 * rename keeps size and mtime, and nothing can have replaced the file in between.
 */
const writeToDisk = async (cacheFilePath: string, index: VanillaPackIndex): Promise<FileStamp | undefined> => {
  const temporaryPath = `${cacheFilePath}.building`;
  try {
    const compressed = await zstdCompress(encodeVanillaPackIndex(index), CACHE_COMPRESSION_LEVEL);
    // Written aside and renamed, so a crash mid-write cannot leave a half file where a whole one was.
    await fs.promises.writeFile(temporaryPath, compressed);
    const stat = await fs.promises.stat(temporaryPath);
    await fs.promises.rename(temporaryPath, cacheFilePath);
    return { size: stat.size, mtimeMs: stat.mtimeMs };
  } catch (error) {
    console.error(`vanilla pack index: could not write ${cacheFilePath}:`, error);
    try {
      await fs.promises.rm(temporaryPath, { force: true });
    } catch {
      // Nothing further to do; the next build overwrites it anyway.
    }
    return undefined;
  }
};

/**
 * What the game's cache file is known to hold: the identity key, the file's stamp and a confirmation number. It is used
 * only while the file still has the stamp, so a file replaced by another process is not confirmed. Each time a file is
 * newly confirmed (a load, a write) it gets a number higher than any before; a record restored after a failed write
 * keeps its own.
 */
interface ConfirmedFile extends FileStamp {
  key: string;
  confirmation: number;
}

const confirmedFiles = new Map<string, ConfirmedFile>();
let lastConfirmation = 0;

/** The record of `key` if the file still has the stamp recorded for it (a stale record is forgotten). */
const confirmedRecord = (game: string, key: string, cacheFilePath: string): ConfirmedFile | undefined => {
  const record = confirmedFiles.get(game);
  if (!record || record.key !== key) return undefined;
  if (sameStamp(record, statOf(cacheFilePath))) return record;
  confirmedFiles.delete(game);
  return undefined;
};

/**
 * Bumped when a write of the game's file starts and when it ends: odd while a write is running, even otherwise. A
 * load may record what it read only if the epoch was even when it started and has not moved since, i.e. no write was
 * running at the start and none started or ended during the read.
 */
const writeEpoch = new Map<string, number>();
const bumpWriteEpoch = (game: string) => writeEpoch.set(game, (writeEpoch.get(game) ?? 0) + 1);
/** Writes in flight by identity key, so concurrent callers share one. */
const writesInFlight = new Map<string, Promise<boolean>>();
/** Every write goes through this chain: the `.building` temporary file is one name per game, never written twice at once. */
let writeChain: Promise<unknown> = Promise.resolve();

const persist = (key: string, game: string, cacheFilePath: string, index: VanillaPackIndex): Promise<boolean> => {
  const shared = writesInFlight.get(key);
  if (shared) return shared;
  let previous: ConfirmedFile | undefined;
  const write = writeChain
    .then(() => {
      // Forgotten before the rename can replace the file, so nobody is told the old identity is on disk meanwhile.
      // (The epoch turns odd here and even again below, on success and failure alike.)
      previous = confirmedFiles.get(game);
      confirmedFiles.delete(game);
      bumpWriteEpoch(game);
      return writeToDisk(cacheFilePath, index);
    })
    .catch(() => undefined)
    .then((stamp) => {
      bumpWriteEpoch(game);
      // Replaces any other identity of this game: the file holds this one now, under a new confirmation number.
      if (stamp) confirmedFiles.set(game, { key, ...stamp, confirmation: ++lastConfirmation });
      // A failed write leaves the earlier file in place (rename is the only step that replaces it); its record comes
      // back with its own number and is used only while the file still has its stamp.
      else if (previous !== undefined && !confirmedFiles.has(game) && fs.existsSync(cacheFilePath)) {
        confirmedFiles.set(game, previous);
      }
      if (writesInFlight.get(key) === write) writesInFlight.delete(key);
      return !!stamp;
    });
  writesInFlight.set(key, write);
  writeChain = write;
  return write;
};

/**
 * Hands the event loop a turn.
 *
 * `readPack` does its work in synchronous `fs.readSync` calls, so awaiting it only drains microtasks
 * - over a 260 pack read the loop never reaches the macrotask phase at all, and every progress
 * message queues up to be delivered after the build has already finished. Measured over a full
 * Warhammer III install, yielding between packs costs nothing and is if anything slightly faster.
 */
const yieldToEventLoop = (): Promise<void> => new Promise((resolve) => setImmediate(resolve));

const buildFromPacks = async (
  request: VanillaPackIndexRequest,
  identity: VanillaPackIndexIdentity,
  buildId: string,
): Promise<VanillaPackIndex> => {
  const packPaths = request.packPaths();
  // Imported here rather than at module load: packFileSerializer pulls in a large dependency graph,
  // and nothing needs it until an index actually has to be built.
  const { readPack } = await import("../packFileSerializer");

  const startTime = performance.now();
  const packs: Array<{ packName: string; fileNames: string[] }> = [];

  // Announced and yielded before the first pack, so the card is on screen for the whole build
  // rather than appearing once the expensive part is already over.
  reportProgress(identity, buildId, "reading-packs", 5);
  await yieldToEventLoop();

  for (const packPath of packPaths) {
    try {
      // Sorting is the single most expensive part of reading an index and the names get sorted
      // together below anyway.
      const indexedPack = await readPack(packPath, {
        skipParsingTables: true,
        skipSorting: true,
        // The header is checked against this game, not whichever one is current by the time the pack is read.
        game: request.game,
      });
      packs.push({
        packName: nodePath.basename(packPath),
        fileNames: indexedPack.packedFiles.map((packedFile) => packedFile.name),
      });
    } catch (error) {
      // A pack that will not parse is left out rather than failing the whole index: every consumer
      // falls back to reading packs directly, so a gap costs speed, not correctness.
      console.warn(`vanilla pack index: could not index ${packPath}:`, error);
    }
    // Reading the packs is most of the build and splits evenly across them, so it carries the bar
    // from 5% to 70%.
    reportProgress(
      identity,
      buildId,
      "reading-packs",
      5 + (packs.length / packPaths.length) * 65,
      "running",
      nodePath.basename(packPath),
    );
    await yieldToEventLoop();
  }

  // Sorting and encoding ~680,000 names is one indivisible step with nothing to report inside it,
  // so the bar is moved before it rather than during.
  reportProgress(identity, buildId, "encoding", 70);
  await yieldToEventLoop();

  const index = buildVanillaPackIndex(identity, packs);
  console.log(
    `vanilla pack index: built from ${packs.length} pack(s), ${index.block.count} file(s), in ${(
      performance.now() - startTime
    ).toFixed(0)}ms`,
  );
  return index;
};

/** The index of a request's identity: from memory, from the file, or built (and written) from the request's packs. */
const obtainIndex = async (
  request: VanillaPackIndexRequest,
  identity: VanillaPackIndexIdentity,
): Promise<VanillaPackIndex | undefined> => {
  const key = identityKey(identity);
  const cached = indexByGame.get(key);
  if (cached) return cached;

  const inFlight = buildsInFlight.get(key);
  if (inFlight) return inFlight;

  if (!rebuildPolicy.mayBuild(key)) return undefined;

  const work = (async (): Promise<VanillaPackIndex | undefined> => {
    const cacheFilePath = nodePath.join(app.getPath("userData"), cacheFileName(identity.game));
    const buildId = `${identity.game}-packIndex-${++nextBuildId}`;
    try {
      // Loading is a single 38ms read, so nothing is reported for it: a card that flickered up and
      // straight back down would be noise.
      const epoch = writeEpoch.get(identity.game) ?? 0;
      const fromDisk = await loadFromDisk(cacheFilePath, identity);
      if (fromDisk) {
        console.log(`vanilla pack index: loaded ${fromDisk.index.block.count} file(s) from ${cacheFilePath}`);
        indexByGame.set(key, fromDisk.index);
        // A write that was running at the start, or started or ended during the read, may have replaced the file we
        // read, and so may anything else (the stamp before and after the read must be the same).
        if (epoch % 2 === 0 && (writeEpoch.get(identity.game) ?? 0) === epoch && fromDisk.stamp) {
          const known = confirmedFiles.get(identity.game);
          if (!(known && known.key === key && sameStamp(known, fromDisk.stamp))) {
            confirmedFiles.set(identity.game, { key, ...fromDisk.stamp, confirmation: ++lastConfirmation });
          }
        }
        return fromDisk.index;
      }

      const built = await buildFromPacks(request, identity, buildId);
      indexByGame.set(key, built);

      reportProgress(identity, buildId, "writing", 90);
      await persist(key, identity.game, cacheFilePath, built);

      reportProgress(identity, buildId, "complete", 100, "complete");
      return built;
    } catch (error) {
      const { abandoned } = rebuildPolicy.recordRecoverableFailure(key);
      console.error(
        `vanilla pack index: build failed${abandoned ? " and will not be retried this session" : ""}:`,
        error,
      );
      reportProgress(
        identity,
        buildId,
        "complete",
        0,
        "failed",
        error instanceof Error ? error.message : "File index build failed",
      );
      return undefined;
    } finally {
      buildsInFlight.delete(key);
    }
  })();

  buildsInFlight.set(key, work);
  return work;
};

/**
 * The vanilla pack index for the current game, building it if there is no usable file.
 *
 * Undefined means "no index available" - no data folder, no manifest, or a build that failed. Every
 * caller must have a path that works without it. For callers that only need the index in memory: it does not wait for
 * the file to be written any more than it ever did.
 */
export const getVanillaPackIndex = async (): Promise<VanillaPackIndex | undefined> => {
  const request = captureVanillaPackIndexRequest();
  const identity = request.identity();
  return identity ? obtainIndex(request, identity) : undefined;
};

export interface ResolvedVanillaPackIndex {
  /** The index in memory, if there is one. */
  index?: VanillaPackIndex;
  /**
   * What Rust is given. `null` ONLY when no index can exist (no data folder, no packs, no manifest). Otherwise always the
   * identity, with `path: null` when the file is not confirmed (also after a failed build or a blocked one).
   */
  arg: VanillaPackIndexArg | null;
  /** The confirmation number behind `arg.path`, else undefined. */
  confirmation?: number;
}

export interface ResolveVanillaPackIndexOptions {
  /** Retry a failed write of the file (default true). A write in progress is waited for either way. */
  retryFailedSave?: boolean;
}

/**
 * The index of a request and, if the file on disk is confirmed to hold exactly that index, its path: Rust checks the
 * identity it is given, so what is handed out is the one identity of the request, never a second manifest stat.
 * Waits for a write in flight, retries a failed write once per call (unless asked not to) and never rejects.
 */
export const resolveVanillaPackIndex = async (
  request: VanillaPackIndexRequest,
  options: ResolveVanillaPackIndexOptions = {},
): Promise<ResolvedVanillaPackIndex> => {
  let identity: VanillaPackIndexIdentity | undefined;
  try {
    identity = request.identity();
    if (!identity) return { arg: null };
    const asArg = (path: string | null): VanillaPackIndexArg => ({
      identity: identity as VanillaPackIndexIdentity,
      path,
    });
    const key = identityKey(identity);
    const index = await obtainIndex(request, identity);
    if (!index) return { arg: asArg(null) };

    const cacheFilePath = nodePath.join(app.getPath("userData"), cacheFileName(identity.game));
    const inFlight = writesInFlight.get(key);
    if (inFlight) await inFlight;
    let record = confirmedRecord(identity.game, key, cacheFilePath);
    if (!record && options.retryFailedSave !== false) {
      if (await persist(key, identity.game, cacheFilePath, index))
        record = confirmedRecord(identity.game, key, cacheFilePath);
      else console.warn("vanilla pack index: the index file could not be written; callers fall back to the db pack");
    }
    return record
      ? { index, arg: asArg(cacheFilePath), confirmation: record.confirmation }
      : { index, arg: asArg(null) };
  } catch (error) {
    console.warn("vanilla pack index: could not provide the index file:", error);
    return { arg: identity ? { identity, path: null } : null };
  }
};

/**
 * The confirmation number of the CURRENT game's index file if it is confirmed right now and still has its stamp, else
 * undefined. Only stats: no load, build, save or await; never throws.
 */
export const getConfirmedVanillaPackIndexNumber = (): number | undefined => {
  try {
    const request = captureVanillaPackIndexRequest();
    const identity = request.identity();
    if (!identity) return undefined;
    const cacheFilePath = nodePath.join(app.getPath("userData"), cacheFileName(identity.game));
    return confirmedRecord(identity.game, identityKey(identity), cacheFilePath)?.confirmation;
  } catch {
    return undefined;
  }
};

/** Drops what is held in memory (the file on disk, and what it is known to hold, are not affected). The file on disk stands or falls on its own identity. */
export const clearVanillaPackIndexCache = (): void => {
  indexByGame.clear();
  buildsInFlight.clear();
};
