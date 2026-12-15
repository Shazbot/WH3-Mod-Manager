// Opt-in (WHMM_FIDELITY=1) end-to-end check of the technology data on real data (S3b-2). Read-only against the game and
// Workshop folders; every cache write goes to a temp userData folder. The real IPC handlers run in-process under a
// mocked `electron` (the S3-0 harness approach): `getTechnologyNodeSets`, `getTechnologyTree` for every set and the
// catalog. Scenarios: the vanilla game, each profiling mod alone, all of them; Rust runs cold (no vanilla core cache)
// and warm (a fresh module graph on the same user data).
//
//   * WHMM_TECH_DUMP_DIR=<dir>: writes `<scenario>.json.gz` (the answers, catalogs split out of the trees). The same
//     file runs against a pristine checkout of the TypeScript build (whose trees still carry the catalogs, which the
//     dump splits off) to produce the oracle dumps; WHMM_TECH_SKIP_WARM=1 skips the second pass there.
//   * WHMM_TECH_ORACLE=<dir of those dumps>: compares them with this run and writes the bucketed report to
//     WHMM_TECH_REPORT (default %TEMP%/tech-parity.json).
//   * test/fixtures/techNativeGolden.json: sha256 of the normalised answers per scenario, frozen from the Rust output
//     after the comparison (WHMM_UPDATE_GOLDEN=1 rewrites it). Without an oracle this is the whole test.
//   * WHMM_TECH_SCENARIOS=<comma list> narrows the scenarios (`vanilla`, `m00`..`mNN`, `all`).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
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
const DUMP_DIR = env.WHMM_TECH_DUMP_DIR;
const ORACLE_DIR = env.WHMM_TECH_ORACLE;
const REPORT = env.WHMM_TECH_REPORT ?? path.join(os.tmpdir(), "tech-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/techNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-tech-${process.pid}`);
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

/** The answers of one pass: the node sets, every tree text per set key (catalogs split out) and the catalog. */
interface Dump {
  sets: string;
  trees: Record<string, string>;
  catalog: string;
  /** TypeScript only: whether every tree carried the same catalog (it did, by construction). */
  catalogsConsistent: boolean;
}

const asText = (answer: unknown): string => (typeof answer === "string" ? answer : JSON.stringify(answer));
const CATALOG_FIELDS = ["allTechnologies", "allTechnologyIcons", "allEffects"] as const;

const drive = async (loaded: Loaded, mods: Mod[]): Promise<Dump> => {
  loaded.appData.enabledMods = mods;
  const sets = asText(await loaded.call("getTechnologyNodeSets"));
  const keys: string[] = (JSON.parse(sets) as Array<{ key: string }>).map((nodeSet) => nodeSet.key);
  const trees: Record<string, string> = {};
  let catalog: string | undefined;
  let catalogsConsistent = true;
  for (const key of keys) {
    const tree = JSON.parse(asText(await loaded.call("getTechnologyTree", key)) ?? "null");
    if (!tree) continue;
    if (CATALOG_FIELDS.some((field) => field in tree)) {
      // The retired TypeScript tree: split the catalog off, as the Rust commands answer it separately.
      const fromTree = JSON.stringify(Object.fromEntries(CATALOG_FIELDS.map((field) => [field, tree[field]])));
      if (catalog === undefined) catalog = fromTree;
      else if (catalog !== fromTree) catalogsConsistent = false;
      for (const field of CATALOG_FIELDS) delete tree[field];
    }
    trees[key] = JSON.stringify(tree);
  }
  if (catalog === undefined) {
    const answer = await loaded.call("getTechnologyCatalog");
    catalog = answer === undefined ? "null" : asText(answer);
  }
  return { sets, trees, catalog, catalogsConsistent };
};

/** The icon asset generation is a cache buster owned by the process; it is not part of the answer. */
const normaliseText = (text: string) => text.replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/");
const sha = (text: string) => createHash("sha256").update(text).digest("hex");

const digest = (dump: Dump) => {
  const treeKeys = Object.keys(dump.trees).sort();
  return {
    sets: (JSON.parse(dump.sets) as unknown[]).length,
    setsSha: sha(normaliseText(dump.sets)),
    trees: treeKeys.length,
    treesSha: sha(treeKeys.map((key) => `${key}\u0000${normaliseText(dump.trees[key])}`).join("\u0001")),
    catalogSha: sha(normaliseText(dump.catalog)),
  };
};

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
const IDENTITY_FIELDS = ["nodeKey", "key", "path", "effectKey", "groupKey"];
const identityOf = (item: unknown): string | undefined => {
  if (!isObject(item)) return undefined;
  for (const field of IDENTITY_FIELDS) if (typeof item[field] === "string") return `${field}=${item[field]}`;
  if (typeof item.parentKey === "string") return `link=${item.parentKey}|${item.childKey}`;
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
    if (
      tsIds.every((id) => id !== undefined) &&
      rustIds.every((id) => id !== undefined) &&
      ts.length + rust.length > 0
    ) {
      const rustById = new Map(rust.map((item, i) => [rustIds[i]!, item]));
      const tsById = new Map(ts.map((item, i) => [tsIds[i]!, item]));
      for (const [id, item] of tsById) {
        if (!rustById.has(id)) add(`${collapse(segments)}<onlyTypeScript>`, { path: segments.join("."), id });
        else diffValues(item, rustById.get(id), [...segments, id], (p, e) => add(p.replace(/\.[a-z]+=[^.]*/, "[]"), e));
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
    const a = Object.keys(ts);
    const b = Object.keys(rust);
    if (a.length === b.length && a.some((key, i) => key !== b[i])) add(`${collapse(segments)}<key order>`, a.join());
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
    const na = normaliseText(a);
    if (na === normaliseText(b)) return;
    diffValues(JSON.parse(na), JSON.parse(normaliseText(b)), [], add(where));
  };
  if (!ts.catalogsConsistent) add("catalog")("<typescript catalogs differ between trees>", scenario);
  compareText("sets", ts.sets, rust.sets, "sets");
  compareText("catalog", ts.catalog, rust.catalog, "catalog");
  for (const key of new Set([...Object.keys(ts.trees), ...Object.keys(rust.trees)]))
    compareText("tree", ts.trees[key], rust.trees[key], key);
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

describeFidelity("technology data on real data (Rust tech_* commands)", () => {
  it(
    "matches the golden (and the TypeScript dumps when given)",
    async () => {
      const log = (line: string) => console.log(`[tech] ${line}`);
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
      const wanted = env.WHMM_TECH_SCENARIOS?.split(",");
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
        let start = performance.now();
        const cold = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods);
        const coldMs = Math.round(performance.now() - start);
        let warmMs = 0;
        if (DUMP_DIR) writeDump(DUMP_DIR, scenario.oracle, cold);
        next[scenario.name] = digest(cold);
        if (env.WHMM_TECH_SKIP_WARM !== "1") {
          await settle(dir);
          start = performance.now();
          const warm = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods);
          warmMs = Math.round(performance.now() - start);
          // The Rust answers do not depend on whether the vanilla core came from its cache.
          if (JSON.stringify(digest(warm)) !== JSON.stringify(next[scenario.name]))
            mismatches.push(`${scenario.name}: cold and warm differ`);
        }
        timings[scenario.name] = { coldMs, warmMs };
        log(`${scenario.name}: ${next[scenario.name].trees} trees, cold ${coldMs} ms, warm ${warmMs} ms`);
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
