// The Ancillaries data on a small synthetic world (S3d-1): hand-made packs (test/helpers/ancillariesWorld.ts) read
// through the real IPC handlers (`getAncillariesCatalog`, `getAncillariesDetail` for every ancillary, with and without
// pending rows), whose reads are the Rust `ancillaries_*` commands. Not gated; needs the addon. The expected answers are
// frozen in test/fixtures/ancillariesSyntheticGolden.json: they come from Rust after being compared with the retired
// TypeScript build on the same packs (the differences are listed in docs/NATIVE.md S3d-1).
// With WHMM_SYNTH_DUMP=<dir> the test writes the answers it got instead of comparing them (that is how the TypeScript
// build was dumped).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import { toAncillariesPendingRows } from "../../src/featurePendingRows";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildAncillariesWorld } from "../helpers/ancillariesWorld";
import { ancillariesEditReducer, emptyAncillariesEditState } from "../../src/ancillariesData/edits";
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
const ROOT = path.join(os.tmpdir(), `whmm-anc-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/ancillariesSyntheticGolden.json");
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
  return buildAncillariesWorld(ROOT, (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
};

type Edits = ReturnType<typeof emptyAncillariesEditState>;
type NewRow = { table: string; origin: string; values: Record<string, string> };
const stateOf = (rows: NewRow[]): Edits =>
  ancillariesEditReducer(emptyAncillariesEditState(), { type: "addRows", rows: rows as never });
const loc = (key: string, text: string): NewRow => ({ table: "__loc__", origin: "manual", values: { key, text } });

/** Pending states over the synthetic keys: a new ancillary, overrides and effect rows, and one full of issues. */
const PENDING: Record<string, { edits: Edits; keys: string[] }> = {
  newAncillary: {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "newAncillary",
        values: { key: "anc_new", category: "weapon", type: "t_sword", subcategory: "", uniqueness_score: "12" },
      },
      { table: "ancillary_info_tables", origin: "newAncillary", values: { ancillary: "anc_new" } },
      loc("ancillaries_onscreen_name_anc_new", "Brand new"),
      loc("ancillaries_explanation_text_anc_new", "Explained {{tr:foe}}"),
      loc("ancillaries_colour_text_anc_new", ""),
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: "anc_new", effect: "eff_b", effect_scope: "character_to_character_own", value: "7" },
      },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: "anc_new", effect: "eff_unused", effect_scope: "faction_to_faction_own", value: "2" },
      },
    ]),
    keys: ["anc_new", "anc_plain"],
  },
  overrides: {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "editAncillary",
        values: {
          key: "anc_sword",
          category: "armour",
          subcategory: "sub_b",
          type: "t_shield",
          uniqueness_score: "99",
        },
      },
      loc("ancillaries_onscreen_name_anc_sword", "Renamed"),
      loc("ancillaries_explanation_text_anc_shield", ""),
      loc("ancillaries_colour_text_anc_charm", "Pending colour"),
      {
        table: "ancillary_to_effects_tables",
        origin: "editEffect",
        values: { ancillary: "anc_shield", effect: "eff_a", effect_scope: "faction_to_faction_own", value: "11" },
      },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: "anc_charm", effect: "eff_c", effect_scope: "character_to_character_own", value: "-4" },
      },
    ]),
    keys: ["anc_sword", "anc_shield", "anc_charm", "anc_plain"],
  },
  issues: {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "manual",
        values: { key: "anc_plain", category: "no_such_category", type: "no_such_type", subcategory: "no_such_sub" },
      },
      {
        table: "ancillaries_tables",
        origin: "newAncillary",
        values: { key: "anc_dup", category: "weapon", type: "t_sword" },
      },
      {
        table: "ancillaries_tables",
        origin: "newAncillary",
        values: { key: "anc_dup", category: "weapon", type: "t_sword" },
      },
      { table: "ancillaries_tables", origin: "newAncillary", values: { key: "", category: "weapon", type: "t_sword" } },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: "no_such", effect: "no_such_effect", effect_scope: "x", value: "1" },
      },
      loc("", "no key"),
    ]),
    keys: ["anc_plain", "anc_dup"],
  },
};

/**
 * The catalog, every ancillary's detail (and an unknown one) and, in the `all` scenario, the pending states: the
 * catalog with the pending rows and the details they affect. The retired TypeScript detail carried that catalog.
 */
const reads = async (loaded: Loaded, mods: Mod[], withPending: boolean) => {
  loaded.appData.enabledMods = mods;
  const catalog = asObject(await loaded.call("getAncillariesCatalog", mods));
  if (!catalog.success) throw new Error(`catalog failed: ${catalog.error}`);
  delete catalog.success;
  const keys: string[] = catalog.catalog.ancillaries.map((entry: { key: string }) => entry.key);
  const details: Record<string, unknown> = {};
  for (const key of [...new Set(keys), "no_such_ancillary"]) {
    const response = asObject(await loaded.call("getAncillariesDetail", mods, key));
    delete response.catalog;
    details[key] = response;
  }
  const pending: Record<string, unknown> = {};
  if (withPending) {
    for (const [name, state] of Object.entries(PENDING)) {
      const stateDetails: Record<string, unknown> = {};
      let pendingCatalog: unknown;
      for (const key of state.keys) {
        const response = asObject(await loaded.call("getAncillariesDetail", mods, key, state.edits));
        pendingCatalog ??= response.catalog;
        delete response.catalog;
        stateDetails[key] = response;
      }
      pendingCatalog ??= asObject(await loaded.call("getAncillariesCatalog", mods, state.edits)).catalog;
      pending[name] = { catalog: pendingCatalog, details: stateDetails };
    }
  }
  return JSON.parse(
    JSON.stringify({ catalog: catalog.catalog, details, pending })
      .replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/")
      .replaceAll(JSON.stringify(ROOT).slice(1, -1), "ROOT"),
  );
};

describe.skipIf(!available)("ancillaries data on a synthetic world", () => {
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
      translationOnly: { mods: [d] },
    };
    freezeRustWorld("ancillaries", ROOT, ["game", "mods"], {
      scenarios: Object.fromEntries(Object.entries(scenarios).map(([name, s]) => [name, toSortedModArgs(s.mods)])),
      pending: Object.fromEntries(
        Object.entries(PENDING).map(([name, s]) => [name, { rows: toAncillariesPendingRows(s.edits), keys: s.keys }]),
      ),
    });
    const results: Record<string, unknown> = {};
    for (const [name, scenario] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      results[name] = await reads(await loadFresh(userData, world.dataFolder), scenario.mods, name !== "reversedInput");
    }
    // the same user data in a fresh module graph (the finished model cache answers) says the same
    const warmData = path.join(ROOT, "userdata-all");
    expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c, d], true), "model cache hit").toEqual(
      results.all,
    );
    // without the finished model the vanilla core cache is read
    fs.rmSync(path.join(warmData, "ancillaries", "model-cache-wh3.bin"), { force: true });
    expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c, d], true), "core cache hit").toEqual(
      results.all,
    );
    // a mod toggle in one process: the model is rebuilt for the new mods and answers like a fresh process
    if (!env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(path.join(ROOT, "userdata-toggle"), { recursive: true });
      const toggle = await loadFresh(path.join(ROOT, "userdata-toggle"), world.dataFolder);
      await reads(toggle, [a, b], false);
      expect(await reads(toggle, [], true), "toggled off").toEqual(results.vanilla);
      expect(await reads(toggle, [a], true), "toggled on").toEqual(results.aOnly);
    }
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "ancillaries-synthetic.json"), JSON.stringify(results));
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
      expect(asObject(await loaded.call("getAncillariesCatalog", mods))).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      expect(await loaded.call("getAncillariesDetail", mods, "anc_sword")).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      fs.rmSync(ROOT, { recursive: true, force: true });
    },
    120_000,
  );
});
