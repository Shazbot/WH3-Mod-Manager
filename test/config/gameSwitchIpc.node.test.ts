import { EventEmitter } from "node:events";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, expect, it, vi } from "vitest";
import type { SupportedGames } from "../../src/supportedGames";

const ipc = vi.hoisted(() => {
  type Listener = (...args: unknown[]) => unknown;
  return { main: new Map<string, Listener>(), renderer: new Map<string, Listener>(), root: "" };
});
vi.mock("electron", () => {
  const stub = (): (() => unknown) =>
    new Proxy(function () {}, {
      get: (_target, key) => (key === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: (key: string) => (key === "exe" ? path.join(ipc.root, "app.exe") : ipc.root),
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
      on: (name: string, handler: (...args: unknown[]) => unknown) => ipc.main.set(name, handler),
      handle: () => undefined,
      removeHandler: () => undefined,
      removeAllListeners: (name: string) => ipc.main.delete(name),
      once: (name: string, handler: (...args: unknown[]) => unknown) => ipc.main.set(name, handler),
    },
    ipcRenderer: {
      on: (name: string, listener: (...args: unknown[]) => unknown) => ipc.renderer.set(name, listener),
      send: (name: string, ...args: unknown[]) => ipc.main.get(name)?.({}, ...args),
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
  };
});
vi.mock("../../src/utility/githubWh3PatchHistory", () => ({ fetchGithubWh3PatchHistory: async () => [] }));
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
vi.mock("../../src/modFunctions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/modFunctions")>()),
  getMods: async () => [],
  getFolderPaths: async () => undefined,
}));
vi.mock("../../src/openDialog", () => ({
  showOpenDialog: async () => ({ canceled: false, filePaths: [path.join(ipc.root, "chosen")] }),
}));
vi.mock("../../src/schema", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/schema")>()),
  initializeAllSchemaForGame: async () => undefined,
}));
vi.mock("../../src/steamWorker", () => ({
  forkSteamWorker: () => {
    const child = new EventEmitter();
    queueMicrotask(() => child.emit("exit", 0));
    return child;
  },
  terminateSteamWorker: () => undefined,
}));
// A scan with full folders starts the mod watchers; none of these tests needs a real one.
vi.mock("../../src/utility/watchNative", async (importOriginal) => {
  const fake = () => {
    const watcher: Record<string, unknown> = {
      on: () => watcher,
      once: () => watcher,
      close: async () => undefined,
    };
    return watcher;
  };
  return { ...(await importOriginal<typeof import("../../src/utility/watchNative")>()), watchFiles: fake };
});
const saves = vi.hoisted(() => ({
  /** Each call of the saves setup, with the game that was current at the time. */
  setups: [] as string[],
}));
vi.mock("../../src/gameSaves", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/gameSaves")>();
  return {
    ...actual,
    getSaveFiles: async () => [],
    setupSavesWatcher: vi.fn(async () => {
      const { default: appData } = await import("../../src/appData");
      saves.setups.push(appData.currentGame);
    }),
  };
});

const visuals = vi.hoisted(() => ({ resets: 0 }));
vi.mock("../../src/backend/visualsSession", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/backend/visualsSession")>()),
  resetVisualsSessions: vi.fn(async () => {
    visuals.resets += 1;
  }),
}));

const rules = (prefix: string) => ({
  loadOrderRules: [{ before: prefix + ".pack", after: "other.pack", subjectPackName: prefix + ".pack" }],
  disabledModLoadOrderRules: [prefix + "-rule"],
  loadOrderRuleDisabledPacks: [prefix + "-disabled.pack"],
});

afterEach(async () => {
  if (ipc.root) await fs.rm(ipc.root, { recursive: true, force: true, maxRetries: 3 });
  ipc.root = "";
  ipc.main.clear();
  ipc.renderer.clear();
  saves.setups.length = 0;
  visuals.resets = 0;
  vi.unstubAllGlobals();
  vi.resetModules();
});

it.each([false, true])(
  "saves each game's own rules (deferred folder selection = %s)",
  async (deferred) => {
    ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-game-switch-"));
    vi.stubGlobal("window", {});
    const { default: appData } = await import("../../src/appData");
    const { default: reducer, setCurrentGame } = await import("../../src/appSlice");
    const { default: initialState } = await import("../../src/initialAppState");
    const { emptyGameConfig } = await import("../../src/config/migrateAppConfig");
    const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
    const { flushAppConfigWrites } = await import("../../src/appConfigFunctions");
    const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
    await import("../../src/preload");

    let state = { ...initialState, currentGame: "wh3" as const, ...rules("warhammer") } as AppState;
    appData.currentGame = "wh3";
    appData.hasReadConfig = true;
    appData.gameToConfig.rome2 = { ...emptyGameConfig(), ...rules("rome") };
    appData.gamesToGameFolderPaths.wh3 = {
      ...initialState.appFolderPaths,
      gamePath: undefined,
      dataFolder: undefined,
      contentFolder: ipc.root,
    };
    appData.gamesToGameFolderPaths.rome2 = {
      ...initialState.appFolderPaths,
      gamePath: undefined,
      dataFolder: undefined,
      contentFolder: deferred ? undefined : ipc.root,
    };
    const emit = vi.fn((name: string, ...args: unknown[]) => ipc.renderer.get(name)?.({}, ...structuredClone(args)));
    const main = {
      webContents: { send: emit, isDestroyed: () => false },
      isDestroyed: () => false,
      setTitle: vi.fn(),
      once: vi.fn(),
    };
    registerIpcMainListeners(main as never, false);
    window.api!.setCurrentGame((_event, payload) => {
      state = reducer(state, setCurrentGame(payload));
    });
    const payload = () => structuredClone(selectConfigSavePayload(state));
    const switchTo = (game: SupportedGames) => ipc.main.get("requestGameChange")!({}, game, payload());

    try {
      const delayedPayload = payload();
      await switchTo("rome2");
      if (deferred) {
        expect(state.currentGame).toBe("wh3");
        expect(emit).toHaveBeenCalledWith("requestGameFolderPaths", "rome2");
        await ipc.main.get("selectContentFolder")!({}, "rome2");
        await vi.waitFor(() => expect(state.currentGame).toBe("rome2"));
      }
      expect(state).toMatchObject({ currentGame: "rome2", ...rules("rome") });
      expect(appData).toMatchObject(rules("rome"));
      await ipc.main.get("saveConfig")!({}, { ...delayedPayload, mods: undefined });
      expect(appData).toMatchObject(rules("rome"));
      await ipc.main.get("saveConfig")!({}, payload());
      await switchTo("wh3");
      expect(state).toMatchObject({ currentGame: "wh3", ...rules("warhammer") });
      expect(appData).toMatchObject(rules("warhammer"));
    } finally {
      await flushAppConfigWrites();
    }
    const saved = JSON.parse(await fs.readFile(path.join(ipc.root, "config.json"), "utf8")) as AppConfig;
    expect(saved.games.wh3).toMatchObject(rules("warhammer"));
    expect(saved.games.rome2).toMatchObject(rules("rome"));
  },
  20_000,
);

// S11-4: saves watcher restarts on game switch
it("an ordinary game switch sets the saves watcher up again for the new game", async () => {
  ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-game-switch-saves-"));
  vi.stubGlobal("window", {});
  const { default: appData } = await import("../../src/appData");
  const { default: reducer, setCurrentGame } = await import("../../src/appSlice");
  const { default: initialState } = await import("../../src/initialAppState");
  const { emptyGameConfig } = await import("../../src/config/migrateAppConfig");
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { flushAppConfigWrites } = await import("../../src/appConfigFunctions");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await import("../../src/preload");

  let state = { ...initialState, currentGame: "wh3" as const } as AppState;
  appData.currentGame = "wh3";
  appData.hasReadConfig = true;
  for (const game of ["wh3", "rome2"] as const) {
    const base = path.join(ipc.root, game);
    const folders = {
      gamePath: path.join(base, "game"),
      dataFolder: path.join(base, "game", "data"),
      contentFolder: path.join(base, "content"),
    };
    await fs.mkdir(folders.dataFolder, { recursive: true });
    await fs.mkdir(folders.contentFolder, { recursive: true });
    appData.gameToConfig[game] = { ...emptyGameConfig() };
    // Every folder is configured, so a switch never goes through the first-time folder discovery.
    appData.gamesToGameFolderPaths[game] = { ...initialState.appFolderPaths, ...folders };
  }
  const main = {
    webContents: {
      send: (name: string, ...args: unknown[]) => ipc.renderer.get(name)?.({}, ...structuredClone(args)),
      isDestroyed: () => false,
    },
    isDestroyed: () => false,
    setTitle: vi.fn(),
    once: vi.fn(),
  };
  registerIpcMainListeners(main as never, false);
  window.api!.setCurrentGame((_event, payload) => {
    state = reducer(state, setCurrentGame(payload));
  });
  const switchTo = (game: SupportedGames) =>
    ipc.main.get("requestGameChange")!({}, game, structuredClone(selectConfigSavePayload(state)));

  try {
    // The first scan of the session sets the watcher up for the game it runs for.
    await switchTo("rome2");
    await vi.waitFor(() => expect(state.currentGame).toBe("rome2"));
    await vi.waitFor(() => expect(saves.setups).toEqual(["rome2"]));
    // Going on to another configured game must set it up again, for that game's own save folder.
    await switchTo("wh3");
    await vi.waitFor(() => expect(state.currentGame).toBe("wh3"));
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(saves.setups).toEqual(["rome2", "wh3"]);
    await switchTo("rome2");
    await vi.waitFor(() => expect(state.currentGame).toBe("rome2"));
    await new Promise((resolve) => setTimeout(resolve, 300));
    expect(saves.setups).toEqual(["rome2", "wh3", "rome2"]);
  } finally {
    await flushAppConfigWrites();
  }
}, 20_000);

// S17-2a: the Visuals sessions belong to the game being left
it("every game switch resets the Visuals sessions", async () => {
  ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-game-switch-visuals-"));
  vi.stubGlobal("window", {});
  const { default: appData } = await import("../../src/appData");
  const { default: reducer, setCurrentGame } = await import("../../src/appSlice");
  const { default: initialState } = await import("../../src/initialAppState");
  const { emptyGameConfig } = await import("../../src/config/migrateAppConfig");
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { flushAppConfigWrites } = await import("../../src/appConfigFunctions");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await import("../../src/preload");

  let state = { ...initialState, currentGame: "wh3" as const } as AppState;
  appData.currentGame = "wh3";
  appData.hasReadConfig = true;
  for (const game of ["wh3", "rome2"] as const) {
    const base = path.join(ipc.root, game);
    const folders = {
      gamePath: path.join(base, "game"),
      dataFolder: path.join(base, "game", "data"),
      contentFolder: path.join(base, "content"),
    };
    await fs.mkdir(folders.dataFolder, { recursive: true });
    await fs.mkdir(folders.contentFolder, { recursive: true });
    appData.gameToConfig[game] = { ...emptyGameConfig() };
    appData.gamesToGameFolderPaths[game] = { ...initialState.appFolderPaths, ...folders };
  }
  const main = {
    webContents: {
      send: (name: string, ...args: unknown[]) => ipc.renderer.get(name)?.({}, ...structuredClone(args)),
      isDestroyed: () => false,
    },
    isDestroyed: () => false,
    setTitle: vi.fn(),
    once: vi.fn(),
  };
  registerIpcMainListeners(main as never, false);
  window.api!.setCurrentGame((_event, payload) => {
    state = reducer(state, setCurrentGame(payload));
  });
  const switchTo = (game: SupportedGames) =>
    ipc.main.get("requestGameChange")!({}, game, structuredClone(selectConfigSavePayload(state)));

  try {
    await switchTo("rome2");
    await vi.waitFor(() => expect(state.currentGame).toBe("rome2"));
    expect(visuals.resets).toBe(1);
    await switchTo("wh3");
    await vi.waitFor(() => expect(state.currentGame).toBe("wh3"));
    expect(visuals.resets).toBe(2);
  } finally {
    await flushAppConfigWrites();
  }
}, 20_000);
