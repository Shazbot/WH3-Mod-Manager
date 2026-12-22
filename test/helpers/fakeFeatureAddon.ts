// A stand-in for what the Rust app state answers to the feature adapters (`src/vanillaPackIndex/main.ts`,
// `src/vanillaCacheNative.ts`), for the Electron IPC tests that fake the whole native backend. Rust's real rules (one state read, prepare order, the game switch at each await, confirmations) are tested in
// `native/crates/whmm-backend/src/app/feature/feature_tests.rs`; these tests only need inputs that follow the world the
// test builds in `appData`, read at the moment of the call like Rust's one state read.
import * as path from "node:path";

interface AppDataLike {
  currentGame: string;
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
  /** The index resolve of `app_vanilla_index_resolve` (default: the identity, unconfirmed). */
  resolve?: (capture: Capture) => Promise<Resolution>;
}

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
    appCaptureIndexRequest: () => JSON.stringify(requestNow()),
    appConfirmedIndexNumber: () => null,
    appCacheGeneration: () => 0,
    appInvalidateCacheGeneration: () => undefined,
  };

  /** Answers the app commands of the feature layer; undefined for any other command. */
  const command = async (name: string, argsJson: string): Promise<string | undefined> => {
    const args = JSON.parse(argsJson) as Record<string, any>;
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
