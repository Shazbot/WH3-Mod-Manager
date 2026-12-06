// Main process only. The inputs of the backend-built features (skills, technology, unit viewer, ancillaries,
// buildings) and the handles they are kept under.
//
// Everything a build reads from `appData` is read in ONE synchronous step, `captureFeatureInputs`, in the same tick as
// the handle's key and BEFORE the build is queued, so a build that waits behind another one, or sits on an await while
// the game is switched, still uses its own game, language, English option, mods, vanilla pack names, schema, table
// prefixes and index request. `prepareFeatureInputs` then works only from that capture: the table packs, the index
// argument and the confirmation number all come from one resolve of the capture's index request.
import * as fsExtra from "fs-extra";
import { app } from "electron";
import * as nodePath from "path";
import appData from "../appData";
import { getSchemaFilePath } from "../schema";
import { gameToPackWithDBTablesName, type SupportedGames, type SupportedLanguage } from "../supportedGames";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import { getVanillaDbCacheFilePath, getVanillaDbCacheReader } from "../vanillaDbCache/store";
import {
  EXACT_VANILLA_LOC_DECODER_REVISION,
  EXACT_VANILLA_LOC_SOURCE_FORMAT,
  indexExactVanillaLocPackSet,
} from "../vanillaLocCache/exactSource";
import { getVanillaLocCacheFilePath } from "../vanillaLocCache/identity";
import { getVanillaLocalisationPackPaths } from "../vanillaLocCache/packs";
import { openOrBuildVanillaLocCache } from "../vanillaLocCache/store";
import type { VanillaPackIndexRequest } from "../vanillaPackIndex/store";
import {
  getConfirmedMainVanillaPackIndexNumber,
  captureMainVanillaPackIndexRequest,
  getMainVanillaPackPaths,
  resolveMainVanillaPackIndex,
  selectMainVanillaPacksHoldingTables,
} from "../vanillaPackIndex/main";
import { DEGRADED_RETRY_MS, type DegradedState, needsDegradedRebuild } from "../utility/degradedHandle";
import { getMainBackend } from "./main";
import type { SkillsBuildInputs } from "./skills";

export interface FeatureCapture {
  game: SupportedGames;
  dataFolder: string;
  /** `appData.currentLanguage ?? "en"`. */
  language: string;
  currentLanguage: SupportedLanguage | undefined;
  isUsingEnglishLocalizations: boolean;
  /** The mods asked for, copied, in `sortByNameAndLoadOrder` order. */
  sortedMods: Mod[];
  tablePrefixes: string[];
  coreCachePath: string;
  schemaPath: string;
  userDataPath: string;
  appVersion: string;
  request: VanillaPackIndexRequest;
}

/**
 * The synchronous capture. Undefined when the current game has no data folder. `tablePrefixes` must be worked out by
 * the caller in the same tick too (`resolveTable` reads the current game).
 */
export const captureFeatureInputs = (
  mods: readonly Mod[],
  tablePrefixes: string[],
  coreCacheRelativePath: (game: string) => string,
): FeatureCapture | undefined => {
  const game = appData.currentGame;
  const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder;
  if (!dataFolder) return undefined;
  const userDataPath = app.getPath("userData");
  return {
    game,
    dataFolder,
    language: appData.currentLanguage ?? "en",
    currentLanguage: appData.currentLanguage,
    isUsingEnglishLocalizations: !!appData.isUsingEnglishLocalizations,
    sortedMods: sortByNameAndLoadOrder(mods.map((mod) => ({ ...mod }))),
    tablePrefixes: [...tablePrefixes],
    coreCachePath: nodePath.join(userDataPath, coreCacheRelativePath(game)),
    schemaPath: getSchemaFilePath(game),
    userDataPath,
    appVersion: app.getVersion(),
    request: captureMainVanillaPackIndexRequest(),
  };
};

/** The vanilla loc cache the feature texts come from, made current here and passed by path (undefined: unavailable). */
export const getFeatureLocCachePath = async (capture: FeatureCapture): Promise<string | undefined> => {
  const localPackPaths = getVanillaLocalisationPackPaths(
    capture.request.packNames,
    capture.currentLanguage,
    capture.dataFolder,
    capture.isUsingEnglishLocalizations,
  );
  try {
    const exactPackSet = indexExactVanillaLocPackSet(localPackPaths, capture.game, "gui");
    const locReader = await openOrBuildVanillaLocCache({
      userDataPath: capture.userDataPath,
      game: capture.game,
      packPaths: localPackPaths,
      sourceFormat: EXACT_VANILLA_LOC_SOURCE_FORMAT,
      decoderRevision: EXACT_VANILLA_LOC_DECODER_REVISION,
      orderFingerprint: exactPackSet.orderFingerprint,
      packSet: exactPackSet,
    });
    return locReader ? getVanillaLocCacheFilePath(capture.userDataPath, capture.game, localPackPaths) : undefined;
  } catch (error) {
    console.log("vanilla loc cache: exact source unavailable", error);
    return undefined;
  }
};

/**
 * The vanilla DB cache path of the capture's game, only while the current game is still that game: the reader is
 * opened for the CURRENT game, so for another one Rust reads the packs instead (same results).
 */
export const getFeatureDbCachePath = async (game: SupportedGames): Promise<string | undefined> => {
  if (appData.currentGame !== game) return undefined;
  const reader = await getVanillaDbCacheReader();
  if (!reader || appData.currentGame !== game) return undefined;
  const filePath = getVanillaDbCacheFilePath(game);
  return fsExtra.existsSync(filePath) ? filePath : undefined;
};

export interface PreparedFeatureInputs {
  inputs: SkillsBuildInputs;
  /** The confirmation number behind the index path of this build, if it was confirmed. */
  confirmation: number | undefined;
}

/**
 * `cacheOnly` does no index work at all (no manifest stat, no resolve) and passes `vanillaPackIndex: null`: Rust never
 * treats a degraded model as a hit for it. Otherwise the index is resolved ONCE and everything comes from it.
 */
export const prepareFeatureInputs = async (
  capture: FeatureCapture,
  cacheOnly: boolean,
): Promise<PreparedFeatureInputs> => {
  // Throws the clear "needs the WHMM native addon" error (WHMM_NATIVE=off, a missing addon) before any cache work.
  getMainBackend();
  const dbPackPath = nodePath.join(capture.dataFolder, gameToPackWithDBTablesName[capture.game]);
  const vanillaDbCachePath = cacheOnly ? undefined : await getFeatureDbCachePath(capture.game);
  const vanillaLocCachePath = await getFeatureLocCachePath(capture);
  const resolved = cacheOnly ? undefined : await resolveMainVanillaPackIndex(capture.request);
  const vanillaPackPaths = cacheOnly ? [] : getMainVanillaPackPaths(capture.request);
  return {
    inputs: {
      game: capture.game,
      language: capture.language,
      schemaPath: capture.schemaPath,
      dbPackPath,
      // The packs the SAME index says hold the tables (`readVanillaTablePacks`); empty reads `db.pack` alone.
      vanillaTablePackPaths: resolved
        ? await selectMainVanillaPacksHoldingTables(capture.request, capture.tablePrefixes, vanillaPackPaths, resolved)
        : [],
      vanillaDbCachePath,
      vanillaLocCachePath,
      vanillaPackIndex: resolved?.arg ?? null,
      vanillaPackPaths,
      sortedMods: capture.sortedMods,
      cachePath: capture.coreCachePath,
      appVersion: capture.appVersion,
    },
    confirmation: resolved?.confirmation,
  };
};

/** What a handle of a feature has to carry. */
export interface FeatureHandle {
  key: string;
  degraded: DegradedState;
}

export interface EnsureFeatureHandleOptions<H extends FeatureHandle> {
  key: string;
  current: () => H | undefined;
  queue: { run<T>(key: string, build: () => Promise<T>): Promise<T> };
  /** Called only after a miss, synchronously, before anything is awaited or queued. */
  capture: () => FeatureCapture | undefined;
  /** A request that was already captured by its caller (the map resolves its index before Buildings). */
  preCaptured?: FeatureCapture;
  build: (capture: FeatureCapture) => Promise<H>;
  store: (handle: H) => void;
  /** Test seams. */
  confirmedNow?: () => number | undefined;
  now?: () => number;
}

/**
 * The handle for `key`: a good one is returned as it is (nothing else is done, no index check); a degraded one only if
 * the index is not confirmed with a new number, or 30 s have not passed. A rebuild goes through the queue under the same
 * key (two callers cause one rebuild, and the check is made again inside it); if it fails the old handle is kept and
 * used and `triedAt` moves on. Without a handle a failure is thrown, as always. Undefined: nothing to capture.
 */
export const ensureFeatureHandle = async <H extends FeatureHandle>(
  options: EnsureFeatureHandleOptions<H>,
): Promise<H | undefined> => {
  const confirmedNow = options.confirmedNow ?? (() => getConfirmedMainVanillaPackIndexNumber());
  const now = options.now ?? (() => performance.now());
  const usable = (handle: H | undefined, checkConfirmed = confirmedNow): H | undefined =>
    handle && handle.key === options.key && !needsDegradedRebuild(handle.degraded, now(), checkConfirmed)
      ? handle
      : undefined;

  const isCapturedGameCurrent = (capture: FeatureCapture) =>
    appData.currentGame === capture.game &&
    appData.gamesToGameFolderPaths[capture.game]?.dataFolder === capture.dataFolder;
  const checkCapturedConfirmation = (capture: FeatureCapture) => () =>
    isCapturedGameCurrent(capture)
      ? options.confirmedNow?.() ?? getConfirmedMainVanillaPackIndexNumber(capture.request)
      : undefined;
  const hit = usable(
    options.current(),
    options.preCaptured ? checkCapturedConfirmation(options.preCaptured) : confirmedNow,
  );
  if (hit) return hit;
  const capture = options.preCaptured ?? options.capture();
  if (!capture) return undefined;
  return options.queue.run(options.key, async () => {
    // The global current-game check is correct for the synchronous pre-queue hit above. Once queued, use the request
    // captured for this key so switching games while waiting cannot compare this handle with another game's stamp.
    const again = usable(options.current(), checkCapturedConfirmation(capture));
    if (again) return again;
    const old = options.current()?.key === options.key ? options.current() : undefined;
    try {
      const handle = await options.build(capture);
      options.store(handle);
      return handle;
    } catch (error) {
      if (!old) throw error;
      console.log(
        "Rebuilding a model that was built without the vanilla pack index failed; keeping the old one:",
        error,
      );
      const triedAt = now();
      old.degraded = { ...old.degraded, triedAt, cooldownUntil: triedAt + DEGRADED_RETRY_MS };
      return old;
    }
  });
};
