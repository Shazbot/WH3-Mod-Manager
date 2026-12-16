// A stand-in for what the Rust app state answers to the feature adapters (`src/backend/featureInputs.ts`,
// `src/vanillaPackIndex/main.ts`, `src/vanillaCacheNative.ts`), for the Electron IPC tests that fake the whole native
// backend. Rust's real rules (one state read, prepare order, the game switch at each await, confirmations) are tested in
// `native/crates/whmm-backend/src/app/feature/feature_tests.rs`; these tests only need inputs that follow the world the
// test builds in `appData`, read at the moment of the call like Rust's one state read.
import * as path from "node:path";

interface AppDataLike {
  currentGame: string;
  currentLanguage?: string;
  isUsingEnglishLocalizations?: boolean;
  allVanillaPackNames: Iterable<string>;
  gamesToGameFolderPaths: Record<string, { dataFolder?: string } | undefined>;
}

type Capture = Record<string, any>;
interface Resolution {
  arg: unknown;
  confirmation?: number | null;
}

export interface FeatureAddonStubOptions {
  appData: () => AppDataLike;
  userData: () => string;
  schemaPath: () => string;
  /** The index resolve of a full prepare and of `app_vanilla_index_resolve` (default: the identity, unconfirmed). */
  resolve?: (capture: Capture) => Promise<Resolution>;
}

const cacheFolder: Record<string, string> = {
  skills: "skills",
  tech: "technology",
  unitViewer: "unit-viewer",
  buildings: "buildings",
  ancillaries: "ancillaries",
};

export const createFeatureAddonStub = (options: FeatureAddonStubOptions) => {
  let lastKey: string | undefined;
  let generation = 0;
  const requestNow = () => {
    const appData = options.appData();
    const game = appData.currentGame;
    const dataFolder = appData.gamesToGameFolderPaths[game]?.dataFolder ?? null;
    const packNames = [...appData.allVanillaPackNames];
    const key = JSON.stringify([game, dataFolder, packNames]);
    if (key !== lastKey) {
      lastKey = key;
      generation += 1;
    }
    return { game, dataFolder, packNames, generation, userDataPath: options.userData() };
  };
  const identityOf = (request: { game: string; dataFolder: string | null }) => ({
    game: request.game,
    dataFolder: request.dataFolder,
    manifestSize: 1,
    manifestMtimeMs: 2,
    packCount: 1,
  });
  const defaultResolve = async (capture: Capture): Promise<Resolution> => ({
    arg: { identity: identityOf(capture.request), path: null },
    confirmation: null,
  });

  const methods = {
    appCaptureFeature: (argsJson: string) => {
      const args = JSON.parse(argsJson) as { feature: string; mods: unknown[] };
      const appData = options.appData();
      const request = requestNow();
      if (!request.dataFolder) return "null";
      const language = appData.currentLanguage ?? "en";
      return JSON.stringify({
        feature: args.feature,
        game: request.game,
        dataFolder: request.dataFolder,
        language,
        currentLanguage: appData.currentLanguage ?? null,
        isUsingEnglishLocalizations: !!appData.isUsingEnglishLocalizations,
        sortedMods: args.mods,
        coreCachePath: path.join(options.userData(), cacheFolder[args.feature], `core-cache-${request.game}.bin`),
        schemaPath: options.schemaPath(),
        userDataPath: options.userData(),
        appVersion: "0.0.0",
        request,
      });
    },
    appCaptureIndexRequest: () => JSON.stringify(requestNow()),
    appConfirmedIndexNumber: () => null,
    appCacheGeneration: () => 0,
    appInvalidateCacheGeneration: () => undefined,
  };

  /** Answers the app commands of the feature layer; undefined for any other command. */
  const command = async (name: string, argsJson: string): Promise<string | undefined> => {
    const args = JSON.parse(argsJson) as Record<string, any>;
    if (name === "app_feature_prepare") {
      const capture = args.capture as Capture;
      const cacheOnly = !!args.cacheOnly;
      const resolved = cacheOnly ? undefined : await (options.resolve ?? defaultResolve)(capture);
      return JSON.stringify({
        inputs: {
          game: capture.game,
          language: capture.language,
          schemaPath: capture.schemaPath,
          dbPackPath: path.join(capture.dataFolder, "db.pack"),
          vanillaTablePackPaths: [],
          ...(cacheOnly
            ? {}
            : { vanillaDbCachePath: path.join(capture.userDataPath, `vanilla-db-cache-${capture.game}.bin`) }),
          vanillaLocCachePath: path.join(capture.userDataPath, `vanilla-loc-cache-${capture.game}-stub.bin`),
          vanillaPackIndex: cacheOnly ? null : (resolved?.arg ?? null),
          vanillaPackPaths: [],
          cachePath: capture.coreCachePath,
          appVersion: capture.appVersion,
        },
        confirmation: resolved?.confirmation ?? null,
      });
    }
    if (name === "app_vanilla_index_resolve") {
      const resolved = await (options.resolve ?? defaultResolve)({ request: args.request });
      return JSON.stringify({ arg: resolved.arg ?? null, confirmation: resolved.confirmation ?? null });
    }
    if (name === "app_vanilla_db_cache_ensure") {
      return JSON.stringify({
        path: path.join(options.userData(), `vanilla-db-cache-${args.game}.bin`),
        result: { status: "opened" },
      });
    }
    if (name === "app_vanilla_loc_cache_ensure") {
      return JSON.stringify({
        status: "opened",
        path: path.join(options.userData(), `vanilla-loc-cache-${args.game}-stub.bin`),
        identity: "stub",
        orderFingerprint: "stub",
      });
    }
    // The mirror and the optimizer talk to the backend on their own; none of it matters to these tests.
    if (name.startsWith("app_") || name.startsWith("workshop_optimizer")) return "null";
    return undefined;
  };

  return { methods, command };
};
