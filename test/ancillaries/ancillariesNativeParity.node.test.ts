// Opt-in (WHMM_FIDELITY=1) end-to-end check of the Ancillaries data on real data (S3d-1). Read-only against the game
// and Workshop folders; every cache write goes to a temp userData folder. The real IPC handlers run in-process under a
// mocked `electron` (the S3-0 harness approach): `getAncillariesCatalog`, `getAncillariesDetail` for EVERY ancillary
// (the detail, its row issues and the ability tooltips) and a few pending-edit states (catalog + the affected details).
// Scenarios: the vanilla game, each profiling mod alone, all of them. Rust runs cold (no caches), warm (the finished
// model cache) and core-only (model cache deleted, vanilla core cache kept); the three must agree.
//
//   * WHMM_ANC_DUMP_DIR=<dir>: writes `<scenario>.json.gz` (the answers). The same file runs against a pristine
//     checkout of the TypeScript build (whose detail responses still carry the catalog, which the dump takes as the
//     pending catalog and drops) to produce the oracle dumps; WHMM_ANC_SKIP_WARM=1 skips the extra passes there.
//   * WHMM_ANC_ORACLE=<dir of those dumps>: compares them with this run and writes the bucketed report to
//     WHMM_ANC_REPORT (default %TEMP%/ancillaries-parity.json).
//   * test/fixtures/ancillariesNativeGolden.json: sha256 of the normalised answers per scenario, frozen from the Rust
//     output after the comparison (WHMM_UPDATE_GOLDEN=1 rewrites it). Without an oracle this is the whole test.
//   * WHMM_ANC_SCENARIOS=<comma list> narrows the scenarios (`vanilla`, `m00`..`mNN`, `all`).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import { ancillariesEditReducer, emptyAncillariesEditState } from "../../src/ancillariesData/edits";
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
const DUMP_DIR = env.WHMM_ANC_DUMP_DIR;
const ORACLE_DIR = env.WHMM_ANC_ORACLE;
const REPORT = env.WHMM_ANC_REPORT ?? path.join(os.tmpdir(), "ancillaries-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/ancillariesNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-anc-${process.pid}`);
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

/** The answers of one state of the world (no pending rows, or one pending state): the catalog and some/all details. */
interface Answers {
  catalog: string;
  details: Record<string, string>;
}
interface Dump {
  base: Answers;
  pending: Record<string, Answers>;
}

const asText = (answer: unknown): string => (typeof answer === "string" ? answer : JSON.stringify(answer));

/** The icon generation is a cache buster owned by the process; the URL is compared by its path. */
const normaliseText = (text: string) => text.replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/");
const sha = (text: string) => createHash("sha256").update(text).digest("hex");

type Edits = ReturnType<typeof emptyAncillariesEditState>;
type NewRow = { table: string; origin: string; values: Record<string, string> };

const stateOf = (rows: NewRow[]): Edits =>
  ancillariesEditReducer(emptyAncillariesEditState(), { type: "addRows", rows: rows as never });

/** The detail of one key (the oracle's carries the catalog of the pending rows, which the dump keeps apart). */
const callDetail = async (loaded: Loaded, mods: Mod[], key: string, edits?: Edits) => {
  const response = await loaded.call("getAncillariesDetail", mods, key, edits);
  if (!response.success) throw new Error(`detail ${key} failed: ${response.error}`);
  const catalog = response.catalog;
  delete response.catalog;
  return { text: normaliseText(JSON.stringify(response)), catalog, response };
};

/** Pending states built from what the base data has, identically for the TypeScript oracle and Rust. */
const buildPendingStates = (
  base: any,
  details: Record<string, any>,
): Record<string, { edits: Edits; keys: string[] }> => {
  const keys = (base.ancillaries as Array<{ key: string }>).map((entry) => entry.key).sort();
  const pick = (fraction: number) => keys[Math.min(keys.length - 1, Math.floor(keys.length * fraction))];
  const k1 = pick(0);
  const k2 = pick(0.3);
  const k3 = pick(0.6);
  const k4 = pick(0.99);
  const effects = (base.effects as Array<{ key: string; usedByAncillaries: boolean }>).filter(
    (e) => e.usedByAncillaries,
  );
  const e1 = effects[0]?.key ?? "";
  const e2 = effects[Math.floor(effects.length / 2)]?.key ?? e1;
  const scope: string = base.effectScopes[0] ?? "";
  const categories: string[] = base.categories.map((category: { key: string }) => category.key);
  const type: string = base.types[0]?.key ?? "";
  const newKey = "zz_parity_new";
  const loc = (key: string, text: string, origin: string): NewRow => ({
    table: "__loc__",
    origin,
    values: { key, text },
  });
  const rowValuesOf = (key: string) => details[key]?.detail?.rowValues ?? { key };
  const states: Record<string, { edits: Edits; keys: string[] }> = {};
  states.newAncillary = {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "newAncillary",
        values: { key: newKey, category: categories[0], type, subcategory: "", uniqueness_score: "12" },
      },
      { table: "ancillary_info_tables", origin: "newAncillary", values: { ancillary: newKey } },
      loc(`ancillaries_onscreen_name_${newKey}`, "Parity Ancillary", "newAncillary"),
      loc(`ancillaries_explanation_text_${newKey}`, "Some explanation", "newAncillary"),
      loc(`ancillaries_colour_text_${newKey}`, "", "newAncillary"),
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: newKey, effect: e1, effect_scope: scope, value: "7" },
      },
    ]),
    keys: [newKey, k4],
  };
  states.overrides = {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "editAncillary",
        values: {
          ...rowValuesOf(k1),
          key: k1,
          category: categories[categories.length - 1],
          uniqueness_score: "99",
        },
      },
      loc(`ancillaries_onscreen_name_${k1}`, "Renamed Ancillary", "editAncillary"),
      loc(`ancillaries_explanation_text_${k2}`, "", "editAncillary"),
      {
        table: "ancillary_to_effects_tables",
        origin: "editEffect",
        values: { ancillary: k2, effect: e2, effect_scope: scope, value: "11" },
      },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: k3, effect: e1, effect_scope: scope, value: "3" },
      },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: k3, effect: e2, effect_scope: scope, value: "-4" },
      },
    ]),
    keys: [k1, k2, k3, k4],
  };
  states.issues = {
    edits: stateOf([
      {
        table: "ancillaries_tables",
        origin: "manual",
        values: { key: k4, category: "no_such_category", type: "no_such_type", subcategory: "no_such_sub" },
      },
      { table: "ancillaries_tables", origin: "newAncillary", values: { key: newKey, category: categories[0], type } },
      { table: "ancillaries_tables", origin: "newAncillary", values: { key: newKey, category: categories[0], type } },
      { table: "ancillaries_tables", origin: "newAncillary", values: { key: "", category: categories[0], type } },
      {
        table: "ancillary_to_effects_tables",
        origin: "addEffect",
        values: { ancillary: "no_such_ancillary", effect: "no_such_effect", effect_scope: scope, value: "1" },
      },
      loc("", "text without a key", "manual"),
    ]),
    keys: [k4, newKey],
  };
  return states;
};

const PENDING_SCENARIOS = new Set(["vanilla", "m00", "all"]);

const drive = async (loaded: Loaded, mods: Mod[], withPending: boolean): Promise<Dump> => {
  loaded.appData.enabledMods = mods;
  const baseResponse = JSON.parse(asText(await loaded.call("getAncillariesCatalog", mods)));
  if (!baseResponse.success) throw new Error(`catalog failed: ${baseResponse.error}`);
  const base = baseResponse.catalog;
  const keys: string[] = base.ancillaries.map((entry: { key: string }) => entry.key);
  const details: Record<string, string> = {};
  const parsed: Record<string, any> = {};
  for (const key of keys) {
    const { text, response } = await callDetail(loaded, mods, key);
    details[key] = text;
    parsed[key] = response;
  }
  const dump: Dump = { base: { catalog: normaliseText(JSON.stringify(base)), details }, pending: {} };
  if (!withPending) return dump;
  for (const [name, state] of Object.entries(buildPendingStates(base, parsed))) {
    const pendingDetails: Record<string, string> = {};
    let catalog: unknown;
    for (const key of state.keys) {
      const { text, catalog: oracleCatalog } = await callDetail(loaded, mods, key, state.edits);
      pendingDetails[key] = text;
      catalog ??= oracleCatalog;
    }
    // The TypeScript detail carried the catalog of the pending rows; the new API asks for it.
    if (!catalog) {
      const response = JSON.parse(asText(await loaded.call("getAncillariesCatalog", mods, state.edits)));
      if (!response.success) throw new Error(`pending catalog failed: ${response.error}`);
      catalog = response.catalog;
    }
    dump.pending[name] = { catalog: normaliseText(JSON.stringify(catalog)), details: pendingDetails };
  }
  return dump;
};

const digestAnswers = (answers: Answers) => {
  const keys = Object.keys(answers.details).sort();
  return {
    details: keys.length,
    catalogSha: sha(answers.catalog),
    detailsSha: sha(keys.map((key) => `${key}\u0000${answers.details[key]}`).join("\u0001")),
  };
};
const digest = (dump: Dump) => ({
  base: digestAnswers(dump.base),
  pending: Object.fromEntries(Object.entries(dump.pending).map(([name, answers]) => [name, digestAnswers(answers)])),
});

// -- comparison against the TypeScript dumps ---------------------------------------------------------------------

interface Bucket {
  count: number;
  scenarios: Set<string>;
  examples: unknown[];
}
type Buckets = Map<string, Bucket>;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Arrays of keyed objects are compared by identity first (membership), then by order; positions would drown it. */
const identityOf = (item: unknown): string | undefined => {
  if (!isObject(item)) return undefined;
  if (typeof item.key === "string") return `key=${item.key}`;
  if (typeof item.groupKey === "string") return `group=${item.groupKey}`;
  if (typeof item.effectKey === "string") return `effect=${item.ancillary}|${item.effectKey}`;
  if (typeof item.path === "string") return `path=${item.path}`;
  return undefined;
};

const collapse = (segments: Array<string | number>) =>
  segments
    .map((segment) => (typeof segment === "number" ? "[]" : segment))
    .join(".")
    .replaceAll(".[]", "[]");

const diffValues = (
  ts: unknown,
  rust: unknown,
  segments: Array<string | number>,
  add: (path: string, example: unknown) => void,
) => {
  if (Array.isArray(ts) && Array.isArray(rust)) {
    const tsIds = ts.map(identityOf);
    const rustIds = rust.map(identityOf);
    if (tsIds.every((id) => id !== undefined) && rustIds.every((id) => id !== undefined) && ts.length > 0) {
      const rustById = new Map(rust.map((item, i) => [rustIds[i]!, item]));
      const tsById = new Map(ts.map((item, i) => [tsIds[i]!, item]));
      for (const [id, item] of tsById) {
        if (!rustById.has(id)) add(`${collapse(segments)}<onlyTypeScript>`, { path: segments.join("."), id });
        else diffValues(item, rustById.get(id), [...segments, id], add);
      }
      for (const id of rustById.keys())
        if (!tsById.has(id)) add(`${collapse(segments)}<onlyRust>`, { path: segments.join("."), id });
      const sameMembers = tsById.size === rustById.size && [...tsById.keys()].every((id) => rustById.has(id));
      if (sameMembers && tsIds.some((id, i) => id !== rustIds[i])) {
        const at = tsIds.findIndex((id, i) => id !== rustIds[i]);
        add(`${collapse(segments)}<order>`, { path: segments.join("."), at, typescript: tsIds[at], rust: rustIds[at] });
      }
      return;
    }
    if (ts.length !== rust.length)
      add(`${collapse(segments)}<length>`, { path: segments.join("."), typescript: ts.length, rust: rust.length });
    for (let i = 0; i < Math.min(ts.length, rust.length); i++) diffValues(ts[i], rust[i], [...segments, i], add);
    return;
  }
  if (isObject(ts) && isObject(rust)) {
    for (const key of new Set([...Object.keys(ts), ...Object.keys(rust)])) {
      if (!(key in ts))
        add(`${collapse([...segments, key])}<onlyRust>`, { path: [...segments, key].join("."), rust: rust[key] });
      else if (!(key in rust))
        add(`${collapse([...segments, key])}<onlyTypeScript>`, {
          path: [...segments, key].join("."),
          typescript: ts[key],
        });
      else diffValues(ts[key], rust[key], [...segments, key], add);
    }
    return;
  }
  if (JSON.stringify(ts) !== JSON.stringify(rust))
    add(collapse(segments), { path: segments.join("."), typescript: ts, rust });
};

const compareDumps = (scenario: string, ts: Dump, rust: Dump, buckets: Buckets) => {
  const add = (where: string) => (id: string, example: unknown) => {
    const key = `${where}:${id}`;
    let bucket = buckets.get(key);
    if (!bucket) buckets.set(key, (bucket = { count: 0, scenarios: new Set(), examples: [] }));
    bucket.count++;
    bucket.scenarios.add(scenario);
    if (bucket.examples.length < 3) bucket.examples.push(example);
  };
  const compareText = (where: string, a: string | undefined, b: string | undefined, label: string) => {
    if (a === undefined) return add(where)("<onlyRust>", label);
    if (b === undefined) return add(where)("<onlyTypeScript>", label);
    if (a === b) return;
    diffValues(JSON.parse(a), JSON.parse(b), [], add(where));
  };
  const compareAnswers = (prefix: string, a: Answers, b: Answers) => {
    compareText(`${prefix}catalog`, a.catalog, b.catalog, "catalog");
    for (const key of new Set([...Object.keys(a.details), ...Object.keys(b.details)]))
      compareText(`${prefix}detail`, a.details[key], b.details[key], key);
  };
  compareAnswers("", ts.base, rust.base);
  for (const name of new Set([...Object.keys(ts.pending), ...Object.keys(rust.pending)])) {
    if (!ts.pending[name] || !rust.pending[name]) add("pending")("<missing state>", name);
    else compareAnswers(`pending.${name}.`, ts.pending[name], rust.pending[name]);
  }
};

/**
 * Every pass builds a fresh module graph (and a fresh backend with its models); the previous ones are garbage but a
 * long run keeps them until the collector gets to them, which crashed the worker after about twelve scenarios. Only
 * digests are kept per scenario, and the heap is collected between passes.
 */
const collect = () => {
  try {
    v8.setFlagsFromString("--expose-gc");
    (vm.runInNewContext("gc") as () => void)();
  } catch {
    // no gc available: the run just relies on the automatic one
  }
};

const dumpPath = (dir: string, scenario: string) => path.join(dir, `${scenario}.json.gz`);
const writeDump = (dir: string, scenario: string, dump: Dump) => {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(dumpPath(dir, scenario), zlib.gzipSync(JSON.stringify(dump)));
};
const readDump = (dir: string, scenario: string): Dump | undefined => {
  const file = dumpPath(dir, scenario);
  return fs.existsSync(file)
    ? (JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString("utf8")) as Dump)
    : undefined;
};

describeFidelity("Ancillaries data on real data (Rust ancillaries_* commands)", () => {
  it(
    "matches the golden (and the TypeScript dumps when given)",
    async () => {
      const log = (line: string) => console.log(`[anc] ${line}`);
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
      const wanted = env.WHMM_ANC_SCENARIOS?.split(",");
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
        ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as { scenarios: Record<string, ReturnType<typeof digest>> })
        : { scenarios: {} };
      const next: Record<string, ReturnType<typeof digest>> = {};
      const buckets: Buckets = new Map();
      const mismatches: string[] = [];
      const timings: Record<string, { coldMs: number; warmMs: number }> = {};
      for (const scenario of scenarios) {
        const dir = path.join(WORK_ROOT, `run-${scenario.oracle}`);
        fs.cpSync(template, dir, { recursive: true });
        const withPending = PENDING_SCENARIOS.has(scenario.oracle);
        let start = performance.now();
        const cold = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, withPending);
        const coldMs = Math.round(performance.now() - start);
        collect();
        let warmMs = 0;
        if (DUMP_DIR) writeDump(DUMP_DIR, scenario.oracle, cold);
        next[scenario.name] = digest(cold);
        if (env.WHMM_ANC_SKIP_WARM !== "1") {
          await settle(dir);
          start = performance.now();
          const warm = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, withPending);
          warmMs = Math.round(performance.now() - start);
          collect();
          // The answers do not depend on whether the finished model came from its cache.
          if (JSON.stringify(digest(warm)) !== JSON.stringify(next[scenario.name]))
            mismatches.push(`${scenario.name}: cold and model cache hit differ`);
          // Model cache gone, vanilla core cache kept.
          fs.rmSync(path.join(dir, "ancillaries", "model-cache-wh3.bin"), { force: true });
          const coreOnly = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, withPending);
          if (JSON.stringify(digest(coreOnly)) !== JSON.stringify(next[scenario.name]))
            mismatches.push(`${scenario.name}: cold and core cache hit differ`);
          collect();
        }
        collect();
        timings[scenario.name] = { coldMs, warmMs };
        const memory = process.memoryUsage();
        log(
          `${scenario.name}: ${next[scenario.name].base.details} ancillaries, cold ${coldMs} ms, warm ${warmMs} ms, heap ${Math.round(memory.heapUsed / 1048576)} MB, rss ${Math.round(memory.rss / 1048576)} MB`,
        );
        if (ORACLE_DIR) {
          const oracle = readDump(ORACLE_DIR, scenario.oracle);
          if (oracle) compareDumps(scenario.name, oracle, cold, buckets);
          else log(`${scenario.name}: no oracle dump`);
        }
        const expected = golden.scenarios[scenario.name];
        if (expected && JSON.stringify(expected) !== JSON.stringify(next[scenario.name]))
          mismatches.push(scenario.name);
        fs.rmSync(dir, { recursive: true, force: true });
      }
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      if (ORACLE_DIR) {
        const report = [...buckets].map(([id, bucket]) => ({
          id,
          count: bucket.count,
          scenarios: [...bucket.scenarios],
          examples: bucket.examples,
        }));
        fs.writeFileSync(REPORT, JSON.stringify({ timings, report }, null, 2));
        log(`report: ${REPORT} (${report.length} buckets)`);
      }
      if (env.WHMM_UPDATE_GOLDEN === "1") {
        const merged = { ...golden.scenarios, ...next };
        fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify({ scenarios: merged }, null, 2)}\n`);
        log(`golden written: ${Object.keys(merged).length} scenarios`);
        return;
      }
      if (DUMP_DIR && !ORACLE_DIR && Object.keys(golden.scenarios).length === 0) return;
      expect(Object.keys(golden.scenarios).length, "no golden: run once with WHMM_UPDATE_GOLDEN=1").toBeGreaterThan(0);
      expect(mismatches).toEqual([]);
    },
    6 * 3600 * 1000,
  );
});
