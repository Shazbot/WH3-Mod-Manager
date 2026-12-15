// Model reads and index-work rules of the feature builds, driven through the real handlers with a stubbed backend.
import * as fs from "node:fs/promises";
import * as fsSync from "node:fs";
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
  return { handlers, listeners, rendererListeners, sent, webContents, event, userData: "", schemaPath: "" };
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
    dialog: stub(),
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

/** The fake addon models S9's ensure/open/selection commands while keeping fixture bytes and timing in this TS suite. */
const mockPackIndexCommand = (
  name: string,
  argsJson: string,
  confirmation: number | undefined,
  onEnsure?: (args: Record<string, unknown>, identity: Record<string, unknown>) => void,
): string | undefined => {
  const args = JSON.parse(argsJson) as Record<string, unknown>;
  if (name === "vanilla_pack_index_ensure") {
    const dataFolder = String(args.dataFolder);
    const packNames = args.packNames as string[];
    fsSync.mkdirSync(dataFolder, { recursive: true });
    const manifestPath = path.join(dataFolder, "manifest.txt");
    if (!fsSync.existsSync(manifestPath)) fsSync.writeFileSync(manifestPath, "");
    const manifest = fsSync.statSync(manifestPath);
    const identity = {
      game: args.game,
      dataFolder,
      manifestSize: manifest.size,
      manifestMtimeMs: manifest.mtimeMs,
      packCount: packNames.filter((packName) => fsSync.existsSync(path.join(dataFolder, packName))).length,
    };
    onEnsure?.(args, identity);
    const cachePath = path.join(String(args.userDataPath), `vanilla-pack-index-${args.game}.bin`);
    if (confirmation !== undefined && !fsSync.existsSync(cachePath)) {
      fsSync.mkdirSync(path.dirname(cachePath), { recursive: true });
      fsSync.writeFileSync(cachePath, "confirmed mock WVPI");
    }
    return JSON.stringify({
      identity,
      path: confirmation === undefined ? null : cachePath,
      confirmation: confirmation ?? null,
    });
  }
  if (name === "vanilla_db_cache_ensure") {
    return JSON.stringify({
      status: "opened",
      path: path.join(String(args.userDataPath), `vanilla-db-cache-${args.game}.bin`),
      identity: { game: args.game, dbPackPath: "db.pack", schemaHash: "mock" },
    });
  }
  if (name === "vanilla_loc_cache_ensure") {
    return JSON.stringify({
      status: "opened",
      path: path.join(String(args.userDataPath), `vanilla-loc-cache-${args.game}-mock.bin`),
      identity: "mock",
      orderFingerprint: "mock",
    });
  }
  if (name === "vanilla_pack_index_open") return JSON.stringify({ status: "ready" });
  if (
    name === "vanilla_pack_index_select_packs_holding_tables" ||
    name === "vanilla_pack_index_select_pack_paths_to_search"
  ) {
    return JSON.stringify({ packPaths: [] });
  }
  if (name === "vanilla_pack_index_files_under_prefix") return JSON.stringify({ files: [] });
  if (name === "vanilla_cache_close") return "null";
  if (name === "default_table_versions") return "{}";
  return undefined;
};

afterEach(async () => {
  vi.doUnmock("../../src/backend/native");
  vi.doUnmock("../../src/vanillaPackIndex/main");
  vi.doUnmock("../../src/vanillaPackIndex/store");
  vi.doUnmock("../../src/vanillaDbCache/store");
  vi.resetModules();
  for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
});

describe.skipIf(!getNativeBinding())("Skills saves through Electron IPC", () => {
  it(
    "reads every model query of one pack save from the same model when a rebuild becomes eligible",
    { timeout: 60_000 },
    async () => {
      let confirmation: number | undefined;
      let buildCount = 0;
      let currentModel = 0;
      const treeCalls: string[] = [];
      const queries: Array<{ kind: string; subtype?: string; model: number }> = [];
      let releaseFirstQuery!: () => void;
      const firstQuery = new Promise<void>((resolve) => (releaseFirstQuery = resolve));
      let enteredFirstQuery!: () => void;
      const started = new Promise<void>((resolve) => (enteredFirstQuery = resolve));
      const command = vi.fn(async (name: string, args: string) => {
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
        throw new Error(`Unexpected backend command ${name} with ${args}`);
      });
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          command: async (name: string, args: string, requestId: string | null) =>
            mockPackIndexCommand(name, args, confirmation) ?? command(name, args),
          cancel: () => undefined,
          commandNames: () => [],
        }),
        logToConsole: () => undefined,
      }));
      vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => ({
        ...(await importOriginal<typeof import("../../src/vanillaPackIndex/main")>()),
        getConfirmedMainVanillaPackIndexNumber: () => confirmation,
      }));
      const fx = await makeFixture();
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
        confirmation = 1;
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
        vi.doUnmock("../../src/vanillaPackIndex/store");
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
      const command = vi.fn(async (name: string, args: string) => {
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
          if (query.kind === "setInfo" && query.subtype !== "save-subtype") return JSON.stringify({ setKey: "set" });
          if (query.kind === "pendingIcons") return JSON.stringify({});
          kinds.push(query.kind);
          if (query.kind === "usedKeys") throw new Error(JSON.stringify({ code, message: "synthetic" }));
          return JSON.stringify({ campaignKey: "campaign", originalSet: {} });
        }
        throw new Error(`Unexpected backend command ${name} with ${args}`);
      });
      vi.doMock("../../src/backend/native", () => ({
        createNativeBackend: () => ({
          command: async (name: string, args: string, requestId: string | null) =>
            mockPackIndexCommand(name, args, undefined) ?? command(name, args),
          cancel: () => undefined,
          commandNames: () => [],
        }),
        logToConsole: () => undefined,
      }));
      const fx = await makeFixture();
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

// --- Input capture and index work of the five feature builds and the global search ---------------------------------

type Hook = "dbCache" | "locCache" | "index" | "quickBuild" | "iconRead";
type Feature = "skills" | "tech" | "unit_viewer" | "buildings" | "ancillaries";
interface FeatureCase {
  feature: Feature;
  /** Asks for the finished model on disk first (a `cacheOnly` build). */
  quick: boolean;
  /** Reads icon packs after its build. */
  icons: boolean;
  hooks: Hook[];
}
const featureCases: FeatureCase[] = [
  { feature: "skills", quick: false, icons: true, hooks: ["dbCache", "locCache", "index", "iconRead"] },
  { feature: "tech", quick: false, icons: true, hooks: ["dbCache", "locCache", "index", "iconRead"] },
  { feature: "unit_viewer", quick: true, icons: false, hooks: ["dbCache", "locCache", "index", "quickBuild"] },
  { feature: "buildings", quick: true, icons: false, hooks: ["dbCache", "locCache", "index", "quickBuild"] },
  { feature: "ancillaries", quick: true, icons: false, hooks: ["dbCache", "locCache", "index", "quickBuild"] },
];
const handlerOf: Record<Exclude<Feature, "skills">, string> = {
  tech: "getTechnologyNodeSets",
  unit_viewer: "getVisualsUnitParts",
  buildings: "getBuildingsCaiRows",
  ancillaries: "getAncillariesDetail",
};
const queryOf: Record<Feature, string> = {
  skills: "skills_tree",
  tech: "tech_node_sets",
  unit_viewer: "unit_viewer_parts",
  buildings: "buildings_cai_rows",
  ancillaries: "ancillaries_detail",
};
/** What of game B must never reach a build or a search of game A. */
const GAME_B_MARKERS = /rome2|changed\.pack|other-data|other\.pack|local_fr/;

interface Ctx {
  dir: string;
  dbCachePath: string;
  /** Calls of `getVanillaDbCacheReader`. */
  dbReaderCalls: number;
  appData: typeof import("../../src/appData").default;
  confirmation: number | undefined;
  /** What full builds report. */
  degraded: boolean;
  /** Whether a `cacheOnly` build finds the finished model. */
  quickReady: boolean;
  hookAt: Hook | undefined;
  switched: boolean;
  switchToB: () => void;
  builds: Array<{ name: string; arg: Record<string, unknown> }>;
  searches: Array<Record<string, unknown>>;
  indexRequests: unknown[];
  locOpens: unknown[];
  iconReads: unknown[];
  counts: { identity: number; resolve: number; confirmed: number; trees: number };
  /** Called by the first full build; lets a test hold it. */
  holdFullBuild?: () => Promise<void>;
  fullBuilds: number;
}

/** Everything one scenario needs: the fixture, game A as current, the stubbed backend and the counted index store. */
const withScenario = async <T>(
  c: Pick<FeatureCase, "feature" | "icons"> | undefined,
  body: (ctx: Ctx) => Promise<T>,
  options: { hookAt?: Hook; confirmation?: number; degraded?: boolean; quickReady?: boolean } = {},
): Promise<T> => {
  const ctx = { counts: { identity: 0, resolve: 0, confirmed: 0, trees: 0 } } as Ctx;
  Object.assign(ctx, {
    confirmation: options.confirmation,
    degraded: options.degraded ?? false,
    quickReady: options.quickReady ?? false,
    hookAt: options.hookAt,
    switched: false,
    builds: [],
    searches: [],
    indexRequests: [],
    locOpens: [],
    iconReads: [],
    fullBuilds: 0,
    dbReaderCalls: 0,
  });
  const hook = (name: Hook) => {
    if (ctx.hookAt === name && !ctx.switched) {
      ctx.switched = true;
      ctx.switchToB();
    }
  };
  const command = vi.fn(async (name: string, args: string) => {
    if (c && name === `${c.feature}_build`) {
      const arg = JSON.parse(args) as Record<string, unknown>;
      ctx.builds.push({ name, arg });
      const done = (ready: boolean) =>
        JSON.stringify({
          ready,
          signature: `${c.feature}-${ctx.fullBuilds}`,
          degraded: ctx.degraded,
          defaultSubtype: "default",
          defaultIndex: 0,
          iconLoadPlan: c.icons ? [{ packPath: path.join(ctx.dir, "icons.pack"), path: "ui\\a.png" }] : [],
          statIcons: [],
          icons: [],
          diplomacyIcons: [],
        });
      if (arg.cacheOnly) {
        hook("quickBuild");
        return ctx.quickReady ? (ctx.fullBuilds++, done(true)) : JSON.stringify({ ready: false });
      }
      await ctx.holdFullBuild?.();
      ctx.fullBuilds++;
      return done(true);
    }
    if (c && name === queryOf[c.feature]) {
      if (name === "skills_tree") ctx.counts.trees++;
      return name === "tech_node_sets" ? "[]" : "{}";
    }
    if (name === "skills_query") return JSON.stringify({ setKey: "set" });
    if (name === "global_search") {
      ctx.searches.push(JSON.parse(args) as Record<string, unknown>);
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
    throw new Error(`Unexpected backend command ${name} with ${args}`);
  });
  vi.doMock("../../src/backend/native", () => ({
    createNativeBackend: () => ({
      command: async (name: string, args: string, requestId: string | null) =>
        mockPackIndexCommand(name, args, ctx.confirmation, (captured) => {
          ctx.counts.resolve++;
          const packNames = captured.packNames as string[];
          ctx.indexRequests.push({
            game: captured.game,
            dataFolder: captured.dataFolder,
            packNames,
            packPaths: packNames
              .filter((packName) => fsSync.existsSync(path.join(String(captured.dataFolder), packName)))
              .map((packName) => path.join(String(captured.dataFolder), packName)),
          });
          hook("index");
        }) ?? command(name, args),
      cancel: () => undefined,
      commandNames: () => [],
    }),
    logToConsole: () => undefined,
  }));
  vi.doMock("../../src/vanillaPackIndex/main", async (importOriginal) => {
    const original = await importOriginal<typeof import("../../src/vanillaPackIndex/main")>();
    return {
      ...original,
      getConfirmedMainVanillaPackIndexNumber: (
        ...args: Parameters<typeof original.getConfirmedMainVanillaPackIndexNumber>
      ) => {
        ctx.counts.confirmed++;
        return original.getConfirmedMainVanillaPackIndexNumber(...args);
      },
    };
  });
  vi.doMock("../../src/vanillaPackIndex/store", async (importOriginal) => {
    const original = await importOriginal<typeof import("../../src/vanillaPackIndex/store")>();
    return {
      ...original,
      captureVanillaPackIndexRequest: () => {
        const request = original.captureVanillaPackIndexRequest();
        return {
          ...request,
          identity: () => {
            ctx.counts.identity++;
            return request.identity();
          },
        };
      },
      getConfirmedVanillaPackIndexNumber: () => {
        ctx.counts.confirmed++;
        return ctx.confirmation;
      },
      resolveVanillaPackIndex: async (request: import("../../src/vanillaPackIndex/store").VanillaPackIndexRequest) => {
        ctx.counts.resolve++;
        request.identity();
        ctx.indexRequests.push({
          game: request.game,
          dataFolder: request.dataFolder,
          packNames: request.packNames,
          packPaths: request.packPaths(),
        });
        hook("index");
        return {
          arg: {
            identity: {
              game: request.game,
              dataFolder: request.dataFolder,
              manifestSize: 1,
              manifestMtimeMs: 2,
              packCount: request.packPaths().length,
            },
            path: ctx.confirmation ? path.join(state.userData, "index.bin") : null,
          },
          confirmation: ctx.confirmation,
        };
      },
    };
  });
  vi.doMock("../../src/vanillaDbCache/store", async (importOriginal) => ({
    ...(await importOriginal<typeof import("../../src/vanillaDbCache/store")>()),
    getVanillaDbCacheReader: async () => {
      ctx.dbReaderCalls++;
      hook("dbCache");
      return {} as never;
    },
  }));
  vi.doMock("../../src/vanillaLocCache/store", async (importOriginal) => ({
    ...(await importOriginal<typeof import("../../src/vanillaLocCache/store")>()),
    openOrBuildVanillaLocCache: async (options: { game: string; userDataPath: string; packPaths: string[] }) => {
      ctx.locOpens.push({ game: options.game, userDataPath: options.userDataPath, packPaths: options.packPaths });
      hook("locCache");
      return {} as never;
    },
  }));
  // Addon-on, the caches come from the Rust ensure through this adapter; the same stubs and hooks apply.
  vi.doMock("../../src/vanillaCacheNative", async (importOriginal) => ({
    ...(await importOriginal<typeof import("../../src/vanillaCacheNative")>()),
    ensureNativeVanillaDbCache: async () => {
      ctx.dbReaderCalls++;
      hook("dbCache");
      return { path: ctx.dbCachePath, result: { status: "opened" } } as never;
    },
    ensureNativeVanillaLocCache: async (options: { game: string; packPaths: string[] }) => {
      ctx.locOpens.push({ game: options.game, userDataPath: state.userData, packPaths: options.packPaths });
      hook("locCache");
      const { getVanillaLocCacheFilePath } = await import("../../src/vanillaLocCache/identity");
      return {
        status: "opened",
        path: getVanillaLocCacheFilePath(state.userData, options.game, options.packPaths),
      } as never;
    },
  }));
  vi.doMock("../../src/packsDataLoader", async (importOriginal) => {
    const original = await importOriginal<typeof import("../../src/packsDataLoader")>();
    return {
      ...original,
      readPackRegistered: async (packPath: string, options: { game?: string }) => {
        ctx.iconReads.push({ packPath, game: options.game });
        hook("iconRead");
        return original.readPackRegistered(packPath, options as never);
      },
    };
  });
  const fx = await makeFixture();
  try {
    ctx.dir = fx.dir;
    const { default: appData } = await import("../../src/appData");
    ctx.appData = appData;
    await writeRawPack(path.join(fx.dir, "icons.pack"), [], metadata);
    await writeRawPack(path.join(fx.dir, "local_en.pack"), [], metadata);
    const dbStore = await import("../../src/vanillaDbCache/store");
    ctx.dbCachePath = dbStore.getVanillaDbCacheFilePath("wh3");
    await fs.writeFile(ctx.dbCachePath, "");
    await fs.writeFile(path.join(fx.dir, "manifest.txt"), "db.pack\nlocal_en.pack\n");
    await fs.utimes(path.join(fx.dir, "manifest.txt"), new Date(0), new Date(0));
    const folderA = appData.gamesToGameFolderPaths.wh3;
    const english = !!appData.isUsingEnglishLocalizations;
    asWritable(appData).allVanillaPackNames = new Set(["db.pack", "local_en.pack"]);
    asWritable(appData).currentLanguage = "en";
    ctx.switchToB = () => {
      asWritable(appData).currentGame = "rome2";
      asWritable(appData).currentLanguage = "fr";
      asWritable(appData).isUsingEnglishLocalizations = !english;
      asWritable(appData).allVanillaPackNames = new Set(["other.pack", "local_fr.pack"]);
      appData.gamesToGameFolderPaths.wh3 = { ...folderA, dataFolder: path.join(fx.dir, "other-data") };
      appData.gamesToGameFolderPaths.rome2 = { ...folderA, dataFolder: path.join(fx.dir, "other-data") };
      for (const mod of appData.enabledMods) mod.path = path.join(fx.dir, "changed.pack");
    };
    return await body(ctx);
  } finally {
    await cleanup(fx.dir);
    for (const module of [
      "backend/native",
      "vanillaPackIndex/store",
      "vanillaDbCache/store",
      "vanillaLocCache/store",
      "vanillaCacheNative",
      "packsDataLoader",
    ]) {
      vi.doUnmock(`../../src/${module}`);
    }
    // A test runs a scenario twice: the second one must load the modules again, with its own stubs.
    vi.resetModules();
    for (const map of [state.handlers, state.listeners, state.rendererListeners, state.sent]) map.clear();
  }
};

const modOf = (dir: string, name: string, loadOrder: number) =>
  ({ name, path: path.join(dir, name), loadOrder, isEnabled: true, lastChangedLocal: loadOrder }) as Mod;

/** Starts one call of a feature for `mods`. The promise settles when its backend work has finished. */
const startFeature = (ctx: Ctx, c: FeatureCase, mods: Mod[]): Promise<unknown> => {
  asWritable(ctx.appData).enabledMods = mods;
  if (c.feature === "skills") {
    const target = ctx.counts.trees + 1;
    state.listeners.get("requestSkillsData")!(state.event, mods);
    return vi.waitFor(() => expect(ctx.counts.trees).toBeGreaterThanOrEqual(target), { timeout: 30_000 });
  }
  const args = { tech: [], unit_viewer: [mods], buildings: [mods, "chain"], ancillaries: [mods, "item"] }[c.feature];
  return Promise.resolve(state.handlers.get(handlerOf[c.feature])!(state.event, ...args));
};

/**
 * The DB cache path of each call must be there exactly where `expected` says (worked out from where the switch
 * happened, not from what the code returned), and then be game A's file.
 */
const expectDbCachePaths = (ctx: Ctx, calls: Array<Record<string, unknown>>, expected: boolean[]) => {
  expect(calls.map((call) => "vanillaDbCachePath" in call)).toEqual(expected);
  for (const call of calls) if ("vanillaDbCachePath" in call) expect(call.vanillaDbCachePath).toBe(ctx.dbCachePath);
};

/** The calls with their DB cache path taken out (it was checked on its own). */
const withoutDbCachePath = (calls: Array<Record<string, unknown>>) =>
  calls.map((call) => {
    const copy = structuredClone(call);
    delete copy.vanillaDbCachePath;
    return copy;
  });

/** The value with the scenario's temp folder replaced, so two runs can be compared. */
const normalize = <T>(ctx: Ctx, value: T): T =>
  JSON.parse(
    JSON.stringify(value)
      .replaceAll(JSON.stringify(ctx.dir).slice(1, -1), "<DIR>")
      // The loc cache file name holds a hash of its pack paths, which lie in the temp folder.
      .replace(/vanilla-loc-cache-wh3-[0-9a-f]+\.bin/g, "vanilla-loc-cache-wh3-<HASH>.bin"),
  ) as T;

const snapshotOf = (ctx: Ctx) =>
  normalize(ctx, {
    builds: ctx.builds.map((build) => ({ name: build.name, ...build.arg })),
    indexRequests: ctx.indexRequests,
    locOpens: ctx.locOpens,
    iconReads: ctx.iconReads,
    searches: ctx.searches,
  });

/** Every loc cache path an argument holds is the one of game A's loc packs. */
const expectLocPathsOfGameA = async (ctx: Ctx, calls: Array<Record<string, unknown>>) => {
  const { getVanillaLocCacheFilePath } = await import("../../src/vanillaLocCache/identity");
  const { getVanillaLocalisationPackPaths } = await import("../../src/vanillaLocCache/packs");
  const packPaths = getVanillaLocalisationPackPaths(["db.pack", "local_en.pack"], "en", ctx.dir, false);
  expect((ctx.locOpens[0] as { packPaths: string[] }).packPaths).toEqual(packPaths);
  for (const call of calls.filter((entry) => entry.vanillaLocCachePath)) {
    expect(call.vanillaLocCachePath).toBe(getVanillaLocCacheFilePath(state.userData, "wh3", packPaths));
  }
};

/**
 * `fullPaths`: for each full (not cacheOnly) build of the switched run, in order, whether it has a DB cache path.
 * `readerCalls`: how often `getVanillaDbCacheReader` is called in the switched run.
 */
const expectSameAsControl = async (
  switched: Ctx,
  control: Ctx,
  expectation: { fullPaths: boolean[]; readerCalls: number },
) => {
  const full = (ctx: Ctx) => ctx.builds.filter((build) => !build.arg.cacheOnly).map((build) => build.arg);
  // The control has the path on every full build, and asked the reader once for each.
  expectDbCachePaths(
    control,
    full(control),
    full(control).map(() => true),
  );
  expect(control.dbReaderCalls).toBe(full(control).length);
  expectDbCachePaths(switched, full(switched), expectation.fullPaths);
  expect(switched.dbReaderCalls).toBe(expectation.readerCalls);
  await expectLocPathsOfGameA(switched, [...switched.builds.map((build) => build.arg), ...switched.searches]);
  const actual = snapshotOf(switched);
  const reference = snapshotOf(control);
  expect(JSON.stringify(actual)).not.toMatch(GAME_B_MARKERS);
  for (const key of ["indexRequests", "locOpens"] as const) expect(actual[key]).toEqual(reference[key]);
  // Under another current game the shared icon pack list does not serve the read, so it may be read once more; every
  // read still names game A.
  expect([...new Set(actual.iconReads.map((read) => JSON.stringify(read)))]).toEqual([
    ...new Set(reference.iconReads.map((read) => JSON.stringify(read))),
  ]);
  expect(withoutDbCachePath(actual.builds)).toEqual(withoutDbCachePath(reference.builds));
};

describe.skipIf(!getNativeBinding())("feature builds keep game A's inputs through Electron IPC", () => {
  const cases = featureCases.flatMap((c) => c.hooks.map((hook) => ({ ...c, hook })));
  it.each(cases)(
    "$feature: switching the game at the $hook await changes none of its arguments",
    { timeout: 120_000 },
    async (c) => {
      const run = (hookAt?: Hook) =>
        withScenario(
          c,
          async (ctx) => {
            await startFeature(ctx, c, [modOf(ctx.dir, "original.pack", 1)]);
            return ctx;
          },
          { hookAt, confirmation: 1 },
        );
      const control = await run();
      expect(control.builds.length).toBeGreaterThan(0);
      expect(control.locOpens.length).toBeGreaterThan(0);
      expect(control.indexRequests.length).toBeGreaterThan(0);
      if (c.icons) expect(control.iconReads).toHaveLength(1);
      const switched = await run(c.hook);
      expect(switched.switched).toBe(true);
      // The path is worked out when the full build starts (after its reader call): a switch before that gives no
      // path (quickBuild, and the loc await of a feature whose quick stage opens the loc cache first), a switch at
      // or after the reader's await still has game A's path only if it came after the check that follows the await.
      const hasPath = !(c.hook === "dbCache" || c.hook === "quickBuild" || (c.hook === "locCache" && c.quick));
      const readerAsked = hasPath || c.hook === "dbCache";
      await expectSameAsControl(switched, control, { fullPaths: [hasPath], readerCalls: readerAsked ? 1 : 0 });
    },
  );

  it.each(featureCases)(
    "$feature: switching the game while a build waits in the queue changes none of its arguments",
    { timeout: 120_000 },
    async (c) => {
      const run = (switchWhileQueued: boolean) =>
        withScenario(
          c,
          async (ctx) => {
            let enteredFirst!: () => void;
            const entered = new Promise<void>((resolve) => (enteredFirst = resolve));
            let releaseFirst!: () => void;
            const gate = new Promise<void>((resolve) => (releaseFirst = resolve));
            ctx.holdFullBuild = async () => {
              ctx.holdFullBuild = undefined;
              enteredFirst();
              await gate;
            };
            const first = startFeature(ctx, c, [modOf(ctx.dir, "first.pack", 1)]);
            await entered;
            const second = startFeature(ctx, c, [modOf(ctx.dir, "second.pack", 2)]);
            if (switchWhileQueued) {
              ctx.switched = true;
              ctx.switchToB();
            }
            await new Promise<void>((resolve) => setTimeout(resolve, 50));
            releaseFirst();
            await Promise.all([first, second]);
            return ctx;
          },
          { confirmation: 1 },
        );
      const control = await run(false);
      // Both calls built: one per mod set.
      expect(control.builds.filter((build) => !build.arg.cacheOnly)).toHaveLength(2);
      const switched = await run(true);
      expect(switched.builds).toHaveLength(control.builds.length);
      // The first build started before the switch and keeps its path; the queued one never asks the reader.
      await expectSameAsControl(switched, control, { fullPaths: [true, false], readerCalls: 1 });
    },
  );
});

describe.skipIf(!getNativeBinding())("global search keeps game A's inputs through Electron IPC", () => {
  const searchRequest = {
    searchId: "search",
    query: "needle",
    caseSensitive: false,
    regex: false,
    kinds: { db: true, loc: true, text: true, rigidModel: false },
    sources: [{ kind: "vanilla" }],
  };
  const runSearch = (hookAt?: Hook) =>
    withScenario(
      undefined,
      async (ctx) => {
        asWritable(ctx.appData).allMods = [modOf(ctx.dir, "original.pack", 1)];
        asWritable(ctx.appData).enabledMods = ctx.appData.allMods;
        await state.handlers.get("runGlobalSearch")!(state.event, searchRequest);
        return ctx;
      },
      { hookAt, confirmation: 1 },
    );
  it.each(["dbCache", "locCache", "index"] as const)(
    "switching the game at the %s await changes none of the arguments global_search gets",
    { timeout: 120_000 },
    async (hook) => {
      const control = await runSearch();
      expect(control.searches).toHaveLength(1);
      expect(control.searches[0]).toMatchObject({ game: "wh3", vanillaDbCachePath: control.dbCachePath });
      expect(control.searches[0].vanillaLocCachePath).toBeTruthy();
      expect(control.searches[0].vanillaPackIndex).toMatchObject({ identity: { game: "wh3" } });
      const switched = await runSearch(hook);
      expect(switched.switched).toBe(true);
      expect(switched.searches).toHaveLength(1);
      expect(JSON.stringify(switched.searches)).not.toMatch(GAME_B_MARKERS);
      const actual = snapshotOf(switched);
      const reference = snapshotOf(control);
      expectDbCachePaths(switched, switched.searches, [hook !== "dbCache"]);
      expect(switched.dbReaderCalls).toBe(1);
      expect(control.dbReaderCalls).toBe(1);
      expect(withoutDbCachePath(actual.searches)).toEqual(withoutDbCachePath(reference.searches));
      expect(actual.locOpens).toEqual(reference.locOpens);
      expect(actual.indexRequests).toEqual(reference.indexRequests);
    },
  );
});

describe.skipIf(!getNativeBinding())("index work of the feature builds through Electron IPC", () => {
  const work = (ctx: Ctx) => ({ ...ctx.counts, trees: 0 });
  it.each(featureCases)(
    "$feature: a finished model on disk and an in-memory hit on a good handle do no index work",
    { timeout: 120_000 },
    async (c) => {
      await withScenario(
        c,
        async (ctx) => {
          const mods = [modOf(ctx.dir, "original.pack", 1)];
          await startFeature(ctx, c, mods);
          if (c.quick) {
            // A `cacheOnly` call that finds its model: no manifest stat, no resolve, no confirmed check.
            expect(ctx.builds.map((build) => Boolean(build.arg.cacheOnly))).toEqual([true]);
            expect(work(ctx)).toEqual({ identity: 0, resolve: 0, confirmed: 0, trees: 0 });
          } else {
            // Skills and Technology have no cacheOnly call; this proves the counters see a build's index work.
            expect(work(ctx)).toMatchObject({ identity: 0, resolve: 1, confirmed: 0 });
          }
          const before = work(ctx);
          await startFeature(ctx, c, mods);
          await startFeature(ctx, c, mods);
          expect(work(ctx)).toEqual(before);
          expect(ctx.builds.filter((build) => !build.arg.cacheOnly)).toHaveLength(c.quick ? 0 : 1);
        },
        { confirmation: 1, quickReady: true },
      );
    },
  );

  it.each(featureCases)(
    "$feature: an in-memory hit on a degraded handle only makes the cheap confirmed check",
    { timeout: 120_000 },
    async (c) => {
      await withScenario(
        c,
        async (ctx) => {
          const mods = [modOf(ctx.dir, "original.pack", 1)];
          await startFeature(ctx, c, mods);
          expect(work(ctx)).toMatchObject({ identity: 0, resolve: 1 });
          const before = work(ctx);
          // Not confirmed now: nothing to rebuild for, so the call reuses the handle after one cheap check.
          await startFeature(ctx, c, mods);
          const after = work(ctx);
          expect(after.identity).toBe(before.identity);
          expect(after.resolve).toBe(before.resolve);
          expect(after.confirmed - before.confirmed).toBeGreaterThan(0);
          expect(after.confirmed - before.confirmed).toBeLessThanOrEqual(1);
          expect(ctx.builds.filter((build) => !build.arg.cacheOnly)).toHaveLength(1);
        },
        { confirmation: undefined, degraded: true, quickReady: false },
      );
    },
  );

  it("global search asks for the index only when a vanilla file search needs it", { timeout: 120_000 }, async () => {
    await withScenario(
      undefined,
      async (ctx) => {
        asWritable(ctx.appData).allMods = [modOf(ctx.dir, "original.pack", 1)];
        const kinds = { db: true, loc: true, text: false, rigidModel: false };
        await state.handlers.get("runGlobalSearch")!(state.event, {
          searchId: "search",
          query: "needle",
          caseSensitive: false,
          regex: false,
          kinds,
          sources: [{ kind: "vanilla" }],
        });
        expect(ctx.searches[0].vanillaPackIndex).toBeNull();
        expect(ctx.counts).toMatchObject({ identity: 0, resolve: 0, confirmed: 0 });
      },
      { confirmation: 1 },
    );
  });
});

// --- The campaign map with the real addon -------------------------------------------------------------------------

/** The smallest startpos the map loader accepts as a campaign: only the identity record (a port of `test_world`). */
const minimalStartpos = (campaign: string, map: string) => {
  const names = ["CAMPAIGN_PREOPEN_MAP_INFO", "CAMPAIGN_STARTPOS", "REGIONS_ARRAY"];
  const strings = [campaign, map];
  const u32 = (value: number) => {
    const out = Buffer.alloc(4);
    out.writeUInt32LE(value);
    return out;
  };
  const u16 = (value: number) => {
    const out = Buffer.alloc(2);
    out.writeUInt16LE(value);
    return out;
  };
  const cauleb = (value: number) => {
    const digits = [value % 128];
    for (let rest = Math.floor(value / 128); rest > 0; rest = Math.floor(rest / 128))
      digits.unshift((rest % 128) | 0x80);
    return Buffer.from(digits);
  };
  const record = (name: string, body: Buffer) =>
    Buffer.concat([Buffer.from([0xa0]), u16(names.indexOf(name)), Buffer.from([0]), cauleb(body.length), body]);
  const ascii = (text: string) => Buffer.concat([Buffer.from([0x0f]), u32(strings.indexOf(text) + 1)]);
  const identity = record("CAMPAIGN_PREOPEN_MAP_INFO", Buffer.concat([ascii(campaign), ascii(map)]));
  const root = record("CAMPAIGN_STARTPOS", Buffer.concat([identity, record("REGIONS_ARRAY", Buffer.alloc(0))]));
  return Buffer.concat([
    u32(0xabcb),
    u32(7),
    u32(1234),
    u32(16 + root.length),
    root,
    u16(names.length),
    ...names.map((name) => Buffer.concat([u16(name.length), Buffer.from(name)])),
    u32(0),
    u32(strings.length),
    ...strings.map((text, index) => Buffer.concat([u32(text.length), Buffer.from(text), u32(index + 1)])),
  ]);
};

describe.skipIf(!getNativeBinding())("campaign map index confirmation through Electron IPC and the addon", () => {
  it(
    "reads the packs when the confirmed index file is replaced before Rust opens it, and trusts a matching file",
    { timeout: 120_000 },
    async () => {
      type Replace = "none" | "otherIdentity" | "sameIdentity";
      let replace: Replace = "none";
      const sentPaths: Array<string | null | undefined> = [];
      const mapResults: string[] = [];
      vi.doMock("../../src/backend/native", async (importOriginal) => {
        const actual = await importOriginal<typeof import("../../src/backend/native")>();
        const { buildVanillaPackIndex, encodeVanillaPackIndex } = await import("../../src/vanillaPackIndex/format");
        return {
          ...actual,
          createNativeBackend: (...params: Parameters<typeof actual.createNativeBackend>) => {
            const backend = actual.createNativeBackend(...params);
            return {
              commandNames: backend.commandNames.bind(backend),
              cancel: backend.cancel.bind(backend),
              releaseMemory: backend.releaseMemory?.bind(backend),
              command: async (name: string, args: string, requestId: string | null) => {
                if (name === "esf_map") {
                  const index = (
                    JSON.parse(args) as {
                      build: { vanillaPackIndex: import("../../src/backend/bindings").VanillaPackIndexArg | null };
                    }
                  ).build.vanillaPackIndex;
                  sentPaths.push(index?.path);
                  if (replace !== "none" && index?.path) {
                    // Claims the map file in a pack that has none: trusted, it changes what the plan finds.
                    const changed = buildVanillaPackIndex(
                      {
                        ...index.identity,
                        manifestSize: (index.identity.manifestSize ?? 0) + (replace === "otherIdentity" ? 1 : 0),
                        manifestMtimeMs: index.identity.manifestMtimeMs ?? 0,
                        packCount: index.identity.packCount ?? 0,
                      },
                      [{ packName: "ghost.pack", fileNames: ["campaign_maps\\wh3_main_combi\\map_data.esf"] }],
                    );
                    await fs.writeFile(index.path, Buffer.from(await compress(encodeVanillaPackIndex(changed))));
                    const replacementTime = new Date(Date.now() - 60_000);
                    await fs.utimes(index.path, replacementTime, replacementTime);
                  }
                }
                try {
                  return await backend.command(name, args, requestId);
                } catch (error) {
                  if (name === "esf_map") mapResults.push(error instanceof Error ? error.message : String(error));
                  throw error;
                }
              },
            };
          },
        };
      });
      const fx = await makeFixture();
      try {
        const { default: appData } = await import("../../src/appData");
        asWritable(appData).allVanillaPackNames = new Set(["db.pack", "extra.pack"]);
        asWritable(appData).currentLanguage = "en";
        await fs.writeFile(path.join(fx.dir, "manifest.txt"), "db.pack\nextra.pack\n");
        await fs.utimes(path.join(fx.dir, "manifest.txt"), new Date(0), new Date(0));
        await writeRawPack(
          path.join(fx.dir, "extra.pack"),
          [{ name: "campaign_maps\\wh3_main_combi\\map_data.esf", buffer: Buffer.from("not an esf file") }],
          metadata,
        );
        await fs.mkdir(path.join(fx.dir, "campaigns", "wh3_main_combi"), { recursive: true });
        await fs.writeFile(
          path.join(fx.dir, "campaigns", "wh3_main_combi", "startpos.esf"),
          minimalStartpos("wh3_main_combi", "wh3_main_combi"),
        );
        const ask = async () => {
          const result = await state.handlers.get("getEsfMap")!(state.event, [], "wh3_main_combi");
          return typeof result === "string" ? result : JSON.stringify(result);
        };
        const indexFile = path.join(fx.dir, "vanilla-pack-index-wh3.bin");

        const confirmed = await ask();
        // The packs hold a map file that is not an ESF: this failure is what a read of the packs gives.
        expect(confirmed).toContain("Invalid ESF file");
        expect(confirmed).not.toContain("ghost.pack");
        expect(sentPaths).toEqual([indexFile]);

        replace = "otherIdentity";
        const rejected = await ask();
        expect(sentPaths).toEqual([indexFile, indexFile]);
        // Rust did not trust the replaced file: the same packs were read, so the same failure.
        expect(rejected).toBe(confirmed);

        replace = "sameIdentity";
        const trusted = await ask();
        expect(sentPaths).toHaveLength(3);
        // Control: a file that matches the identity IS trusted, and what it claims changes the answer.
        expect(trusted).not.toBe(confirmed);
        expect(JSON.stringify(mapResults) + trusted).toContain("ghost");
      } finally {
        await cleanup(fx.dir);
        vi.doUnmock("../../src/backend/native");
      }
    },
  );
});
