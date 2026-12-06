/**
 * Main-process adapter for the Rust-owned vanilla DB cache (WDBC) and localisation cache (WLCC) stores. With the addon,
 * Rust is the only writer of both: it takes the identity, builds, validates, publishes and confirms the file, and these
 * helpers only pass the request and map the answer back. The TS stores (`vanillaDbCache/store`, `vanillaLocCache/store`)
 * stay for `WHMM_NATIVE=off` and the headless tools.
 */
import { app } from "electron";
import * as nodePath from "path";
import appData from "./appData";
import type {
  LocFileOrder,
  VanillaCachesDiscardCorruptResult,
  VanillaDbCacheEnsureResult,
  VanillaLocCacheEnsureResult,
  VanillaPackFilesCacheEnsureArgs,
  VanillaPackFilesCacheEnsureResult,
} from "./backend/bindings";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import { getNativeBinding } from "./native/loader";
import { getSchemaFilePath } from "./schema";
import { gameToPackWithDBTablesName, type SupportedGames } from "./supportedGames";
import { createCacheBuildGeneration } from "./vanillaDbCache/buildGeneration";
import {
  reportVanillaDbCacheBuildProgress,
  type VanillaDbCacheBuildPhase,
  type VanillaDbCacheBuildStatus,
} from "./vanillaDbCache/progress";

/** One counter for both caches: Rust compares generations per userData root, and a game switch moves both. */
export const vanillaCacheGeneration = createCacheBuildGeneration();

let nextRequest = 0;
const inFlight = new Set<string>();
let progressSubscribed = false;

const subscribeProgress = () => {
  if (progressSubscribed) return;
  progressSubscribed = true;
  subscribeBackendEvents((name, payloadJson) => {
    if (name !== "vanilla_db_cache_build_progress") return;
    try {
      const event = JSON.parse(payloadJson) as {
        buildId: string;
        game: string;
        phase: string;
        percent: number | null;
        status: string;
        detail: string | null;
      };
      const phases = new Set(["indexing", "parsing", "encoding", "validating", "writing", "complete"]);
      const statuses = new Set(["running", "complete", "failed", "cancelled"]);
      if (!phases.has(event.phase) || !statuses.has(event.status)) return;
      reportVanillaDbCacheBuildProgress({
        buildId: event.buildId,
        game: event.game,
        phase: event.phase as VanillaDbCacheBuildPhase,
        percent: Math.max(0, Math.min(100, event.percent ?? 0)),
        status: event.status as VanillaDbCacheBuildStatus,
        detail: event.detail ?? undefined,
      });
    } catch (error) {
      console.warn("Could not parse native vanilla DB cache progress:", error);
    }
  });
};

/** Runs one native ensure under a request id, so a game switch or `shouldCancel` can cancel it. */
const runCancellable = async <T>(run: (requestId: string) => Promise<T>, shouldCancel?: () => boolean): Promise<T> => {
  const requestId = `vanilla-cache-ensure-${++nextRequest}`;
  inFlight.add(requestId);
  let timer: ReturnType<typeof setInterval> | undefined;
  if (shouldCancel) {
    timer = setInterval(() => {
      if (shouldCancel()) cancelRequest(requestId);
    }, 50);
  }
  try {
    return await run(requestId);
  } finally {
    if (timer) clearInterval(timer);
    inFlight.delete(requestId);
  }
};

const cancelRequest = (requestId: string) => {
  try {
    getMainBackend().cancel(requestId);
  } catch {
    // No addon or already finished: nothing is running.
  }
};

/** Cancels every in-flight native cache ensure (a game switch). The generation is moved by the caller. */
export const cancelNativeVanillaCacheEnsures = (): void => {
  for (const requestId of inFlight) cancelRequest(requestId);
};

export interface NativeDbCacheEnsure {
  /** The confirmed cache file (`opened` or `built`); undefined for every other status. */
  path: string | undefined;
  result: VanillaDbCacheEnsureResult;
}

/**
 * Ensures the vanilla DB cache of `game` (the current game, as with the TS store). Undefined `path`: the caller reads
 * the packs, as it did when the TS builder gave up.
 */
export const ensureNativeVanillaDbCache = async (
  game: SupportedGames = appData.currentGame,
): Promise<NativeDbCacheEnsure> => {
  subscribeProgress();
  const generation = vanillaCacheGeneration.capture();
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
  if (!dataFolder) return { path: undefined, result: { status: "unavailable" } };
  const userDataPath = app.getPath("userData");
  const result = await runCancellable((requestId) =>
    createMainCommands().vanillaDbCacheEnsure(
      {
        game,
        dataFolder,
        dbPackName: gameToPackWithDBTablesName[game],
        schemaPath: getSchemaFilePath(game),
        userDataPath,
        generation,
      },
      requestId,
    ),
  );
  const confirmed = result.status === "opened" || result.status === "built";
  // A game switch while it ran means the answer is for the old game.
  if (!vanillaCacheGeneration.isCurrent(generation) || appData.currentGame !== game) return { path: undefined, result };
  return { path: confirmed && result.path ? result.path : undefined, result };
};

export interface NativeLocCacheRequest {
  game: SupportedGames;
  packPaths: string[];
  order?: LocFileOrder;
  shouldCancel?: () => boolean;
}

export interface NativeVanillaPackFilesCacheRequest {
  game: SupportedGames;
  dataFolder: string;
  /** Complete manifest names in load order, even when only `packPaths` will be refreshed. */
  packNames: string[];
  /** Optional subset of existing manifest pack paths to refresh. */
  packPaths?: string[];
  shouldCancel?: () => boolean;
}

/** Ensures WVFC through its main-only Rust writer. Undefined means the addon or game folder is unavailable. */
export const ensureNativeVanillaPackFilesCache = async (
  request: NativeVanillaPackFilesCacheRequest,
): Promise<{ path: string | undefined; result: VanillaPackFilesCacheEnsureResult } | undefined> => {
  if (!getNativeBinding()) return undefined;
  const generation = vanillaCacheGeneration.capture();
  const args: VanillaPackFilesCacheEnsureArgs = {
    game: request.game,
    dataFolder: request.dataFolder,
    packNames: request.packNames,
    packPaths: request.packPaths,
    userDataPath: app.getPath("userData"),
    generation,
  };
  const result = await runCancellable(
    (requestId) => createMainCommands().vanillaPackFilesCacheEnsure(args, requestId),
    request.shouldCancel,
  );
  const isCurrent = vanillaCacheGeneration.isCurrent(generation) && appData.currentGame === request.game;
  return {
    path: isCurrent && result.status !== "cancelled" && result.status !== "failed" ? result.path : undefined,
    result,
  };
};

/**
 * Ensures the localisation cache of an explicit pack set and returns its confirmed path. Throws like the TS
 * `indexExactVanillaLocPackSet` did when a pack cannot be read or validated (callers log it and use the live path).
 */
export const ensureNativeVanillaLocCache = async (
  request: NativeLocCacheRequest,
): Promise<VanillaLocCacheEnsureResult & { path: string | undefined }> => {
  const generation = vanillaCacheGeneration.capture();
  const dataFolder = request.packPaths.length > 0 ? nodePath.dirname(request.packPaths[0]) : "";
  const result = await runCancellable(
    (requestId) =>
      createMainCommands().vanillaLocCacheEnsure(
        {
          game: request.game,
          dataFolder,
          packNames: [],
          packPaths: request.packPaths,
          order: request.order ?? "gui",
          userDataPath: app.getPath("userData"),
          generation,
        },
        requestId,
      ),
    request.shouldCancel,
  );
  const confirmed = result.status === "opened" || result.status === "built";
  if (!vanillaCacheGeneration.isCurrent(generation)) return { ...result, path: undefined };
  return { ...result, path: confirmed && result.path ? result.path : undefined };
};

/** A reader found the confirmed file corrupt: Rust records the failure, closes its handle and unlinks the file. */
export const discardNativeVanillaCache = async (
  kind: "db" | "loc",
  game: SupportedGames,
  path: string,
  reason: string,
): Promise<VanillaCachesDiscardCorruptResult> =>
  createMainCommands().vanillaCachesDiscardCorrupt({ kind, game, path, reason });

export const isNativeVanillaCacheAvailable = (): boolean => !!getNativeBinding();
