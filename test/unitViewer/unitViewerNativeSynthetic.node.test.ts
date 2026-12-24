// The Unit Viewer data on a small synthetic world (S3c): hand-made packs (test/helpers/unitViewerWorld.ts) read through
// the real IPC handlers (`getUnitViewerCatalog`, `getUnitViewerDetails` for every unit, `getVisualsUnitParts`), whose
// reads are the Rust `unit_viewer_*` commands. Not gated; needs the addon. The expected answers are frozen in
// test/fixtures/unitViewerSyntheticGolden.json: they come from Rust after being compared with the retired TypeScript
// build on the same packs (the differences are listed in docs/NATIVE.md S3c).
// With WHMM_SYNTH_DUMP=<dir> the test writes the answers it got instead of comparing them (that is how the TypeScript
// build was dumped).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildUnitViewerWorld } from "../helpers/unitViewerWorld";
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

const env = process.env;
const ROOT = path.join(os.tmpdir(), `whmm-uv-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/unitViewerSyntheticGolden.json");
const available = !!getNativeBinding() || env.WHMM_SYNTH_DUMP !== undefined;

interface Mod {
  [key: string]: unknown;
  path: string;
}
interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  appData: any;
}

const loadFresh = async (userData: string, dataFolder: string, language = "en", english = false): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = language as never;
  asWritable(appData).isUsingEnglishLocalizations = english;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: path.dirname(dataFolder),
    dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(["db.pack", "local_en.pack"]);
  const webContents = { send: () => undefined, isDestroyed: () => false };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  await syncRustAppState(userData);
  registerIpcMainListeners(quiet({ isDestroyed: () => false, webContents: quiet(webContents) }) as never, false);
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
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

const toMod = (entry: { path: string; humanName: string; name: string; loadOrder: number }): Mod => {
  const stat = fs.statSync(entry.path);
  return {
    humanName: entry.humanName,
    name: entry.name,
    path: entry.path,
    imgPath: "",
    workshopId: "",
    isEnabled: true,
    modDirectory: path.dirname(entry.path),
    isInData: false,
    lastChanged: stat.mtimeMs,
    lastChangedLocal: stat.mtimeMs,
    loadOrder: entry.loadOrder,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stat.size,
    isSymbolicLink: false,
    tags: [],
  };
};

/** A snapshot: the TypeScript build answered live objects. */
const asObject = (answer: unknown) =>
  typeof answer === "string" ? JSON.parse(answer) : JSON.parse(JSON.stringify(answer));

const makeWorld = async () => {
  fs.rmSync(ROOT, { recursive: true, force: true });
  await initializeAllSchemaForGame("wh3");
  return buildUnitViewerWorld(ROOT, (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
};

/** The catalog, every unit's details and the parts list; generations and the session id are not part of the answer. */
const reads = async (loaded: Loaded, mods: Mod[]) => {
  loaded.appData.enabledMods = mods;
  const catalog = asObject(await loaded.call("getUnitViewerCatalog", mods));
  const sessionId: string = catalog.sessionId;
  const keys: string[] = catalog.groups.flatMap((group: { units: Array<{ key: string }> }) =>
    group.units.map((unit) => unit.key),
  );
  const units: Record<string, unknown> = {};
  for (const key of [...new Set(keys), "no_such_unit"])
    units[key] = asObject(await loaded.call("getUnitViewerDetails", sessionId, key));
  const parts = asObject(await loaded.call("getVisualsUnitParts", mods));
  const expired = asObject(await loaded.call("getUnitViewerDetails", "no-such-session", "u_inf"));
  delete catalog.sessionId;
  return JSON.parse(
    JSON.stringify({ catalog, units, parts, expired })
      .replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/")
      .replaceAll(encodeURIComponent(sessionId), "SESSION")
      .replaceAll(JSON.stringify(ROOT).slice(1, -1), "ROOT"),
  );
};

describe.skipIf(!available)("unit viewer data on a synthetic world", () => {
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("builds the frozen answers", async () => {
    const world = await makeWorld();
    const [a, b, c, d] = world.mods.map(toMod);
    const scenarios: Record<string, { mods: Mod[] }> = {
      vanilla: { mods: [] },
      all: { mods: [a, b, c, d] },
      reversedInput: { mods: [d, c, b, a] },
      aOnly: { mods: [a] },
      bOnly: { mods: [b] },
      damagedOnly: { mods: [c] },
      plainOnly: { mods: [d] },
    };
    freezeRustWorld("unitViewer", ROOT, ["game", "mods"], {
      scenarios: Object.fromEntries(Object.entries(scenarios).map(([name, s]) => [name, toSortedModArgs(s.mods)])),
    });
    const results: Record<string, unknown> = {};
    for (const [name, scenario] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      results[name] = await reads(await loadFresh(userData, world.dataFolder), scenario.mods);
    }
    // a second model on the same user data (the vanilla core cache is read) answers the same
    const warmData = path.join(ROOT, "userdata-all");
    expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c, d]), "warm").toEqual(results.all);
    // a mod toggle in one process: the model is rebuilt for the new mods and answers like a fresh process
    if (!env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(path.join(ROOT, "userdata-toggle"), { recursive: true });
      const toggle = await loadFresh(path.join(ROOT, "userdata-toggle"), world.dataFolder);
      await reads(toggle, [a, b]);
      expect(await reads(toggle, []), "toggled off").toEqual(results.vanilla);
      expect(await reads(toggle, [a]), "toggled on").toEqual(results.aOnly);
    }
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "unit-viewer-synthetic.json"), JSON.stringify(results));
      return;
    }
    if (env.WHMM_UPDATE_GOLDEN === "1") {
      fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify(results, null, 1)}\n`);
      return;
    }
    const golden = JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Record<string, unknown>;
    expect(Object.keys(golden).sort()).toEqual(Object.keys(results).sort());
    for (const [name, result] of Object.entries(results)) {
      expect(result, name).toEqual(golden[name]);
      expect(JSON.stringify(result) === JSON.stringify(golden[name]), `${name}: same key and array order`).toBe(true);
    }
  }, 300_000);

  it.skipIf(!!env.WHMM_SYNTH_DUMP)(
    "answers with the native backend error when the addon is off (WHMM_NATIVE=off)",
    async () => {
      const world = await makeWorld();
      const userData = path.join(ROOT, "userdata-off");
      fs.mkdirSync(userData, { recursive: true });
      env.WHMM_NATIVE = "off";
      resetNativeBindingForTests();
      const loaded = await loadFresh(userData, world.dataFolder);
      const mods = [toMod(world.mods[0])];
      loaded.appData.enabledMods = mods;
      const addonError = /The Rust backend needs the WHMM native addon.*WHMM_NATIVE=off/;
      expect(await loaded.call("getUnitViewerCatalog", mods)).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      expect(await loaded.call("getVisualsUnitParts", mods)).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      fs.rmSync(ROOT, { recursive: true, force: true });
    },
    120_000,
  );
});
