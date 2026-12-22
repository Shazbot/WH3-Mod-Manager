// Opt-in (WHMM_FIDELITY=1) end-to-end check of the skills data on real data (S3b-1). Read-only against the game and
// Workshop folders; every cache write goes to a temp userData folder. The real IPC handlers run in-process under a
// mocked `electron` (the S3-0 harness approach, test/profiling/featureBuilders.node.test.ts): `requestSkillsData`, then
// every subtype x set index tree (`prefetchSkillsForSubtype`), the editor data and, for a sample of ancillaries, their
// ability tooltips (`getAncillariesDetail`). Scenarios: the vanilla game, each profiling mod alone, all of them; each
// is run cold (no vanilla core cache) and warm (a fresh module graph on the same user data).
//
//   * WHMM_SKILLS_DUMP_DIR=<dir>: writes `<scenario>.<cold|warm>.json.gz` (the raw answers). The same file runs
//     against a pristine checkout of the TypeScript build to produce the oracle dumps.
//   * WHMM_SKILLS_ORACLE=<dir of those dumps>: compares the TypeScript cold and warm dumps with this run's answers
//     and writes the bucketed report to WHMM_SKILLS_REPORT (default %TEMP%/skills-parity.json).
//   * test/fixtures/skillsNativeGolden.json: sha256 of the normalised answers per scenario, frozen from the Rust
//     output after the comparison (WHMM_UPDATE_GOLDEN=1 rewrites it). Without an oracle this is the whole test.
//   * WHMM_SKILLS_SCENARIOS=<comma list> narrows the scenarios (`vanilla`, `m00`..`mNN`, `all`).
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
const DUMP_DIR = env.WHMM_SKILLS_DUMP_DIR;
const ORACLE_DIR = env.WHMM_SKILLS_ORACLE;
const REPORT = env.WHMM_SKILLS_REPORT ?? path.join(os.tmpdir(), "skills-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/skillsNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-skills-${process.pid}`);
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];
const ANCILLARY_SAMPLE = Number(env.WHMM_SKILLS_ANCILLARIES ?? 150);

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
  trees: string[];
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
  // Rust sends the trees itself: the JSON texts of `setSkillsData`, in order (tab mode, so every tree reaches this window).
  const trees: string[] = [];
  const webContents = {
    send: (channel: string, payload: unknown) => {
      if (channel === "setSkillsData") trees.push(payload as string);
    },
    isDestroyed: () => false,
  };
  const quiet = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) => (property in target ? target[property as string] : () => undefined),
    });
  asWritable(appData).skillTreesDisplayMode = "tab" as never;
  const mainWindow = quiet({ isDestroyed: () => false, webContents: quiet(webContents) });
  registerIpcMainListeners(mainWindow as never, false);
  const { windows } = await import("../../src/mainWindows");
  // the window Rust's `setSkillsData` is forwarded to
  windows.mainWindow = mainWindow as never;
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
    trees,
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

/** The raw answers of one pass: tree text per `subtype#index`, the editor text, ancillary tooltips per key. */
interface Dump {
  trees: Record<string, string>;
  editor: string;
  ancillaries: Record<string, unknown>;
}

const asText = (answer: unknown): string => (typeof answer === "string" ? answer : JSON.stringify(answer));

const drive = async (loaded: Loaded, mods: Mod[], withAncillaries: boolean): Promise<Dump> => {
  loaded.appData.enabledMods = mods;
  const before = loaded.trees.length;
  loaded.send("requestSkillsData", mods);
  await waitFor(() => loaded.trees.length > before, "skills data");
  const first: string = JSON.parse(loaded.trees[loaded.trees.length - 1]).currentSubtype;
  const firstTree = JSON.parse(asText(await loaded.call("prefetchSkillsForSubtype", first, 0)));
  const trees: Record<string, string> = {};
  for (const [subtype, sets] of Object.entries(firstTree.subtypesToSet as Record<string, string[]>)) {
    for (let index = 0; index < sets.length; index++) {
      trees[`${subtype}#${index}`] = asText(await loaded.call("prefetchSkillsForSubtype", subtype, index));
    }
  }
  const editor = asText(await loaded.call("getSkillsEditorData"));
  const ancillaries: Record<string, unknown> = {};
  if (withAncillaries && ANCILLARY_SAMPLE > 0) {
    // The catalog is the JSON text of the response since S3d-1 (an object in the TypeScript oracle).
    const rawCatalog = await loaded.call("getAncillariesCatalog", mods);
    const catalog = typeof rawCatalog === "string" ? JSON.parse(rawCatalog) : rawCatalog;
    const keys: string[] = (catalog.catalog?.ancillaries ?? []).map((a: { key: string }) => a.key);
    // Sampled in plain code-unit order: independent of the catalog's (collation dependent) sort.
    keys.sort();
    const step = Math.max(1, Math.floor(keys.length / ANCILLARY_SAMPLE));
    for (let i = 0; i < keys.length; i += step) {
      const response = await loaded.call("getAncillariesDetail", mods, keys[i]);
      const tooltips = response?.detail?.abilityTooltips;
      if (tooltips) ancillaries[keys[i]] = tooltips;
    }
  }
  return { trees, editor, ancillaries };
};

/** The icon asset generation is a cache buster owned by the process; it is not part of the answer. */
const normaliseText = (text: string) => text.replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/");
const sha = (text: string) => createHash("sha256").update(text).digest("hex");

const digest = (dump: Dump) => {
  const treeKeys = Object.keys(dump.trees).sort();
  return {
    trees: treeKeys.length,
    treesSha: sha(treeKeys.map((key) => `${key}\u0000${normaliseText(dump.trees[key])}`).join("\u0001")),
    editorSha: sha(normaliseText(dump.editor)),
    ancillaries: Object.keys(dump.ancillaries).length,
    ancillariesSha: sha(
      normaliseText(JSON.stringify(Object.entries(dump.ancillaries).sort(([a], [b]) => (a < b ? -1 : 1)))),
    ),
  };
};

// -- comparison against the TypeScript dumps ---------------------------------------------------------------------

/** Top-level fields that are records keyed by game keys: their keys collapse to `{}` in a difference path. */
const KEYED_FIELDS = new Set([
  "abilityTooltipsByKey",
  "effectToUnitAbilityEnables",
  "taggedImages",
  "effectAttributes",
  "subtypesToLocalizedNames",
  "icons",
  "nodeLinks",
  "nodeRequirements",
  "nodeToSkillLocks",
  "setToCulture",
  "culturesToLocalizedNames",
  "subtypesToSet",
  "subtypeToNumSets",
  "byEffect",
]);

interface Bucket {
  count: number;
  scenarios: Set<string>;
  examples: unknown[];
}
type Buckets = Map<string, Bucket>;

const collapsePath = (segments: Array<string | number>) => {
  const out: string[] = [];
  segments.forEach((segment, index) => {
    if (typeof segment === "number") out.push("[]");
    else if (index === 1 && KEYED_FIELDS.has(String(segments[0]))) out.push("{}");
    else out.push(segment);
  });
  return out.join(".").replaceAll(".[]", "[]");
};

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const diffValues = (
  ts: unknown,
  rust: unknown,
  segments: Array<string | number>,
  add: (path: string, example: unknown) => void,
) => {
  if (Array.isArray(ts) && Array.isArray(rust)) {
    const length = Math.max(ts.length, rust.length);
    if (ts.length !== rust.length)
      add(`${collapsePath(segments)}<length>`, { path: segments.join("."), typescript: ts.length, rust: rust.length });
    for (let i = 0; i < Math.min(ts.length, rust.length); i++) diffValues(ts[i], rust[i], [...segments, i], add);
    void length;
    return;
  }
  if (isObject(ts) && isObject(rust)) {
    for (const key of new Set([...Object.keys(ts), ...Object.keys(rust)])) {
      if (!(key in ts))
        add(`${collapsePath([...segments, key])}<onlyRust>`, { path: [...segments, key].join("."), rust: rust[key] });
      else if (!(key in rust))
        add(`${collapsePath([...segments, key])}<onlyTypeScript>`, {
          path: [...segments, key].join("."),
          typescript: ts[key],
        });
      else diffValues(ts[key], rust[key], [...segments, key], add);
    }
    return;
  }
  if (JSON.stringify(ts) !== JSON.stringify(rust))
    add(collapsePath(segments), { path: segments.join("."), typescript: ts, rust });
};

const keyOrderDiffers = (ts: unknown, rust: unknown): boolean => {
  if (Array.isArray(ts) && Array.isArray(rust)) return ts.some((item, i) => keyOrderDiffers(item, rust[i]));
  if (isObject(ts) && isObject(rust)) {
    const a = Object.keys(ts);
    const b = Object.keys(rust);
    if (a.length === b.length && a.some((key, i) => key !== b[i])) return true;
    return a.some((key) => key in rust && keyOrderDiffers(ts[key], rust[key]));
  }
  return false;
};

const compareDumps = (scenario: string, pass: string, ts: Dump, rust: Dump, buckets: Buckets) => {
  const bucketOf = (id: string) => {
    const key = `${pass}:${id}`;
    let bucket = buckets.get(key);
    if (!bucket) buckets.set(key, (bucket = { count: 0, scenarios: new Set(), examples: [] }));
    return bucket;
  };
  const add = (where: string) => (id: string, example: unknown) => {
    const bucket = bucketOf(`${where}:${id}`);
    bucket.count++;
    bucket.scenarios.add(scenario);
    if (bucket.examples.length < 3) bucket.examples.push(example);
  };
  const compareText = (where: string, a: string | undefined, b: string | undefined, label: string) => {
    if (a === undefined) return add(where)("<onlyRust>", label);
    if (b === undefined) return add(where)("<onlyTypeScript>", label);
    const na = normaliseText(a);
    const nb = normaliseText(b);
    if (na === nb) return;
    const parsedA = JSON.parse(na);
    const parsedB = JSON.parse(nb);
    diffValues(parsedA, parsedB, [], add(where));
    if (keyOrderDiffers(parsedA, parsedB)) add(where)("<key order>", label);
  };
  for (const key of new Set([...Object.keys(ts.trees), ...Object.keys(rust.trees)])) {
    compareText("tree", ts.trees[key], rust.trees[key], key);
  }
  compareText("editor", ts.editor, rust.editor, "editor");
  for (const key of new Set([...Object.keys(ts.ancillaries), ...Object.keys(rust.ancillaries)])) {
    compareText(
      "ancillary",
      ts.ancillaries[key] === undefined ? undefined : JSON.stringify(ts.ancillaries[key]),
      rust.ancillaries[key] === undefined ? undefined : JSON.stringify(rust.ancillaries[key]),
      key,
    );
  }
};

const dumpPath = (dir: string, scenario: string, pass: string) => path.join(dir, `${scenario}.${pass}.json.gz`);
const writeDump = (dir: string, scenario: string, pass: string, dump: Dump) => {
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(dumpPath(dir, scenario, pass), zlib.gzipSync(JSON.stringify(dump)));
};
const readDump = (dir: string, scenario: string, pass: string): Dump | undefined => {
  const file = dumpPath(dir, scenario, pass);
  return fs.existsSync(file)
    ? (JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString("utf8")) as Dump)
    : undefined;
};

describeFidelity("skills data on real data (Rust skills_* commands)", () => {
  it(
    "matches the golden (and the TypeScript dumps when given)",
    async () => {
      const log = (line: string) => console.log(`[skills] ${line}`);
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
      const wanted = env.WHMM_SKILLS_SCENARIOS?.split(",");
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
        // ancillaries and their tooltips are sampled where mods cannot change much of the data (vanilla) and in the full set
        const withAncillaries = scenario.oracle === "vanilla" || scenario.oracle === "all";
        const dir = path.join(WORK_ROOT, `run-${scenario.oracle}`);
        fs.cpSync(template, dir, { recursive: true });
        let start = performance.now();
        const cold = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, withAncillaries);
        const coldMs = Math.round(performance.now() - start);
        await settle(dir);
        start = performance.now();
        const warm = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, withAncillaries);
        const warmMs = Math.round(performance.now() - start);
        timings[scenario.name] = { coldMs, warmMs };
        if (DUMP_DIR) {
          writeDump(DUMP_DIR, scenario.oracle, "cold", cold);
          writeDump(DUMP_DIR, scenario.oracle, "warm", warm);
        }
        next[scenario.name] = digest(cold);
        // The Rust answers do not depend on whether the vanilla core came from its cache.
        if (
          digest(warm).treesSha !== next[scenario.name].treesSha ||
          digest(warm).editorSha !== next[scenario.name].editorSha
        ) {
          mismatches.push(`${scenario.name}: cold and warm differ`);
        }
        log(`${scenario.name}: ${next[scenario.name].trees} trees, cold ${coldMs} ms, warm ${warmMs} ms`);
        if (ORACLE_DIR) {
          for (const pass of ["cold", "warm"]) {
            const oracle = readDump(ORACLE_DIR, scenario.oracle, pass);
            if (oracle) compareDumps(scenario.name, `ts-${pass}`, oracle, cold, buckets);
            else log(`${scenario.name}: no ${pass} oracle dump`);
          }
        }
        const expected = golden.scenarios[scenario.name];
        if (expected && JSON.stringify(expected) !== JSON.stringify(next[scenario.name])) {
          const actual = next[scenario.name] as Record<string, unknown>;
          const fields = Object.keys(actual).filter(
            (field) => JSON.stringify((expected as Record<string, unknown>)[field]) !== JSON.stringify(actual[field]),
          );
          mismatches.push(`${scenario.name} (fields: ${fields.join(", ")})`);
        }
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
      expect(Object.keys(golden.scenarios).length, "no golden: run once with WHMM_UPDATE_GOLDEN=1").toBeGreaterThan(0);
      expect(mismatches).toEqual([]);
    },
    6 * 3600 * 1000,
  );
});
