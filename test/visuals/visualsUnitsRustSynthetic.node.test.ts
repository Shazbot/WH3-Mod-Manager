// The Visuals unit list on a small synthetic world (S3a): hand-made packs for every priority rule of the build (see
// test/helpers/visualsUnitsWorld.ts), read through the real `getVisualsUnitsData` handler, whose table and loc build
// is the Rust `visuals_units` command. Not gated; needs the addon.
// The expected lists are frozen in test/fixtures/visualsUnitsSyntheticGolden.json. They were produced by the retired
// TypeScript build on the same packs and, when frozen, Rust gave the identical lists. With WHMM_SYNTH_DUMP=<dir> the
// test writes the lists it got instead of comparing them (that is how the TypeScript build was dumped).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildVisualsWorld, type VisualsWorld } from "../helpers/visualsUnitsWorld";
import { DBNameToDBVersions, initializeAllSchemaForGame } from "../../src/schema";
import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { asWritable } from "../helpers/writableAppData";
import { syncRustAppState } from "../helpers/rustAppState";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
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
    protocol: stub(),
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});

// test/setup/node.ts stubs this module for every test; the builders need the real one.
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

interface Mod {
  [key: string]: unknown;
  path: string;
}

const makeMod = (modPath: string, loadOrder: number): Mod => {
  const stat = fs.statSync(modPath);
  const name = path.basename(modPath);
  return {
    humanName: name.replace(/\.pack$/i, ""),
    name,
    path: modPath,
    imgPath: "",
    workshopId: "",
    isEnabled: true,
    modDirectory: path.dirname(modPath),
    isInData: path.dirname(modPath).toLowerCase().endsWith("\\data"),
    lastChanged: stat.mtimeMs,
    lastChangedLocal: stat.mtimeMs,
    loadOrder,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stat.size,
    isSymbolicLink: false,
    tags: [],
  };
};

const copyDir = (from: string, to: string) => fs.cpSync(from, to, { recursive: true });
interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  sent: { channel: string; bytes: number }[];
  appData: any;
}

/** A fresh module graph with the listeners registered, as at app start but with no feature data built. */
const loadFresh = async (userData: string, allVanillaPackNames: string[], dataFolder: string): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  // The app loads the schema at startup, not when a tab opens, so it is outside every timed region.
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: path.dirname(dataFolder),
    dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  const sent: { channel: string; bytes: number }[] = [];
  const webContents = {
    send: (channel: string, ...args: unknown[]) => {
      let bytes = 0;
      try {
        bytes = JSON.stringify(args).length;
      } catch {
        // Not serialisable (a Buffer or a class instance): the size is simply unknown.
      }
      sent.push({ channel, bytes });
    },
    isDestroyed: () => false,
  };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  const mainWindow = quiet({ isDestroyed: () => false, webContents: quiet(webContents) });
  await syncRustAppState(userData);
  registerIpcMainListeners(mainWindow as never, false);
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
    sent,
    call: async (channel, ...args) => {
      const handler = state.handlers.get(channel);
      if (!handler) throw new Error(`no handler for ${channel}`);
      return handler(event, ...args);
    },
    send: (channel, ...args) => {
      const listener = state.listeners.get(channel);
      if (!listener) throw new Error(`no listener for ${channel}`);
      void listener(event, ...args);
    },
  };
};

const env = process.env;
const ROOT = path.join(os.tmpdir(), `whmm-visuals-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/visualsUnitsSyntheticGolden.json");
const available = !!getNativeBinding() || env.WHMM_SYNTH_DUMP !== undefined;

type Unit = Record<string, unknown>;
const normalise = (units: Unit[]): Unit[] =>
  units.map((unit) => ({ ...unit, originPackPath: path.basename(String(unit.originPackPath)).toLowerCase() }));

const toMod = (entry: VisualsWorld["mods"][number]): Mod => ({
  humanName: entry.humanName,
  name: entry.name,
  path: entry.path,
  imgPath: "",
  workshopId: "",
  isEnabled: true,
  modDirectory: path.dirname(entry.path),
  isInData: false,
  lastChanged: fs.statSync(entry.path).mtimeMs,
  lastChangedLocal: fs.statSync(entry.path).mtimeMs,
  loadOrder: entry.loadOrder,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: fs.statSync(entry.path).size,
  isSymbolicLink: false,
  tags: [],
});

const makeWorld = async () => {
  fs.rmSync(ROOT, { recursive: true, force: true });
  await initializeAllSchemaForGame("wh3");
  return buildVisualsWorld(ROOT, (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
};

describe.skipIf(!available)("getVisualsUnitsData on a synthetic world", () => {
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("builds the frozen unit lists", async () => {
    const world = await makeWorld();
    const [a, b, c, d] = world.mods.map(toMod);
    const scenarios: Record<string, Mod[]> = {
      vanilla: [],
      all: [a, b, c, d],
      reversedInput: [d, c, b, a],
      aOnly: [a],
      bOnly: [b],
      damagedOnly: [c],
      plainOnly: [d],
      aAndB: [b, a],
    };
    freezeRustWorld("visualsUnits", ROOT, ["game", "mods"], {
      scenarios: Object.fromEntries(Object.entries(scenarios).map(([name, mods]) => [name, toSortedModArgs(mods as never)])),
    });
    const results: Record<string, Unit[]> = {};
    for (const [name, mods] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      const loaded = await loadFresh(userData, ["db.pack", "local_en.pack"], world.dataFolder);
      loaded.appData.enabledMods = mods;
      const response = await loaded.call("getVisualsUnitsData", mods);
      const parsed = typeof response === "string" ? JSON.parse(response) : response;
      expect(parsed?.error, name).toBeUndefined();
      expect(parsed.success, name).toBe(true);
      results[name] = normalise(parsed.units as Unit[]);
      if (name === "all") {
        // a second call in the same user data folder is served by the contribution cache and gives the same list
        const again = await loadFresh(userData, ["db.pack", "local_en.pack"], world.dataFolder);
        const second = await again.call("getVisualsUnitsData", mods);
        const reparsed = typeof second === "string" ? JSON.parse(second) : second;
        expect(normalise(reparsed.units as Unit[])).toEqual(results[name]);
      }
    }
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "synthetic.json"), JSON.stringify(results));
      return;
    }
    const golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Record<string, Unit[]>;
    for (const [name, units] of Object.entries(results)) {
      expect(JSON.parse(JSON.stringify(units)), name).toEqual(golden[name]);
      expect(JSON.stringify(units) === JSON.stringify(golden[name]), `${name}: same key and array order`).toBe(true);
    }
    expect(Object.keys(golden).sort()).toEqual(Object.keys(results).sort());
  }, 300_000);
  it("answers with the native backend error when the addon is off (WHMM_NATIVE=off)", async () => {
    const world = await makeWorld();
    const userData = path.join(ROOT, "userdata-off");
    fs.mkdirSync(userData, { recursive: true });
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    const loaded = await loadFresh(userData, ["db.pack", "local_en.pack"], world.dataFolder);
    const response = await loaded.call("getVisualsUnitsData", [toMod(world.mods[0])]);
    expect(response).toEqual({
      success: false,
      error: expect.stringMatching(/The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/),
    });
    fs.rmSync(ROOT, { recursive: true, force: true });
  }, 120_000);
});
