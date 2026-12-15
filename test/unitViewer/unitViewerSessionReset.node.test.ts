// S18-2 (D-RESET-RULE): the Visuals, hover and Unit Viewer sessions are reset by `setCurrentGame` only when the game or its
// data folder actually changes. Drives the registered listeners (`requestGameChange`, `selectWarhammer3Folder`) over the
// synthetic assets world with the addon; folder discovery and the dialog are mocked, so no real %APPDATA% is touched.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

import { unitAssetUrl } from "../../src/assetUrls";
import { getNativeBinding } from "../../src/native/loader";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import {
  ASSET_MOD_FILES,
  ASSET_VANILLA_PACK_NAMES,
  buildAssetsWorld,
  G,
  type AssetsWorld,
} from "../helpers/unitViewerAssetsWorld";
import { bootRustAppState, registerAppChannelsForTest } from "../helpers/rustAppState";
import { loadFresh, makeMod, parseAnswer, type DriverState, type Loaded } from "../helpers/visualsSessionDriver";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
  /** The folder the mocked dialog answers with. */
  dialogFolder: "",
  folderLookups: 0,
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : path.join(state.userData, name)),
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
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: {
      handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response> | Response) => {
        state.protocolHandler = fn;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});
vi.unmock("../../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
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
  });
  return { default: log };
});
vi.mock("../../src/utility/githubWh3PatchHistory", () => ({ fetchGithubWh3PatchHistory: async () => [] }));
// Both games have complete folders (set by the test), so Rust never goes looking in the registry or Steam.
vi.mock("../../src/modFunctions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/modFunctions")>()),
  getMods: async () => [],
}));
vi.mock("../../src/openDialog", () => ({
  showOpenDialog: async () => ({ canceled: false, filePaths: [state.dialogFolder] }),
}));
vi.mock("../../src/steamWorker", () => ({
  forkSteamWorker: () => ({ on: () => undefined, once: () => undefined, kill: () => undefined }),
  terminateSteamWorker: () => undefined,
}));

const driverState = state as DriverState;
const ROOT = path.join(os.tmpdir(), "s18-2", `reset-${process.pid}`);
const EXPIRED = "Unit Viewer session expired";
const OFF = process.env.WHMM_NATIVE === "off";
const ICON = `${G}icon_all.png`;

let world: AssetsWorld;
let otherData: string;
let userDataCounter = 0;

beforeAll(async () => {
  if (OFF) return;
  expect(getNativeBinding(), "the catalog needs the addon").toBeTruthy();
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  fs.rmSync(ROOT, { recursive: true, force: true });
  fs.mkdirSync(ROOT, { recursive: true });
  await initializeAllSchemaForGame("wh3");
  world = await buildAssetsWorld(path.join(ROOT, "world"), (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
  otherData = path.join(ROOT, "other", "data");
  fs.mkdirSync(otherData, { recursive: true });
}, 120_000);
afterAll(() => {
  if (OFF) return;
  vi.restoreAllMocks();
  fs.rmSync(ROOT, { recursive: true, force: true });
});

/** A loaded app with one Unit Viewer session and one Visuals session open. */
const openSessions = async () => {
  state.folderLookups = 0;
  const userData = path.join(ROOT, `userdata-${userDataCounter++}`);
  fs.mkdirSync(userData, { recursive: true });
  const loaded = await loadFresh(driverState, {
    userData,
    allVanillaPackNames: ASSET_VANILLA_PACK_NAMES,
    dataFolder: world.dataFolder,
  });
  const visuals = await import("../../src/backend/visualsSession");
  const mods = [makeMod(world.assetMods[ASSET_MOD_FILES.a2])];
  loaded.appData.enabledMods = mods;
  const { emptyGameConfig } = await import("../../src/config/emptyGameConfig");
  const folders = (game: string, dataFolder: string) => ({
    gamePath: path.dirname(dataFolder),
    dataFolder,
    contentFolder: path.join(ROOT, game, "content"),
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  });
  await bootRustAppState({
    userDataDir: userData,
    mainWindow: { webContents: { send: () => undefined, isDestroyed: () => false }, isDestroyed: () => false },
    fields: {
      currentGame: "wh3",
      gamesToGameFolderPaths: {
        wh3: folders("wh3", world.dataFolder),
        rome2: folders("rome2", path.join(ROOT, "rome2", "game", "data")),
      },
      gameToConfig: { wh3: emptyGameConfig(), rome2: emptyGameConfig() },
      hasReadConfig: true,
    },
  });
  await registerAppChannelsForTest();
  const catalog = parseAnswer(await loaded.call("getUnitViewerCatalog", mods));
  expect(catalog.success).toBe(true);
  const visualsId = "visuals_reset_test";
  await visuals.openVisualsSession({
    sessionId: visualsId,
    game: "wh3",
    vanillaPackPaths: [path.join(world.dataFolder, "db.pack")],
    modPackPaths: [],
    cachePath: path.join(userData, "files-cache-wh3.bin"),
    appVersion: "0.0.0",
  });
  return { loaded, visuals, uvId: catalog.sessionId as string, visualsId };
};

type Opened = Awaited<ReturnType<typeof openSessions>>;

const alive = async ({ loaded, visuals, uvId, visualsId }: Opened) => {
  expect((await loaded.fetchProtocol(unitAssetUrl(uvId, ICON))).status).toBe(200);
  const details = await loaded.call("getUnitViewerDetails", uvId, "u_inf");
  expect(details.success).toBe(true);
  const search = await visuals.searchVisualsFiles(visualsId, "");
  expect(typeof search === "string" ? JSON.parse(search).success : search.success).toBe(true);
};
const expired = async ({ loaded, visuals, uvId, visualsId }: Opened) => {
  expect((await loaded.fetchProtocol(unitAssetUrl(uvId, ICON))).status).toBe(404);
  expect(await loaded.call("getUnitViewerDetails", uvId, "u_inf")).toEqual({ success: false, error: EXPIRED });
  expect(await loaded.call("prewarmUnitViewerAssets", uvId, [ICON])).toEqual({ success: false, error: EXPIRED });
  const search = await visuals.searchVisualsFiles(visualsId, "");
  expect(search).toEqual({ success: false, error: "Visuals session expired or missing" });
};

/** The folder reselect: `selectWarhammer3Folder` sets the folders and runs the switch (the listener answers when it is done). */
const reselectFolder = async (loaded: Loaded, gameFolder: string) => {
  state.dialogFolder = gameFolder;
  await state.listeners.get("selectWarhammer3Folder")!({}, undefined);
  void loaded;
};
const changeGame = async (loaded: Loaded, game: "wh3" | "rome2") => {
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { default: initialState } = await import("../../src/initialAppState");
  const payload = structuredClone(selectConfigSavePayload({ ...initialState, currentGame: "wh3" } as AppState));
  await state.listeners.get("requestGameChange")!({}, game, payload);
  void loaded;
};

describe.skipIf(OFF)("D-RESET-RULE: sessions reset only when the game or its data folder changes", () => {
  it("a same-game, same-folder reselect and game change keep a Unit Viewer and a Visuals session", async () => {
    const opened = await openSessions();
    await alive(opened);
    await changeGame(opened.loaded, "wh3");
    await reselectFolder(opened.loaded, path.dirname(world.dataFolder));
    await alive(opened);
    // the same folder again after something was recorded
    await reselectFolder(opened.loaded, path.dirname(world.dataFolder));
    await alive(opened);
  }, 120_000);

  it("a data-folder change expires both", async () => {
    const opened = await openSessions();
    await alive(opened);
    await changeGame(opened.loaded, "wh3");
    await alive(opened);
    await reselectFolder(opened.loaded, path.dirname(otherData));
    await expired(opened);
  }, 120_000);

  it("a game change expires both", async () => {
    const opened = await openSessions();
    await alive(opened);
    await changeGame(opened.loaded, "rome2");
    await expired(opened);
  }, 120_000);
});
