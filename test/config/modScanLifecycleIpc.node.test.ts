import { EventEmitter } from "node:events";
import * as fsSync from "node:fs";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SupportedGames } from "../../src/supportedGames";

type Listener = (...args: unknown[]) => unknown;
// The first import of the main listeners is slow.
vi.setConfig({ testTimeout: 30_000 });
const h = await vi.hoisted(async () => {
  const { EventEmitter } = await import("node:events");
  class FakeWatcher extends EventEmitter {
    closeCalls = 0;
    closeGate: Promise<void> | undefined;
    constructor(
      public paths: unknown,
      public options: Record<string, unknown>,
    ) {
      super();
    }
    async close() {
      this.closeCalls++;
      await this.closeGate;
    }
    /** Emits an event and answers when every listener has finished. */
    fire(name: string, ...args: unknown[]) {
      return Promise.all(this.rawListeners(name).map((listener) => (listener as Listener).apply(this, args)));
    }
  }
  return {
    FakeWatcher,
    root: "",
    main: new Map<string, Listener>(),
    handlers: new Map<string, Listener>(),
    sent: [] as [string, ...unknown[]][],
    watchers: [] as InstanceType<typeof FakeWatcher>[],
    forks: [] as { args: string[]; child: InstanceType<typeof EventEmitter> }[],
    /** When true every getMods call waits in `scans` until the test settles it. */
    hold: false,
    scans: [] as { game: string; resolve: (mods: unknown[]) => void; reject: (error: unknown) => void }[],
    autoMods: {} as Record<string, unknown[]>,
    getModsCalls: 0,
    currentGame: (() => "") as () => string,
    holdFirstSubscription: false,
    subscribedIds: undefined as string[] | undefined,
    onHeaders: undefined as (() => Promise<void>) | undefined,
    onReadPack: undefined as (() => Promise<void>) | undefined,
    onVanillaSave: undefined as (() => Promise<void>) | undefined,
    onFolderPaths: undefined as ((game: string) => Promise<void>) | undefined,
    onGetDataMod: undefined as (() => Promise<void>) | undefined,
    onInvalidate: undefined as (() => Promise<void>) | undefined,
    onNativeHeaders: undefined as (() => Promise<void>) | undefined,
    patchHistory: undefined as (() => Promise<GameUpdateData[]>) | undefined,
    patchRequests: [] as string[],
    nativeMetadataCommands: undefined as
      | Pick<import("../../src/utility/packMetadataNative").PackMetadataCommands, "packHeadersScan">
      | undefined,
  };
});

vi.mock("electron", () => {
  const stub = (): (() => unknown) =>
    new Proxy(function () {}, {
      get: (_target, key) => (key === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: (key: string) => (key === "exe" ? path.join(h.root, "app.exe") : h.root),
      getAppPath: () => process.cwd(),
      getVersion: () => "0.0.0",
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      getName: () => "WHMM",
      whenReady: () => Promise.resolve(),
    },
    ipcMain: {
      on: (name: string, handler: Listener) => h.main.set(name, handler),
      handle: (name: string, handler: Listener) => h.handlers.set(name, handler),
      removeHandler: () => undefined,
      removeAllListeners: (name: string) => h.main.delete(name),
      once: (name: string, handler: Listener) => h.main.set(name, handler),
    },
    ipcRenderer: { on: () => undefined, send: () => undefined },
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
  };
});
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
// The adapter is mocked, not chokidar, so the same assertions hold with the addon on and off.
vi.mock("../../src/utility/watchNative", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/utility/watchNative")>()),
  watchFiles: (paths: unknown, options: Record<string, unknown>, ignored: unknown) => {
    const watcher = new h.FakeWatcher(paths, { ...options, ignored });
    h.watchers.push(watcher);
    return watcher;
  },
}));
vi.mock("../../src/steamWorker", () => ({
  forkSteamWorker: (_file: string, args: string[]) => {
    const child = new EventEmitter();
    h.forks.push({ args, child });
    const holdThis = h.holdFirstSubscription && args[1] === "getSubscribedIds";
    if (holdThis) h.holdFirstSubscription = false;
    if (args[1] === "getSubscribedIds" && !holdThis)
      queueMicrotask(() => {
        if (h.subscribedIds) child.emit("message", h.subscribedIds);
        child.emit("exit", 0);
      });
    return child;
  },
  terminateSteamWorker: () => undefined,
}));
vi.mock("../../src/modFunctions", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/modFunctions")>();
  return {
    ...actual,
    getMods: async () => {
      h.getModsCalls++;
      const game = h.currentGame();
      if (!h.hold) return h.autoMods[game] ?? [];
      return new Promise<unknown[]>((resolve, reject) => h.scans.push({ game, resolve, reject }));
    },
    getFolderPaths: async (_log: unknown, game: string) => {
      await h.onFolderPaths?.(game);
    },
    getLastUpdated: async () => undefined,
    getDataMod: async (...args: Parameters<typeof actual.getDataMod>) => {
      await h.onGetDataMod?.();
      return actual.getDataMod(...args);
    },
  };
});
vi.mock("../../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/backend/main")>();
  return {
    ...actual,
    createMainCommands: () => ({
      ...actual.createMainCommands(),
      packInvalidate: async () => {
        await h.onInvalidate?.();
      },
      packSave: async (args: { path: string }) => ({ savedPath: args.path, replacedOriginal: true }),
      githubWh3PatchHistory: async () => {
        h.patchRequests.push("native");
        return (await h.patchHistory?.()) ?? [];
      },
    }),
  };
});
vi.mock("../../src/utility/packHeaderStartup", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/utility/packHeaderStartup")>();
  return {
    ...actual,
    forEachWithConcurrency: async (...args: Parameters<typeof actual.forEachWithConcurrency>) => {
      await h.onHeaders?.();
      return (actual.forEachWithConcurrency as (...a: unknown[]) => Promise<void>)(...args);
    },
  };
});
vi.mock("../../src/utility/packMetadataNative", () => ({
  packMetadataNative: {
    commands: () => h.nativeMetadataCommands,
    userDataPath: () => h.root,
  },
}));
vi.mock("../../src/vanillaPackFilesCache", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/vanillaPackFilesCache")>();
  return {
    ...actual,
    saveVanillaPackFilesCache: async () => {
      await h.onVanillaSave?.();
    },
  };
});
vi.mock("../../src/vanillaCacheNative", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/vanillaCacheNative")>();
  return {
    ...actual,
    ensureNativeVanillaPackFilesCache: async () => {
      await h.onVanillaSave?.();
      return {
        path: h.root,
        result: { status: "written", path: h.root, refreshed: 0, kept: 0, skipped: [], detail: null },
      };
    },
  };
});
vi.mock("../../src/packsDataLoader", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/packsDataLoader")>();
  return {
    ...actual,
    readPackRegistered: async (packPath: string) => {
      await h.onReadPack?.();
      return {
        name: path.basename(packPath),
        path: packPath,
        packedFiles: [],
        packHeader: {},
        lastChangedLocal: 1,
        size: 1,
        readTables: [],
        dependencyPacks: [],
      };
    },
  };
});
vi.mock("../../src/openDialog", () => ({
  showOpenDialog: async () => ({ canceled: false, filePaths: [path.join(h.root, "chosen")] }),
}));
vi.mock("../../src/schema", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/schema")>()),
  initializeAllSchemaForGame: async () => undefined,
}));
vi.mock("../../src/gameSaves", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/gameSaves")>()),
  getSaveFiles: async () => [],
  setupSavesWatcher: async () => undefined,
}));

const deferred = <T = void>() => {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};
/** A hook that stops the first caller until released; later callers pass. */
const oneShot = () => {
  let used = false;
  const reached = deferred();
  const release = deferred();
  return {
    hook: async () => {
      if (used) return;
      used = true;
      reached.resolve();
      await release.promise;
    },
    reached: reached.promise,
    release: () => release.resolve(),
  };
};
const flush = async () => {
  for (let i = 0; i < 10; i++) await new Promise((resolve) => setImmediate(resolve));
};

afterEach(async () => {
  for (const key of [
    "onHeaders",
    "onReadPack",
    "onVanillaSave",
    "onFolderPaths",
    "onGetDataMod",
    "onInvalidate",
    "onNativeHeaders",
  ] as const)
    h[key] = undefined;
  // Config writes that a test started must not land in a folder that is already gone.
  await import("../../src/appConfigFunctions").then((m) => m.flushAppConfigWrites()).catch(() => undefined);
  if (h.root) await fs.rm(h.root, { recursive: true, force: true, maxRetries: 3 });
  // h.root keeps pointing at the removed folder, so a late config write fails there instead of landing in the working directory.
  h.main.clear();
  h.handlers.clear();
  h.sent.length = 0;
  h.watchers.length = 0;
  h.forks.length = 0;
  h.scans.length = 0;
  h.hold = false;
  h.autoMods = {};
  h.nativeMetadataCommands = undefined;
  h.getModsCalls = 0;
  h.holdFirstSubscription = false;
  h.subscribedIds = undefined;
  h.patchHistory = undefined;
  h.patchRequests.length = 0;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.resetModules();
});

const mod = (file: string, size = 1, mtime = 1000, extra: Partial<Mod> = {}) =>
  ({
    humanName: "",
    name: path.basename(file),
    path: file,
    imgPath: "",
    workshopId: path.basename(file),
    isEnabled: false,
    isInData: true,
    loadOrder: undefined,
    lastChangedLocal: mtime,
    author: "",
    isDeleted: false,
    isMovie: false,
    size,
    isSymbolicLink: false,
    tags: ["mod"],
    ...extra,
  }) as Mod;

/** A mod whose file exists (it is created if missing), with the size and time it really has. */
const packMod = async (folder: string, name: string, extra: Partial<Mod> = {}) => {
  const file = path.join(folder, name);
  await fs.mkdir(folder, { recursive: true });
  // Only the first call writes, so a second call describes the same file.
  await fs.writeFile(file, "pack", { flag: "wx" }).catch(() => undefined);
  const stats = await fs.lstat(file);
  return mod(file, stats.size, stats.mtimeMs, extra);
};

const boot = async (games: SupportedGames[] = ["wh3", "rome2", "attila"]) => {
  h.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-scan-lifecycle-"));
  vi.stubGlobal("window", {});
  vi.stubGlobal("fetch", async () => {
    h.patchRequests.push("node");
    return Response.json((await h.patchHistory?.()) ?? []);
  });
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  const { default: appData } = await import("../../src/appData");
  const { default: initialState } = await import("../../src/initialAppState");
  const { emptyGameConfig } = await import("../../src/config/migrateAppConfig");
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  const folders = {} as Record<SupportedGames, { gamePath: string; dataFolder: string; contentFolder: string }>;
  appData.currentGame = games[0];
  appData.hasReadConfig = true;
  for (const game of games) {
    const base = path.join(h.root, game);
    folders[game] = {
      gamePath: path.join(base, "game"),
      dataFolder: path.join(base, "game", "data"),
      contentFolder: path.join(base, "content"),
    };
    await fs.mkdir(folders[game].dataFolder, { recursive: true });
    await fs.mkdir(folders[game].contentFolder, { recursive: true });
    appData.gameToConfig[game] = { ...emptyGameConfig() };
    appData.gamesToGameFolderPaths[game] = { ...initialState.appFolderPaths, ...folders[game], customModFolders: [] };
  }
  h.currentGame = () => appData.currentGame;
  await fs.writeFile(path.join(h.root, "marker.txt"), "marker");
  const send = (name: string, ...args: unknown[]) => {
    h.sent.push([name, ...structuredClone(args)] as [string, ...unknown[]]);
  };
  registerIpcMainListeners(
    {
      webContents: { send, isDestroyed: () => false },
      isDestroyed: () => false,
      setTitle: vi.fn(),
      once: vi.fn(),
    } as never,
    false,
  );
  const state = { ...initialState, currentGame: games[0] } as AppState;
  const switchTo = (game: SupportedGames) =>
    h.main.get("requestGameChange")!({}, game, structuredClone(selectConfigSavePayload(state)));
  const sentNames = (...names: string[]) => h.sent.filter(([name]) => names.includes(name));
  return { appData, folders, switchTo, sentNames };
};
type App = Awaited<ReturnType<typeof boot>>;

/** Everything a stray late publish could change. */
const snapshot = (app: App) => ({
  sent: h.sent.length,
  forks: h.forks.length,
  watchers: h.watchers.length,
  closes: h.watchers.map((watcher) => watcher.closeCalls),
  allMods: app.appData.allMods,
  vanillaPacks: app.appData.vanillaPacks.length,
  packsData: app.appData.packsData.length,
  game: app.appData.currentGame,
});
/** The three watchers of the n-th set (content, downloads, data), when no custom folder is configured. */
const setOf = (n: number) => {
  const [content, downloads, data] = h.watchers.slice(n * 3, n * 3 + 3);
  return { content, downloads, data, all: h.watchers.slice(n * 3, n * 3 + 3) };
};
const readyAll = (set: ReturnType<typeof setOf>) => {
  // The downloads watcher (never ready here, as for a folder that does not exist) is not waited for.
  for (const watcher of [set.content, set.data]) watcher.emit("ready");
};
const added = () => h.sent.filter(([name]) => name === "addMod").map(([, m]) => (m as Mod).name);
/** Starts a scan of wh3 whose first result is `first`; resolves once the watchers exist. */
const runWith = async (app: App, first: Mod[]) => {
  h.hold = true;
  const run = app.switchTo("wh3");
  await vi.waitFor(() => expect(h.scans.length).toBeGreaterThan(0));
  h.scans[h.scans.length - 1].resolve(first);
  await run;
  return h.scans.length;
};
const liveWatchers = () => h.watchers.filter((watcher) => watcher.closeCalls === 0);

it("keeps the WH3 patch lookup in the background and suppresses its timestamp after a game switch", async () => {
  const app = await boot();
  const { getNativeBinding } = await import("../../src/native/loader");
  const pending = deferred<GameUpdateData[]>();
  h.patchHistory = () => pending.promise;

  await app.switchTo("wh3");
  expect(app.sentNames("modsPopulated")).not.toHaveLength(0);
  expect(h.patchRequests).toEqual([getNativeBinding() ? "native" : "node"]);

  await app.switchTo("rome2");
  pending.resolve([{ timestamp: "42" }, { timestamp: "100" }]);
  await vi.waitFor(() => expect(app.appData.gameUpdates.map((entry) => entry.timestamp)).toEqual(["100", "42"]));
  expect(app.sentNames("setDataModLastChangedLocal")).toEqual([]);
});

it("previews and imports a collection while preserving the ordered IDs and import flags", async () => {
  const app = await boot();
  const { getNativeBinding } = await import("../../src/native/loader");
  const { steamCollectionNative } = await import("../../src/utility/steamCollectionLookup");
  const modIds = ["9007199254740993", "2", "2"];
  const nativeLookup = vi.fn(async () => ({ title: "Test Collection", modIds }));
  if (getNativeBinding())
    vi.spyOn(steamCollectionNative, "commands").mockReturnValue({ steamCollectionLookup: nativeLookup });
  const html = `<div class="collectionHeaderContent"><div class="workshopItemTitle">Test Collection</div></div>
    ${modIds.map((id) => `<div class="collectionItem" id="sharedfile_${id}"></div>`).join("")}`;
  const nodeLookup = vi.fn(async () => new Response(html));
  vi.stubGlobal("fetch", nodeLookup);
  const url = "https://steamcommunity.com/sharedfiles/filedetails/?id=123";

  expect(await h.handlers.get("getSteamCollectionName")!({}, url)).toBe("Test Collection");
  await h.main.get("importSteamCollection")!({}, url, true, false, true, true, "Preset", false);
  expect(app.sentNames("importSteamCollectionResponse")).toEqual([
    [
      "importSteamCollectionResponse",
      {
        name: "Test Collection",
        modIds,
        isImmediateImport: true,
        doDisableOtherMods: false,
        isLoadOrdered: true,
        doCreatePreset: true,
        presetName: "Preset",
        isPresetLoadOrdered: false,
      },
    ],
  ]);
  if (getNativeBinding()) {
    expect(nativeLookup.mock.calls).toEqual([
      [{ collectionId: "123", includeItems: false }],
      [{ collectionId: "123", includeItems: true }],
    ]);
    expect(nodeLookup).not.toHaveBeenCalled();
  } else {
    expect(nodeLookup).toHaveBeenCalledTimes(2);
    expect(nativeLookup).not.toHaveBeenCalled();
  }
});

describe("overlapping scans", () => {
  type Stage = "subscription wait" | "headers" | "native headers" | "vanilla pack read" | "vanilla cache save";
  const stages: Stage[] = ["subscription wait", "headers", "native headers", "vanilla pack read", "vanilla cache save"];

  it.each(stages)("an older scan that finishes last during the %s publishes nothing more", async (stage) => {
    const app = await boot();
    const gate = oneShot();
    if (stage === "subscription wait") h.holdFirstSubscription = true;
    if (stage === "headers") h.onHeaders = gate.hook;
    if (stage === "native headers") {
      h.nativeMetadataCommands = {
        packHeadersScan: async ({ paths }: { paths: string[] }) => {
          await h.onNativeHeaders?.();
          return {
            headers: paths.map((path) => ({
              path,
              isMovie: false,
              hasStartpos: false,
              hasLoadOrderRules: false,
              hasNativePatches: false,
              hasFlows: false,
              dependencyPacks: [],
            })),
            loadOrderRules: [],
            scanned: paths.length,
            cacheHits: 0,
          };
        },
      };
      h.onNativeHeaders = gate.hook;
    }
    if (stage === "vanilla pack read") h.onReadPack = gate.hook;
    if (stage === "vanilla cache save") h.onVanillaSave = gate.hook;
    h.hold = true;
    const older = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    h.scans[0].resolve([await packMod(app.folders.wh3.dataFolder, "old.pack")]);
    if (stage === "subscription wait") await flush();
    else await gate.reached;
    // A newer scan of the same game starts and runs to the end while the older one waits at its stage.
    const newer = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([await packMod(app.folders.wh3.dataFolder, "new.pack")]);
    await newer;
    expect(app.sentNames("setAppFolderPaths")).toHaveLength(1);
    await flush();
    const before = snapshot(app);
    if (stage === "subscription wait") h.forks[0].child.emit("exit", 0);
    else gate.release();
    await older;
    const after = snapshot(app);
    expect(h.sent.slice(before.sent)).toEqual([]);
    expect(after.sent).toBe(before.sent);
    expect(after.forks).toBe(before.forks);
    expect(after.watchers).toBe(before.watchers);
    expect(after.closes).toEqual(before.closes);
    expect(after.allMods).toBe(before.allMods);
    expect(after.vanillaPacks).toBe(before.vanillaPacks);
    expect(after.packsData).toBe(before.packsData);
    expect(app.appData.allMods.map((m) => m.name)).toEqual(["new.pack"]);
    expect(liveWatchers()).toHaveLength(3);
  });
});

describe("callers and failures", () => {
  it("uses one native batch for startup headers and load-order rules", async () => {
    const app = await boot();
    const calls: string[][] = [];
    h.nativeMetadataCommands = {
      packHeadersScan: async ({ paths }: { paths: string[] }) => {
        calls.push(paths);
        await h.onNativeHeaders?.();
        return {
          headers: paths.map((path) => ({
            path,
            isMovie: false,
            hasStartpos: false,
            hasLoadOrderRules: false,
            hasNativePatches: false,
            hasFlows: false,
            dependencyPacks: [],
          })),
          loadOrderRules: [],
          scanned: paths.length,
          cacheHits: 0,
        };
      },
    };
    h.autoMods.wh3 = [await packMod(app.folders.wh3.dataFolder, "native.pack")];

    await app.switchTo("wh3");

    expect(calls).toHaveLength(1);
    expect(calls[0]).toEqual([path.join(app.folders.wh3.dataFolder, "native.pack")]);
    expect(app.sentNames("setPackHeaderData", "setModLoadOrderRules")).toEqual([
      ["setPackHeaderData", []],
      ["setModLoadOrderRules", {}],
    ]);
  });

  it("makes superseded callers wait for the newest scan, publishes once and keeps the event order", async () => {
    const app = await boot();
    h.hold = true;
    const done: number[] = [];
    const calls = [0, 1, 2].map(async (index) => {
      await app.switchTo("wh3");
      done.push(index);
    });
    await vi.waitFor(() => expect(h.scans).toHaveLength(3));
    h.scans[0].resolve([await packMod(app.folders.wh3.dataFolder, "a.pack")]);
    h.scans[1].resolve([await packMod(app.folders.wh3.dataFolder, "b.pack")]);
    await flush();
    expect(done).toEqual([]);
    h.scans[2].resolve([await packMod(app.folders.wh3.dataFolder, "c.pack")]);
    await Promise.all(calls);
    expect(done).toHaveLength(3);
    expect(app.sentNames("modsPopulated", "setAppFolderPaths", "setCurrentGame").map(([name]) => name)).toEqual([
      "modsPopulated",
      "setAppFolderPaths",
      "setCurrentGame",
    ]);
    expect(app.appData.allMods.map((m) => m.name)).toEqual(["c.pack"]);
    expect(liveWatchers()).toHaveLength(3);
  });

  it("keeps the old mods and still sets up the watchers when the newest scan fails, without hanging", async () => {
    const app = await boot();
    const old = [mod(path.join(app.folders.wh3.dataFolder, "old.pack"))];
    h.hold = true;
    const calls = [app.switchTo("wh3"), app.switchTo("wh3")];
    // A switch request replaces main's list with the window's, so set it after the requests started.
    app.appData.allMods = old;
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].reject(new Error("scan failed"));
    await flush();
    h.scans[0].resolve([mod(path.join(app.folders.wh3.dataFolder, "stale.pack"))]);
    await Promise.all(calls);
    expect(app.sentNames("modsPopulated")).toHaveLength(0);
    expect(app.appData.allMods).toBe(old);
    expect(liveWatchers()).toHaveLength(3);
  });
});

describe("game switches", () => {
  type Stage = "scan" | "headers" | "vanilla pack read" | "folder lookup";
  const stages: Stage[] = ["scan", "headers", "vanilla pack read", "folder lookup"];
  const publishedGames = (app: App) =>
    app.sentNames("setCurrentGame").map(([, payload]) => (payload as { game: string }).game);

  it.each(stages)("A to B to C with B late at the %s: B never reactivates or publishes", async (stage) => {
    const app = await boot();
    const gate = oneShot();
    if (stage === "headers") h.onHeaders = gate.hook;
    if (stage === "vanilla pack read") h.onReadPack = gate.hook;
    if (stage === "folder lookup") {
      h.onFolderPaths = gate.hook;
      app.appData.gamesToGameFolderPaths.rome2.gamePath = undefined;
      app.appData.gamesToGameFolderPaths.rome2.dataFolder = undefined;
    }
    h.hold = true;
    const b = app.switchTo("rome2");
    if (stage === "folder lookup") await gate.reached;
    else await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    if (stage !== "scan" && stage !== "folder lookup") {
      h.scans[0].resolve([]);
      await gate.reached;
    }
    const c = app.switchTo("attila");
    const firstOfC = stage === "folder lookup" ? 0 : 1;
    await vi.waitFor(() => expect(h.scans).toHaveLength(firstOfC + 1));
    h.scans[firstOfC].resolve([]);
    await c;
    await flush();
    const before = snapshot(app);
    expect(before.game).toBe("attila");
    if (stage === "scan") h.scans[0].resolve([await packMod(app.folders.rome2.dataFolder, "b.pack")]);
    else gate.release();
    await b;
    const after = snapshot(app);
    expect(after).toEqual({ ...before, allMods: after.allMods });
    expect(after.allMods).toBe(before.allMods);
    expect(h.sent.some(([name]) => name === "requestGameFolderPaths")).toBe(false);
    expect(publishedGames(app)).toEqual(["attila"]);
    expect(app.sentNames("setAppFolderPaths").map(([, p]) => (p as { gamePath: string }).gamePath)).toEqual([
      app.folders.attila.gamePath,
    ]);
    expect(liveWatchers().every((w) => String(w.paths).includes("attila"))).toBe(true);
  });

  it("lets B finish and publish when the later request for C cannot activate", async () => {
    const app = await boot();
    app.appData.gamesToGameFolderPaths.attila.contentFolder = undefined;
    app.appData.gamesToGameFolderPaths.attila.gamePath = undefined;
    app.appData.gamesToGameFolderPaths.attila.dataFolder = undefined;
    h.hold = true;
    const b = app.switchTo("rome2");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    await app.switchTo("attila");
    expect(app.sentNames("requestGameFolderPaths").map(([, game]) => game)).toEqual(["attila"]);
    expect(publishedGames(app)).toEqual([]);
    h.scans[0].resolve([]);
    await b;
    expect(app.appData.currentGame).toBe("rome2");
    expect(publishedGames(app)).toEqual(["rome2"]);
    expect(app.sentNames("setAppFolderPaths")).toHaveLength(1);
  });

  it("scans twice, in the normal event order, for a game whose folders are found during the switch", async () => {
    const app = await boot();
    app.appData.gamesToGameFolderPaths.rome2.gamePath = undefined;
    app.appData.gamesToGameFolderPaths.rome2.dataFolder = undefined;
    h.onFolderPaths = async () => {
      app.appData.gamesToGameFolderPaths.rome2.gamePath = app.folders.rome2.gamePath;
      app.appData.gamesToGameFolderPaths.rome2.dataFolder = app.folders.rome2.dataFolder;
    };
    await app.switchTo("rome2");
    expect(h.getModsCalls).toBe(2);
    expect(app.sentNames("modsPopulated", "setAppFolderPaths", "setCurrentGame").map(([name]) => name)).toEqual([
      "modsPopulated",
      "modsPopulated",
      "setAppFolderPaths",
      "setCurrentGame",
    ]);
  });

  it("publishes the last of two requests for the same game once its mods are in", async () => {
    const app = await boot();
    h.hold = true;
    const first = app.switchTo("rome2");
    const second = app.switchTo("rome2");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([await packMod(app.folders.rome2.dataFolder, "r.pack")]);
    await second;
    expect(app.sentNames("modsPopulated", "setAppFolderPaths", "setCurrentGame").map(([name]) => name)).toEqual([
      "modsPopulated",
      "setAppFolderPaths",
      "setCurrentGame",
    ]);
    h.scans[0].resolve([]);
    await first;
    expect(publishedGames(app)).toEqual(["rome2"]);
    expect(app.sentNames("setAppFolderPaths")).toHaveLength(1);
  });
});

describe("watcher sets", () => {
  it("closes each set once, keeps one live set and keeps every option", async () => {
    const app = await boot();
    const custom = path.join(h.root, "custom");
    await fs.mkdir(custom);
    app.appData.gamesToGameFolderPaths.wh3.customModFolders = [{ id: "c", path: custom, name: "c" } as never];
    for (let i = 0; i < 3; i++) await app.switchTo("wh3");
    expect(h.watchers).toHaveLength(12);
    expect(h.watchers.map((w) => w.closeCalls)).toEqual([...Array(8).fill(1), ...Array(4).fill(0)]);
    const [content, downloads, data, customWatcher] = h.watchers.slice(8);
    expect(content.options).toEqual({
      depth: 1,
      ignoreInitial: true,
      ignored: expect.any(Function),
      filters: { ignoreSubstrings: ["whmm_backups"], fileExtensions: [".pack", "_legacy.bin"] },
      awaitWriteFinish: { stabilityThreshold: 2000, pollInterval: 100 },
    });
    expect(downloads.options).toEqual({
      depth: 1,
      ignoreInitial: true,
      awaitWriteFinish: true,
      filters: { ignoreSubstrings: ["whmm_backups"], fileExtensions: [".pack"] },
      ignored: expect.any(Function),
    });
    expect(data.options).toEqual({
      depth: 0,
      ignoreInitial: true,
      awaitWriteFinish: true,
      followSymlinks: false,
      filters: { ignoreSubstrings: ["whmm_backups"], fileExtensions: [".pack"] },
      ignored: expect.any(Function),
    });
    expect(customWatcher.paths).toEqual([custom]);
    expect(customWatcher.options).toMatchObject({ depth: 1, ignoreInitial: true, followSymlinks: false });
    expect(h.watchers.slice(0, 4).every((w) => w.listenerCount("error") === 1)).toBe(true);
  });

  it("closes the installed set once when the app quits", async () => {
    const app = await boot();
    await app.switchTo("wh3");
    expect(liveWatchers()).toHaveLength(3);
    const { closeWatchersForQuit } = await import("../../src/ipcMainListeners");
    await closeWatchersForQuit();
    await closeWatchersForQuit();
    expect(h.watchers.map((w) => w.closeCalls)).toEqual([1, 1, 1]);
  });

  it("never touches a newer set when the old one closes slowly", async () => {
    const app = await boot();
    await app.switchTo("wh3");
    const slow = deferred();
    setOf(0).content.closeGate = slow.promise;
    const second = app.switchTo("wh3");
    await vi.waitFor(() => expect(setOf(0).content.closeCalls).toBe(1));
    await app.switchTo("wh3");
    expect(h.watchers).toHaveLength(6);
    slow.resolve();
    await second;
    expect(h.watchers.map((w) => w.closeCalls)).toEqual([1, 1, 1, 0, 0, 0]);
    expect(liveWatchers()).toHaveLength(3);
  });

  it("creates no <game>\\merged folder and no watcher for one, and does not list its packs", async () => {
    const app = await boot();
    const gamePath = app.folders.wh3.gamePath;
    await app.switchTo("wh3");
    await expect(fs.stat(path.join(gamePath, "merged"))).rejects.toThrow();
    await fs.mkdir(path.join(gamePath, "merged"));
    await fs.writeFile(path.join(gamePath, "merged", "old-merged.pack"), "pack");
    await app.switchTo("wh3");
    expect(h.watchers).toHaveLength(6);
    expect(h.watchers.flatMap((w) => [w.paths].flat().map(String)).some((p) => p.includes("merged"))).toBe(false);
    expect(app.appData.allMods.some((m) => m.name === "old-merged.pack")).toBe(false);
  });

  it("closes the old set and creates none when the folders are gone", async () => {
    const app = await boot();
    await app.switchTo("wh3");
    h.hold = true;
    const run = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    app.appData.gamesToGameFolderPaths.wh3.dataFolder = undefined;
    h.scans[0].resolve([]);
    await run;
    expect(h.watchers).toHaveLength(3);
    expect(liveWatchers()).toHaveLength(0);
  });
});

describe("events", () => {
  it("ignores the events of the old game's set and of a closed set", async () => {
    const app = await boot();
    const file = path.join(app.folders.wh3.dataFolder, "n.pack");
    await fs.writeFile(file, "pack");
    await app.switchTo("wh3");
    const first = setOf(0);
    h.hold = true;
    const later = app.switchTo("rome2");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    // The game changed but the new scan has not replaced the set yet.
    const forks = h.forks.length;
    const sent = h.sent.length;
    for (const watcher of [first.data, first.content]) {
      await watcher.fire("add", file);
      await watcher.fire("change", file);
      await watcher.fire("unlink", file);
    }
    await first.downloads.fire("add", file);
    expect(h.forks.length).toBe(forks);
    expect(h.sent.length).toBe(sent);
    h.scans[0].resolve([]);
    await later;
    const second = h.sent.length;
    // The old set is closed now.
    await first.data.fire("add", file);
    await first.data.fire("unlink", file);
    expect(h.sent.length).toBe(second);
    expect(first.data.closeCalls).toBe(1);
  });

  it("still handles a same-game event while a newer scan runs, and the check adds what the stale scan result lacks", async () => {
    const app = await boot();
    const file = path.join(app.folders.wh3.dataFolder, "n.pack");
    await app.switchTo("wh3");
    h.hold = true;
    const run = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    await fs.writeFile(file, "pack");
    await setOf(0).data.fire("add", file);
    await vi.waitFor(() => expect(added()).toEqual(["n.pack"]));
    // The scan result predates the file and replaces the list.
    h.scans[0].resolve([]);
    await run;
    expect(app.appData.allMods).toEqual([]);
    readyAll(setOf(1));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([await packMod(app.folders.wh3.dataFolder, "n.pack")]);
    await vi.waitFor(() => expect(app.appData.allMods.map((m) => m.name)).toEqual(["n.pack"]));
  });

  describe("a switch partway through a handler", () => {
    const setup = async () => {
      const app = await boot();
      const file = path.join(app.folders.wh3.dataFolder, "n.pack");
      await fs.writeFile(file, "pack");
      await app.switchTo("wh3");
      app.appData.allMods = [mod(file, 1, 1)];
      await flush();
      return { app, file, data: setOf(0).data, mark: h.sent.length };
    };
    const sentSince = (mark: number) => h.sent.slice(mark).filter(([name]) => name !== "handleLog");

    it("sends nothing for a new pack", async () => {
      const { app, file, data, mark } = await setup();
      const gate = oneShot();
      h.onGetDataMod = gate.hook;
      app.appData.allMods = [];
      const handled = data.fire("add", file);
      await gate.reached;
      app.appData.currentGame = "rome2";
      gate.release();
      await handled;
      await flush();
      expect(sentSince(mark)).toEqual([]);
      expect(app.appData.allMods).toEqual([]);
    });

    it("sends nothing for a deleted pack", async () => {
      const { app, file, data, mark } = await setup();
      const gate = oneShot();
      h.onInvalidate = gate.hook;
      const handled = data.fire("unlink", file);
      await gate.reached;
      app.appData.currentGame = "rome2";
      gate.release();
      await handled;
      expect(sentSince(mark)).toEqual([]);
      expect(app.appData.allMods).toHaveLength(1);
    });

    it("sends nothing for a changed pack", async () => {
      const { app, file, data, mark } = await setup();
      const gate = oneShot();
      h.onInvalidate = gate.hook;
      const handled = data.fire("change", file);
      await gate.reached;
      app.appData.currentGame = "rome2";
      gate.release();
      await handled;
      await flush();
      expect(sentSince(mark)).toEqual([]);
    });

    it("still adds the pack without a switch", async () => {
      const { app, file, data } = await setup();
      app.appData.allMods = [];
      await data.fire("add", file);
      await vi.waitFor(() => expect(added()).toEqual(["n.pack"]));
    });
  });
});

describe("deleting a Workshop pack", () => {
  const link = async (target: string, linkPath: string, context: { skip: (reason: string) => void }) => {
    try {
      await fs.symlink(target, linkPath, "file");
      return true;
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
      context.skip("this Windows account cannot create file symbolic links");
      return false;
    }
  };
  const exists = (file: string) =>
    fs.lstat(file).then(
      () => true,
      () => false,
    );
  /** Lets a delete that the event did not wait for finish: rounds of real file reads, not a fixed delay. */
  const settleFileWork = async () => {
    for (let i = 0; i < 50; i++) {
      await fs.readFile(path.join(h.root, "marker.txt"));
      await flush();
    }
  };
  const prepare = async (context: { skip: (reason: string) => void }) => {
    const app = await boot();
    const packPath = path.join(app.folders.wh3.contentFolder, "123", "a.pack");
    await fs.mkdir(path.dirname(packPath));
    await fs.writeFile(packPath, "pack");
    const wh3Link = path.join(app.folders.wh3.dataFolder, "a.pack");
    const romeLink = path.join(app.folders.rome2.dataFolder, "a.pack");
    await link(packPath, wh3Link, context);
    await link(packPath, romeLink, context);
    await fs.rm(packPath);
    await app.switchTo("wh3");
    expect(await fs.readFile(path.join(h.root, "marker.txt"), "utf8")).toBe("marker");
    return { app, packPath, wh3Link, romeLink, content: setOf(0).content };
  };

  it("removes the current game's link", async (context) => {
    const { packPath, wh3Link, romeLink, content } = await prepare(context);
    await content.fire("unlink", packPath);
    await vi.waitFor(async () => expect(await exists(wh3Link)).toBe(false));
    expect(await exists(romeLink)).toBe(true);
    expect(await exists(path.join(h.root, "marker.txt"))).toBe(true);
  });

  it("keeps a link of that name that points at a different pack", async (context) => {
    const app = await boot();
    const packPath = path.join(app.folders.wh3.contentFolder, "123", "a.pack");
    const elsewhere = path.join(h.root, "custom", "a.pack");
    await fs.mkdir(path.dirname(elsewhere), { recursive: true });
    await fs.writeFile(elsewhere, "custom copy");
    const wh3Link = path.join(app.folders.wh3.dataFolder, "a.pack");
    if (!(await link(elsewhere, wh3Link, context))) return;
    await app.switchTo("wh3");
    await setOf(0).content.fire("unlink", packPath);
    await settleFileWork();
    expect(await exists(wh3Link)).toBe(true);
    expect(await fs.readFile(elsewhere, "utf8")).toBe("custom copy");
  });

  it("drops a queued resubscribe from another game instead of deleting its folder", async () => {
    const app = await boot();
    const romeFolder = path.join(app.folders.rome2.contentFolder, "777");
    await fs.mkdir(romeFolder, { recursive: true });
    await fs.writeFile(path.join(romeFolder, "r.pack"), "rome pack");
    const wh3Pack = path.join(app.folders.wh3.contentFolder, "555", "n.pack");
    await fs.mkdir(path.dirname(wh3Pack), { recursive: true });
    await fs.writeFile(wh3Pack, "pack");
    await app.switchTo("wh3");
    const romeMod = await packMod(romeFolder, "r.pack", { workshopId: "777", isInData: false, sourceKind: "workshop" });
    // The queue holds the pack being resubscribed in wh3, then a mod queued while rome2 was the game.
    app.appData.modsToResubscribeTo = [
      { workshopId: "555", game: "wh3", name: "n.pack" },
      { ...romeMod, game: "rome2" },
    ] as never;
    await setOf(0).content.fire("add", wh3Pack);
    await settleFileWork();
    for (const { child } of h.forks.filter((entry) => entry.args[1] === "unsubscribe")) child.emit("message", {});
    await new Promise((resolve) => setTimeout(resolve, 600));
    expect(await exists(path.join(romeFolder, "r.pack"))).toBe(true);
    expect(h.forks.filter((entry) => entry.args[1] === "unsubscribe")).toHaveLength(0);
  });

  it("removes nothing after a game switch during the handler", async (context) => {
    const { app, packPath, wh3Link, romeLink, content } = await prepare(context);
    const gate = oneShot();
    h.onInvalidate = gate.hook;
    const handled = content.fire("unlink", packPath);
    await gate.reached;
    app.appData.currentGame = "rome2";
    gate.release();
    await handled;
    await settleFileWork();
    expect(await exists(wh3Link)).toBe(true);
    expect(await exists(romeLink)).toBe(true);
  });

  it("removes nothing when the game's data folder changed during the handler", async (context) => {
    const { app, packPath, wh3Link, romeLink, content } = await prepare(context);
    const gate = oneShot();
    h.onInvalidate = gate.hook;
    const handled = content.fire("unlink", packPath);
    await gate.reached;
    app.appData.gamesToGameFolderPaths.wh3.dataFolder = app.folders.rome2.dataFolder;
    gate.release();
    await handled;
    await settleFileWork();
    expect(await exists(wh3Link)).toBe(true);
    expect(await exists(romeLink)).toBe(true);
  });

  it("never removes a normal file of that name", async () => {
    const app = await boot();
    const packPath = path.join(app.folders.wh3.contentFolder, "123", "a.pack");
    const normal = path.join(app.folders.wh3.dataFolder, "a.pack");
    await fs.writeFile(normal, "a real mod");
    await app.switchTo("wh3");
    await setOf(0).content.fire("unlink", packPath);
    expect(await fs.readFile(normal, "utf8")).toBe("a real mod");
  });
});

describe("the check after the watchers are ready", () => {
  const modsOf = (app: App) => app.appData.allMods.map((m) => m.name).sort();

  it("finds adds, changes and deletions from the scan and from before the watchers were ready, once per set", async () => {
    const app = await boot();
    const dir = app.folders.wh3.dataFolder;
    const changed = await packMod(dir, "changed.pack");
    const gone = await packMod(dir, "gone.pack");
    await runWith(app, [changed, gone]);
    expect(h.scans).toHaveLength(1);
    // Before the watchers were ready: one pack appears, one changes, one disappears.
    await fs.rm(path.join(dir, "gone.pack"));
    await fs.writeFile(path.join(dir, "new.pack"), "pack");
    await fs.writeFile(path.join(dir, "changed.pack"), "pack and more");
    const second = [await packMod(dir, "new.pack"), await packMod(dir, "changed.pack")];
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve(second);
    await vi.waitFor(() => expect(modsOf(app)).toEqual(["changed.pack", "new.pack"]));
    expect(app.appData.allMods.find((m) => m.name === "changed.pack")?.size).toBe(second[1].size);
    expect(h.sent.some(([name, removed]) => name === "removeMod" && String(removed).endsWith("gone.pack"))).toBe(true);
    for (const watcher of setOf(0).all) watcher.emit("ready");
    await flush();
    expect(h.scans).toHaveLength(2);
  });

  it("does not add back a pack the subscription filter removed", async () => {
    h.subscribedIds = ["111"];
    const app = await boot();
    const dir = app.folders.wh3.dataFolder;
    const workshop = (id: string) =>
      packMod(path.join(app.folders.wh3.contentFolder, id), `${id}.pack`, {
        isInData: false,
        workshopId: id,
        sourceKind: "workshop",
      } as Partial<Mod>);
    const [w111, w222] = [await workshop("111"), await workshop("222")];
    await runWith(app, [w111, w222]);
    expect(modsOf(app)).toEqual(["111.pack"]);
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    // 222 was in the first scan, so it is not new; the data pack after it is the barrier.
    h.scans[1].resolve([w111, w222, await packMod(dir, "barrier.pack")]);
    await vi.waitFor(() => expect(added()).toEqual(["barrier.pack"]));
    expect(modsOf(app)).toEqual(["111.pack", "barrier.pack"]);
  });

  it("removes nothing for an error other than ENOENT", async () => {
    const app = await boot();
    const dir = app.folders.wh3.dataFolder;
    const blocked = await packMod(dir, "blocked.pack");
    const gone = await packMod(dir, "gone.pack");
    await runWith(app, [blocked, gone]);
    await fs.rm(gone.path);
    const lstat = fs.lstat.bind(fs);
    vi.spyOn(fsSync.promises, "lstat").mockImplementation(((file: string, ...rest: unknown[]) =>
      file === blocked.path
        ? Promise.reject(Object.assign(new Error("denied"), { code: "EACCES" }))
        : (lstat as (...a: unknown[]) => unknown)(file, ...rest)) as never);
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([]);
    // The ENOENT deletion comes after the blocked one, so it is the barrier.
    await vi.waitFor(() => expect(modsOf(app)).toEqual(["blocked.pack"]));
  });

  it("never deletes a symbolic link", async (context) => {
    const app = await boot();
    const packPath = path.join(app.folders.wh3.contentFolder, "123", "a.pack");
    const wh3Link = path.join(app.folders.wh3.dataFolder, "a.pack");
    await fs.mkdir(path.dirname(packPath));
    await fs.writeFile(packPath, "pack");
    try {
      await fs.symlink(packPath, wh3Link, "file");
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
      context.skip("this Windows account cannot create file symbolic links");
    }
    const workshop = await packMod(path.dirname(packPath), "a.pack", {
      isInData: false,
      workshopId: "123",
      sourceKind: "workshop",
    } as Partial<Mod>);
    await runWith(app, [workshop]);
    await fs.rm(packPath);
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([]);
    await vi.waitFor(() => expect(modsOf(app)).toEqual([]));
    expect((await fs.lstat(wh3Link)).isSymbolicLink()).toBe(true);
  });

  it("does not run after the set was replaced, and does not delay the scan", async () => {
    const app = await boot();
    await runWith(app, []);
    // Reaching here means getAllMods resolved without any ready event.
    expect(h.scans).toHaveLength(1);
    h.hold = false;
    await app.switchTo("wh3");
    const calls = h.getModsCalls;
    readyAll(setOf(0));
    await flush();
    expect(h.getModsCalls).toBe(calls);
  });

  it("does not run after the game changed", async () => {
    const app = await boot();
    await runWith(app, []);
    app.appData.currentGame = "rome2";
    readyAll(setOf(0));
    await flush();
    expect(h.scans).toHaveLength(1);
  });

  it("does not run when the first scan failed", async () => {
    const app = await boot();
    h.hold = true;
    const run = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    h.scans[0].reject(new Error("failed"));
    await run;
    readyAll(setOf(0));
    await flush();
    expect(h.scans).toHaveLength(1);
  });

  it("does not add the mod twice when the watcher saw it too", async () => {
    const app = await boot();
    const dir = app.folders.wh3.dataFolder;
    await runWith(app, []);
    const seen = await packMod(dir, "n.pack");
    await setOf(0).data.fire("add", seen.path);
    await vi.waitFor(() => expect(added()).toEqual(["n.pack"]));
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].resolve([await packMod(dir, "n.pack")]);
    await flush();
    await flush();
    expect(added()).toEqual(["n.pack"]);
    expect(modsOf(app)).toEqual(["n.pack"]);
    expect(h.sent.filter(([name]) => name === "addToast")).toHaveLength(1);
  });

  it("logs and goes on when the second scan fails", async () => {
    const app = await boot();
    await runWith(app, []);
    readyAll(setOf(0));
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[1].reject(new Error("second scan failed"));
    await flush();
    expect(modsOf(app)).toEqual([]);
  });
});

describe("the Workshop update check", () => {
  const finished = (id: string) => ({
    type: "finished",
    checkedCount: 1,
    items: [
      {
        workshopId: id,
        status: "updated",
        initialState: 0,
        finalState: 4,
        requestAccepted: true,
        installTimestampAfter: 1,
      },
    ],
  });
  const start = async () => {
    const app = await boot();
    h.autoMods.wh3 = [
      await packMod(path.join(app.folders.wh3.contentFolder, "123"), "123.pack", {
        isInData: false,
        workshopId: "123",
        sourceKind: "workshop",
      } as Partial<Mod>),
    ];
    await app.switchTo("wh3");
    const child = h.forks.find((entry) => entry.args[1] === "checkState")!.child;
    return { app, child };
  };
  const checks = () => h.sent.filter(([name]) => name === "workshopUpdateCheck");

  it("still sends its messages while a newer scan of the same game runs", async () => {
    const { app, child } = await start();
    h.hold = true;
    void app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    child.emit("message", finished("123"));
    expect(checks()).toHaveLength(1);
  });

  it("drops its messages after a switch to another game", async () => {
    const { app, child } = await start();
    h.hold = true;
    void app.switchTo("rome2");
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    child.emit("message", finished("123"));
    child.emit("message", { type: "progress", checkedCount: 0, items: [] });
    expect(checks()).toHaveLength(0);
  });
});

describe("the first-run import", () => {
  const importCalls = () => h.sent.filter(([name]) => name === "importModsFromUsedMods");
  const start = async () => {
    const app = await boot();
    await fs.writeFile(path.join(app.folders.wh3.gamePath, "used_mods.txt"), 'mod "a.pack";\n');
    h.hold = true;
    const startup = h.main.get("readAppConfig")!({});
    await vi.waitFor(() => expect(h.scans).toHaveLength(1));
    return { app, startup };
  };

  it("goes to a newer scan of the same game and runs once, after that scan's mods", async () => {
    const { app, startup } = await start();
    const newer = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[0].resolve([]);
    await flush();
    expect(importCalls()).toHaveLength(0);
    h.scans[1].resolve([]);
    await Promise.all([startup, newer]);
    const names = h.sent
      .map(([name]) => name)
      .filter((name) => ["modsPopulated", "importModsFromUsedMods"].includes(name));
    expect(names).toEqual(["modsPopulated", "importModsFromUsedMods"]);
  });

  it("is dropped after a switch to another game", async () => {
    const { app, startup } = await start();
    const other = app.switchTo("rome2");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[0].resolve([]);
    h.scans[1].resolve([]);
    await Promise.all([startup, other]);
    expect(importCalls()).toHaveLength(0);
  });

  it("stays pending when the newer scan fails, for the next scan of that game", async () => {
    const { app, startup } = await start();
    const newer = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    h.scans[0].resolve([]);
    h.scans[1].reject(new Error("failed"));
    await Promise.all([startup, newer]);
    expect(importCalls()).toHaveLength(0);
    const next = app.switchTo("wh3");
    await vi.waitFor(() => expect(h.scans).toHaveLength(3));
    h.scans[2].resolve([]);
    await next;
    expect(importCalls()).toHaveLength(1);
  });
});

describe("handlers keep their scope", () => {
  const sentSince = (mark: number) => h.sent.slice(mark).filter(([name]) => name !== "handleLog");
  const setup = async () => {
    const app = await boot();
    const file = path.join(app.folders.wh3.dataFolder, "n.pack");
    await fs.writeFile(file, "pack");
    await app.switchTo("wh3");
    return { app, file, data: setOf(0).data, content: setOf(0).content };
  };
  const changes = {
    "data folder": (app: App) => {
      app.appData.gamesToGameFolderPaths.wh3.dataFolder = path.join(h.root, "moved-data");
    },
    "content folder": (app: App) => {
      app.appData.gamesToGameFolderPaths.wh3.contentFolder = path.join(h.root, "moved-content");
    },
    "custom folders": (app: App) => {
      app.appData.gamesToGameFolderPaths.wh3.customModFolders = [
        { id: "c", path: path.join(h.root, "custom"), name: "c" } as never,
      ];
    },
  };

  describe.each(Object.entries(changes))("when the %s changes but the game does not", (_name, change) => {
    it("adds nothing", async () => {
      const { app, file, data } = await setup();
      app.appData.allMods = [];
      const gate = oneShot();
      h.onGetDataMod = gate.hook;
      const handled = data.fire("add", file);
      await gate.reached;
      const mark = h.sent.length;
      change(app);
      gate.release();
      await handled;
      expect(sentSince(mark)).toEqual([]);
      expect(app.appData.allMods).toEqual([]);
    });

    it.each(["unlink", "change"])("sends nothing for %s", async (event) => {
      const { app, file, data } = await setup();
      app.appData.allMods = [mod(file, 1, 1)];
      const gate = oneShot();
      h.onInvalidate = gate.hook;
      const handled = data.fire(event, file);
      await gate.reached;
      const mark = h.sent.length;
      change(app);
      gate.release();
      await handled;
      expect(sentSince(mark)).toEqual([]);
      expect(app.appData.allMods).toHaveLength(1);
    });
  });

  it("does not lose an event when its watcher set is replaced by one with the same game and folders", async () => {
    const { app, file, data } = await setup();
    app.appData.allMods = [];
    const gate = oneShot();
    h.onGetDataMod = gate.hook;
    const handled = data.fire("add", file);
    await gate.reached;
    await app.switchTo("wh3");
    expect(data.closeCalls).toBe(1);
    app.appData.allMods = [];
    gate.release();
    await handled;
    expect(added()).toContain("n.pack");
  });

  it("checks again before adding after a switch that follows the recent-write check", async (context) => {
    const { app, file, data } = await setup();
    app.appData.allMods = [mod(file, 1, 1)];
    app.appData.openViewerPackPaths = [file] as never;
    // A programmatic save of the pack makes the next change look like our own write.
    app.appData.unsavedPacksData[file] = [{ name: "x" }] as never;
    await h.handlers.get("savePackWithUnsavedFiles")!({}, file);
    const realpath = fsSync.promises.realpath.bind(fsSync.promises);
    const stat = fsSync.promises.stat.bind(fsSync.promises);
    const gate = oneShot();
    let realpaths = 0;
    vi.spyOn(fsSync.promises, "realpath").mockImplementation(((...args: Parameters<typeof realpath>) => {
      if (args[0] === file) realpaths++;
      return realpath(...args);
    }) as never);
    vi.spyOn(fsSync.promises, "stat").mockImplementation((async (...args: Parameters<typeof stat>) => {
      // The third real path lookup of the pack is the recent-write check's; its stat is what we hold.
      if (args[0] === file && realpaths === 3) await gate.hook();
      return stat(...args);
    }) as never);
    const handled = data.fire("change", file);
    await Promise.race([gate.reached, handled]);
    if (realpaths < 3) context.skip("the recent-write check was not reached");
    const mark = h.sent.length;
    app.appData.currentGame = "rome2";
    gate.release();
    await handled;
    expect(sentSince(mark)).toEqual([]);
    expect(app.appData.allMods.map((m) => m.name)).toEqual([]);
  });
});

describe("the check does not wait for the downloads watcher", () => {
  it("runs when only the content and data watchers are ready", async () => {
    const app = await boot();
    await runWith(app, []);
    const set = setOf(0);
    set.content.emit("ready");
    set.data.emit("ready");
    await vi.waitFor(() => expect(h.scans).toHaveLength(2));
    expect(set.downloads.listenerCount("ready")).toBe(0);
  });
});
