/**
 * Main-process adapter for the vanilla pack index. Rust owns the request capture, the resolve (ensure, open, confirm) and
 * the confirmations (`app/feature` in whmm-backend); this passes the captured request on and maps the answers back. The
 * original TS store is the addon-off path, and what the headless tools use.
 */
import type { IndexRequest, VanillaPackIndexArg } from "../backend/bindings";
import { createMainCommands, getMainBackend } from "../backend/main";
import { getNativeBinding } from "../native/loader";
import type { SupportedGames } from "../supportedGames";
import {
  captureVanillaPackIndexRequest,
  createVanillaPackIndexRequest,
  getConfirmedVanillaPackIndexNumber,
  resolveVanillaPackIndex,
  type VanillaPackIndexRequest,
} from "./store";
import { computeVanillaPackPaths } from "../utility/vanillaPackPaths";

export type MainVanillaPackIndexResolution = {
  arg: VanillaPackIndexArg | null;
  confirmation: number | undefined;
};

/** What Rust captured for each request (its generation and the user data folder travel back with it). */
const rustRequests = new WeakMap<VanillaPackIndexRequest, IndexRequest>();

/** The request Rust captured, in the shape the callers and the TS store use. */
export const wrapCapturedIndexRequest = (captured: IndexRequest): VanillaPackIndexRequest => {
  const request = createVanillaPackIndexRequest(
    captured.game as SupportedGames,
    captured.dataFolder ?? undefined,
    captured.packNames,
  );
  rustRequests.set(request, captured);
  return request;
};

/** The index request of the current game, taken in ONE read of the app state (Rust) in the tick of the call. */
export const captureMainVanillaPackIndexRequest = (): VanillaPackIndexRequest =>
  getNativeBinding()
    ? wrapCapturedIndexRequest(JSON.parse(getMainBackend().appCaptureIndexRequest()) as IndexRequest)
    : captureVanillaPackIndexRequest();

/** Paths for the captured names. Addon-on callers bypass the legacy game/folder/count memo. */
export const getMainVanillaPackPaths = (request: VanillaPackIndexRequest): string[] =>
  getNativeBinding()
    ? request.dataFolder
      ? computeVanillaPackPaths(request.dataFolder, request.packNames)
      : []
    : [...request.packPaths()];

/** Resolve the exact captured request. Native work owns addon-on building; TS store is only the addon-off path. */
export const resolveMainVanillaPackIndex = async (
  request: VanillaPackIndexRequest,
  options: { retryFailedSave?: boolean } = {},
): Promise<MainVanillaPackIndexResolution> => {
  try {
    if (!getNativeBinding()) {
      const resolved = await resolveVanillaPackIndex(request, options);
      return { arg: resolved.arg, confirmation: resolved.confirmation };
    }
    const captured = rustRequests.get(request);
    if (!request.dataFolder || !captured) return { arg: null, confirmation: undefined };
    const result = await createMainCommands().appVanillaIndexResolve({
      request: captured,
      retryFailedSave: options.retryFailedSave,
    });
    return { arg: result.arg, confirmation: result.confirmation ?? undefined };
  } catch (error) {
    console.warn("vanilla pack index: native ensure failed; callers use the db pack", error);
    try {
      const identity = request.identity();
      return { arg: identity ? { identity, path: null } : null, confirmation: undefined };
    } catch {
      return { arg: null, confirmation: undefined };
    }
  }
};

/** Synchronous degraded-model check (stats only). It never ensures or retries a cache build. */
export const getConfirmedMainVanillaPackIndexNumber = (request?: VanillaPackIndexRequest): number | undefined => {
  if (!getNativeBinding()) return getConfirmedVanillaPackIndexNumber();
  const captured = request ? rustRequests.get(request) : undefined;
  // A request this adapter did not capture has nothing confirmed for it.
  if (request && !captured) return undefined;
  return getMainBackend().appConfirmedIndexNumber(captured ? JSON.stringify(captured) : null) ?? undefined;
};

export const selectMainVanillaPackPathsToSearch = async (
  request: VanillaPackIndexRequest,
  files: string[],
  packPathsByPriority: string[],
  vanillaPackNames: string[] = request.packNames.map((name) => name.toLowerCase()),
  knownResolution?: MainVanillaPackIndexResolution,
): Promise<string[]> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { selectPackPathsToSearch } = await import("./select");
    const index = await getVanillaPackIndex();
    return index
      ? selectPackPathsToSearch(index, files, packPathsByPriority, new Set(vanillaPackNames))
      : packPathsByPriority;
  }
  const resolved = knownResolution ?? await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return packPathsByPriority;
  try {
    return (await createMainCommands().vanillaPackIndexSelectPackPathsToSearch({ path: resolved.arg.path, files, packPathsByPriority, vanillaPackNames })).packPaths;
  } catch { return packPathsByPriority; }
};

export const filesUnderPrefixMainVanillaPackIndex = async (
  request: VanillaPackIndexRequest,
  prefix: string,
): Promise<Array<{ path: string; packName: string }> | undefined> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { collectVanillaFilesUnderPrefix } = await import("./format");
    const index = await getVanillaPackIndex();
    return index ? Array.from(collectVanillaFilesUnderPrefix(index, prefix), ([path, packName]) => ({ path, packName })) : undefined;
  }
  const resolved = await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return undefined;
  try { return (await createMainCommands().vanillaPackIndexFilesUnderPrefix({ path: resolved.arg.path, prefix })).files; }
  catch { return undefined; }
};

export const selectMainVanillaPacksHoldingTables = async (
  request: VanillaPackIndexRequest,
  prefixes: string[],
  packPaths: string[],
  knownResolution?: MainVanillaPackIndexResolution,
): Promise<string[]> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { selectVanillaPacksHoldingTables } = await import("./select");
    const index = await getVanillaPackIndex();
    return index ? selectVanillaPacksHoldingTables(index, prefixes, packPaths) : [];
  }
  const resolved = knownResolution ?? await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return packPaths;
  try { return (await createMainCommands().vanillaPackIndexSelectPacksHoldingTables({ path: resolved.arg.path, prefixes, packPaths })).packPaths; }
  catch { return packPaths; }
};
