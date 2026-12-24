// The Buildings data on a small synthetic world (S3d-2): hand-made packs (test/helpers/buildingsWorld.ts) read
// through the real IPC handlers (`getBuildingsCatalog`, `getBuildingsRegionView` for every region / culture board and
// the horde and undercity boards, `getBuildingsCaiRows`, with and without pending rows), whose reads are the Rust
// `buildings_*` commands. Not gated; needs the addon. The expected answers are
// frozen in test/fixtures/buildingsSyntheticGolden.json: they come from Rust after being compared with the retired
// TypeScript build on the same packs (the differences are listed in docs/NATIVE.md S3d-2).
// With WHMM_SYNTH_DUMP=<dir> the test writes the answers it got instead of comparing them (that is how the TypeScript
// build was dumped).
import { freezeRustWorld } from "../helpers/rustGoldenInputs";
import { toSortedModArgs } from "../../src/featureModArgs";
import { toBuildingsPendingRows } from "../../src/featurePendingRows";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { buildBuildingsWorld } from "../helpers/buildingsWorld";
import { buildingsEditReducer, emptyBuildingsEditState } from "../../src/buildingsData/edits";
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
const ROOT = path.join(os.tmpdir(), `whmm-bld-synthetic-${process.pid}`);
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/buildingsSyntheticGolden.json");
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
  asWritable(appData).allVanillaPackNames = new Set(["db.pack", "local_en.pack", "ui2.pack"]);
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
  return buildBuildingsWorld(ROOT, (name) => {
    const versions = DBNameToDBVersions.wh3[name];
    if (!versions?.length) throw new Error(`no schema for ${name}`);
    return versions[0];
  });
};

type Edits = ReturnType<typeof emptyBuildingsEditState>;
type NewRow = { table: string; origin: string; values: Record<string, string> };
const stateOf = (rows: NewRow[]): Edits =>
  buildingsEditReducer(emptyBuildingsEditState(), { type: "addRows", rows: rows as never });
const loc = (key: string, text: string): NewRow => ({ table: "__loc__", origin: "manual", values: { key, text } });

/** Pending states over the synthetic keys: a new level with effect, variant, upgrade and texts, and one full of issues. */
const PENDING: Record<string, Edits> = {
  newLevel: stateOf([
    {
      table: "building_levels_tables",
      origin: "addBuilding",
      values: { level_name: "a_3", chain: "chain_a", level: "2", visible_in_ui: "true" },
    },
    {
      table: "building_effects_junction_tables",
      origin: "addBuilding",
      values: { building: "a_3", effect: "eff_a", effect_scope: "province_to_province_own", value: "3" },
    },
    {
      table: "building_culture_variants_tables",
      origin: "addBuilding",
      values: { building: "a_3", culture: "cul_emp", subculture: "", faction: "", disables: "false", icon: "ic_b" },
    },
    { table: "building_upgrades_junction_tables", origin: "addBuilding", values: { from: "a_2", to: "a_3" } },
    loc("building_levels_onscreen_name_a_3", "Level A3"),
    loc("building_chains_encyclopedia_name_chain_a", ""),
  ]),
  issues: stateOf([
    { table: "building_levels_tables", origin: "manual", values: { level_name: "", chain: "chain_a", level: "5" } },
    {
      table: "building_levels_tables",
      origin: "manual",
      values: { level_name: "dup", chain: "no_chain", level: "5", building_instance_key: "no_inst" },
    },
    { table: "building_levels_tables", origin: "manual", values: { level_name: "dup", chain: "chain_a", level: "6" } },
    {
      table: "building_levels_tables",
      origin: "manual",
      values: { level_name: "a_1", chain: "chain_a", level: "0", create_cost: "9" },
    },
    { table: "building_upgrades_junction_tables", origin: "manual", values: { from: "a_1", to: "ghost" } },
    {
      table: "start_pos_region_slot_templates_tables",
      origin: "manual",
      values: { campaign: "camp_main", region: "region_a", slot_template: "x", slot_type: "y" },
    },
    loc("", "no key"),
  ]),
};

/** The catalog, the boards of every region x culture, horde boards, CAI rows and, with pending rows, the same again. */
const reads = async (loaded: Loaded, mods: Mod[], withPending: boolean) => {
  loaded.appData.enabledMods = mods;
  const catalog = asObject(await loaded.call("getBuildingsCatalog", mods));
  if (!catalog.success) throw new Error(`catalog failed: ${catalog.error}`);
  const campaign = "camp_main";
  const queries: Array<Record<string, unknown>> = [];
  for (const region of ["region_a", "region_b"]) {
    for (const culture of [undefined, "cul_emp", "cul_dwf"]) {
      queries.push({ campaign, region, culture });
      queries.push({
        campaign,
        region,
        culture,
        includeHiddenInUi: true,
        includeHiddenSets: true,
        includeLevelsWithoutVariant: true,
        includeRuinLevels: true,
        includeUnbandedLevels: true,
        includeOtherCultureChains: true,
        includeChainsWithoutAvailability: true,
      });
    }
  }
  queries.push({
    campaign,
    region: "region_a",
    culture: "cul_emp",
    subculture: "sub_emp",
    faction: "fac_emp",
    primaryBuilding: "a_2",
  });
  for (const culture of [undefined, "cul_emp", "cul_dwf"])
    queries.push({ mode: "horde", campaign, region: "", culture });
  const views: Record<string, unknown> = {};
  const caiChains = [...catalog.catalog.chainKeys, "no_such_chain"];
  const cai: Record<string, unknown> = {};
  for (const chain of caiChains) {
    const response = asObject(await loaded.call("getBuildingsCaiRows", mods, chain));
    cai[chain] = { rowsByTable: response.rowsByTable, superChain: response.superChain };
  }
  for (const query of queries) {
    const response = asObject(await loaded.call("getBuildingsRegionView", mods, query));
    delete response.catalog;
    views[JSON.stringify(query)] = response;
  }
  const pending: Record<string, unknown> = {};
  if (withPending) {
    for (const [name, edits] of Object.entries(PENDING)) {
      const stateViews: Record<string, unknown> = {};
      let pendingCatalog: unknown;
      for (const query of queries.filter((_, i) => i % 3 === 0 || query_isHorde(queries[i]))) {
        const response = asObject(await loaded.call("getBuildingsRegionView", mods, query, edits));
        pendingCatalog ??= response.catalog;
        delete response.catalog;
        stateViews[JSON.stringify(query)] = response;
      }
      pendingCatalog ??= asObject(await loaded.call("getBuildingsCatalog", mods, edits)).catalog;
      const stateCai: Record<string, unknown> = {};
      for (const chain of ["chain_a", "no_such_chain"]) {
        const response = asObject(await loaded.call("getBuildingsCaiRows", mods, chain, edits));
        stateCai[chain] = { rowsByTable: response.rowsByTable, superChain: response.superChain };
      }
      pending[name] = { catalog: pendingCatalog, views: stateViews, cai: stateCai };
    }
  }
  return JSON.parse(
    JSON.stringify({ catalog: catalog.catalog, views, cai, pending })
      .replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/")
      .replaceAll(JSON.stringify(ROOT).slice(1, -1), "ROOT"),
  );
};
const query_isHorde = (query: Record<string, unknown>) => query.mode === "horde";

describe.skipIf(!available)("buildings data on a synthetic world", () => {
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("builds the frozen answers", async () => {
    const world = await makeWorld();
    const [a, b, c] = world.mods.map(toMod);
    const scenarios: Record<string, { mods: Mod[] }> = {
      vanilla: { mods: [] },
      all: { mods: [a, b, c] },
      reversedInput: { mods: [c, b, a] },
      aOnly: { mods: [a] },
      bOnly: { mods: [b] },
      translationOnly: { mods: [c] },
    };
    freezeRustWorld("buildings", ROOT, ["game", "mods"], {
      scenarios: Object.fromEntries(Object.entries(scenarios).map(([name, s]) => [name, toSortedModArgs(s.mods)])),
      pending: Object.fromEntries(Object.entries(PENDING).map(([name, edits]) => [name, toBuildingsPendingRows(edits)])),
    });
    const results: Record<string, unknown> = {};
    for (const [name, scenario] of Object.entries(scenarios)) {
      const userData = path.join(ROOT, `userdata-${name}`);
      fs.mkdirSync(userData, { recursive: true });
      results[name] = await reads(await loadFresh(userData, world.dataFolder), scenario.mods, name !== "reversedInput");
    }
    if (!env.WHMM_SYNTH_DUMP) {
      // the same user data in a fresh module graph (the finished model cache answers) says the same
      const warmData = path.join(ROOT, "userdata-all");
      expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c], true), "model cache hit").toEqual(
        results.all,
      );
      // without the finished model the vanilla core cache is read
      fs.rmSync(path.join(warmData, "buildings", "model-cache-wh3.bin"), { force: true });
      expect(await reads(await loadFresh(warmData, world.dataFolder), [a, b, c], true), "core cache hit").toEqual(
        results.all,
      );
      // a mod toggle in one process: the model is rebuilt for the new mods and answers like a fresh process
      fs.mkdirSync(path.join(ROOT, "userdata-toggle"), { recursive: true });
      const toggle = await loadFresh(path.join(ROOT, "userdata-toggle"), world.dataFolder);
      await reads(toggle, [a, b], false);
      expect(await reads(toggle, [], true), "toggled off").toEqual(results.vanilla);
      expect(await reads(toggle, [a], true), "toggled on").toEqual(results.aOnly);
    }
    fs.rmSync(ROOT, { recursive: true, force: true });
    if (env.WHMM_SYNTH_DUMP) {
      fs.mkdirSync(env.WHMM_SYNTH_DUMP, { recursive: true });
      fs.writeFileSync(path.join(env.WHMM_SYNTH_DUMP, "buildings-synthetic.json"), JSON.stringify(results));
      return;
    }
    if (env.WHMM_UPDATE_GOLDEN === "1") {
      fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify(results)}\n`);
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
      expect(asObject(await loaded.call("getBuildingsCatalog", mods))).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      expect(
        await loaded.call("getBuildingsRegionView", mods, { campaign: "camp_main", region: "region_a" }),
      ).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      expect(await loaded.call("getBuildingsCaiRows", mods, "chain_a")).toMatchObject({
        success: false,
        error: expect.stringMatching(addonError),
      });
      fs.rmSync(ROOT, { recursive: true, force: true });
    },
    120_000,
  );
});
