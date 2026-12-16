// Main process only. The inputs of the backend-built features (skills, technology, unit viewer, ancillaries, buildings)
// and the handles they are kept under.
//
// Rust owns the inputs (`app/feature` in whmm-backend). Everything a build reads from the app state is read in ONE
// synchronous step, `captureFeatureInputs` (a single read of the Rust state), in the same tick as the handle's key and
// BEFORE the build is queued, so a build that waits behind another one, or sits on an await while the game is switched,
// still uses its own game, language, English option, mods, vanilla pack names, schema, table prefixes and index request.
// `prepareFeatureInputs` then works only from that capture: the table packs, the index argument and the confirmation
// number all come from one resolve of the capture's index request. This file is the adapter: the mods are sorted here
// (the load order rules are TypeScript's until T6) and the handle logic of Skills and Technology stays until T8.
import type { Feature, FeatureCapture as RustFeatureCapture, ModArg } from "./bindings";
import { sortByNameAndLoadOrder } from "../modSortingHelpers";
import type { SupportedGames, SupportedLanguage } from "../supportedGames";
import { getConfirmedMainVanillaPackIndexNumber, wrapCapturedIndexRequest } from "../vanillaPackIndex/main";
import { getMainVanillaDbCachePath } from "../vanillaDbCache/main";
import type { VanillaPackIndexRequest } from "../vanillaPackIndex/store";
import { DEGRADED_RETRY_MS, type DegradedState, needsDegradedRebuild } from "../utility/degradedHandle";
import appData from "../appData";
import { createMainCommands, getMainBackend } from "./main";
import type { SkillsBuildInputs } from "./skills";

export interface FeatureCapture {
  feature: Feature;
  game: SupportedGames;
  dataFolder: string;
  /** `appData.currentLanguage ?? "en"`. */
  language: string;
  currentLanguage: SupportedLanguage | undefined;
  isUsingEnglishLocalizations: boolean;
  /** The mods asked for, copied, in `sortByNameAndLoadOrder` order. */
  sortedMods: Mod[];
  coreCachePath: string;
  schemaPath: string;
  userDataPath: string;
  appVersion: string;
  request: VanillaPackIndexRequest;
  /** What Rust captured: `prepareFeatureInputs` hands it back. */
  rust: RustFeatureCapture;
}

const modArgOf = (mod: Mod): ModArg => ({
  path: mod.path,
  name: mod.name,
  humanName: mod.humanName,
  loadOrder: mod.loadOrder,
  lastChangedLocal: mod.lastChangedLocal,
});

/**
 * The synchronous capture (one read of the app state in Rust). Undefined when the current game has no data folder. Throws
 * the clear "needs the WHMM native addon" error when there is no addon.
 */
export const captureFeatureInputs = (mods: readonly Mod[], feature: Feature): FeatureCapture | undefined => {
  const sortedMods = sortByNameAndLoadOrder(mods.map((mod) => ({ ...mod })));
  const text = getMainBackend().appCaptureFeature(JSON.stringify({ feature, mods: sortedMods.map(modArgOf) }));
  const rust = JSON.parse(text) as RustFeatureCapture | null;
  if (!rust) return undefined;
  return {
    feature: rust.feature,
    game: rust.game as SupportedGames,
    dataFolder: rust.dataFolder,
    language: rust.language,
    currentLanguage: (rust.currentLanguage ?? undefined) as SupportedLanguage | undefined,
    isUsingEnglishLocalizations: rust.isUsingEnglishLocalizations,
    sortedMods,
    coreCachePath: rust.coreCachePath,
    schemaPath: rust.schemaPath,
    userDataPath: rust.userDataPath,
    appVersion: rust.appVersion,
    request: wrapCapturedIndexRequest(rust.request),
    rust,
  };
};

/**
 * The vanilla DB cache path of `game`, only while the current game is still that game: the reader is opened for the
 * CURRENT game, so for another one the caller reads the packs instead (same results). For the callers that still ask for
 * it themselves (the global search); the feature builds get theirs from `prepareFeatureInputs`.
 */
export const getFeatureDbCachePath = async (game: SupportedGames): Promise<string | undefined> => {
  if (appData.currentGame !== game) return undefined;
  const filePath = await getMainVanillaDbCachePath(game);
  return filePath && appData.currentGame === game ? filePath : undefined;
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
  const { inputs, confirmation } = await createMainCommands().appFeaturePrepare({ capture: capture.rust, cacheOnly });
  return {
    inputs: {
      ...inputs,
      vanillaDbCachePath: inputs.vanillaDbCachePath ?? undefined,
      vanillaLocCachePath: inputs.vanillaLocCachePath ?? undefined,
      sortedMods: capture.sortedMods,
    },
    confirmation: confirmation ?? undefined,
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
      ? (options.confirmedNow?.() ?? getConfirmedMainVanillaPackIndexNumber(capture.request))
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
