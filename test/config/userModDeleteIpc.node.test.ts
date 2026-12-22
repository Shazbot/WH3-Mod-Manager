import { EventEmitter } from "node:events";
import * as fsSync from "node:fs";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { bootRustAppState } from "../helpers/rustAppState";
import { asWritable } from "../helpers/writableAppData";

type Listener = (...args: unknown[]) => unknown;
// The first import of the main listeners is slow.
vi.setConfig({ testTimeout: 30_000 });
const ipc = vi.hoisted(() => ({
  main: new Map<string, (...args: unknown[]) => unknown>(),
  root: "",
  sent: [] as [string, ...unknown[]][],
  forks: [] as { args: string[]; child: EventEmitter }[],
}));
vi.mock("electron", () => {
  const stub = (): (() => unknown) =>
    new Proxy(function () {}, {
      get: (_target, key) => (key === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: (key: string) => (key === "exe" ? path.join(ipc.root, "app.exe") : path.join(ipc.root, "userData")),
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
      on: (name: string, handler: Listener) => ipc.main.set(name, handler),
      handle: () => undefined,
      removeHandler: () => undefined,
      removeAllListeners: (name: string) => ipc.main.delete(name),
      once: (name: string, handler: Listener) => ipc.main.set(name, handler),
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
vi.mock("../../src/utility/githubWh3PatchHistory", () => ({ fetchGithubWh3PatchHistory: async () => [] }));
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
vi.mock("../../src/steamWorker", () => ({
  forkSteamWorker: (_file: string, args: string[]) => {
    const child = new EventEmitter();
    ipc.forks.push({ args, child });
    return child;
  },
  terminateSteamWorker: () => undefined,
}));
vi.mock("../../src/openDialog", () => ({
  showOpenDialog: async () => ({ canceled: false, filePaths: [] }),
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

afterEach(async () => {
  if (ipc.root) {
    // Links first, as links, so the recursive cleanup never walks into a target outside the sandbox.
    await removeLinks(ipc.root);
    await fs.rm(ipc.root, { recursive: true, force: true, maxRetries: 3 });
  }
  ipc.root = "";
  ipc.main.clear();
  ipc.sent.length = 0;
  ipc.forks.length = 0;
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  vi.resetModules();
});

const removeLinks = async (folder: string) => {
  for (const entry of await fs.readdir(folder, { withFileTypes: true }).catch(() => [])) {
    const full = path.join(folder, entry.name);
    if (entry.isSymbolicLink()) await fs.unlink(full).catch(() => fs.rmdir(full));
    else if (entry.isDirectory()) await removeLinks(full);
  }
};
const exists = (target: string) =>
  fs.lstat(target).then(
    () => true,
    () => false,
  );
/** Before a handler can delete anything, the marker must be there and the paths inside the sandbox. */
const guard = (...paths: string[]) => {
  expect(fsSync.readFileSync(path.join(ipc.root, ".marker"), "utf8")).toBe("marker");
  const prefix = path.resolve(ipc.root).toLowerCase() + path.sep;
  for (const target of paths) expect(path.resolve(target).toLowerCase().startsWith(prefix)).toBe(true);
};
const write = async (file: string, text = "pack") => {
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, text);
  return file;
};
const toMod = async (file: string, extra: Partial<Mod> = {}) => {
  const stats = await fs.lstat(file);
  return {
    humanName: "",
    name: path.basename(file),
    path: file,
    imgPath: "",
    workshopId: "",
    isEnabled: false,
    isInData: true,
    loadOrder: undefined,
    lastChangedLocal: stats.mtimeMs,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stats.size,
    isSymbolicLink: stats.isSymbolicLink(),
    tags: ["mod"],
    ...extra,
  } as Mod;
};
const workshop = (file: string, id: string) => toMod(file, { workshopId: id, isInData: false, sourceKind: "workshop" });

const boot = async () => {
  ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-umd-ipc-"));
  await fs.writeFile(path.join(ipc.root, ".marker"), "marker");
  vi.stubGlobal("window", {});
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  const { default: appData } = await import("../../src/appData");
  const { default: initialState } = await import("../../src/initialAppState");
  const { emptyGameConfig } = await import("../../src/config/emptyGameConfig");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  const folders = {} as Record<string, { gamePath: string; dataFolder: string; contentFolder: string }>;
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).compressModsOnUpload = false;
  for (const game of ["wh3", "rome2"] as const) {
    const base = path.join(ipc.root, game);
    folders[game] = {
      gamePath: path.join(base, "game"),
      dataFolder: path.join(base, "game", "data"),
      contentFolder: path.join(base, "content"),
    };
    await fs.mkdir(path.join(folders[game].dataFolder, "modding"), { recursive: true });
    await fs.mkdir(folders[game].contentFolder, { recursive: true });
    appData.gameToConfig[game] = { ...emptyGameConfig() };
    appData.gamesToGameFolderPaths[game] = { ...initialState.appFolderPaths, ...folders[game], customModFolders: [] };
  }
  const custom = path.join(ipc.root, "custom");
  await fs.mkdir(custom);
  appData.gamesToGameFolderPaths.wh3.customModFolders = [{ id: "c1", path: custom }];
  const send = (name: string, ...args: unknown[]) => {
    ipc.sent.push([name, ...structuredClone(args)] as [string, ...unknown[]]);
  };
  const mainWindow = {
    webContents: { send, isDestroyed: () => false },
    isDestroyed: () => false,
    setTitle: vi.fn(),
    once: vi.fn(),
  };
  await bootRustAppState({
    userDataDir: path.join(ipc.root, "userData"),
    mainWindow,
    fields: {
      currentGame: "wh3",
      compressModsOnUpload: false,
      gamesToGameFolderPaths: structuredClone(appData.gamesToGameFolderPaths),
      hasReadConfig: true,
    },
  });
  registerIpcMainListeners(mainWindow as never, false);
  await new Promise((resolve) => setTimeout(resolve, 50));
  ipc.sent.length = 0;
  const { createMainCommands } = await import("../../src/backend/main");
  /** Main's own mod list, in `appData` and in the Rust state. */
  const listMods = async (mods: Mod[]) => {
    await createMainCommands().appTestBoot({
      userDataDir: path.join(ipc.root, "userData"),
      fieldsJson: JSON.stringify({ allMods: mods }),
    });
    asWritable(appData).allMods = mods;
  };
  const call = (name: string, ...args: unknown[]) => ipc.main.get(name)!({}, ...args);
  const toasts = () => ipc.sent.filter(([name]) => name === "addToast");
  return { appData, folders, custom, call, toasts, listMods };
};
const forksOf = (verb: string) => ipc.forks.filter((entry) => entry.args[1] === verb);
const settle = (ms = 400) => new Promise((resolve) => setTimeout(resolve, ms));

// The app state and the mod listing are Rust: without the addon there is nothing to test.
beforeEach((context) => {
  if (!getNativeBinding()) context.skip();
});

it("deletePack removes a listed pack in data or modding, and nothing else", async () => {
  const app = await boot();
  const { dataFolder } = app.folders.wh3;
  const a = await write(path.join(dataFolder, "a.pack"));
  const b = await write(path.join(dataFolder, "modding", "b.pack"));
  const sidecar = await write(path.join(dataFolder, "a.json"), "{}");
  const custom = await write(path.join(app.custom, "c.pack"));
  const ws = await write(path.join(app.folders.wh3.contentFolder, "123", "w.pack"));
  const unlisted = await write(path.join(dataFolder, "unlisted.pack"));
  const template = await toMod(a);
  await app.listMods([template, await toMod(b), await toMod(custom), await workshop(ws, "123")]);
  const targets = [a, b, custom, ws, unlisted, dataFolder, app.folders.wh3.gamePath];
  // Every target is checked to be inside the temp folder before any delete runs (the drive root is covered by the helper test).
  guard(...targets);

  for (const target of targets) {
    await app.call("deletePack", { ...template, path: target, name: path.basename(target) });
  }
  expect(await exists(a)).toBe(false);
  expect(await exists(b)).toBe(false);
  expect(await exists(sidecar)).toBe(true);
  expect(await exists(custom)).toBe(true);
  expect(await exists(ws)).toBe(true);
  expect(await exists(unlisted)).toBe(true);
  expect(await exists(dataFolder)).toBe(true);
  expect(app.toasts().length).toBeGreaterThan(0);
});

it("deletePack uses main's list: a pack from the previous game is refused after a switch", async () => {
  const app = await boot();
  const romePack = await write(path.join(app.folders.rome2.dataFolder, "r.pack"));
  await app.listMods([await toMod(romePack)]);
  guard(romePack);
  await app.call("deletePack", await toMod(romePack));
  expect(await exists(romePack)).toBe(true);
});

it("deletePack refuses a folder named x.pack and a pack that changed since it was listed", async () => {
  const app = await boot();
  const folderPack = path.join(app.folders.wh3.dataFolder, "x.pack");
  const inner = await write(path.join(folderPack, "inner.txt"));
  const replaced = await write(path.join(app.folders.wh3.dataFolder, "r.pack"), "old");
  const listedReplaced = await toMod(replaced);
  await app.listMods([await toMod(folderPack), listedReplaced]);
  await fs.writeFile(replaced, "a much longer replacement");
  guard(folderPack, replaced);
  await app.call("deletePack", await toMod(folderPack));
  await app.call("deletePack", listedReplaced);
  expect(await exists(inner)).toBe(true);
  expect(await exists(replaced)).toBe(true);
});

it("unsubscribeToMod removes only <content>\\<numeric id>, never data, and refuses a path-only request", async () => {
  const app = await boot();
  const { dataFolder, contentFolder } = app.folders.wh3;
  const dataPack = await write(path.join(dataFolder, "d.pack"));
  const wsPack = await write(path.join(contentFolder, "1234567", "w.pack"));
  await write(path.join(contentFolder, "1234567", "extra.txt"));
  const neighbour = await write(path.join(contentFolder, "123456", "n.pack"));
  asWritable(app.appData).allMods = [
    await toMod(dataPack),
    await workshop(wsPack, "1234567"),
    await workshop(neighbour, "123456"),
  ];
  guard(dataPack, wsPack, neighbour);

  // A mod "in data" with no Workshop id used to remove the whole data folder.
  await app.call("unsubscribeToMod", { ...(await toMod(dataPack)), workshopId: "" });
  await app.call("unsubscribeToMod", await toMod(dataPack));
  expect(forksOf("unsubscribe")).toHaveLength(0);
  expect(await exists(dataFolder)).toBe(true);

  // The renderer's path is ignored; main resolves the Workshop mod from the id.
  await app.call("unsubscribeToMod", { ...(await toMod(dataPack)), workshopId: "1234567" });
  expect(forksOf("unsubscribe")).toHaveLength(1);
  forksOf("unsubscribe")[0].child.emit("message", {});
  await vi.waitFor(async () => expect(await exists(path.join(contentFolder, "1234567"))).toBe(false), {
    timeout: 5000,
  });
  expect(await exists(dataFolder)).toBe(true);
  expect(await exists(dataPack)).toBe(true);
  expect(await exists(neighbour)).toBe(true);
});

it("unsubscribeToMod still calls Steam for a non-numeric folder but leaves it, and logs why", async () => {
  const app = await boot();
  const pack = await write(path.join(app.folders.wh3.contentFolder, "my_manual_copy", "a.pack"));
  asWritable(app.appData).allMods = [await workshop(pack, "my_manual_copy")];
  guard(pack);
  await app.call("unsubscribeToMod", await workshop(pack, "my_manual_copy"));
  expect(forksOf("unsubscribe")).toHaveLength(1);
  forksOf("unsubscribe")[0].child.emit("message", {});
  await vi.waitFor(
    () =>
      expect(ipc.sent.some(([name, text]) => name === "handleLog" && String(text).includes("not a numeric"))).toBe(
        true,
      ),
    { timeout: 5000 },
  );
  await settle(200);
  expect(await exists(pack)).toBe(true);
});

it("forceResubscribeMods resolves ids against the current game and drops other games' mods", async () => {
  const app = await boot();
  const romePack = await write(path.join(app.folders.rome2.contentFolder, "777", "r.pack"));
  const wsPack = await write(path.join(app.folders.wh3.contentFolder, "888", "w.pack"));
  asWritable(app.appData).allMods = [await workshop(wsPack, "888")];
  guard(romePack, wsPack);
  // The renderer names a mod of the other game (stale): nothing is unsubscribed or deleted.
  await app.call("forceResubscribeMods", [await workshop(romePack, "777")]);
  await settle(300);
  expect(forksOf("unsubscribe")).toHaveLength(0);
  expect(await exists(romePack)).toBe(true);
  expect(app.appData.modsToResubscribeTo).toEqual([]);

  await app.call("forceResubscribeMods", [{ ...(await workshop(wsPack, "888")), path: romePack }]);
  expect(forksOf("unsubscribe")).toHaveLength(1);
  expect(app.appData.modsToResubscribeTo).toEqual([{ workshopId: "888", game: "wh3" }]);
  forksOf("unsubscribe")[0].child.emit("message", {});
  await vi.waitFor(async () => expect(await exists(path.join(app.folders.wh3.contentFolder, "888"))).toBe(false), {
    timeout: 5000,
  });
  expect(await exists(romePack)).toBe(true);
});

it("cleanData and cleanSymbolicLinksInData delete only files or links directly in data", async () => {
  const app = await boot();
  const { dataFolder, contentFolder } = app.folders.wh3;
  const dup = await write(path.join(dataFolder, "dup.pack"));
  const ws = await write(path.join(contentFolder, "5", "dup.pack"));
  const overwrites = await write(path.join(app.folders.wh3.gamePath, "whmm_overwrites", "o.pack"));
  const target = await write(path.join(ipc.root, "elsewhere", "t.pack"), "keep");
  const outside = await write(path.join(ipc.root, "outside", "dup.pack"));
  const link = path.join(dataFolder, "lnk.pack");
  let linked = true;
  try {
    await fs.symlink(target, link, "file");
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
    linked = false;
  }
  guard(dup, ws, overwrites, target, outside);
  await app.call("cleanData");
  await vi.waitFor(async () => expect(await exists(dup)).toBe(false));
  expect(await exists(ws)).toBe(true);
  expect(await exists(outside)).toBe(true);
  await vi.waitFor(async () =>
    expect(await exists(path.join(app.folders.wh3.gamePath, "whmm_overwrites"))).toBe(false),
  );
  if (linked) {
    await app.call("cleanSymbolicLinksInData");
    await vi.waitFor(async () => expect(await exists(link)).toBe(false));
    expect(await fs.readFile(target, "utf8")).toBe("keep");
  }
  expect(await exists(outside)).toBe(true);
});

it("updateMod builds the upload folder from main's mod and only for a numeric id", async () => {
  const app = await boot();
  const pack = await write(path.join(app.folders.wh3.dataFolder, "u.pack"));
  const image = await write(path.join(app.folders.wh3.dataFolder, "u.png"), "png");
  const mod = await toMod(pack, { imgPath: image, tags: ["mod"] });
  const unlistedPack = await write(path.join(app.custom, "deep", "deeper", "x.pack"));
  const unlisted = await toMod(unlistedPack, { imgPath: image });
  asWritable(app.appData).allMods = [mod, unlisted];
  guard(pack, image, unlistedPack);

  // A non-numeric id, a pack main does not list and a listed pack outside the scanned folders all stop first.
  await app.call("updateMod", mod, { workshopId: "1\\..\\x", tags: [] });
  await app.call("updateMod", unlisted, { workshopId: "12", tags: [] });
  await app.call(
    "updateMod",
    { ...mod, path: path.join(ipc.root, "elsewhere", "u.pack") },
    { workshopId: "12", tags: [] },
  );
  await settle(200);
  expect(forksOf("update")).toHaveLength(0);
  expect(await exists(path.join(app.folders.wh3.dataFolder, "whmm_uploads_1\\..\\x"))).toBe(false);

  // A valid request makes the folder next to the pack main lists.
  await app.call("updateMod", mod, { workshopId: "12", tags: [] });
  await vi.waitFor(() => expect(forksOf("update")).toHaveLength(1));
  const folder = path.join(app.folders.wh3.dataFolder, "whmm_uploads_12");
  expect(forksOf("update")[0].args[3]).toBe(folder);
  expect(await exists(path.join(folder, "u.pack"))).toBe(true);
  forksOf("update")[0].child.emit("message", { type: "success" });
  await vi.waitFor(async () => expect(await exists(folder)).toBe(false));
  expect(await exists(pack)).toBe(true);
});
