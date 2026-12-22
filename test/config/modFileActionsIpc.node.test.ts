import { EventEmitter } from "node:events";
import { createHash } from "node:crypto";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { format } from "date-fns";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../../src/native/loader";

import type { GameFolderPaths } from "../../src/appData";
import { writeRawPack } from "../../src/packCore";
import { expectNativeNotRan, expectNativeRan, resetNativeRuns, watchNativeCommands } from "../helpers/expectNativeRan";
import { bootRustAppState, registerAppChannelsForTest } from "../helpers/rustAppState";

import { asWritable } from "../helpers/writableAppData";
/**
 * The file-action IPC handlers of `src/ipcMainListeners.ts` that copy, link or back up packs: pinned as they are today
 * (audit s11/audit.md section 1), with real temp folders and a real fs. Only Electron, the Steam worker and the scan
 * are mocked; the mod listing is the real scan of the temp folders. The cases of the members that moved into Rust
 * (`app/mod_actions.rs`, T9e) passed on the TypeScript handlers before the move and pin the same behaviour now.
 * The listed-mod rule of user decision 2 (a path that is not a listed mod is refused) is pinned by the refusal tests.
 */
type Listener = (...args: unknown[]) => unknown;
// The first import of the main listeners is slow.
vi.setConfig({ testTimeout: 30_000 });
const ipc = vi.hoisted(() => ({
  main: new Map<string, (...args: unknown[]) => unknown>(),
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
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
      handle: (name: string, handler: Listener) => ipc.handlers.set(name, handler),
      removeHandler: (name: string) => ipc.handlers.delete(name),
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
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
// A scan with full folders starts the mod watchers; these tests only look at the files the handlers write.
vi.mock("../../src/utility/watchNative", async (importOriginal) => {
  const fake = () => {
    const watcher: Record<string, unknown> = { on: () => watcher, once: () => watcher, close: async () => undefined };
    return watcher;
  };
  return { ...(await importOriginal<typeof import("../../src/utility/watchNative")>()), watchFiles: fake };
});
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
vi.mock("../../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));

const junctions: string[] = [];
afterEach(async () => {
  vi.useRealTimers();
  // Junctions go as junctions (never recursively), so no cleanup can walk into a target.
  for (const junction of junctions.splice(0)) await fs.rmdir(junction).catch(() => undefined);
  if (ipc.root) {
    await removeLinks(ipc.root);
    await fs.rm(ipc.root, { recursive: true, force: true, maxRetries: 3 });
  }
  ipc.root = "";
  ipc.main.clear();
  ipc.handlers.clear();
  ipc.sent.length = 0;
  ipc.forks.length = 0;
  resetNativeRuns();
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
const read = (file: string) => fs.readFile(file, "utf8");
const FIXED_TIME = new Date("2020-01-02T03:04:05.678Z");
/** Writes a file with a fixed past last-write time, so a copy that keeps it is told apart from one that does not. */
const write = async (file: string, text = "pack", mtime: Date | undefined = FIXED_TIME) => {
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, text);
  if (mtime) await fs.utimes(file, mtime, mtime);
  return file;
};
const mtimeNs = async (file: string) => (await fs.stat(file, { bigint: true })).mtimeNs;
const identity = async (file: string) => {
  const stats = await fs.stat(file, { bigint: true });
  return { ino: stats.ino, nlink: stats.nlink };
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
const workshop = (file: string, id: string, extra: Partial<Mod> = {}) =>
  toMod(file, { workshopId: id, isInData: false, sourceKind: "workshop", ...extra });
const customMod = (file: string, extra: Partial<Mod> = {}) =>
  toMod(file, { isInData: false, sourceKind: "custom", sourceId: "c1", ...extra });
/** Tries a file symlink; Windows needs developer mode or admin for it. */
const trySymlink = async (target: string, link: string) => {
  try {
    await fs.symlink(target, link, "file");
    return true;
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "EPERM") throw error;
    console.warn("file symlinks need privilege on Windows (EPERM): the case is skipped");
    return false;
  }
};

const boot = async () => {
  ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-file-actions-"));
  await fs.writeFile(path.join(ipc.root, ".marker"), "marker");
  vi.stubGlobal("window", {});
  const consoleLog = vi.spyOn(console, "log").mockImplementation(() => undefined);
  const { default: appData } = await import("../../src/appData");
  const { default: initialState } = await import("../../src/initialAppState");
  const { emptyGameConfig } = await import("../../src/config/emptyGameConfig");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  const { modFileActionsNative } = await import("../../src/utility/modFileActionsNative");
  watchNativeCommands(modFileActionsNative);
  const folders = {} as Record<string, { gamePath: string; dataFolder: string; contentFolder: string }>;
  const seededFolderPaths: Record<string, unknown> = {};
  const seededGameConfigs: Record<string, unknown> = {};
  for (const game of ["wh3", "rome2"] as const) {
    const base = path.join(ipc.root, game);
    folders[game] = {
      gamePath: path.join(base, "game"),
      dataFolder: path.join(base, "game", "data"),
      contentFolder: path.join(base, "content"),
    };
    await fs.mkdir(path.join(folders[game].dataFolder, "modding"), { recursive: true });
    await fs.mkdir(folders[game].contentFolder, { recursive: true });
    seededGameConfigs[game] = { ...emptyGameConfig() };
    seededFolderPaths[game] = { ...initialState.appFolderPaths, ...folders[game], customModFolders: [] };
  }
  const custom = path.join(ipc.root, "custom");
  await fs.mkdir(custom);
  (seededFolderPaths.wh3 as { customModFolders: unknown }).customModFolders = [{ id: "c1", path: custom }];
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
    userDataDir: path.join(ipc.root, "user-data"),
    mainWindow,
    fields: {
      currentGame: "wh3",
      compressModsOnUpload: false,
      gamesToGameFolderPaths: seededFolderPaths,
      gameToConfig: seededGameConfigs,
      hasReadConfig: true,
    },
  });
  registerIpcMainListeners(mainWindow as never, false);
  await registerAppChannelsForTest();
  // The mirror's first delta already ran the TypeScript reactions to a new language; the tests count what they cause.
  await new Promise((resolve) => setTimeout(resolve, 50));
  ipc.sent.length = 0;
  /** `ipcMain.on` handler (no reply). */
  const call = (name: string, ...args: unknown[]) => ipc.main.get(name)!({}, ...args);
  /** `ipcMain.handle` handler (the reply is the return value). */
  const invoke = async (name: string, ...args: unknown[]) => ipc.handlers.get(name)!({}, ...args);
  const { createMainCommands } = await import("../../src/backend/main");
  /** Sets mirrored fields in the Rust state and in `appData`. */
  const setState = async (fields: Record<string, unknown>) => {
    await createMainCommands().appTestBoot({
      userDataDir: path.join(ipc.root, "user-data"),
      fieldsJson: JSON.stringify(fields),
    });
    Object.assign(asWritable(appData), structuredClone(fields));
  };
  /** Main's own mod list (`allMods`). */
  const listMods = (mods: Mod[]) => setState({ allMods: mods });
  const setFolders = async (patch: Partial<GameFolderPaths>) => {
    const all = structuredClone(appData.gamesToGameFolderPaths);
    Object.assign(all.wh3, patch);
    await setState({ gamesToGameFolderPaths: all });
  };
  const toasts = () => ipc.sent.filter(([name]) => name === "addToast").map(([, toast]) => toast);
  const logs = () => ipc.sent.filter(([name]) => name === "handleLog").map(([, text]) => String(text));
  return { appData, folders, custom, call, invoke, toasts, logs, consoleLog, listMods, setFolders };
};
type App = Awaited<ReturnType<typeof boot>>;
// The app state and the folder logic are Rust (no TypeScript fallback): without the addon there is nothing to test.
beforeEach((context) => {
  if (!getNativeBinding()) context.skip();
});
const warning = (message: string) => ({ type: "warning", messages: [message], startTime: expect.any(Number) });
const forksOf = (verb: string) => ipc.forks.filter((entry) => entry.args[1] === verb);
/** The `dd-MM-yyyy-HH-mm` of a backup made between `from` and now (Rust stamps with the real local time). */
const stampsSince = (from: Date) => [
  ...new Set([format(from, "dd-MM-yyyy-HH-mm"), format(new Date(), "dd-MM-yyyy-HH-mm")]),
];
/** The one backup of `stem` in `folder`, its name checked against the time it was made in. */
const backupOf = async (folder: string, stem: string, from: Date) => {
  const names = await fs.readdir(folder);
  expect(names).toHaveLength(1);
  expect(stampsSince(from).map((stamp) => `${stem}-${stamp}.pack`)).toContain(names[0]);
  return path.join(folder, names[0]);
};
const settle = (ms = 300) => new Promise((resolve) => setTimeout(resolve, ms));

describe("copyToData", () => {
  it("copies the requested Workshop and custom packs into data with their last-write time", async () => {
    const app = await boot();
    const { dataFolder, gamePath, contentFolder } = app.folders.wh3;
    const ws = await write(path.join(contentFolder, "111", "w.pack"), "workshop bytes");
    const cu = await write(path.join(app.custom, "c.pack"), "custom bytes");
    const notAsked = await write(path.join(contentFolder, "222", "other.pack"), "other");
    const inData = await write(path.join(dataFolder, "d.pack"), "already in data");
    // Hard link to the existing destination: the copy replaces the name, so the link keeps the previous bytes.
    const existing = await write(path.join(dataFolder, "w.pack"), "old destination");
    const hardLink = path.join(app.folders.wh3.gamePath, "hard.pack");
    await fs.link(existing, hardLink);
    const before = await identity(existing);

    await app.call("copyToData", [ws, cu, inData, path.join(contentFolder, "not-in-scan.pack")]);

    expect(await read(path.join(dataFolder, "w.pack"))).toBe("workshop bytes");
    expect(await read(path.join(dataFolder, "c.pack"))).toBe("custom bytes");
    expect(await read(inData)).toBe("already in data");
    expect(await exists(path.join(dataFolder, "other.pack"))).toBe(false);
    expect(await mtimeNs(path.join(dataFolder, "w.pack"))).toBe(await mtimeNs(ws));
    expect(await mtimeNs(path.join(dataFolder, "c.pack"))).toBe(await mtimeNs(cu));
    // A new file under the name; the previous one is left to its other hard link.
    expect((await identity(existing)).ino).not.toBe(before.ino);
    expect(await identity(hardLink)).toEqual({ ino: before.ino, nlink: 1n });
    expect(await read(hardLink)).toBe("old destination");
    expect((await fs.readdir(dataFolder)).filter((name) => name.includes("whmm-tmp"))).toEqual([]);
    // One log line per copy, sent before the copies run; no toast on success.
    expect(app.logs().sort()).toEqual(
      [`COPYING ${ws} to ${gamePath}\\data\\w.pack`, `COPYING ${cu} to ${gamePath}\\data\\c.pack`].sort(),
    );
    expect(app.toasts()).toEqual([]);
  });

  it("copies every pack outside data when no paths are given", async () => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const first = await write(path.join(contentFolder, "1", "a.pack"), "a");
    const second = await write(path.join(app.custom, "b.pack"), "b");
    await write(path.join(dataFolder, "z.pack"));
    await app.call("copyToData", undefined);
    expect((await fs.readdir(dataFolder)).sort()).toEqual(["a.pack", "b.pack", "modding", "z.pack"]);
  });

  it("replaces a symlink at the destination and never writes its target", async (context) => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const source = await write(path.join(contentFolder, "5", "s.pack"), "new content");
    const target = await write(path.join(ipc.root, "elsewhere", "target.pack"), "old target");
    const link = path.join(dataFolder, "s.pack");
    if (!(await trySymlink(target, link))) return context.skip("file symlinks need privilege (EPERM)");
    await app.call("copyToData", [source]);
    expect((await fs.lstat(link)).isSymbolicLink()).toBe(false);
    expect(await read(link)).toBe("new content");
    expect(await read(target)).toBe("old target");
    expect(app.toasts()).toEqual([]);
  });

  it("a batch with one failing copy still copies the others, then logs the failure and shows one toast", async () => {
    const app = await boot();
    const { dataFolder, gamePath, contentFolder } = app.folders.wh3;
    const good1 = await write(path.join(contentFolder, "1", "a.pack"), "a");
    const good2 = await write(path.join(contentFolder, "2", "c.pack"), "c");
    const blocked = await write(path.join(contentFolder, "3", "blocked.pack"), "blocked");
    await fs.mkdir(path.join(dataFolder, "blocked.pack"));
    await app.call("copyToData", undefined);
    expect(await read(path.join(dataFolder, "a.pack"))).toBe("a");
    expect(await read(path.join(dataFolder, "c.pack"))).toBe("c");
    expect((await fs.stat(path.join(dataFolder, "blocked.pack"))).isDirectory()).toBe(true);
    const logs = app.logs();
    expect(logs.filter((line) => line.startsWith("COPYING "))).toHaveLength(3);
    expect(logs).toContain(`COPYING ${blocked} to ${gamePath}\\data\\blocked.pack`);
    const failures = logs.filter((line) => line.startsWith("Copy to Data failed: "));
    expect(failures).toHaveLength(1);
    expect(failures[0]).toMatch(/^Copy to Data failed: E[A-Z]+: .*, copyfile '/);
    expect(failures[0]).toContain(`'${blocked}' -> '${path.join(dataFolder, "blocked.pack")}'`);
    expect(app.toasts()).toEqual([warning("Copy to Data failed for 1 file(s).")]);
  });

  it("reports a missing data folder as a failure per pack and does nothing without a game path", async () => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const pack = await write(path.join(contentFolder, "1", "a.pack"));
    await fs.rm(dataFolder, { recursive: true });
    await app.call("copyToData", undefined);
    expect(await exists(dataFolder)).toBe(false);
    expect(app.toasts()).toEqual([warning("Copy to Data failed for 1 file(s).")]);

    ipc.sent.length = 0;
    await app.setFolders({ gamePath: "" });
    await app.call("copyToData", undefined);
    expect(ipc.sent).toEqual([]);
  });
});

describe("copyToDataAsSymbolicLink", () => {
  it("links the requested packs into data (target = the pack), logs each and reports the new mods", async (context) => {
    const app = await boot();
    const { dataFolder, gamePath, contentFolder } = app.folders.wh3;
    const ws = await write(path.join(contentFolder, "7", "w.pack"), "workshop");
    const notAsked = await write(path.join(contentFolder, "8", "n.pack"), "n");
    const probe = path.join(ipc.root, "probe.link");
    if (!(await trySymlink(ws, probe))) return context.skip("file symlinks need privilege (EPERM)");
    await app.call("copyToDataAsSymbolicLink", [ws]);
    const link = path.join(dataFolder, "w.pack");
    expect((await fs.lstat(link)).isSymbolicLink()).toBe(true);
    expect(path.resolve(dataFolder, await fs.readlink(link))).toBe(path.resolve(ws));
    expect(await read(link)).toBe("workshop");
    expect(await exists(path.join(dataFolder, "n.pack"))).toBe(false);
    expect(app.logs()).toContain(`CREATING SYMLINK of ${ws} to ${gamePath}\\data\\w.pack`);
    // Rust's `pack_found` runs for the new link, so the renderer is told about it right away.
    expect(ipc.sent.some(([name]) => name === "addMod")).toBe(true);
    expect(app.toasts().every((toast) => (toast as { type: string }).type !== "warning")).toBe(true);
  });

  it("fails with EEXIST for an existing link to the same pack, as for an existing file (plain fs.symlink, not ensureSymlink)", async (context) => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const same = await write(path.join(contentFolder, "1", "same.pack"), "same");
    const clash = await write(path.join(contentFolder, "2", "clash.pack"), "workshop clash");
    const regular = await write(path.join(dataFolder, "clash.pack"), "a real file in data");
    if (!(await trySymlink(same, path.join(dataFolder, "same.pack")))) return context.skip("EPERM");
    await app.call("copyToDataAsSymbolicLink", undefined);
    expect(await read(regular)).toBe("a real file in data");
    expect((await fs.lstat(path.join(dataFolder, "same.pack"))).isSymbolicLink()).toBe(true);
    const failures = app.logs().filter((line) => line.startsWith("Create symbolic links in Data failed: "));
    // `fsExtra.symlink` is the plain `fs.symlink`: unlike `ensureSymlink` it does not accept an identical link.
    expect(failures).toHaveLength(2);
    expect(failures.every((line) => line.includes("EEXIST"))).toBe(true);
    expect(app.toasts()).toEqual([warning("Create symbolic links in Data failed for 2 file(s).")]);
  });

  it("does nothing when the game path is not set (after the scan)", async () => {
    const app = await boot();
    const pack = await write(path.join(app.folders.wh3.contentFolder, "1", "a.pack"));
    await app.setFolders({ gamePath: "" });
    await app.call("copyToDataAsSymbolicLink", undefined);
    expect(ipc.sent).toEqual([]);
  });
});

describe("copyModToData", () => {
  it("copies a listed pack to the data folder by its file name, replacing it, with its last-write time", async () => {
    const app = await boot();
    const { dataFolder } = app.folders.wh3;
    const source = await write(path.join(app.custom, "m.pack"), "new bytes");
    const destination = await write(path.join(dataFolder, "m.pack"), "old bytes");
    const hardLink = path.join(ipc.root, "m-link.pack");
    await fs.link(destination, hardLink);
    await app.listMods([await customMod(source)]);
    const before = await identity(destination);
    await app.call("copyModToData", source);
    expect(await read(destination)).toBe("new bytes");
    expect(await read(hardLink)).toBe("old bytes");
    expect((await identity(destination)).ino).not.toBe(before.ino);
    expect(await mtimeNs(destination)).toBe(await mtimeNs(source));
    // No reply, no log, no toast.
    expect(ipc.sent).toEqual([]);
  });

  it("does nothing without a data folder", async () => {
    const app = await boot();
    const source = await write(path.join(app.custom, "m.pack"));
    await app.listMods([await customMod(source)]);
    await app.setFolders({ dataFolder: "" });
    await app.call("copyModToData", source);
    expect(await exists(path.join(app.folders.wh3.dataFolder, "m.pack"))).toBe(false);
  });

  // S11-1: the old test pinned an uncaught throw (no log, no toast); a failing copy is now reported like copyToData.
  it("reports a listed pack that cannot be copied: a log line and one toast, no throw", async () => {
    const app = await boot();
    const gone = await write(path.join(app.custom, "gone.pack"));
    await app.listMods([await customMod(gone)]);
    await fs.rm(gone);
    await app.call("copyModToData", gone);
    const failures = app.logs().filter((line) => line.startsWith("Copy to Data failed: "));
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain("ENOENT");
    expect(failures[0]).toContain(gone);
    expect(app.toasts()).toEqual([warning("Copy to Data failed for 1 file(s).")]);
    expect(await exists(path.join(app.folders.wh3.dataFolder, "gone.pack"))).toBe(false);
  });

  it("refuses a path that is not a listed mod: nothing is written and the refusal is logged", async () => {
    const app = await boot();
    const listed = await write(path.join(app.custom, "listed.pack"));
    const unlisted = await write(path.join(ipc.root, "elsewhere", "unlisted.pack"), "not a mod");
    await app.listMods([await customMod(listed)]);
    await app.call("copyModToData", unlisted);
    expect(await exists(path.join(app.folders.wh3.dataFolder, "unlisted.pack"))).toBe(false);
    expect(app.logs().some((line) => /refused/i.test(line) && line.includes("unlisted.pack"))).toBe(true);
    expect(app.toasts()).toHaveLength(1);
  });
});

describe("makePackBackup", () => {
  it("copies the pack to whmm_backups next to it as <name>-dd-MM-yyyy-HH-mm.pack, with its last-write time", async () => {
    const app = await boot();
    const source = await write(path.join(app.folders.wh3.dataFolder, "my.mod.pack"), "backup me");
    await app.listMods([await toMod(source)]);
    const from = new Date();
    await app.call("makePackBackup", await toMod(source));
    const folder = path.join(app.folders.wh3.dataFolder, "whmm_backups");
    const backup = await backupOf(folder, "my.mod", from);
    expect(await read(backup)).toBe("backup me");
    expect(await mtimeNs(backup)).toBe(await mtimeNs(source));
    expect(await read(source)).toBe("backup me");
    // Silent on success.
    expect(ipc.sent).toEqual([]);

    // A second backup in the same minute overwrites the first; a later minute makes a second file.
    await fs.writeFile(source, "changed");
    await app.call("makePackBackup", await toMod(source));
    const names = await fs.readdir(folder);
    expect(names.length).toBeLessThanOrEqual(2);
    expect(await read(path.join(folder, names.sort().at(-1)!))).toBe("changed");
  });

  it("swallows a failure: the log file only, no toast, no log to the UI, no folder content", async () => {
    const app = await boot();
    const missing = path.join(app.folders.wh3.dataFolder, "gone.pack");
    const ghost = await toMod(await write(missing));
    await fs.rm(missing);
    await app.listMods([ghost]);
    await app.call("makePackBackup", ghost);
    expect(ipc.sent).toEqual([]);
    expect(await fs.readdir(path.join(app.folders.wh3.dataFolder, "whmm_backups"))).toEqual([]);
  });

  it("refuses a path that is not a listed mod: nothing is written and the refusal is logged", async () => {
    const app = await boot();
    const unlisted = await write(path.join(ipc.root, "elsewhere", "unlisted.pack"), "not a mod");
    await app.listMods([await customMod(await write(path.join(app.custom, "listed.pack")))]);
    await app.call("makePackBackup", await toMod(unlisted));
    expect(await exists(path.join(ipc.root, "elsewhere", "whmm_backups"))).toBe(false);
    expect(app.logs().some((line) => /refused/i.test(line))).toBe(true);
  });
});

describe("fakeUpdatePack", () => {
  const packEntries = [
    { name: "script\\a.lua", buffer: Buffer.from("print('a')\n"), is_compressed: false },
    { name: "text\\blob.bin", buffer: Buffer.from([0, 255, 1, 254]), is_compressed: false },
  ];
  const writePack = async (file: string) => {
    await fs.mkdir(path.dirname(file), { recursive: true });
    await writeRawPack(file, packEntries, {
      game: "wh3",
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    });
    await fs.utimes(file, FIXED_TIME, FIXED_TIME);
    return file;
  };

  it("keeps a backup, then replaces the mod with a pack that has the extra file; no temp copy is left", async () => {
    const app = await boot();
    const modPath = await writePack(path.join(app.folders.wh3.dataFolder, "fake.pack"));
    const original = await fs.readFile(modPath);
    const originalMtime = await mtimeNs(modPath);
    await app.listMods([await toMod(modPath)]);
    const from = new Date();
    await app.call("fakeUpdatePack", await toMod(modPath));
    const backupFolder = path.join(app.folders.wh3.dataFolder, "whmm_backups");
    // Only the backup remains: the "-NEW-" copy was moved over the mod.
    const backup = await backupOf(backupFolder, "fake", from);
    expect(Buffer.compare(await fs.readFile(backup), original)).toBe(0);
    expect(await mtimeNs(backup)).toBe(originalMtime);
    const { readPack } = await import("../../src/packFileSerializer");
    const updated = await readPack(modPath, { skipParsingTables: true, skipVanillaIndexCache: true });
    expect(updated.packedFiles.map((file) => file.name).sort()).toEqual(
      ["script\\a.lua", "text\\blob.bin", "whmm_update.txt"].sort(),
    );
    // The replaced pack is a new write: it is longer and no longer carries the old last-write time.
    expect((await fs.stat(modPath)).size).toBeGreaterThan(original.length);
    expect((await fs.stat(modPath)).mtimeMs).toBeGreaterThan(FIXED_TIME.getTime());
    // Silent on success.
    expect(ipc.sent).toEqual([]);
  });

  it("leaves the mod untouched, swallows the error and keeps only the backup when the pack cannot be read", async () => {
    const app = await boot();
    const modPath = await write(path.join(app.folders.wh3.dataFolder, "broken.pack"), "not a pack at all");
    await app.listMods([await toMod(modPath)]);
    const from = new Date();
    await app.call("fakeUpdatePack", await toMod(modPath));
    expect(await read(modPath)).toBe("not a pack at all");
    await backupOf(path.join(app.folders.wh3.dataFolder, "whmm_backups"), "broken", from);
  });

  it("refuses a path that is not a listed mod: nothing is written and the refusal is logged", async () => {
    const app = await boot();
    const unlisted = await writePack(path.join(ipc.root, "elsewhere", "unlisted.pack"));
    const original = await fs.readFile(unlisted);
    await app.listMods([await customMod(await write(path.join(app.custom, "listed.pack")))]);
    await app.call("fakeUpdatePack", await toMod(unlisted));
    expect(await exists(path.join(ipc.root, "elsewhere", "whmm_backups"))).toBe(false);
    expect(Buffer.compare(await fs.readFile(unlisted), original)).toBe(0);
    expect(app.logs().some((line) => /refused/i.test(line))).toBe(true);
  });
});

describe("updateMod", () => {
  const prepare = async (app: App) => {
    const { dataFolder } = app.folders.wh3;
    const pack = await write(path.join(dataFolder, "u.pack"), "pack bytes");
    const image = await write(path.join(dataFolder, "u.png"), "png bytes");
    const mod = await toMod(pack, { imgPath: image });
    await app.listMods([mod]);
    return { pack, image, mod, folder: path.join(dataFolder, "whmm_uploads_12") };
  };

  it("makes the upload folder with hard links of the pack and its thumbnail, then hands it to the Steam worker", async () => {
    const app = await boot();
    const { pack, image, mod, folder } = await prepare(app);
    await app.call("updateMod", mod, { workshopId: "12", tags: ["a", "b"] });
    await vi.waitFor(() => expect(forksOf("update")).toHaveLength(1));
    expectNativeRan("hardLink");
    expect((await fs.readdir(folder)).sort()).toEqual(["u.pack", "u.png"]);
    // Hard links: same file as the originals, so a third name each.
    expect(await identity(path.join(folder, "u.pack"))).toEqual(await identity(pack));
    expect((await identity(pack)).nlink).toBe(2n);
    expect(await identity(path.join(folder, "u.png"))).toEqual(await identity(image));
    expect(await read(path.join(folder, "u.pack"))).toBe("pack bytes");
    const [, verb, workshopId, uploadFolder, imgPath, tags] = forksOf("update")[0].args;
    expect([verb, workshopId, uploadFolder, imgPath, tags]).toEqual(["update", "12", folder, image, "a;b"]);
    // A finished upload removes the folder again and leaves the originals.
    forksOf("update")[0].child.emit("message", { type: "success" });
    await vi.waitFor(async () => expect(await exists(folder)).toBe(false));
    expect(await read(pack)).toBe("pack bytes");
    expect((await identity(pack)).nlink).toBe(1n);
  });

  it("an existing upload folder is emptied first, so old files are not uploaded again", async () => {
    const app = await boot();
    const { mod, folder } = await prepare(app);
    await write(path.join(folder, "stale.txt"), "stale");
    await app.call("updateMod", mod, { workshopId: "12", tags: [] });
    await vi.waitFor(() => expect(forksOf("update")).toHaveLength(1));
    expect((await fs.readdir(folder)).sort()).toEqual(["u.pack", "u.png"]);
  });

  it("toasts and stops for a missing or too big thumbnail, before any folder or Steam call", async () => {
    const app = await boot();
    const { pack, image, mod, folder } = await prepare(app);
    await app.call("updateMod", { ...mod, imgPath: "" }, { workshopId: "12", tags: [] });
    // S11-1: the thumbnail checked is the listed mod's own, so a missing file is the listed mod's thumbnail here.
    const none = path.join(path.dirname(pack), "none.png");
    await app.listMods([{ ...mod, imgPath: none }]);
    await app.call("updateMod", { ...mod, imgPath: none }, { workshopId: "12" });
    await app.listMods([mod]);
    expectNativeRan("statKinds");
    await fs.writeFile(image, Buffer.alloc(1024 * 1024 + 1));
    await app.call("updateMod", mod, { workshopId: "12", tags: [] });
    await settle(200);
    expect(app.toasts()).toEqual([
      warning("loc:missingModThumbnail"),
      warning("loc:missingModThumbnail"),
      warning("loc:thumbnailTooBig"),
    ]);
    expect(forksOf("update")).toHaveLength(0);
    expect(await exists(folder)).toBe(false);
  });

  it("accepts a thumbnail path a scan registered even when the listed mod keeps another one", async () => {
    const app = await boot();
    const { mod, folder } = await prepare(app);
    const registered = await write(path.join(app.custom, "shared.png"), "registered png");
    // A scan registers the thumbnails of the mods it lists in Rust; building a custom mod that has that image beside it does the same.
    const { createMainCommands } = await import("../../src/backend/main");
    await createMainCommands().appBuildMod({ path: await write(path.join(app.custom, "listed.pack"), "pack") });
    expect(await createMainCommands().appModThumbnailMime({ path: registered })).toBe("image/png");
    await app.listMods([mod]);
    await app.call("updateMod", { ...mod, imgPath: registered }, { workshopId: "12", tags: [] });
    await vi.waitFor(() => expect(forksOf("update")).toHaveLength(1));
    expectNativeRan("hardLink");
    expect((await fs.readdir(folder)).sort()).toEqual(["shared.png", "u.pack"]);
    expect(forksOf("update")[0].args[4]).toBe(registered);
  });

  // S11-1: the old code let a failing hard link reject the voided promise (console only); it is reported now.
  it("reports a failing hard link with a log line and one toast, and never reaches the Steam worker", async () => {
    const app = await boot();
    const { pack } = await prepare(app);
    // A thumbnail with the pack's own file name: the second link finds the name taken (EEXIST).
    const clash = await write(path.join(app.custom, "u.pack"), "thumbnail with the pack's name");
    const mod = await toMod(pack, { imgPath: clash });
    await app.listMods([mod]);
    await app.call("updateMod", mod, { workshopId: "12", tags: [] });
    await settle(200);
    expectNativeRan("createDirectory", "hardLink");
    const failures = app.logs().filter((line) => line.startsWith("Upload folder failed: "));
    expect(failures).toHaveLength(1);
    expect(failures[0]).toContain("EEXIST");
    expect(app.toasts()).toEqual([warning("Upload folder failed for 1 file(s).")]);
    expect(forksOf("update")).toHaveLength(0);
  });

  it("refuses a thumbnail that is not the listed mod's own: nothing is linked and the refusal is logged", async () => {
    const app = await boot();
    const { pack, mod, folder } = await prepare(app);
    const foreign = await write(path.join(ipc.root, "elsewhere", "secret.png"), "somebody else's file");
    await app.call("updateMod", { ...mod, path: pack, imgPath: foreign }, { workshopId: "12", tags: [] });
    await settle(300);
    expectNativeNotRan();
    expect(await exists(path.join(folder, "secret.png"))).toBe(false);
    expect(forksOf("update")).toHaveLength(0);
    expect(app.logs().some((line) => /refused/i.test(line))).toBe(true);
  });
});

describe("getCustomModFolderStatuses", () => {
  it("answers true for a folder and false for a file, a missing path or an error", async () => {
    const app = await boot();
    const file = await write(path.join(ipc.root, "a-file.txt"));
    const missing = path.join(ipc.root, "missing");
    expect(await app.invoke("getCustomModFolderStatuses", [app.custom, file, missing, ""])).toEqual({
      [app.custom]: true,
      [file]: false,
      [missing]: false,
      "": false,
    });
    expect(ipc.sent).toEqual([]);
  });
});

describe("copyModsToNewCustomFolder", () => {
  const prepare = async (app: App) => {
    const { contentFolder } = app.folders.wh3;
    const destination = path.join(ipc.root, "new-folder");
    await fs.mkdir(destination);
    const first = await write(path.join(contentFolder, "1", "first.pack"), "first");
    const thumbnail = await write(path.join(contentFolder, "1", "preview.PNG"), "png");
    const second = await write(path.join(contentFolder, "2", "second.pack"), "second");
    await app.listMods([await workshop(first, "1", { imgPath: thumbnail }), await workshop(second, "2")]);
    return { destination, first, second, thumbnail };
  };

  it("copies the packs and their png/jpg thumbnails, adds the folder as a custom source and rescans", async () => {
    const app = await boot();
    const { destination, first, second } = await prepare(app);
    const result = (await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [first, second],
      overwrite: false,
    })) as {
      success: boolean;
      copied: string[];
      failed: unknown[];
      folderPaths: GameFolderPaths;
    };
    expect(result.success).toBe(true);
    expect(result.copied).toEqual(["first.pack", "second.pack"]);
    expect(result.failed).toEqual([]);
    expect((await fs.readdir(destination)).sort()).toEqual(["first.png", "first.pack", "second.pack"].sort());
    expect(await read(path.join(destination, "first.pack"))).toBe("first");
    expect(await read(path.join(destination, "first.png"))).toBe("png");
    expect(await mtimeNs(path.join(destination, "first.pack"))).toBe(await mtimeNs(first));
    expect(await mtimeNs(path.join(destination, "second.pack"))).toBe(await mtimeNs(second));
    const added = result.folderPaths.customModFolders!.at(-1)!;
    expect(added.path).toBe(destination);
    expect(added.id).toMatch(/^custom-/);
    expect(result.folderPaths.customModFolders).toHaveLength(2);
    const sent = ipc.sent.filter(([name]) => name === "setAppFolderPaths");
    expect(sent.length).toBeGreaterThan(0);
    // Success shows no toast or log from main; the renderer reports it.
    expect(app.toasts()).toEqual([]);
  });

  it("asks for confirmation when a name already exists, and replaces it after that", async () => {
    const app = await boot();
    const { destination, first, second } = await prepare(app);
    const existing = await write(path.join(destination, "first.pack"), "old first");
    const link = path.join(ipc.root, "first-link.pack");
    await fs.link(existing, link);
    const before = await identity(existing);
    const refused = await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [first, second],
      overwrite: false,
    });
    expect(refused).toEqual({ success: false, requiresConfirmation: true, conflicts: ["first.pack"] });
    expect(await read(existing)).toBe("old first");
    expect(await exists(path.join(destination, "second.pack"))).toBe(false);
    expect(app.appData.gamesToGameFolderPaths.wh3.customModFolders).toHaveLength(1);

    const done = (await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [first, second],
      overwrite: true,
    })) as { success: boolean; copied: string[] };
    expect(done.success).toBe(true);
    expect(await read(existing)).toBe("first");
    expect(await read(link)).toBe("old first");
    expect((await identity(existing)).ino).not.toBe(before.ino);
  });

  it("returns the validation error for an empty selection, a missing folder, a file, or a folder that overlaps a source", async () => {
    const app = await boot();
    const { first } = await prepare(app);
    const file = await write(path.join(ipc.root, "a-file.txt"));
    const ask = (destinationPath: string, modPaths = [first]) =>
      app.invoke("copyModsToNewCustomFolder", { destinationPath, modPaths, overwrite: false });
    expect(await ask(app.custom, [])).toEqual({ success: false, error: "No mods selected." });
    expect(await ask(path.join(ipc.root, "nope"))).toEqual({
      success: false,
      error: `Folder does not exist: ${path.join(ipc.root, "nope")}`,
    });
    expect(await ask(file)).toEqual({ success: false, error: `Not a directory: ${file}` });
    expect(await ask(app.folders.wh3.dataFolder)).toEqual({
      success: false,
      error: `Folder overlaps another mod source: ${app.folders.wh3.dataFolder}`,
    });
    expect(await ask(app.custom)).toEqual({
      success: false,
      error: `Folder overlaps another mod source: ${app.custom}`,
    });
    expect(await ask(path.join(app.folders.wh3.contentFolder, "1"))).toEqual({
      success: false,
      error: `Folder overlaps another mod source: ${app.folders.wh3.contentFolder}`,
    });
  });

  it("reports a failing copy per path, keeps copying, and fails as a whole when nothing was copied", async () => {
    const app = await boot();
    const { destination, first, second: missing } = await prepare(app);
    await fs.unlink(missing);
    const partial = (await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [missing, first],
      overwrite: false,
    })) as {
      success: boolean;
      copied: string[];
      failed: Array<{ path: string; error: string }>;
    };
    expect(partial.success).toBe(true);
    expect(partial.copied).toEqual(["first.pack"]);
    expect(partial.failed).toHaveLength(1);
    expect(partial.failed[0].path).toBe(missing);
    expect(partial.failed[0].error).toContain("ENOENT");

    const second = path.join(ipc.root, "second-destination");
    await fs.mkdir(second);
    const none = (await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: second,
      modPaths: [missing],
      overwrite: false,
    })) as { success: boolean; error: string; failed: Array<{ path: string; error: string }> };
    expect(none).toMatchObject({ success: false, error: "No mods could be copied." });
    expect(none.failed.map((entry) => entry.path)).toEqual([missing]);
    expect(app.appData.gamesToGameFolderPaths.wh3.customModFolders!.map((folder) => folder.path)).not.toContain(second);
  });

  it("skips an unlisted pack before checking conflicts and still copies listed mods", async () => {
    const app = await boot();
    const { destination, first } = await prepare(app);
    const stranger = await write(path.join(ipc.root, "elsewhere", "stranger.pack"), "stranger");
    const existing = await write(path.join(destination, "stranger.pack"), "existing");
    const result = await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [stranger, first],
      overwrite: false,
    });
    expect(result).toMatchObject({
      success: true,
      copied: ["first.pack"],
      failed: [{ path: stranger, error: "Mod is no longer in the current mod list." }],
    });
    expect(await read(existing)).toBe("existing");

    const otherDestination = path.join(ipc.root, "unlisted-destination");
    await fs.mkdir(otherDestination);
    expect(
      await app.invoke("copyModsToNewCustomFolder", {
        destinationPath: otherDestination,
        modPaths: [stranger],
        overwrite: true,
      }),
    ).toEqual({
      success: false,
      error: "No mods could be copied.",
      failed: [{ path: stranger, error: "Mod is no longer in the current mod list." }],
    });
    expect(await fs.readdir(otherDestination)).toEqual([]);
    expect(app.appData.gamesToGameFolderPaths.wh3.customModFolders!.map((folder) => folder.path)).not.toContain(
      otherDestination,
    );
  });

  it("a thumbnail that cannot be copied is reported in failed, the pack still counts as copied", async () => {
    const app = await boot();
    const { destination, first, thumbnail } = await prepare(app);
    // The thumbnail exists when it is checked, then the destination name is taken by a folder.
    await fs.mkdir(path.join(destination, "first.PNG"));
    const result = (await app.invoke("copyModsToNewCustomFolder", {
      destinationPath: destination,
      modPaths: [first],
      overwrite: false,
    })) as {
      success: boolean;
      copied: string[];
      failed: Array<{ path: string; error: string }>;
    };
    expect(result.success).toBe(true);
    expect(result.copied).toEqual(["first.pack"]);
    expect(result.failed).toHaveLength(1);
    expect(result.failed[0].path).toBe(thumbnail);
  });
});

describe("syncWorkshopModsToCustomFolder", () => {
  const prepare = async (app: App) => {
    const { contentFolder } = app.folders.wh3;
    const newer = await write(
      path.join(contentFolder, "1", "update.pack"),
      "workshop new",
      new Date("2021-05-05T10:00:00.123Z"),
    );
    const thumbnail = await write(path.join(contentFolder, "1", "update.png"), "thumb");
    const added = await write(
      path.join(contentFolder, "2", "add.pack"),
      "workshop add",
      new Date("2021-06-06T10:00:00.456Z"),
    );
    const skipped = await write(path.join(contentFolder, "3", "skip.pack"), "not enabled");
    const customPack = await write(
      path.join(app.custom, "update.pack"),
      "old custom",
      new Date("2019-01-01T00:00:00.000Z"),
    );
    const link = path.join(ipc.root, "custom-link.pack");
    await fs.link(customPack, link);
    return { newer, added, skipped, customPack, link };
  };

  it("replaces an older custom copy, adds an enabled new one, and leaves the rest", async () => {
    const app = await boot();
    const { newer, added, customPack, link } = await prepare(app);
    const before = await identity(customPack);
    const result = await app.invoke("syncWorkshopModsToCustomFolder", {
      customSourceId: "c1",
      enabledWorkshopModNames: ["add.pack"],
    });
    expect(result).toEqual({
      success: true,
      updated: ["update.pack"],
      added: ["add.pack"],
      failed: [],
    });
    expect(await read(customPack)).toBe("workshop new");
    expect(await read(link)).not.toBe("workshop new");
    expect((await identity(customPack)).ino).not.toBe(before.ino);
    expect(await mtimeNs(customPack)).toBe(await mtimeNs(newer));
    expect(await read(path.join(app.custom, "add.pack"))).toBe("workshop add");
    expect(await mtimeNs(path.join(app.custom, "add.pack"))).toBe(await mtimeNs(added));
    // The thumbnail is copied beside the destination pack, named after it.
    expect(await read(path.join(app.custom, "update.png"))).toBe("thumb");
    expect(await exists(path.join(app.custom, "skip.pack"))).toBe(false);
    expect(app.toasts()).toEqual([]);
  });

  it("answers with an error for an unknown id, a missing folder or a file", async () => {
    const app = await boot();
    expect(
      await app.invoke("syncWorkshopModsToCustomFolder", { customSourceId: "nope", enabledWorkshopModNames: [] }),
    ).toEqual({
      success: false,
      error: "Custom mod folder not found.",
    });
    const file = await write(path.join(ipc.root, "a-file"));
    await app.setFolders({
      customModFolders: [
        { id: "c1", path: file },
        { id: "c2", path: path.join(ipc.root, "gone") },
      ],
    });
    expect(
      await app.invoke("syncWorkshopModsToCustomFolder", { customSourceId: "c1", enabledWorkshopModNames: [] }),
    ).toEqual({
      success: false,
      error: "Custom mod folder is not a directory.",
    });
    expect(
      await app.invoke("syncWorkshopModsToCustomFolder", { customSourceId: "c2", enabledWorkshopModNames: [] }),
    ).toEqual({
      success: false,
      error: "Custom mod folder does not exist.",
    });
  });

  it("collects failing copies in failed and still reports the others", async () => {
    const app = await boot();
    await prepare(app);
    const gone = await write(path.join(app.folders.wh3.contentFolder, "4", "gone.pack"), "gone");
    await fs.mkdir(path.join(app.custom, "gone.pack"));
    const result = (await app.invoke("syncWorkshopModsToCustomFolder", {
      customSourceId: "c1",
      enabledWorkshopModNames: ["add.pack", "gone.pack"],
    })) as {
      success: boolean;
      updated: string[];
      added: string[];
      failed: Array<{ path: string; error: string }>;
    };
    expect(result.success).toBe(true);
    expect(result.updated).toEqual(["update.pack"]);
    expect(result.added).toEqual(["add.pack"]);
    expect(result.failed).toHaveLength(1);
    expect(result.failed[0].path).toBe(gone);
    expect(result.failed[0].error).toContain("copyfile");
  });
});

describe("cleanData", () => {
  it("removes only data packs that also exist elsewhere, and the whmm_overwrites folder", async () => {
    const app = await boot();
    const { dataFolder, gamePath, contentFolder } = app.folders.wh3;
    const inData = await write(path.join(dataFolder, "dup.pack"), "data copy");
    await fs.chmod(inData, 0o444);
    const workshopCopy = await write(path.join(contentFolder, "5", "dup.pack"), "workshop copy");
    const ownData = await write(path.join(dataFolder, "own.pack"), "only in data");
    const modding = await write(path.join(dataFolder, "modding", "mine.pack"), "modding copy");
    const moddingSource = await write(path.join(app.custom, "mine.pack"), "custom copy");
    const overwrites = path.join(gamePath, "whmm_overwrites");
    await write(path.join(overwrites, "o.pack"));
    await app.call("cleanData");
    await settle();
    expect(await exists(inData)).toBe(false);
    expect(await exists(overwrites)).toBe(false);
    expect(await read(workshopCopy)).toBe("workshop copy");
    expect(await read(ownData)).toBe("only in data");
    expect(await read(modding)).toBe("modding copy");
    expect(await read(moddingSource)).toBe("custom copy");
    const logs = app.logs();
    expect(logs).toContain("is in data own.pack");
    expect(logs).toContain("is in data dup.pack");
    expect(logs).toContain(`DELETING ${inData}`);
    expect(logs.filter((line) => line.startsWith("DELETING "))).toHaveLength(1);
    expect(app.toasts()).toEqual([]);
  });

  it("keeps and lists data packs that are newer than their outside copy and differ from it", async () => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const dated = async (file: string, content: string, seconds: number) => {
      await write(file, content);
      await fs.utimes(file, 1_700_000_000 + seconds, 1_700_000_000 + seconds);
      return file;
    };
    const kept = [];
    for (let index = 0; index < 7; index++) {
      // A Workshop item folder holds one pack.
      await dated(path.join(contentFolder, `7${index}`, `k${index}.pack`), "workshop copy", 0);
      kept.push(await dated(path.join(dataFolder, `k${index}.pack`), "edited in data", 10));
    }
    await dated(path.join(contentFolder, "80", "same.pack"), "same", 0);
    const same = await dated(path.join(dataFolder, "same.pack"), "same", 10);
    await app.call("cleanData");
    await vi.waitFor(() => expect(app.toasts()).toHaveLength(1), { timeout: 5000 });
    for (const file of kept) expect(await read(file)).toBe("edited in data");
    expect(await exists(same)).toBe(false);
    const logs = app.logs();
    expect(logs.filter((line) => line.startsWith("Clean Data kept "))).toHaveLength(7);
    expect(logs.filter((line) => line.startsWith("DELETING "))).toEqual([`DELETING ${same}`]);
    expect(app.toasts()).toHaveLength(1);
    expect(JSON.stringify(app.toasts()[0])).toMatch(
      /Clean Data kept 7 pack\(s\) in data that are newer or could not be checked: (k\d\.pack, ){4}k\d\.pack and 2 more/,
    );
  });

  it("removes a junction named whmm_overwrites as a link and leaves its target", async () => {
    const app = await boot();
    const { gamePath } = app.folders.wh3;
    const target = await write(path.join(ipc.root, "kept", "k.pack"), "keep");
    const link = path.join(gamePath, "whmm_overwrites");
    await fs.symlink(path.dirname(target), link, "junction");
    junctions.push(link);
    await app.call("cleanData");
    await settle();
    expect(await exists(link)).toBe(false);
    expect(await read(target)).toBe("keep");
  });
});

describe("cleanSymbolicLinksInData", () => {
  it("removes the links in data and data\\modding, never their targets, and reports them removed", async (context) => {
    const app = await boot();
    const { dataFolder } = app.folders.wh3;
    const target = await write(path.join(ipc.root, "elsewhere", "t.pack"), "keep");
    const second = await write(path.join(ipc.root, "elsewhere", "u.pack"), "keep too");
    const link = path.join(dataFolder, "t.pack");
    const moddingLink = path.join(dataFolder, "modding", "u.pack");
    if (!(await trySymlink(target, link))) return context.skip("file symlinks need privilege (EPERM)");
    await fs.symlink(second, moddingLink, "file");
    const regular = await write(path.join(dataFolder, "real.pack"), "a real pack");
    await app.call("cleanSymbolicLinksInData");
    await settle();
    expect(await exists(link)).toBe(false);
    expect(await exists(moddingLink)).toBe(false);
    expect(await read(target)).toBe("keep");
    expect(await read(second)).toBe("keep too");
    expect(await read(regular)).toBe("a real pack");
    expect(app.logs()).toEqual(expect.arrayContaining([`DELETING SYMLINK ${link}`, `DELETING SYMLINK ${moddingLink}`]));
    expect(ipc.sent.filter(([name]) => name === "removeMod").map(([, removed]) => removed)).toEqual(
      expect.arrayContaining([link, moddingLink]),
    );
    expect(app.toasts()).toEqual([]);
  });
});

describe("deletePack", () => {
  it("removes a listed read-only pack and words a refusal with the file name", async () => {
    const app = await boot();
    const { dataFolder } = app.folders.wh3;
    const pack = await write(path.join(dataFolder, "gone.pack"));
    await fs.chmod(pack, 0o444);
    const custom = await write(path.join(app.custom, "kept.pack"));
    await app.listMods([await toMod(pack), await customMod(custom)]);
    await app.call("deletePack", await toMod(pack));
    await app.call("deletePack", await customMod(custom));
    await settle();
    expect(await exists(pack)).toBe(false);
    expect(await exists(custom)).toBe(true);
    const message =
      "Delete Mod refused for kept.pack: only packs directly in the data folder or its modding folder can be deleted";
    expect(app.logs()).toEqual([message]);
    expect(app.toasts()).toEqual([warning(message)]);
  });
});

describe("hard cases", () => {
  it("copies into a data folder whose path is longer than 260 characters", async () => {
    const app = await boot();
    const source = await write(path.join(app.custom, "long.pack"), "long path");
    const deep = path.join(ipc.root, "d".repeat(100), "e".repeat(100), "f".repeat(100));
    await fs.mkdir(deep, { recursive: true });
    await app.setFolders({ dataFolder: deep });
    await app.listMods([await customMod(source)]);
    await app.call("copyModToData", source);
    await settle();
    expect(await read(path.join(deep, "long.pack"))).toBe("long path");
    expect(app.toasts()).toEqual([]);
  });

  it("a read-only destination is not replaced, and the failure is reported", async () => {
    const app = await boot();
    const source = await write(path.join(app.custom, "ro.pack"), "new");
    const destination = await write(path.join(app.folders.wh3.dataFolder, "ro.pack"), "old");
    await fs.chmod(destination, 0o444);
    await app.listMods([await customMod(source)]);
    await app.call("copyModToData", source);
    await settle();
    await fs.chmod(destination, 0o666);
    expect(await read(destination)).toBe("old");
    expect(app.logs()[0]).toMatch(/^Copy to Data failed: EACCES: permission denied, copyfile '/);
    expect(app.toasts()).toEqual([warning("Copy to Data failed for 1 file(s).")]);
  });

  it("a copy and a clean at the same time both finish and lose nothing", async () => {
    const app = await boot();
    const { dataFolder, contentFolder } = app.folders.wh3;
    const sources: string[] = [];
    for (let index = 0; index < 8; index++) {
      sources.push(await write(path.join(contentFolder, String(index + 1), `m${index}.pack`), `m${index}`));
    }
    await Promise.all([app.call("copyToData", undefined), app.call("cleanData")]);
    await settle();
    for (const [index, source] of sources.entries()) expect(await read(source)).toBe(`m${index}`);
    for (const name of await fs.readdir(dataFolder)) {
      if (name !== "modding") expect(await read(path.join(dataFolder, name))).toBe(path.parse(name).name);
    }
  });
});

describe("fakeUpdatePack bytes", () => {
  const writePack = async (file: string, byteMask: number, hashed: boolean) => {
    await fs.mkdir(path.dirname(file), { recursive: true });
    await writeRawPack(
      file,
      [
        { name: "z\\last.lua", buffer: Buffer.from("z"), is_compressed: false },
        { name: "a\\packed.bin", buffer: Buffer.from([1, 2, 3, 4]), is_compressed: true },
      ].map((entry, index) => (hashed ? { ...entry, file_name_hash: 100 + index } : entry)),
      {
        game: "wh3",
        byteMask,
        refFileCount: 0,
        headerBuffer: Buffer.from([255, 255, 255, 127]),
        dependencies: ["dep.pack"],
      },
    );
    return file;
  };

  it("writes the same pack around the random marker", async () => {
    const app = await boot();
    const modPath = await writePack(path.join(app.folders.wh3.dataFolder, "gold.pack"), 3, false);
    await app.listMods([await toMod(modPath)]);
    await app.call("fakeUpdatePack", await toMod(modPath));
    await settle();
    const bytes = await fs.readFile(modPath);
    const marker = /[0-9a-f]{100}/.exec(bytes.toString("latin1"));
    expect(marker).not.toBeNull();
    bytes.fill("0", marker!.index, marker!.index + 100);
    expect(`${bytes.length} ${createHash("sha256").update(bytes).digest("hex")}`).toMatchInlineSnapshot(
      `"197 397bb2610a96ab5d3d726215adf7789edc8e151ab3f1c4d01187e01c7351563e"`,
    );
  });

  it("leaves a pack with filename hashes untouched: no hash can be generated for the marker", async () => {
    const app = await boot();
    const modPath = await writePack(path.join(app.folders.wh3.dataFolder, "hashed.pack"), 3 | 0x40, true);
    const original = await fs.readFile(modPath);
    await app.listMods([await toMod(modPath)]);
    await app.call("fakeUpdatePack", await toMod(modPath));
    await settle();
    expect(Buffer.compare(await fs.readFile(modPath), original)).toBe(0);
    expect(await fs.readdir(path.join(app.folders.wh3.dataFolder, "whmm_backups"))).toHaveLength(1);
    expect(app.toasts()).toEqual([]);
  });
});
