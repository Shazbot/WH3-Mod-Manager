import { EventEmitter } from "node:events";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, expect, it, vi } from "vitest";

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
      getPath: (key: string) => {
        // every folder is inside the temp root this test created
        if (!ipc.root) throw new Error(`getPath(${key}) called without a test root`);
        if (key === "exe") return path.join(ipc.root, "exe", "app.exe");
        return key === "userData" ? path.join(ipc.root, "userData") : path.join(ipc.root, `other-${key}`);
      },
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
vi.mock("../../src/gameSaves", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../src/gameSaves")>()),
  getSaveFiles: async () => [],
  setupSavesWatcher: async () => undefined,
}));

const markerName = ".whmm-test-marker";
const userConfig = () => path.join(ipc.root, "userData", "config.json");

afterEach(async () => {
  await import("../../src/appConfigFunctions").then((m) => m.flushAppConfigWrites()).catch(() => undefined);
  // delete only the folder this test created, after checking its marker
  if (ipc.root && (await fs.stat(path.join(ipc.root, markerName)).catch(() => undefined))) {
    await fs.rm(ipc.root, { recursive: true, force: true, maxRetries: 3 });
  }
  ipc.root = "";
  ipc.main.clear();
  ipc.renderer.clear();
  vi.unstubAllGlobals();
  vi.resetModules();
});

const start = async () => {
  ipc.root = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-config-ipc-"));
  await fs.writeFile(path.join(ipc.root, markerName), "");
  await fs.mkdir(path.join(ipc.root, "userData"));
  await fs.mkdir(path.join(ipc.root, "exe"));
  vi.stubGlobal("window", {});
  const { default: appData } = await import("../../src/appData");
  const { default: initialState } = await import("../../src/initialAppState");
  const { selectConfigSavePayload } = await import("../../src/config/configSavePayload");
  const { buildAppConfig } = await import("../../src/config/buildAppConfig");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  const { configIoSettings } = await import("../../src/appConfigFunctions");
  configIoSettings.retryDelaysMs = [1];
  const sent: [string, ...unknown[]][] = [];
  const main = {
    webContents: {
      send: (name: string, ...args: unknown[]) => void sent.push([name, ...args]),
      isDestroyed: () => false,
    },
    isDestroyed: () => false,
    setTitle: vi.fn(),
    once: vi.fn(),
  };
  registerIpcMainListeners(main as never, false);
  const payload = (tag: string) =>
    structuredClone(
      selectConfigSavePayload({
        ...initialState,
        currentGame: "wh3" as const,
        loadOrderRuleDisabledPacks: [`${tag}.pack`],
      } as AppState),
    );
  const readConfig = async () => {
    await ipc.main.get("readAppConfig")!({});
  };
  const save = async (tag: string) => {
    ipc.main.get("saveConfig")!({}, payload(tag));
    await import("../../src/appConfigFunctions").then((m) => m.flushAppConfigWrites());
  };
  const names = () => sent.map(([name]) => name);
  const toasts = () =>
    sent.filter(([name]) => name === "addToast").map(([, toast]) => (toast as Toast).messages.join(" | "));
  return {
    appData,
    sent,
    names,
    toasts,
    readConfig,
    save,
    json: (tag: string) => JSON.stringify(buildAppConfig(payload(tag))),
  };
};

it("missing config: first-run flow without an error toast, and saves work", async () => {
  const t = await start();
  await t.readConfig();
  expect(t.names()).toContain("failedReadingConfig");
  expect(t.names()).not.toContain("fromAppConfig");
  expect(t.toasts()).toEqual([]);
  await t.save("a");
  expect(await fs.readFile(userConfig(), "utf8")).toBe(t.json("a"));
}, 20_000);

it("unreadable config: first-run flow, an error toast naming the file, and saves blocked", async () => {
  const t = await start();
  await fs.mkdir(userConfig()); // reading a folder fails with EISDIR
  await t.readConfig();
  expect(t.names()).toContain("failedReadingConfig");
  const toasts = t.toasts();
  expect(toasts).toHaveLength(1);
  expect(toasts[0]).toContain(userConfig());
  expect(toasts[0]).toContain("EISDIR");
  expect(t.names()).toContain("handleLog");
  await t.save("a");
  expect((await fs.stat(userConfig())).isDirectory()).toBe(true);
  expect(await fs.readdir(path.join(ipc.root, "userData"))).toEqual(["config.json"]);
  expect(await fs.readdir(path.join(ipc.root, "exe"))).toEqual([]);
}, 20_000);

it("invalid config: backed up byte-for-byte, onboarding flow, then saves work", async () => {
  const t = await start();
  const bad = Buffer.from([0x7b, 0xff, 0x00, 0x22]);
  await fs.writeFile(userConfig(), bad);
  await t.readConfig();
  expect(t.names()).toContain("failedReadingConfig");
  const backups = (await fs.readdir(path.join(ipc.root, "userData"))).filter((n) => n.startsWith("config_invalid_"));
  expect(backups).toHaveLength(1);
  expect(Buffer.compare(await fs.readFile(path.join(ipc.root, "userData", backups[0])), bad)).toBe(0);
  const toasts = t.toasts();
  expect(toasts).toHaveLength(1);
  expect(toasts[0]).toContain(backups[0]);
  await t.save("a");
  expect(await fs.readFile(userConfig(), "utf8")).toBe(t.json("a"));
  expect(Buffer.compare(await fs.readFile(path.join(ipc.root, "userData", backups[0])), bad)).toBe(0);
}, 20_000);

it("valid config: loads normally and saves work", async () => {
  const t = await start();
  await fs.writeFile(userConfig(), t.json("x"));
  await t.readConfig();
  expect(t.names()).toContain("fromAppConfig");
  expect(t.names()).not.toContain("failedReadingConfig");
  expect(t.toasts()).toEqual([]);
  await t.save("a");
  expect(await fs.readFile(userConfig(), "utf8")).toBe(t.json("a"));
}, 20_000);
