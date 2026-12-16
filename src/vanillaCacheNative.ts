/**
 * Main-process adapter for the Rust-owned vanilla DB cache (WDBC), localisation cache (WLCC) and pack-files cache (WVFC)
 * stores. With the addon, Rust is the only writer of all three: it takes the identity, builds, validates, publishes and
 * confirms the file, owns the cache generation a game switch moves, and reports build progress to the windows itself
 * (`app/feature` in whmm-backend). These helpers only pass the request and map the answer back. The TS stores
 * (`vanillaDbCache/store`, `vanillaLocCache/store`) stay for `WHMM_NATIVE=off` and the headless tools.
 */
import appData from "./appData";
import type {
  LocFileOrder,
  VanillaCachesDiscardCorruptResult,
  VanillaDbCacheEnsureResult,
  VanillaLocCacheEnsureResult,
  VanillaPackFilesCacheEnsureArgs,
  VanillaPackFilesCacheEnsureResult,
} from "./backend/bindings";
import { createMainCommands, getMainBackend } from "./backend/main";
import { getNativeBinding } from "./native/loader";
import { app } from "electron";
import type { SupportedGames } from "./supportedGames";
import { createCacheBuildGeneration, type CacheBuildGeneration } from "./vanillaDbCache/buildGeneration";

const localGeneration = createCacheBuildGeneration();

/**
 * One counter for the caches: Rust compares generations per userData root, and a game switch moves it (in Rust). With the
 * addon it is Rust's counter; without it a local one for the TS stores.
 */
export const vanillaCacheGeneration: CacheBuildGeneration = {
  capture: () => (getNativeBinding() ? getMainBackend().appCacheGeneration() : localGeneration.capture()),
  isCurrent: (token) => token === vanillaCacheGeneration.capture(),
  invalidate: () => {
    if (getNativeBinding()) getMainBackend().appInvalidateCacheGeneration();
    else localGeneration.invalidate();
  },
};

let nextRequest = 0;
const inFlight = new Set<string>();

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
 * the packs, as it did when the TS builder gave up. A game switch while it ran means the answer is for the old game, so
 * the path is left out.
 */
export const ensureNativeVanillaDbCache = async (
  game: SupportedGames = appData.currentGame,
): Promise<NativeDbCacheEnsure> => {
  const { path, result } = await createMainCommands().appVanillaDbCacheEnsure({ game });
  return { path: path ?? undefined, result };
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
  const result = await runCancellable(
    (requestId) =>
      createMainCommands().appVanillaLocCacheEnsure(
        { game: request.game, packPaths: request.packPaths, order: request.order ?? "gui" },
        requestId,
      ),
    request.shouldCancel,
  );
  return { ...result, path: result.path ?? undefined };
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
