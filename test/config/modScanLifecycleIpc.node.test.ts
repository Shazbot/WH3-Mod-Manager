import { EventEmitter } from "node:events";
import * as fsSync from "node:fs";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { SupportedGames } from "../../src/supportedGames";
import { asWritable } from "../helpers/writableAppData";
import { runAppHookForTest } from "../helpers/appHooks";

type Listener = (...args: unknown[]) => unknown;
// The first import of the main listeners is slow.
vi.setConfig({ testTimeout: 30_000 });
const h = await vi.hoisted(async () => {
  const { EventEmitter } = await import("node:events");
  return {
    root: "",
    main: new Map<string, Listener>(),
    handlers: new Map<string, Listener>(),
    sent: [] as [string, ...unknown[]][],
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
      appSetEnabledMods: async ({ json }: { json: string }) => {
        const { default: appData } = await import("../../src/appData");
        asWritable(appData).enabledMods = JSON.parse(json) as Mod[];
      },
      appSetModLoadOrderRules: async ({ json }: { json: string }) => {
        const { default: appData } = await import("../../src/appData");
        asWritable(appData).modLoadOrderRules = JSON.parse(json) as typeof appData.modLoadOrderRules;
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
  if (h.root) await fs.rm(h.root, { recursive: true, force: true, maxRetries: 3 });
  // h.root keeps pointing at the removed folder, so a late config write fails there instead of landing in the working directory.
  h.main.clear();
  h.handlers.clear();
  h.sent.length = 0;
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
  const { emptyGameConfig } = await import("../../src/config/emptyGameConfig");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  const folders = {} as Record<SupportedGames, { gamePath: string; dataFolder: string; contentFolder: string }>;
  asWritable(appData).currentGame = games[0];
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
  // The game switch itself is Rust (`app/game.rs`, tested there); what these tests are about is what the TypeScript does
  // when Rust activates a game and asks for a scan, so they ask for exactly that.
  let scanRuns = 0;
  const switchTo = async (game: SupportedGames) => {
    asWritable(appData).currentGame = game;
    await runAppHookForTest("gameActivating", { game, clearPacks: false });
    await scanLikeRust(game);
  };
  /**
   * What Rust does for a scan (`app/scan.rs`, tested there): publish the mods, then ask for the TypeScript tail.
   * `published` is the list after the subscription filter.
   */
  const scanLikeRust = async (game: SupportedGames, published?: unknown[]) => {
    const runId = ++scanRuns;
    const isCurrent = () => scanRuns === runId && appData.currentGame === game;
    let mods = published ?? h.autoMods[game] ?? [];
    let listed = true;
    if (h.hold && published === undefined) {
      // The listing is held until the test settles it, like the held `getMods` of the second listing.
      mods = await new Promise<unknown[]>((resolve, reject) => h.scans.push({ game, resolve, reject })).catch(() => {
        listed = false;
        return [];
      });
    }
    if (!isCurrent()) return;
    const writable = asWritable(appData);
    writable.scanRunId = runId;
    if (listed) {
      writable.allMods = mods as Mod[];
      h.sent.push(["modsPopulated", structuredClone(mods)]);
    }
    await runAppHookForTest("scanTail", { game, runId });
  };
  const sentNames = (...names: string[]) => h.sent.filter(([name]) => names.includes(name));
  return { appData, folders, switchTo, sentNames, scanLikeRust };
};
type App = Awaited<ReturnType<typeof boot>>;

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
