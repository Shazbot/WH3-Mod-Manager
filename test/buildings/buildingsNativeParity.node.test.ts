// Opt-in (WHMM_FIDELITY=1) end-to-end check of the Buildings data on real data (S3d-2). Read-only against the game and
// Workshop folders; every cache write goes to a temp userData folder. The real IPC handlers run in-process under a
// mocked `electron` (the S3-0 harness approach): `getBuildingsCatalog`, a deterministic sample of `getBuildingsRegionView`
// boards (normal, undercity, horde; culture / subculture / faction shapes, settlement types, toggles, primary
// buildings), `getBuildingsCaiRows`, five pending-edit states built with the renderer's own edit actions (catalog,
// boards, row issues, CAI rows) and, for vanilla and all mods, `getEsfMap`. Scenarios: the vanilla game, each profiling
// mod alone, all of them.
//
//   * WHMM_BLD_DUMP_DIR=<dir>: writes `<scenario>.ndjson.gz` (the answers). The same file runs against a pristine
//     archive of the TypeScript build (HEAD 49349e82 `src`, whose region view still carries the catalog, which the dump
//     takes as the pending catalog) to produce the oracle dumps; WHMM_BLD_SKIP_WARM=1 skips the model cache pass there.
//   * WHMM_BLD_ORACLE=<dir of those dumps>: compares them with this run and writes the bucketed report to
//     WHMM_BLD_REPORT (default %TEMP%/buildings-parity.json). Only the buckets named in docs/NATIVE.md are accepted.
//   * test/fixtures/buildingsNativeGolden.json: digests of the normalised answers per scenario, frozen from this
//     output after the comparison (WHMM_UPDATE_GOLDEN=1 rewrites it). Without an oracle this is the whole test.
//   * WHMM_BLD_SCENARIOS=<comma list> narrows the scenarios (`vanilla`, `m00`..`mNN`, `all`); run them in chunks, a
//     single process of all 16 kills the worker. WHMM_BLD_QUERIES=<n> sets the normal region queries (default 60).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import { asWritable } from "../helpers/writableAppData";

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
const enabled = env.WHMM_FIDELITY === "1";
const describeFidelity = enabled ? describe : describe.skip;
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const DUMP_DIR = env.WHMM_BLD_DUMP_DIR;
const ORACLE_DIR = env.WHMM_BLD_ORACLE;
const REPORT = env.WHMM_BLD_REPORT ?? path.join(os.tmpdir(), "buildings-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/buildingsNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-bld-${process.pid}`);
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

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

interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  appData: any;
}

/** A fresh module graph with the listeners registered, as at app start but with no feature data built. */
const loadFresh = async (userData: string, allVanillaPackNames: string[]): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder: path.join(GAME_DIR, "data"),
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  const webContents = { send: () => undefined, isDestroyed: () => false };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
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

const waitFor = async (condition: () => boolean, label: string, timeoutMs = 900_000) => {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > timeoutMs) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
};

const dirBytes = (dir: string): number => {
  let total = 0;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    try {
      total += entry.isDirectory() ? dirBytes(full) : fs.statSync(full).size;
    } catch {
      // Renamed away while listing.
    }
  }
  return total;
};
/** Background cache writes finish after the handler returns; wait until the folder stops changing. */
const settle = async (dir: string) => {
  let last = -1;
  let stable = 0;
  for (let i = 0; i < 200 && stable < 6; i++) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    const size = dirBytes(dir);
    stable = size === last ? stable + 1 : 0;
    last = size;
  }
};

// -- answers -------------------------------------------------------------------------------------------------------

/** One state of the world, as normalised JSON text per item: `catalog`, `view:<label>`, `cai:<chain>`, `pending:...`. */
type Items = Record<string, string>;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const asObject = (answer: unknown): any => (typeof answer === "string" ? JSON.parse(answer) : answer);
/** The icon generation is a cache buster owned by the process; the URL is compared by its path. */
const normaliseText = (text: string) =>
  text
    .replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/")
    // the map image files are named by the hash of their PNG bytes, which the encoder decides (S3e)
    .replace(/whmm:\/\/map-cache\/[a-f0-9]{64}\//g, "whmm://map-cache/0/");
const sha = (text: string) => createHash("sha256").update(text).digest("hex");
const textOf = (value: unknown) => normaliseText(JSON.stringify(value ?? null));
const byCodeUnit = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);
const mulberry32 = (seed: number) => () => {
  seed = (seed + 0x6d2b79f5) | 0;
  let t = Math.imul(seed ^ (seed >>> 15), 1 | seed);
  t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
  return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
};

const FLAGS = [
  "includeHiddenInUi",
  "includeHiddenSets",
  "includeLevelsWithoutVariant",
  "includeRuinLevels",
  "includeUnbandedLevels",
  "includeOtherCultureChains",
  "includeChainsWithoutAvailability",
] as const;

interface Sample {
  label: string;
  query: Record<string, unknown>;
}

/** The queries and chains of a scenario, from the catalog alone (both sides derive the same ones). */
const buildSample = (catalog: any, count: number): { queries: Sample[]; chains: string[] } => {
  const rng = mulberry32(20261127);
  const queries: Sample[] = [];
  const factions = [...catalog.factions].sort((a: any, b: any) => byCodeUnit(a.key, b.key));
  const settlementTypes: string[] = catalog.settlementTypes.map((s: any) => s.key).sort(byCodeUnit);
  const campaigns: string[] = catalog.campaigns.map((c: any) => c.key).sort(byCodeUnit);
  const regionPairs: Array<[string, string]> = [];
  for (const region of [...catalog.regions].sort((a: any, b: any) => byCodeUnit(a.key, b.key))) {
    for (const campaign of region.campaigns.length ? region.campaigns : campaigns)
      regionPairs.push([campaign, region.key]);
  }
  const stride = Math.max(1, Math.floor(regionPairs.length / count));
  const toggles = (query: Record<string, unknown>) => {
    for (const flag of FLAGS) if (rng() < 0.15) query[flag] = true;
    return query;
  };
  let i = 0;
  for (let at = 0; at < regionPairs.length && queries.length < count; at += stride, i++) {
    const [campaign, region] = regionPairs[at];
    const faction = factions[(i * 37) % Math.max(1, factions.length)];
    const query: Record<string, unknown> = { campaign, region };
    if (i % 2 === 1) query.mode = "normal";
    const shape = i % 5;
    if (faction) {
      if (shape <= 2) query.culture = faction.culture;
      if (shape === 1 || shape === 2) query.subculture = faction.subculture;
      if (shape === 2 || shape === 3) query.faction = faction.key;
    }
    if (i % 4 === 0 && settlementTypes.length) query.settlementType = settlementTypes[(i * 5) % settlementTypes.length];
    queries.push({ label: `normal ${campaign}|${region} s${shape}`, query: toggles(query) });
  }
  if (regionPairs.length) {
    const [campaign, region] = regionPairs[0];
    queries.push({ label: "normal bare", query: { campaign, region } });
    queries.push({
      label: "normal all toggles",
      query: { campaign, region, culture: factions[0]?.culture, ...Object.fromEntries(FLAGS.map((f) => [f, true])) },
    });
  }
  const types = catalog.foreignSlotTypes.map((t: any) => t.key as string).sort(byCodeUnit);
  const typeStride = Math.max(1, Math.floor(types.length / 24));
  types.forEach((type: string, index: number) => {
    if (index % typeStride !== 0) return;
    const option = catalog.foreignSlotTypes.find((entry: any) => entry.key === type);
    const query: Record<string, unknown> = {
      mode: "undercity",
      campaign: campaigns[0] ?? "",
      region: "",
      foreignSlotType: type,
    };
    const shape = (index / typeStride) % 3;
    if (shape >= 1 && option?.cultures.length) query.culture = option.cultures[0];
    if (shape === 2 && option?.factions.length) query.faction = option.factions[0];
    queries.push({ label: `undercity ${type} s${shape}`, query: toggles(query) });
  });
  if (types.length)
    queries.push({
      label: "undercity legacy (no mode)",
      query: { campaign: campaigns[0] ?? "", region: "", foreignSlotType: types[0] },
    });
  const cultures: string[] = catalog.cultures.map((c: any) => c.key).sort(byCodeUnit);
  cultures.forEach((culture, index) => {
    if (index % 3 !== 0) return;
    const query: Record<string, unknown> = { mode: "horde", campaign: campaigns[0] ?? "", region: "", culture };
    const factionOfCulture = factions.find((f: any) => f.culture === culture);
    if (index % 2 === 0 && factionOfCulture) {
      query.subculture = factionOfCulture.subculture;
      query.faction = factionOfCulture.key;
    }
    queries.push({ label: `horde ${culture}`, query: toggles(query) });
  });
  queries.push({ label: "horde bare", query: { mode: "horde", campaign: campaigns[0] ?? "", region: "" } });
  const chainKeys: string[] = [...catalog.chainKeys].sort(byCodeUnit);
  const chainStride = Math.max(1, Math.floor(chainKeys.length / 150));
  return {
    queries,
    chains: [...chainKeys.filter((_, index) => index % chainStride === 0), "zz_no_such_chain"],
  };
};

type Edits = any;
type Draft = { table: string; origin: string; values: Record<string, string> };

/**
 * The pending-edit states, built with the renderer's own edit actions from the first board that has tiles, so both
 * sides get identical rows: a new level, culture variants with a disable, loc edits, an invalid state and a new chain
 * with cloned CAI rows.
 */
const buildPendingStates = async (
  loaded: Loaded,
  mods: Mod[],
  catalog: any,
  firstBoard: { query: any; view: any },
): Promise<{ states: Record<string, Edits>; stateQueries: Array<[string, any]>; chainKeys: string[] }> => {
  const {
    addBuildingLevelRows,
    addBuildingCultureVariantRows,
    disableBuildingRows,
    addBuildingChainRows,
    cloneCaiRows,
  } = await import("../../src/buildingsData/editActions");
  const { buildingsEditReducer, emptyBuildingsEditState, LOC_TABLE } = await import("../../src/buildingsData/edits");
  const { buildVariantNameLocKey } = await import("../../src/buildingsData/data");
  const stateOf = (drafts: Draft[], cursors: Record<string, number>) =>
    buildingsEditReducer(emptyBuildingsEditState(cursors), {
      type: "addRows",
      rows: drafts as never,
      numericIdCursors: cursors,
    });
  const q = firstBoard.query;
  const band = firstBoard.view.bands[0];
  const column = band.columns[0];
  const tile = column.tiles[column.tiles.length - 1];
  const otherTile =
    firstBoard.view.bands
      .flatMap((b: any) => b.columns.flatMap((c: any) => c.tiles))
      .find((t: any) => t.levelKey !== tile.levelKey) ?? tile;
  const otherCulture = catalog.cultures.find((c: any) => c.key !== q.culture)?.key ?? "other_culture";
  const iconName = catalog.buildingIcons[0]?.name ?? "";
  const unitGroup = catalog.unitGroups[0]?.key;
  const unit = catalog.units[0]?.key;
  const cursors = () => ({ ...catalog.nextNumericIds });
  const setKey = band.setKey === "__no_set__" ? undefined : band.setKey;
  const states: Record<string, Edits> = {};
  {
    const c = cursors();
    states.newLevel = stateOf(
      addBuildingLevelRows(
        {
          levelKey: "zz_parity_new_level",
          chainKey: tile.chainKey,
          level: tile.level + 1,
          setKey,
          isChainAlreadyInSet: true,
          culture: q.culture ?? "",
          subculture: q.subculture ?? "",
          faction: q.faction ?? "",
          title: "Parity New Level",
          shortDescription: "Short text",
          longDescription: "Long text",
          icon: iconName,
          createTime: 3,
          createCost: 150,
          upkeepCost: 7,
          primarySlotLevelRequirement: tile.tierRow + 1,
          effects: (tile.effects ?? [])
            .slice(0, 2)
            .map((e: any) => ({ effectKey: e.effectKey, scope: e.scope, value: e.value + 1 })),
          recruitableUnits: unit ? [{ unitKey: unit, xp: 2 }] : [],
          garrisonUnitGroups: unitGroup ? [unitGroup] : [],
          upgradeFromLevelKey: tile.levelKey,
        } as never,
        c,
      ),
      c,
    );
  }
  states.variantsAndDisable = stateOf(
    [
      ...addBuildingCultureVariantRows({
        levelKey: tile.levelKey,
        culture: otherCulture,
        subculture: "",
        faction: "",
        icon: iconName,
      } as never),
      ...disableBuildingRows({
        levelKey: otherTile.levelKey,
        culture: q.culture ?? "",
        subculture: q.subculture ?? "",
        faction: q.faction ?? "",
      }),
      {
        table: LOC_TABLE,
        origin: "manual",
        values: { key: buildVariantNameLocKey(tile.levelKey, otherCulture, "", ""), text: "Other culture name" },
      },
    ] as Draft[],
    cursors(),
  );
  states.locEdits = stateOf(
    [
      {
        table: LOC_TABLE,
        origin: "manual",
        values: { key: `building_chains_encyclopedia_name_${tile.chainKey}`, text: "Renamed Chain" },
      },
      {
        table: LOC_TABLE,
        origin: "manual",
        values: { key: `building_chains_encyclopedia_name_${otherTile.chainKey}`, text: "" },
      },
      {
        table: LOC_TABLE,
        origin: "manual",
        values: { key: ` building_sets_onscreen_name_${band.setKey} `, text: "Renamed Set" },
      },
      {
        table: LOC_TABLE,
        origin: "manual",
        values: {
          key: buildVariantNameLocKey(
            tile.levelKey,
            tile.variant?.culture ?? "",
            tile.variant?.subculture ?? "",
            tile.variant?.faction ?? "",
          ),
          text: "Renamed Level",
        },
      },
      { table: LOC_TABLE, origin: "manual", values: { key: "", text: "no key" } },
    ],
    cursors(),
  );
  states.invalid = stateOf(
    [
      {
        table: "building_levels_tables",
        origin: "manual",
        values: { level_name: "", chain: tile.chainKey, level: "1" },
      },
      {
        table: "building_levels_tables",
        origin: "manual",
        values: { level_name: "zz_dup", chain: "zz_no_chain", level: "1", building_instance_key: "zz_no_instance" },
      },
      {
        table: "building_levels_tables",
        origin: "manual",
        values: { level_name: "zz_dup", chain: tile.chainKey, level: "2" },
      },
      {
        table: "building_levels_tables",
        origin: "manual",
        values: { level_name: tile.levelKey, chain: tile.chainKey, level: `${tile.level}`, create_cost: "999" },
      },
      {
        table: "building_levels_tables",
        origin: "moveBuilding",
        values: { level_name: otherTile.levelKey, chain: otherTile.chainKey, level: `${otherTile.level}` },
      },
      { table: "building_upgrades_junction_tables", origin: "manual", values: { from: tile.levelKey, to: "zz_ghost" } },
      {
        table: "building_set_to_building_junctions_tables",
        origin: "manual",
        values: { building_chain: tile.chainKey, building_level: "", building_set: "zz_ghost_set" },
      },
      {
        table: "building_effects_junction_tables",
        origin: "manual",
        values: { building: "zz_ghost_level", effect: "e", effect_scope: "s", value: "1" },
      },
      {
        table: "start_pos_region_slot_templates_tables",
        origin: "manual",
        values: { campaign: q.campaign, region: q.region, slot_template: "zz_t", slot_type: "x" },
      },
      { table: "not_a_buildings_table", origin: "manual", values: { a: "b" } },
    ],
    cursors(),
  );
  {
    const c = cursors();
    const cai = asObject(await loaded.call("getBuildingsCaiRows", mods, tile.chainKey));
    states.newChain = stateOf(
      [
        ...addBuildingChainRows(
          {
            chainKey: "zz_parity_chain",
            superChain: cai.superChain ?? "",
            sortOrder: 3,
            culture: q.culture ?? "",
            subculture: "",
            faction: "",
            campaign: q.campaign,
            slotTemplates: firstBoard.view.slotTemplates.map((s: any) => s.slotTemplate),
            settlementTypes: [],
          } as never,
          c,
        ),
        ...addBuildingLevelRows(
          {
            levelKey: "zz_parity_chain_1",
            chainKey: "zz_parity_chain",
            level: 1,
            setKey,
            culture: q.culture ?? "",
            subculture: "",
            faction: "",
            title: "Chain Level",
            createTime: 1,
            createCost: 10,
            upkeepCost: 1,
            primarySlotLevelRequirement: 1,
          } as never,
          c,
        ),
        ...cloneCaiRows({
          fromChainKey: tile.chainKey,
          toChainKey: "zz_parity_chain",
          rowsByTable: cai.rowsByTable ?? {},
          fromSuperChain: cai.superChain,
          levelKeyMap: { [tile.levelKey]: "zz_parity_chain_1" },
        } as never),
      ] as Draft[],
      c,
    );
  }
  const stateQueries: Array<[string, any]> = [
    ["board", q],
    ["board other culture", { ...q, culture: otherCulture, subculture: undefined, faction: undefined }],
    ["horde", { mode: "horde", campaign: q.campaign, region: "", culture: q.culture }],
    ["undercity", undefined],
    [
      "all toggles",
      {
        ...q,
        includeHiddenInUi: true,
        includeHiddenSets: true,
        includeLevelsWithoutVariant: true,
        includeUnbandedLevels: true,
        includeOtherCultureChains: true,
        includeChainsWithoutAvailability: true,
      },
    ],
  ];
  return { states, stateQueries, chainKeys: [tile.chainKey, "zz_parity_chain"] };
};

/** Every answer of one scenario through the real handlers. `light` is the cheap subset the cache passes repeat. */
const drive = async (
  loaded: Loaded,
  mods: Mod[],
  options: { light: boolean; esf: boolean; queryCount: number; problems: string[]; name: string },
): Promise<Items> => {
  loaded.appData.enabledMods = mods;
  const items: Items = {};
  const catalogResponse = asObject(await loaded.call("getBuildingsCatalog", mods));
  if (!catalogResponse.success) throw new Error(`catalog failed: ${catalogResponse.error}`);
  const catalog = catalogResponse.catalog;
  items.catalog = textOf(catalog);
  const sample = buildSample(catalog, options.queryCount);
  // The light drive repeats the first queries and chains of the same sample, so its items equal the full drive's.
  if (options.light) {
    sample.queries = sample.queries.slice(0, 10);
    sample.chains = sample.chains.slice(0, 10);
  }
  let firstBoard: { query: any; view: any } | undefined;
  for (const { label, query } of sample.queries) {
    const response = asObject(await loaded.call("getBuildingsRegionView", mods, query));
    if (!response.success) {
      options.problems.push(`${options.name}: view failed for ${label}: ${response.error}`);
      continue;
    }
    if (response.rowIssues !== undefined)
      options.problems.push(`${options.name}: ${label}: rowIssues without pending rows`);
    items[`view:${label}`] = textOf(response.view);
    const tiles = response.view.bands.reduce(
      (n: number, b: any) => n + b.columns.reduce((m: number, c: any) => m + c.tiles.length, 0),
      0,
    );
    if (!firstBoard && tiles >= 2 && query.culture && !query.mode) firstBoard = { query, view: response.view };
  }
  // primary buildings: the levels of the first board
  if (firstBoard && !options.light) {
    const levels = firstBoard.view.bands
      .flatMap((b: any) => b.columns.flatMap((c: any) => c.tiles.map((t: any) => t.levelKey as string)))
      .filter((_: string, i: number) => i % 3 === 0)
      .slice(0, 8);
    for (const primaryBuilding of levels) {
      const query = { ...firstBoard.query, primaryBuilding };
      const response = asObject(await loaded.call("getBuildingsRegionView", mods, query));
      items[`view:primary ${primaryBuilding}`] = textOf(response.success ? response.view : response);
    }
  }
  for (const chainKey of sample.chains) {
    const response = asObject(await loaded.call("getBuildingsCaiRows", mods, chainKey));
    items[`cai:${chainKey}`] = textOf({ rowsByTable: response.rowsByTable, superChain: response.superChain });
  }
  if (options.light) return items;

  if (firstBoard) {
    const { states, stateQueries, chainKeys } = await buildPendingStates(loaded, mods, catalog, firstBoard);
    stateQueries[3][1] = sample.queries.find((s) => (s.query as any).mode === "undercity")?.query;
    for (const [stateName, editState] of Object.entries(states)) {
      for (const [queryName, query] of stateQueries) {
        if (!query) continue;
        const response = asObject(await loaded.call("getBuildingsRegionView", mods, query, editState));
        if (!response.success) {
          options.problems.push(
            `${options.name}: pending view failed for ${stateName}/${queryName}: ${response.error}`,
          );
          continue;
        }
        items[`pending:${stateName}:view:${queryName}`] = textOf(response.view);
        items[`pending:${stateName}:issues:${queryName}`] = textOf(response.rowIssues);
        if (queryName === "board") {
          const text = JSON.stringify(response.view);
          if (stateName === "newLevel" && !text.includes("zz_parity_new_level"))
            options.problems.push(`${options.name}: the new level is not on the board`);
          if (stateName === "invalid" && (response.rowIssues?.length ?? 0) < 6)
            options.problems.push(`${options.name}: the invalid state gave ${response.rowIssues?.length} issues`);
          if (stateName === "locEdits" && !text.includes("Renamed"))
            options.problems.push(`${options.name}: the loc edits are not on the board`);
          // The pristine region view carries the catalog of the pending rows; the new API asks for it.
          const pendingCatalog =
            response.catalog ?? asObject(await loaded.call("getBuildingsCatalog", mods, editState)).catalog;
          items[`pending:${stateName}:catalog`] = textOf(pendingCatalog);
        }
      }
      for (const chainKey of chainKeys) {
        const response = asObject(await loaded.call("getBuildingsCaiRows", mods, chainKey, editState));
        items[`pending:${stateName}:cai:${chainKey}`] = textOf({
          rowsByTable: response.rowsByTable,
          superChain: response.superChain,
        });
      }
    }
    // an empty edit state: rowIssues is `[]`, the data is the base data
    const { emptyBuildingsEditState } = await import("../../src/buildingsData/edits");
    const empty = asObject(
      await loaded.call("getBuildingsRegionView", mods, firstBoard.query, emptyBuildingsEditState({})),
    );
    items["pending:empty:view"] = textOf(empty.view);
    items["pending:empty:issues"] = textOf(empty.rowIssues);
  } else {
    options.problems.push(`${options.name}: no sampled board had tiles; the pending states were skipped`);
  }
  if (options.esf) {
    const map = asObject(await loaded.call("getEsfMap", mods));
    if (!map.success) options.problems.push(`${options.name}: getEsfMap failed: ${map.error}`);
    items.esf = textOf(map);
  }
  return items;
};

const digestOf = (items: Items) => {
  const groups: Record<string, string[]> = {};
  for (const key of Object.keys(items).sort(byCodeUnit)) {
    const group = key.startsWith("pending:") ? key.split(":").slice(0, 2).join(":") : key.split(":")[0];
    (groups[group] ||= []).push(`${key}\u0000${items[key]}`);
  }
  return Object.fromEntries(
    Object.entries(groups)
      .sort(([a], [b]) => byCodeUnit(a, b))
      .map(([group, entries]) => [group, { items: entries.length, sha: sha(entries.join("\u0001")) }]),
  );
};

// -- comparison against the pristine TypeScript dumps ----------------------------------------------------------------

interface Diff {
  path: string;
  kind: "value" | "missing" | "extra" | "length" | "order" | "keyOrder";
  ts?: unknown;
  rust?: unknown;
  /** The TypeScript object an `extra` field is missing from (its source cell sits next to it). */
  parent?: Record<string, unknown>;
}

/** Field by field. Arrays holding the same items in another order are one `order` diff (collation). */
const diffValues = (a: unknown, b: unknown, at: string, out: Diff[]) => {
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length === b.length && JSON.stringify(a) !== JSON.stringify(b)) {
      const sorted = (list: unknown[]) => list.map((item) => JSON.stringify(item)).sort();
      if (JSON.stringify(sorted(a)) === JSON.stringify(sorted(b))) {
        const first = a.findIndex((item, index) => JSON.stringify(item) !== JSON.stringify(b[index]));
        out.push({ path: at, kind: "order", ts: a.slice(first, first + 3), rust: b.slice(first, first + 3) });
        return;
      }
    }
    if (a.length !== b.length) out.push({ path: at, kind: "length", ts: a.length, rust: b.length });
    for (let i = 0; i < Math.min(a.length, b.length); i++) diffValues(a[i], b[i], `${at}[${i}]`, out);
    return;
  }
  if (isObject(a) && isObject(b)) {
    const keysA = Object.keys(a);
    const keysB = Object.keys(b);
    for (const key of keysA) if (!(key in b)) out.push({ path: `${at}.${key}`, kind: "missing", ts: a[key] });
    for (const key of keysB)
      if (!(key in a)) out.push({ path: `${at}.${key}`, kind: "extra", rust: b[key], parent: a });
    const common = keysA.filter((key) => key in b);
    if (JSON.stringify(common) !== JSON.stringify(keysB.filter((key) => key in a)))
      out.push({ path: at, kind: "keyOrder" });
    for (const key of common) diffValues(a[key], b[key], `${at}.${key}`, out);
    return;
  }
  if (a !== b && JSON.stringify(a) !== JSON.stringify(b)) out.push({ path: at, kind: "value", ts: a, rust: b });
};

const ICON_URL = /^whmm:\/\/icon\/\d+\//;
/** URLs without the generation (the two sides own different counters) and decoded, so a path reads as a path. */
const stripGeneration = (value: any): any => {
  if (typeof value === "string")
    return ICON_URL.test(value) ? `icon:${decodeURIComponent(value.replace(ICON_URL, ""))}` : value;
  if (Array.isArray(value)) return value.map(stripGeneration);
  if (isObject(value)) return Object.fromEntries(Object.entries(value).map(([k, v]) => [k, stripGeneration(v)]));
  return value;
};
const normalisePath = (iconPath: string) => iconPath.replaceAll("/", "\\").toLowerCase();
/** A cell the TypeScript's exact-key icon lookup misses: the pack names are lower case with `\`. */
const isNonCanonicalPath = (cell: unknown) =>
  typeof cell === "string" && (cell.includes("/") || cell !== cell.toLowerCase());

/** The value at a diff path (`.bands[0].columns[1].tiles[2]`) of a parsed document. */
const valueAt = (root: any, at: string): any => {
  let current = root;
  for (const match of at.matchAll(/\.([^.[\]]+)|\[(\d+)\]/g)) {
    if (current == null) return undefined;
    current = match[1] !== undefined ? current[match[1]] : current[Number(match[2])];
  }
  return current;
};

/** What a bucket is: accepted ones are named in docs/NATIVE.md, everything else is a finding. */
const classify = (diff: Diff, rustRoot: any): { id: string; accepted: boolean } => {
  if (diff.kind === "order") {
    return {
      id: `accepted: collation order|${diff.path.replace(/^[^.]*\[[^\]]*\]/, "").replace(/\[\d+\]/g, "[]")}`,
      accepted: true,
    };
  }
  const generic = diff.path.replace(/\[\d+\]/g, "[]");
  if (diff.kind === "extra" && typeof diff.rust === "string" && diff.rust.startsWith("icon:") && diff.parent) {
    const parent = diff.parent;
    // Only an exact-key miss in the TypeScript: the source cell is spelled with `/` or capitals.
    if (/\.effects\[\]\.iconUrl$/.test(generic) && isNonCanonicalPath(parent.icon)) {
      return { id: "accepted: icon url by normalised path", accepted: true };
    }
    if (/\.(garrison|recruitable)\[\]\.cardUrl$/.test(generic) && isNonCanonicalPath(parent.cardPath)) {
      return { id: "accepted: icon url by normalised path", accepted: true };
    }
    if (/\.recruitableRows\[\]\.cardUrl$/.test(generic)) {
      const tilePath = diff.path.slice(0, diff.path.lastIndexOf(".recruitableRows"));
      const tile = valueAt(rustRoot, tilePath);
      const sameUnit = (tile?.recruitable ?? []).find((unit: any) => unit.unitKey === parent.unitKey && unit.cardUrl);
      const own = typeof parent.cardPath === "string" ? `icon:${normalisePath(parent.cardPath)}` : undefined;
      const resolved = normalisePath((diff.rust as string).slice("icon:".length));
      if (sameUnit?.cardUrl === diff.rust || (own !== undefined && resolved === own.slice("icon:".length))) {
        return { id: "accepted: recruitableRows cardUrl (TS state)", accepted: true };
      }
    }
  }
  return { id: `${generic.split(".").slice(0, 3).join(".")}|${diff.kind}`, accepted: false };
};

// -- dumps -----------------------------------------------------------------------------------------------------------

const dumpPath = (dir: string, scenario: string) => path.join(dir, `${scenario}.ndjson.gz`);
const writeDump = (dir: string, scenario: string, items: Items) => {
  fs.mkdirSync(dir, { recursive: true });
  const lines = Object.entries(items).map(([key, text]) => JSON.stringify([key, text]));
  fs.writeFileSync(dumpPath(dir, scenario), zlib.gzipSync(lines.join("\n")));
};
const readDump = (dir: string, scenario: string): Items | undefined => {
  const file = dumpPath(dir, scenario);
  if (!fs.existsSync(file)) return undefined;
  const items: Items = {};
  for (const line of zlib.gunzipSync(fs.readFileSync(file)).toString("utf8").split("\n")) {
    if (!line) continue;
    const [key, text] = JSON.parse(line) as [string, string];
    items[key] = text;
  }
  return items;
};

interface Bucket {
  accepted: boolean;
  count: number;
  scenarios: Set<string>;
  examples: unknown[];
  paths: Set<string>;
}
const compareItems = (scenario: string, oracle: Items, current: Items, buckets: Map<string, Bucket>) => {
  let compared = 0;
  const add = (id: string, accepted: boolean, item: string, diff: Diff) => {
    const bucket = buckets.get(id) ?? {
      accepted,
      count: 0,
      scenarios: new Set<string>(),
      examples: [],
      paths: new Set<string>(),
    };
    bucket.count++;
    bucket.scenarios.add(scenario);
    if (bucket.examples.length < 3)
      bucket.examples.push({ item, path: diff.path, kind: diff.kind, ts: diff.ts, rust: diff.rust });
    if (accepted && typeof diff.rust === "string" && diff.rust.startsWith("icon:")) bucket.paths.add(diff.rust);
    buckets.set(id, bucket);
  };
  for (const key of new Set([...Object.keys(oracle), ...Object.keys(current)])) {
    compared++;
    if (!(key in oracle)) {
      add(`${key.split(":")[0]}|onlyNew`, false, key, { path: "", kind: "extra" });
      continue;
    }
    if (!(key in current)) {
      add(`${key.split(":")[0]}|onlyOracle`, false, key, { path: "", kind: "missing" });
      continue;
    }
    if (oracle[key] === current[key]) continue;
    const ts = stripGeneration(JSON.parse(oracle[key]));
    const rust = stripGeneration(JSON.parse(current[key]));
    const diffs: Diff[] = [];
    diffValues(ts, rust, "", diffs);
    for (const diff of diffs.filter((d) => d.kind !== "keyOrder")) {
      const { id, accepted } =
        key === "esf"
          ? { id: `esf${diff.path.split(".").slice(0, 3).join(".")}|${diff.kind}`, accepted: false }
          : classify(diff, rust);
      add(id, accepted, key, diff);
    }
  }
  return compared;
};

/**
 * Every pass builds a fresh module graph (and a fresh backend with its models); the previous ones are garbage but a
 * long run keeps them until the collector gets to them. Only digests are kept per scenario, and the heap is collected
 * between passes.
 */
const collect = () => {
  try {
    v8.setFlagsFromString("--expose-gc");
    (vm.runInNewContext("gc") as () => void)();
  } catch {
    // no gc available: the run just relies on the automatic one
  }
};

const ESF_SCENARIOS = new Set(["vanilla", "all"]);

describeFidelity(
  "Buildings on real data (the app's handlers against the frozen golden and the pristine TypeScript dumps)",
  () => {
    it(
      "matches the golden (and the pristine dumps when given)",
      async () => {
        const log = (line: string) => console.log(`[bld] ${line}`);
        const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(log);
        const allMods = modPaths.map((modPath, index) => makeMod(modPath, index));
        fs.rmSync(WORK_ROOT, { recursive: true, force: true });
        fs.mkdirSync(WORK_ROOT, { recursive: true });
        const template = path.join(WORK_ROOT, "template");
        fs.mkdirSync(template);
        for (const name of fs.readdirSync(REAL_USER_DATA)) {
          if (VANILLA_CACHE_FILES.some((pattern) => pattern.test(name))) {
            fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(template, name));
          }
        }
        if (!fs.existsSync(path.join(template, "vanilla-db-cache-wh3.bin"))) {
          await loadFresh(template, allVanillaPackNames);
          const { getVanillaDbCacheReader } = await import("../../src/vanillaDbCache/store");
          await getVanillaDbCacheReader();
        }
        const wanted = env.WHMM_BLD_SCENARIOS?.split(",");
        const queryCount = Number(env.WHMM_BLD_QUERIES ?? 60);
        const scenarios = [
          { name: "vanilla", oracle: "vanilla", mods: [] as Mod[] },
          ...allMods.map((mod, index) => ({
            name: path.basename(mod.path).toLowerCase(),
            oracle: `m${String(index).padStart(2, "0")}`,
            mods: [mod],
          })),
          { name: "all", oracle: "all", mods: allMods },
        ].filter((scenario) => !wanted || wanted.includes(scenario.oracle));
        const golden = fs.existsSync(GOLDEN_PATH)
          ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as {
              scenarios: Record<string, ReturnType<typeof digestOf>>;
            })
          : { scenarios: {} };
        const next: Record<string, ReturnType<typeof digestOf>> = {};
        const buckets = new Map<string, Bucket>();
        const mismatches: string[] = [];
        const problems: string[] = [];
        const timings: Record<string, { coldMs: number; warmMs: number }> = {};
        let compared = 0;
        for (const scenario of scenarios) {
          const dir = path.join(WORK_ROOT, `run-${scenario.oracle}`);
          fs.cpSync(template, dir, { recursive: true });
          const esf = ESF_SCENARIOS.has(scenario.oracle) && env.WHMM_BLD_NO_ESF !== "1";
          let start = performance.now();
          const cold = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, {
            light: false,
            esf,
            queryCount,
            problems,
            name: scenario.name,
          });
          const coldMs = Math.round(performance.now() - start);
          collect();
          let warmMs = 0;
          if (DUMP_DIR) writeDump(DUMP_DIR, scenario.oracle, cold);
          next[scenario.name] = digestOf(cold);
          if (env.WHMM_BLD_SKIP_WARM !== "1") {
            await settle(dir);
            start = performance.now();
            const warm = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, {
              light: true,
              esf: false,
              queryCount,
              problems,
              name: scenario.name,
            });
            warmMs = Math.round(performance.now() - start);
            // The answers do not depend on whether the finished model came from its cache (the light drive's items
            // are a subset of the full one's: the same queries come first).
            for (const [key, text] of Object.entries(warm)) {
              if (cold[key] !== text) mismatches.push(`${scenario.name}: ${key} differs on a model cache hit`);
            }
            collect();
          }
          timings[scenario.name] = { coldMs, warmMs };
          const memory = process.memoryUsage();
          log(
            `${scenario.name}: ${Object.keys(cold).length} items, cold ${coldMs} ms, warm ${warmMs} ms, heap ${Math.round(memory.heapUsed / 1048576)} MB, rss ${Math.round(memory.rss / 1048576)} MB`,
          );
          if (ORACLE_DIR) {
            const oracle = readDump(ORACLE_DIR, scenario.oracle);
            if (oracle) compared += compareItems(scenario.name, oracle, cold, buckets);
            else log(`${scenario.name}: no oracle dump`);
          }
          const expected = golden.scenarios[scenario.name];
          if (expected && JSON.stringify(expected) !== JSON.stringify(next[scenario.name]))
            mismatches.push(scenario.name);
          fs.rmSync(dir, { recursive: true, force: true });
          collect();
        }
        fs.rmSync(WORK_ROOT, { recursive: true, force: true });
        const bucketList = [...buckets].map(([id, bucket]) => ({
          id,
          accepted: bucket.accepted,
          count: bucket.count,
          scenarios: [...bucket.scenarios],
          examples: bucket.examples,
          distinctPaths: bucket.paths.size,
          paths: [...bucket.paths].slice(0, 10),
        }));
        if (ORACLE_DIR) {
          fs.writeFileSync(REPORT, JSON.stringify({ compared, timings, problems, buckets: bucketList }, null, 2));
          log(
            `report: ${REPORT} (${compared} comparisons, ${bucketList.length} buckets, ${bucketList.filter((b) => !b.accepted).length} unexpected)`,
          );
        }
        if (env.WHMM_UPDATE_GOLDEN === "1") {
          const merged = { ...golden.scenarios, ...next };
          fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify({ scenarios: merged }, null, 2)}\n`);
          log(`golden written: ${Object.keys(merged).length} scenarios`);
          expect(problems).toEqual([]);
          return;
        }
        if (DUMP_DIR && !ORACLE_DIR && Object.keys(golden.scenarios).length === 0) return;
        expect(problems).toEqual([]);
        expect(bucketList.filter((bucket) => !bucket.accepted)).toEqual([]);
        expect(Object.keys(golden.scenarios).length, "no golden: run once with WHMM_UPDATE_GOLDEN=1").toBeGreaterThan(
          0,
        );
        expect(mismatches).toEqual([]);
      },
      6 * 3600 * 1000,
    );
  },
);
