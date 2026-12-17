// What the Electron side still guarantees about the inputs of the feature builds, driven through the real handlers.
//
// Rust owns the inputs now (`native/crates/whmm-backend/src/app/feature`, tested in `feature_tests.rs`: one state read per
// capture, the order of prepare, `cacheOnly` doing no index work, a game switch at every await changing none of a build's
// arguments, confirmation stamps, the cache generation). What is left here is the adapter contract
// (`src/backend/featureInputs.ts`, `src/vanillaPackIndex/main.ts`): the capture is taken ONCE in the tick of the call,
// before anything is queued or awaited; prepare gets that capture back and nothing else; a good handle does no index work
// and a degraded one only the cheap confirmed check; global search resolves the index only for vanilla file targets and
// keeps game A's request. The fake addon models Rust's atomic read: its capture is the world at the moment of the call.
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { deserialize, serialize } from "node:v8";
import { afterEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { compress } from "../../src/native/zstd";
import { writeRawPack } from "../../src/packCore/packFile";
import { asWritable } from "../helpers/writableAppData";

const state = vi.hoisted(() => {
  type Listener = (...args: unknown[]) => unknown;
  const handlers = new Map<string, Listener>();
  const listeners = new Map<string, Listener>();
  const rendererListeners = new Map<string, Listener>();
  const sent = new Map<string, unknown[]>();
  const webContents = {
    isDestroyed: () => false,
    send: (channel: string, ...args: unknown[]) => {
      sent.set(channel, args);
      rendererListeners.get(channel)?.({}, ...deserialize(serialize(args)));
    },
  };
  const event = { sender: webContents, reply: () => undefined };
  const saveDialog = vi.fn();
  const openDialog = vi.fn();
  return {
    handlers,
    listeners,
    rendererListeners,
    sent,
    webContents,
    event,
    saveDialog,
    openDialog,
    userData: "",
    schemaPath: "",
  };
});

vi.mock("electron", () => {
  const stub = () =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: () => state.userData,
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    ipcRenderer: {
      invoke: async (channel: string, ...args: unknown[]) => {
        const handler = state.handlers.get(channel);
        if (!handler) throw new Error("Missing test IPC handler " + channel);
        return deserialize(serialize(await handler(state.event, ...args)));
      },
      send: (channel: string, ...args: unknown[]) => state.listeners.get(channel)?.(state.event, ...args),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.rendererListeners.set(channel, fn),
    },
    webUtils: stub(),
    BrowserWindow: Object.assign(stub(), { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: { showSaveDialog: state.saveDialog, showOpenDialog: state.openDialog },
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: stub(),
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});

vi.mock("electron-is-dev", () => ({ default: false }));
vi.unmock("../../src/packsDataLoader");
vi.mock("electron-log/preload", () => ({}));
vi.mock("electron-log/main", () => {
  const log = {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  };
  return { default: log };
});
vi.mock("../../src/schema", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/schema")>();
  return { ...original, getSchemaFilePath: () => state.schemaPath };
});

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};

const stringField = (name: string) => ({
  name,
  field_type: "StringU16",
  is_reference: null,
  is_key: false,
  default_value: "",
  is_filename: false,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const makeFixture = async () => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-feature-capture-ipc-"));
  state.userData = dir;
  await fs.writeFile(path.join(dir, "manifest.txt"), "");
  await fs.utimes(path.join(dir, "manifest.txt"), new Date(0), new Date(0));
  state.schemaPath = path.join(dir, "schema_wh3.json.zst");
  const definitions = {
    // The only table a Skills pack save without nodes writes.
    character_skill_node_sets_tables: [
      {
        version: 0,
        fields: [
          "key",
          "agent_subtype_key",
          "agent_key",
          "campaign_key",
          "faction_key",
          "subculture",
          "for_army",
          "for_navy",
        ].map(stringField),
      },
    ],
  };
  await fs.writeFile(state.schemaPath, Buffer.from(await compress(Buffer.from(JSON.stringify({ definitions })))));
  await writeRawPack(path.join(dir, "db.pack"), [], metadata);
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: dir,
    dataFolder: dir,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  const main = new Proxy(
    { webContents: state.webContents, isDestroyed: () => false },
    { get: (target, key) => Reflect.get(target, key) ?? (() => undefined) },
  );
  registerIpcMainListeners(main as never, false);
  await (await import("../../src/schema")).initializeSchemaForGame("wh3");
  return { dir };
};

const cleanup = async (dir: string) => {
  const { getMainBackend } = await import("../../src/backend/main");
  getMainBackend().releaseMemory?.();
  await fs.rm(dir, { recursive: true, force: true });
};

afterEach(async () => {
  vi.doUnmock("../../src/backend/native");
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

// --- The fake addon: Rust's side of the contract ---------------------------------------------------------------------

type Feature = "skills" | "tech";
/** What the app state holds. The fake's capture reads it at the moment of the call, like Rust's one state read. */
interface World {
  game: string;
  dataFolder: string;
  language: string;
  english: boolean;
  packNames: string[];
  generation: number;
}

interface Fake {
  world: World;
  /** Every call the adapters make, in order: `capture:<feature>`, `prepare:<cacheOnly>`, `confirmed`, `resolve`, ... */
  log: string[];
  captures: Array<{ feature: string; mods: Array<{ path: string }>; capture: Record<string, unknown> }>;
  prepares: Array<{ capture: Record<string, unknown>; cacheOnly: boolean }>;
  builds: Array<{ name: string; arg: Record<string, unknown> }>;
  searches: Array<Record<string, unknown>>;
  resolves: Array<Record<string, unknown>>;
  dbEnsures: string[];
  locEnsures: Array<{ game: string; packPaths: string[] }>;
  /** What `appConfirmedIndexNumber` answers. */
  confirmation: number | undefined;
  /** Whether builds report `degraded`. */
  degraded: boolean;
  /** Runs right after the capture was taken (the same tick in which the app could switch games). */
  afterCapture?: () => void;
  /** Runs at the start of a prepare / a cache ensure, so a test can switch the game while it is awaited. */
  atAwait?: (what: string) => void;
  /** Lets a test hold a full build. */
  holdFullBuild?: () => Promise<void>;
  fullBuilds: number;
  trees: number;
  memberAnswer?: (name: string, args: Record<string, unknown>) => unknown;
}

const queryOf: Record<Feature, string> = {
  skills: "skills_tree",
  tech: "tech_node_sets",
};
const cacheFolder: Record<Feature, string> = {
  skills: "skills",
  tech: "technology",
};
const nativeFeature: Record<Feature, string> = {
  skills: "skills",
  tech: "tech",
};

const requestOf = (world: World) => ({
  game: world.game,
  dataFolder: world.dataFolder,
  packNames: world.packNames,
  generation: world.generation,
  userDataPath: state.userData,
});

const identityOf = (request: { game: string; dataFolder: string }) => ({
  game: request.game,
  dataFolder: request.dataFolder,
  manifestSize: 1,
  manifestMtimeMs: 2,
  packCount: 2,
});

/** What `prepare` returns: everything from the capture it was given (so a wrong capture shows in the build arguments). */
const inputsOf = (fake: Fake, capture: Record<string, any>, cacheOnly: boolean) => ({
  game: capture.game,
  language: capture.language,
  schemaPath: capture.schemaPath,
  dbPackPath: path.join(capture.dataFolder, "db.pack"),
  vanillaTablePackPaths: cacheOnly ? [] : [path.join(capture.dataFolder, "db.pack")],
  ...(cacheOnly ? {} : { vanillaDbCachePath: path.join(capture.userDataPath, `db-${capture.game}.bin`) }),
  vanillaLocCachePath: path.join(capture.userDataPath, `loc-${capture.language}.bin`),
  vanillaPackIndex: cacheOnly
    ? null
    : {
        identity: identityOf(capture.request),
        path: fake.confirmation === undefined ? null : path.join(capture.userDataPath, "index.bin"),
      },
  vanillaPackPaths: cacheOnly
    ? []
    : capture.request.packNames.map((name: string) => path.join(capture.dataFolder, name)),
  cachePath: capture.coreCachePath,
  appVersion: capture.appVersion,
});

const installFake = (options: Partial<Pick<Fake, "confirmation" | "degraded">> = {}): Fake => {
  const fake: Fake = {
    world: {
      game: "wh3",
      dataFolder: "",
      language: "en",
      english: false,
      packNames: ["db.pack", "local_en.pack"],
      generation: 1,
    },
    log: [],
    captures: [],
    prepares: [],
    builds: [],
    searches: [],
    resolves: [],
    dbEnsures: [],
    locEnsures: [],
    confirmation: options.confirmation,
    degraded: options.degraded ?? false,
    fullBuilds: 0,
    trees: 0,
  };
  const command = async (name: string, argsJson: string) => {
    const args = JSON.parse(argsJson) as Record<string, any>;
    const memberAnswer = fake.memberAnswer?.(name, args);
    if (memberAnswer !== undefined) return JSON.stringify(memberAnswer);
    if (name === "app_feature_prepare") {
      fake.log.push(`prepare:${args.cacheOnly}`);
      fake.prepares.push({ capture: args.capture, cacheOnly: args.cacheOnly });
      fake.atAwait?.("prepare");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({
        inputs: inputsOf(fake, args.capture, args.cacheOnly),
        confirmation: args.cacheOnly ? null : (fake.confirmation ?? null),
      });
    }
    if (name === "app_vanilla_index_resolve") {
      fake.log.push("resolve");
      fake.resolves.push(args.request);
      fake.atAwait?.("resolve");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({
        arg: {
          identity: identityOf(args.request),
          path: fake.confirmation === undefined ? null : path.join(args.request.userDataPath, "index.bin"),
        },
        confirmation: fake.confirmation ?? null,
      });
    }
    if (name === "app_vanilla_db_cache_ensure") {
      fake.log.push("db");
      fake.dbEnsures.push(args.game);
      fake.atAwait?.("db");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({ path: path.join(state.userData, `db-${args.game}.bin`), result: { status: "opened" } });
    }
    if (name === "app_vanilla_loc_cache_ensure") {
      fake.log.push("loc");
      fake.locEnsures.push({ game: args.game, packPaths: args.packPaths });
      fake.atAwait?.("loc");
      await new Promise((resolve) => setImmediate(resolve));
      return JSON.stringify({ status: "opened", path: path.join(state.userData, "loc.bin") });
    }
    const built = Object.values(nativeFeature).find((native) => name === `${native}_build`);
    if (built) {
      fake.builds.push({ name, arg: args });
      const done = (ready: boolean) =>
        JSON.stringify({
          ready,
          signature: `${built}-${fake.fullBuilds}`,
          degraded: fake.degraded,
          defaultSubtype: "default",
          defaultIndex: 0,
          iconLoadPlan: [],
          iconGeneration: 1,
          diplomacyIcons: [],
        });
      await fake.holdFullBuild?.();
      fake.fullBuilds++;
      return done(true);
    }
    const queried = (Object.keys(queryOf) as Feature[]).find((key) => queryOf[key] === name);
    if (queried) {
      if (name === "skills_tree") fake.trees++;
      return name === "tech_node_sets" ? "[]" : "{}";
    }
    if (name === "skills_query") return JSON.stringify({ setKey: "set" });
    if (name === "global_search") {
      fake.searches.push(args);
      return JSON.stringify({
        success: true,
        searchId: "search",
        canceled: false,
        truncated: false,
        results: [],
        counts: { db: 0, loc: 0, text: 0, rigidModel: 0 },
        targetsSearched: 0,
        filesScanned: 0,
        skippedFiles: [],
        warnings: [],
      });
    }
    if (name === "default_table_versions") return "{}";
    if (name === "vanilla_cache_close") return "null";
    // The mirror and the optimizer talk to the backend on their own; none of it matters here.
    if (name.startsWith("app_") || name.startsWith("workshop_optimizer")) return "null";
    throw new Error(`Unexpected backend command ${name} with ${argsJson}`);
  };
  vi.doMock("../../src/backend/native", () => ({
    createNativeBackend: () => ({
      command,
      cancel: () => undefined,
      commandNames: () => [],
      appCaptureFeature: (argsJson: string) => {
        const args = JSON.parse(argsJson) as { feature: Feature; mods: Array<{ path: string }> };
        fake.log.push(`capture:${args.feature}`);
        const world = fake.world;
        const capture = {
          feature: args.feature,
          game: world.game,
          dataFolder: world.dataFolder,
          language: world.language,
          currentLanguage: world.language,
          isUsingEnglishLocalizations: world.english,
          sortedMods: args.mods,
          coreCachePath: path.join(state.userData, cacheFolder[args.feature], `core-cache-${world.game}.bin`),
          schemaPath: path.join(state.userData, `schema-${world.game}.json.zst`),
          userDataPath: state.userData,
          appVersion: "0.0.0",
          request: requestOf(world),
        };
        fake.captures.push({ feature: args.feature, mods: args.mods, capture });
        const text = JSON.stringify(capture);
        fake.afterCapture?.();
        return text;
      },
      appCaptureIndexRequest: () => {
        fake.log.push("captureRequest");
        const text = JSON.stringify(requestOf(fake.world));
        fake.afterCapture?.();
        return text;
      },
      appConfirmedIndexNumber: (requestJson?: string | null) => {
        fake.log.push(requestJson ? "confirmed:request" : "confirmed");
        return fake.confirmation ?? null;
      },
      appCacheGeneration: () => 0,
      appInvalidateCacheGeneration: () => undefined,
    }),
    logToConsole: () => undefined,
  }));
  return fake;
};

/** Everything of game B that must never reach an argument of a build or a search of game A. */
const GAME_B_MARKERS = /rome2|changed\.pack|other-data|other\.pack|local_fr|"fr"/;

/** The app moves on to game B (Rust state and the TS mirror both). */
const switchToB = (fake: Fake, dir: string, appData: typeof import("../../src/appData").default) => {
  fake.world = {
    game: "rome2",
    dataFolder: path.join(dir, "other-data"),
    language: "fr",
    english: true,
    packNames: ["other.pack", "local_fr.pack"],
    generation: fake.world.generation + 1,
  };
  asWritable(appData).currentGame = "rome2";
  appData.gamesToGameFolderPaths.rome2 = {
    ...appData.gamesToGameFolderPaths.wh3,
    dataFolder: path.join(dir, "other-data"),
  };
  for (const mod of appData.enabledMods) mod.path = path.join(dir, "changed.pack");
};

const modOf = (dir: string, name: string, loadOrder: number) =>
  ({ name, path: path.join(dir, name), loadOrder, isEnabled: true, lastChangedLocal: loadOrder }) as Mod;

interface Case {
  feature: Feature;
}
const cases: Case[] = [{ feature: "skills" }, { feature: "tech" }];
/** Starts one call of a feature for `mods`. The promise settles when its backend work has finished. */
const startFeature = (fake: Fake, c: Case, mods: Mod[], appData: typeof import("../../src/appData").default) => {
  asWritable(appData).enabledMods = mods;
  if (c.feature === "skills") {
    const target = fake.trees + 1;
    state.listeners.get("requestSkillsData")!(state.event, mods);
    return vi.waitFor(() => expect(fake.trees).toBeGreaterThanOrEqual(target), { timeout: 30_000 });
  }
  return Promise.resolve(state.handlers.get("getTechnologyNodeSets")!(state.event));
};

const withScenario = async <T>(
  options: Partial<Pick<Fake, "confirmation" | "degraded">>,
  body: (fake: Fake, dir: string, appData: typeof import("../../src/appData").default) => Promise<T>,
): Promise<T> => {
  vi.resetModules();
  const fake = installFake(options);
  const fx = await makeFixture();
  fake.world.dataFolder = fx.dir;
  try {
    const { default: appData } = await import("../../src/appData");
    return await body(fake, fx.dir, appData);
  } finally {
    await cleanup(fx.dir);
    vi.doUnmock("../../src/backend/native");
    vi.resetModules();
    for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
  }
};

describe.skipIf(!getNativeBinding())("feature inputs through Electron IPC: the adapter contract", () => {
  it.each(cases)(
    "$feature: the capture is taken once in the tick of the call and prepare gets exactly that capture",
    { timeout: 120_000 },
    async (c) => {
      await withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
        // The app switches games right after the capture: in the same tick, before anything is awaited or queued.
        let switched = false;
        fake.afterCapture = () => {
          if (switched) return;
          switched = true;
          switchToB(fake, dir, appData);
        };
        await startFeature(fake, c, [modOf(dir, "original.pack", 1)], appData);
        expect(switched).toBe(true);
        expect(fake.log.filter((entry) => entry.startsWith("capture:"))).toEqual([`capture:${c.feature}`]);
        // Every prepare of the call (the quick stage and the full one) was given the SAME capture, game A's.
        expect(fake.prepares.length).toBe(1);
        for (const prepare of fake.prepares) {
          expect(prepare.capture).toEqual(fake.captures[0].capture);
          expect(prepare.capture.game).toBe("wh3");
        }
        expect(fake.prepares.map((prepare) => prepare.cacheOnly)).toEqual([false]);
        // The build arguments come from that prepare: game A's, with the mods of the call in the order the adapter sorted.
        expect(fake.builds.length).toBeGreaterThan(0);
        expect(JSON.stringify(fake.builds)).not.toMatch(GAME_B_MARKERS);
        for (const build of fake.builds) {
          expect(build.arg).toMatchObject({ game: "wh3", cachePath: fake.captures[0].capture.coreCachePath });
          if (!build.arg.cacheOnly) {
            expect(build.arg.vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
            expect(build.arg.vanillaDbCachePath).toBeTruthy();
          }
        }
        expect(fake.captures[0].mods.map((mod) => path.basename(mod.path))).toEqual(["original.pack"]);
      });
    },
  );

  it.each(cases)(
    "$feature: a call that waits in the queue keeps the capture it took when it was made",
    { timeout: 120_000 },
    async (c) => {
      await withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
        let enteredFirst!: () => void;
        const entered = new Promise<void>((resolve) => (enteredFirst = resolve));
        let releaseFirst!: () => void;
        const gate = new Promise<void>((resolve) => (releaseFirst = resolve));
        fake.holdFullBuild = async () => {
          fake.holdFullBuild = undefined;
          enteredFirst();
          await gate;
        };
        const first = startFeature(fake, c, [modOf(dir, "first.pack", 1)], appData);
        await entered;
        const second = startFeature(fake, c, [modOf(dir, "second.pack", 2)], appData);
        // The second call took its capture when it was made (game A); the game changes while it waits.
        switchToB(fake, dir, appData);
        await new Promise<void>((resolve) => setTimeout(resolve, 50));
        releaseFirst();
        await Promise.all([first, second]);
        expect(fake.captures.map((entry) => entry.capture.game)).toEqual(["wh3", "wh3"]);
        expect(fake.captures.map((entry) => path.basename(entry.mods[0].path))).toEqual(["first.pack", "second.pack"]);
        const full = fake.builds.filter((build) => !build.arg.cacheOnly);
        expect(full).toHaveLength(2);
        expect(JSON.stringify(fake.builds)).not.toMatch(GAME_B_MARKERS);
        expect(full.map((build) => build.arg.game)).toEqual(["wh3", "wh3"]);
        // Each prepare got its own call's capture (the mods differ), not a fresh one.
        const prepared = fake.prepares.map(
          (prepare) => (prepare.capture.sortedMods as Array<{ path: string }>)[0].path,
        );
        expect(new Set(prepared.map((p) => path.basename(p)))).toEqual(new Set(["first.pack", "second.pack"]));
      });
    },
  );

  it.each(cases)("$feature: an in-memory hit on a good handle does no index work", { timeout: 120_000 }, async (c) => {
    await withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
      const mods = [modOf(dir, "original.pack", 1)];
      await startFeature(fake, c, mods, appData);
      expect(fake.prepares.map((prepare) => prepare.cacheOnly)).toEqual([false]);
      const before = [...fake.log];
      await startFeature(fake, c, mods, appData);
      await startFeature(fake, c, mods, appData);
      const added = fake.log.slice(before.length);
      expect(added.filter((entry) => entry.startsWith("prepare") || entry === "resolve")).toEqual([]);
      expect(added.filter((entry) => entry.startsWith("confirmed"))).toEqual([]);
      expect(fake.builds.filter((build) => !build.arg.cacheOnly)).toHaveLength(1);
    });
  });

  it.each(cases)(
    "$feature: an in-memory hit on a degraded handle only makes the cheap confirmed check, and rebuilds once a new number confirms it",
    { timeout: 120_000 },
    async (c) => {
      await withScenario({ confirmation: undefined, degraded: true }, async (fake, dir, appData) => {
        const mods = [modOf(dir, "original.pack", 1)];
        await startFeature(fake, c, mods, appData);
        const prepared = fake.prepares.length;
        const fullBuilds = () => fake.builds.filter((build) => !build.arg.cacheOnly).length;
        expect(fullBuilds()).toBe(1);
        // Not confirmed now: nothing to rebuild for, so the call reuses the handle after the check (Rust's, in stats only).
        const before = fake.log.length;
        await startFeature(fake, c, mods, appData);
        const added = fake.log.slice(before);
        expect(added.filter((entry) => entry.startsWith("confirmed")).length, JSON.stringify(fake.log)).toBeGreaterThan(
          0,
        );
        expect(added.filter((entry) => entry.startsWith("confirmed")).length).toBeLessThanOrEqual(2);
        expect(added.filter((entry) => entry.startsWith("prepare") || entry === "resolve")).toEqual([]);
        expect(fake.prepares.length).toBe(prepared);
        expect(fullBuilds()).toBe(1);
        // The index is confirmed now with a number the handle's build did not have: the next call builds again, once.
        fake.confirmation = 5;
        fake.degraded = false;
        await startFeature(fake, c, mods, appData);
        expect(fullBuilds()).toBe(2);
        await startFeature(fake, c, mods, appData);
        expect(fullBuilds()).toBe(2);
      });
    },
  );
});

describe.skipIf(!getNativeBinding())("global search keeps game A's inputs through Electron IPC", () => {
  const searchRequest = (kinds: { db: boolean; loc: boolean; text: boolean }) => ({
    searchId: "search",
    query: "needle",
    caseSensitive: false,
    regex: false,
    kinds: { ...kinds, rigidModel: false },
    sources: [{ kind: "vanilla" }],
  });

  it.each(["db", "loc", "resolve"])(
    "switching the game at the %s await changes none of the arguments global_search gets",
    { timeout: 120_000 },
    async (at) => {
      const run = (hookAt?: string) =>
        withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
          asWritable(appData).allMods = [modOf(dir, "original.pack", 1)];
          asWritable(appData).enabledMods = appData.allMods;
          let switched = false;
          fake.atAwait = (what) => {
            if (what === hookAt && !switched) {
              switched = true;
              switchToB(fake, dir, appData);
            }
          };
          await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: true, loc: true, text: true }));
          return { fake, switched, dir };
        });
      const control = await run();
      expect(control.fake.searches).toHaveLength(1);
      expect(control.fake.searches[0]).toMatchObject({ game: "wh3" });
      expect(control.fake.searches[0].vanillaDbCachePath).toBeTruthy();
      expect(control.fake.searches[0].vanillaLocCachePath).toBeTruthy();
      expect(control.fake.searches[0].vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
      const switched = await run(at);
      expect(switched.switched).toBe(true);
      expect(switched.fake.searches).toHaveLength(1);
      expect(JSON.stringify(switched.fake.searches)).not.toMatch(GAME_B_MARKERS);
      // The index request is the one captured for game A, whatever the game became while the caches were awaited.
      expect(switched.fake.resolves).toHaveLength(1);
      expect(switched.fake.resolves[0]).toMatchObject({ game: "wh3", generation: 1 });
      expect(switched.fake.locEnsures[0].game).toBe("wh3");
      // The DB cache path goes where the current game is still game A, as before the move to Rust.
      const search = switched.fake.searches[0];
      expect("vanillaDbCachePath" in search).toBe(at !== "db");
      const norm = (value: unknown, dir: string) =>
        JSON.parse(JSON.stringify(value).replaceAll(JSON.stringify(dir).slice(1, -1), "<DIR>"));
      const strip = (value: Record<string, unknown>) => {
        const copy = { ...value };
        delete copy.vanillaDbCachePath;
        return copy;
      };
      expect(norm(strip(search), switched.dir)).toEqual(norm(strip(control.fake.searches[0]), control.dir));
    },
  );

  it("asks for the index only when a vanilla file search needs it", { timeout: 120_000 }, async () => {
    await withScenario({ confirmation: 1 }, async (fake, dir, appData) => {
      asWritable(appData).allMods = [modOf(dir, "original.pack", 1)];
      await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: true, loc: true, text: false }));
      expect(fake.searches[0].vanillaPackIndex).toBeNull();
      expect(fake.log.filter((entry) => entry === "resolve" || entry.startsWith("confirmed"))).toEqual([]);
      await state.handlers.get("runGlobalSearch")!(state.event, searchRequest({ db: false, loc: false, text: true }));
      expect(fake.searches[1].vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
      expect(fake.log.filter((entry) => entry === "resolve")).toHaveLength(1);
    });
  });
});

describe.skipIf(!getNativeBinding())("Skills saves through Electron IPC", () => {
  it(
    "reads every model query of one pack save from the same model when a rebuild becomes eligible",
    { timeout: 60_000 },
    async () => {
      let buildCount = 0;
      let currentModel = 0;
      const treeCalls: string[] = [];
      const queries: Array<{ kind: string; subtype?: string; model: number }> = [];
      let releaseFirstQuery!: () => void;
      const firstQuery = new Promise<void>((resolve) => (releaseFirstQuery = resolve));
      let enteredFirstQuery!: () => void;
      const started = new Promise<void>((resolve) => (enteredFirstQuery = resolve));
      const fake = installFake({ confirmation: undefined });
      // Wrap the fake's command with the Skills specifics (builds that are degraded at first, gated queries).
      const base = (await import("../../src/backend/native")).createNativeBackend(
        () => undefined,
        () => undefined,
      );
      const command = base.command;
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          ...base,
          command: async (name: string, args: string, requestId: string | null) => {
            if (name === "pack_write_generated") return JSON.stringify({ savedPath: JSON.parse(args).path });
            if (name === "skills_build") {
              currentModel = ++buildCount;
              return JSON.stringify({
                signature: "shared-signature",
                degraded: buildCount === 1,
                defaultSubtype: "default",
                defaultIndex: 0,
                iconLoadPlan: [],
              });
            }
            if (name === "skills_tree") {
              treeCalls.push(args);
              return "{}";
            }
            if (name === "skills_query") {
              const query = JSON.parse(args) as { kind: string; subtype?: string };
              const model = currentModel;
              if (query.kind === "setInfo" && query.subtype === "save-subtype") {
                enteredFirstQuery();
                await firstQuery;
              }
              queries.push({ kind: query.kind, subtype: query.subtype, model });
              if (query.kind === "usedKeys") return JSON.stringify({ nodeKeys: [], skillKeys: [] });
              if (query.kind === "originalSet") return JSON.stringify({ originalSet: {} });
              return JSON.stringify({ setKey: "set", campaignKey: "campaign" });
            }
            return command(name, args, requestId);
          },
        }),
        logToConsole: () => undefined,
      }));
      const fx = await makeFixture();
      fake.world.dataFolder = fx.dir;
      try {
        const request = () => state.listeners.get("requestSkillsData")!(state.event, []);
        request();
        await vi.waitFor(() => expect(treeCalls).toHaveLength(1));
        expect(buildCount).toBe(1);
        queries.length = 0;

        const save = Promise.resolve(
          state.handlers.get("saveSkillsPack")!(state.event, {
            subtype: "save-subtype",
            subtypeIndex: 0,
            nodes: [],
            edges: [],
            packName: "synthetic",
            packDirectory: fx.dir,
          }),
        );
        await Promise.race([
          started,
          save.then((result) => {
            throw new Error(JSON.stringify(result));
          }),
        ]);
        // The first query of the save is held: the model is now eligible for a rebuild, which queues behind it.
        fake.confirmation = 1;
        request();
        await new Promise<void>((resolve) => setImmediate(resolve));
        releaseFirstQuery();
        const result = await save;
        await vi.waitFor(() => expect(buildCount).toBe(2));
        // The save has no nodes, so it writes only the set table, which the synthetic schema defines.
        expect(result).toMatchObject({ success: true });
        const saveQueries = queries.filter((query) =>
          query.kind === "setInfo"
            ? query.subtype === "save-subtype"
            : ["usedKeys", "originalSet"].includes(query.kind),
        );
        expect(saveQueries.map((query) => `${query.kind}:model${query.model}`)).toEqual([
          "setInfo:model1",
          "usedKeys:model1",
          "originalSet:model1",
        ]);
      } finally {
        releaseFirstQuery();
        await cleanup(fx.dir);
        vi.doUnmock("../../src/backend/native");
      }
    },
  );

  it.each([
    { code: "INVALID_ARGS", queried: ["setInfo", "usedKeys", "originalSet"], dropsModel: false },
    { code: "SKILLS_MODEL_STALE", queried: ["setInfo", "usedKeys"], dropsModel: true },
  ])(
    "keeps the result of the other queries when one pack save query fails with $code",
    { timeout: 60_000 },
    async ({ code, queried, dropsModel }) => {
      const kinds: string[] = [];
      const fake = installFake({ confirmation: undefined });
      const base = (await import("../../src/backend/native")).createNativeBackend(
        () => undefined,
        () => undefined,
      );
      const command = base.command;
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          ...base,
          command: async (name: string, args: string, requestId: string | null) => {
            if (name === "pack_write_generated") return JSON.stringify({ savedPath: JSON.parse(args).path });
            if (name === "skills_build") {
              return JSON.stringify({
                signature: "model",
                degraded: false,
                defaultSubtype: "default",
                defaultIndex: 0,
                iconLoadPlan: [],
              });
            }
            if (name === "skills_tree") return "{}";
            if (name === "skills_query") {
              const query = JSON.parse(args) as { kind: string; subtype?: string };
              if (query.kind === "setInfo" && query.subtype !== "save-subtype")
                return JSON.stringify({ setKey: "set" });
              if (query.kind === "pendingIcons") return JSON.stringify({});
              kinds.push(query.kind);
              if (query.kind === "usedKeys") throw new Error(JSON.stringify({ code, message: "synthetic" }));
              return JSON.stringify({ campaignKey: "campaign", originalSet: {} });
            }
            return command(name, args, requestId);
          },
        }),
        logToConsole: () => undefined,
      }));
      const fx = await makeFixture();
      fake.world.dataFolder = fx.dir;
      try {
        const { default: appData } = await import("../../src/appData");
        state.listeners.get("requestSkillsData")!(state.event, []);
        await vi.waitFor(() => expect(appData.skillsData).toBeDefined());
        const result = await state.handlers.get("saveSkillsPack")!(state.event, {
          subtype: "save-subtype",
          subtypeIndex: 0,
          nodes: [],
          edges: [],
          packName: "synthetic",
          packDirectory: fx.dir,
        });
        expect(result, JSON.stringify(result)).toMatchObject({ success: true });
        expect(kinds).toEqual(queried);
        expect(appData.skillsData === undefined).toBe(dropsModel);
      } finally {
        await cleanup(fx.dir);
        vi.doUnmock("../../src/backend/native");
      }
    },
  );
});

describe.skipIf(!!getNativeBinding())("without the addon", () => {
  it("a feature capture fails with the native-addon error instead of capturing in TypeScript", async () => {
    const { captureFeatureInputs } = await import("../../src/backend/featureInputs");
    expect(() => captureFeatureInputs([], "skills")).toThrow(/native/i);
  });
});

describe.skipIf(!getNativeBinding())("T3d feature replies through Electron IPC", () => {
  it("uses one command for the map and Buildings members and preserves their IPC reply forms", async () => {
    await withScenario({}, async (fake, dir) => {
      const expected = { success: true, model: { key: "one" } };
      const answer = vi.fn((name: string) =>
        name === "app_get_esf_map" ? { success: false, error: "map missing" } : expected,
      );
      fake.memberAnswer = answer;
      const mods = [modOf(dir, "b.pack", 2), modOf(dir, "a.pack", 1)];
      const sentMods = mods.toReversed().map(({ path, name, humanName, loadOrder, lastChangedLocal }) => ({
        path,
        name,
        humanName,
        loadOrder,
        lastChangedLocal,
      }));
      const query = { campaign: "wh3_main_combi", region: "one" };
      await expect(state.handlers.get("getBuildingsCatalog")!(state.event, mods)).resolves.toBe(
        JSON.stringify(expected),
      );
      await expect(state.handlers.get("getBuildingsRegionView")!(state.event, mods, query)).resolves.toEqual(expected);
      await expect(state.handlers.get("getBuildingsCaiRows")!(state.event, mods, "chain")).resolves.toEqual(expected);
      await expect(state.handlers.get("getEsfMap")!(state.event, mods, "wh3_main_combi")).resolves.toEqual({
        success: false,
        error: "map missing",
      });
      expect(answer.mock.calls).toEqual([
        ["app_get_buildings_catalog", { mods: sentMods }],
        ["app_get_buildings_region_view", { mods: sentMods, query }],
        ["app_get_buildings_cai_rows", { mods: sentMods, chainKey: "chain" }],
        ["app_get_esf_map", { mods: sentMods, campaign: "wh3_main_combi" }],
      ]);
    });
  });

  it("adds the Electron-only Skills tooltips to a native ancillary detail", async () => {
    await withScenario({ confirmation: 1 }, async (fake) => {
      const detail = { effects: [{ effectKey: "effect" }] };
      const rowIssues = [{ rowId: "row" }];
      const tooltips = { byEffect: { effect: [] }, abilityData: {} };
      const answer = vi.fn((name: string) => {
        if (name === "app_get_ancillaries_detail") return { success: true, detail, rowIssues };
        if (name === "ancillary_ability_tooltips") return tooltips;
      });
      fake.memberAnswer = answer;
      await expect(state.handlers.get("getAncillariesDetail")!(state.event, [], "item")).resolves.toEqual({
        success: true,
        detail: { ...detail, abilityTooltips: tooltips },
        rowIssues,
      });
      expect(answer).toHaveBeenCalledWith(
        "ancillary_ability_tooltips",
        expect.objectContaining({ effectKeys: ["effect"] }),
      );
    });
  });

  it("keeps the path picker in Electron and delegates the campaign file operations", async () => {
    await withScenario({}, async (fake) => {
      const answer = vi.fn((name: string) => {
        if (name === "app_map_dialog_game_path") return "game";
        if (name === "app_prepare_campaign_save_export") return { success: true, defaultPath: "copy.save" };
        return { success: true };
      });
      fake.memberAnswer = answer;
      state.saveDialog.mockReset().mockResolvedValue({ canceled: false, filePath: "selected" });
      state.openDialog.mockReset().mockResolvedValue({ canceled: false, filePaths: ["picked.save"] });
      await expect(state.handlers.get("exportRegionOwnership")!(state.event, "{}", "")).resolves.toEqual({
        success: true,
      });
      expect(state.saveDialog).toHaveBeenCalledWith(
        expect.anything(),
        expect.objectContaining({ defaultPath: path.join("game", "map.json") }),
      );
      await expect(state.handlers.get("importRegionOwnership")!(state.event)).resolves.toEqual({ success: true });
      await expect(state.handlers.get("importRegionOwnership")!(state.event, "named.save")).resolves.toEqual({
        success: true,
      });
      await expect(
        state.handlers.get("exportCampaignSave")!(state.event, "source.save", { actions: [] }),
      ).resolves.toEqual({ success: true });
      expect(answer.mock.calls).toEqual([
        ["app_map_dialog_game_path", {}],
        ["app_write_region_ownership", { path: "selected", json: "{}" }],
        ["app_map_dialog_game_path", {}],
        ["app_read_region_ownership_file", { path: "picked.save" }],
        ["app_read_region_ownership_save", { name: "named.save" }],
        ["app_prepare_campaign_save_export", { sourcePath: "source.save" }],
        ["app_write_campaign_save", { sourcePath: "source.save", outputPath: "selected", editsJson: '{"actions":[]}' }],
      ]);
    });
  });
});
