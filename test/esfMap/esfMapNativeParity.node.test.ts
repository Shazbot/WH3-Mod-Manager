// Opt-in (WHMM_FIDELITY=1) end-to-end check of the campaign map on real data (S3e). Read-only against the game, Workshop
// and saves folders; every cache write goes to a temp userData folder. The app's real `getEsfMap` handler runs
// in-process under the S3-0 harness (a mocked `electron`, the modules loaded fresh).
//
// Scenarios: the vanilla game, each of the profiling mods alone and all of them, each with `wh3_main_combi`
// (and the default campaign), vanilla and all also with `wh3_main_chaos`; vanilla and all also read the smallest `.save`
// of the user's saves folder through `importRegionOwnership` (skipped with a message when there is none).
// Items are the whole response as JSON text, the icon generation normalised and the background images replaced by their
// decoded pixels (the two sides encode their PNGs differently, the URL is the hash of the bytes).
//
//   * WHMM_ESFMAP_DUMP_DIR=<dir>: writes `<scenario>.ndjson.gz` (the items). The same file runs against a pristine
//     archive of the TypeScript build (HEAD 7b68792e `src`) to produce the oracle dumps; WHMM_ESFMAP_SKIP_WARM=1 skips
//     the cache hit pass there.
//   * WHMM_ESFMAP_ORACLE=<dir of those dumps>: compares them with this run and writes the report to WHMM_ESFMAP_REPORT
//     (default %TEMP%/esfmap-parity.json). Only a collation reorder of a list is accepted.
//   * test/fixtures/esfMapNativeGolden.json: digests of the items per scenario, frozen after the comparison
//     (WHMM_UPDATE_GOLDEN=1 rewrites it). Without an oracle this is the whole test.
//   * WHMM_ESFMAP_SCENARIOS=<comma list> narrows the scenarios (`vanilla`, `m00`..`mNN`, `all`).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";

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
      // The saves folder is the real one (read-only); everything else the app writes goes under the temp userData.
      getPath: (name: string) =>
        name === "userData"
          ? state.userData
          : name === "appData" && process.env.APPDATA
            ? process.env.APPDATA
            : path.join(state.userData, name),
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

// The app forks a webpack-built worker to read a save; there is none under vitest, so the same native reader runs here.
vi.mock("../../src/esfMap/campaignSave", async () => {
  const native = await import("../../src/esfMap/campaignSaveNative");
  return {
    readCampaignSaveMap: async (filePath: string, resourceBySlotTemplate?: Record<string, string>) => ({
      ok: true,
      ...(await native.readCampaignSaveState(filePath, resourceBySlotTemplate)),
    }),
    writeCampaignSave: async () => {
      throw new Error("not used by this test");
    },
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
const DUMP_DIR = env.WHMM_ESFMAP_DUMP_DIR;
const ORACLE_DIR = env.WHMM_ESFMAP_ORACLE;
const REPORT = env.WHMM_ESFMAP_REPORT ?? path.join(os.tmpdir(), "esfmap-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/esfMapNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-esfmap-${process.pid}`);
const DEFAULT_CAMPAIGN = "wh3_main_combi";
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
  appData.currentGame = "wh3";
  appData.currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder: path.join(GAME_DIR, "data"),
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  appData.allVanillaPackNames = new Set(allVanillaPackNames);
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

/** One state of the world, as normalised JSON text per item: `esf:<campaign>`, `save:<name>`. */
type Items = Record<string, string>;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);
const asObject = (answer: unknown): any => (typeof answer === "string" ? JSON.parse(answer) : answer);
const sha = (data: Buffer | string) => createHash("sha256").update(data).digest("hex");
const byCodeUnit = (a: string, b: string) => (a < b ? -1 : a > b ? 1 : 0);

/** 8 bit RGBA, filter 0 (what both encoders write). */
const decodePng = (png: Buffer) => {
  expect(png.subarray(0, 8).toString("hex")).toBe("89504e470d0a1a0a");
  let at = 8;
  let width = 0;
  let height = 0;
  const idat: Buffer[] = [];
  while (at < png.length) {
    const length = png.readUInt32BE(at);
    const type = png.toString("ascii", at + 4, at + 8);
    const data = png.subarray(at + 8, at + 8 + length);
    if (type === "IHDR") {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      expect([data[8], data[9]]).toEqual([8, 6]);
    } else if (type === "IDAT") idat.push(data);
    at += 12 + length;
  }
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = width * 4 + 1;
  const pixels = Buffer.alloc(width * height * 4);
  for (let y = 0; y < height; y++) {
    if (raw[y * stride] !== 0) throw new Error(`PNG filter ${raw[y * stride]} is not supported by the test decoder`);
    raw.copy(pixels, y * width * 4, y * stride + 1, (y + 1) * stride);
  }
  return { width, height, pixels };
};

const MAP_IMAGE_URL = /^whmm:\/\/map-cache\/([a-f0-9]{64})\/(background|background-text)\.png$/;
/**
 * The icon generation is a cache buster owned by the process, and the two sides encode their PNGs differently (the
 * URL is the hash of the bytes): the image reads as its decoded pixels.
 */
const normaliseMap = (map: any, userData: string, problems: string[], name: string): string => {
  for (const field of ["backgroundImage", "backgroundTextImage"]) {
    const image = map[field];
    if (!image) continue;
    const match = MAP_IMAGE_URL.exec(image.src);
    if (!match) {
      problems.push(`${name}: ${field} is not a cached image URL: ${String(image.src).slice(0, 80)}`);
      continue;
    }
    const file = path.join(userData, "esf-map-images", `${match[1]}.png`);
    if (!fs.existsSync(file)) {
      problems.push(`${name}: ${field} file is missing: ${file}`);
      continue;
    }
    const png = fs.readFileSync(file);
    if (sha(png) !== match[1]) problems.push(`${name}: ${field} file is not named by its content hash`);
    const decoded = decodePng(png);
    image.src = `pixels:${decoded.width}x${decoded.height}:${sha(decoded.pixels)}`;
    if (image.width !== decoded.width || image.height !== decoded.height)
      problems.push(`${name}: ${field} size differs from its PNG`);
  }
  return JSON.stringify(map).replace(/whmm:\/\/icon\/\d+\//g, "whmm://icon/0/");
};

interface DriveOptions {
  campaigns: string[];
  saves: boolean;
  problems: string[];
  name: string;
  userData: string;
  timings: Record<string, number>;
}

const savesOf = async (): Promise<string[]> => {
  const { getSavesFolderPath } = await import("../../src/gameSaves");
  try {
    const savesFolder = await getSavesFolderPath();
    return fs
      .readdirSync(savesFolder, { withFileTypes: true })
      .filter((entry) => entry.isFile() && /\.save$/i.test(entry.name))
      .map((entry) => ({ name: entry.name, size: fs.statSync(path.join(savesFolder, entry.name)).size }))
      .sort((a, b) => a.size - b.size || byCodeUnit(a.name, b.name))
      .map((entry) => entry.name);
  } catch {
    return [];
  }
};

const drive = async (loaded: Loaded, mods: Mod[], options: DriveOptions): Promise<Items> => {
  const items: Items = {};
  const campaigns: Array<string | undefined> = [...options.campaigns];
  if (options.campaigns.includes(DEFAULT_CAMPAIGN)) campaigns.push(undefined);
  for (const campaign of campaigns) {
    const label = `esf:${campaign ?? "default"}`;
    const start = performance.now();
    const answer = asObject(await loaded.call("getEsfMap", mods, campaign));
    options.timings[label] = Math.round(performance.now() - start);
    if (!answer.success) {
      options.problems.push(`${options.name}: ${label} failed: ${answer.error}`);
      items[label] = JSON.stringify({ error: answer.error });
      continue;
    }
    items[label] = normaliseMap(answer.map, options.userData, options.problems, `${options.name} ${label}`);
  }
  if (options.saves) {
    const names = await savesOf();
    if (names.length === 0) console.log("[esfmap] no .save in the saves folder: importRegionOwnership is skipped");
    for (const saveName of names.slice(0, 1)) {
      const answer = asObject(await loaded.call("importRegionOwnership", saveName));
      const { filePath: _filePath, ...rest } = answer;
      items[`save:${saveName}`] = JSON.stringify(rest);
    }
  }
  return items;
};

const digestOf = (items: Items) =>
  Object.fromEntries(
    Object.keys(items)
      .sort(byCodeUnit)
      .map((key) => [key, sha(items[key]).slice(0, 32)]),
  );

// -- comparison against the pristine TypeScript dumps ----------------------------------------------------------------

interface Diff {
  path: string;
  kind: "value" | "missing" | "extra" | "length" | "order" | "keyOrder";
  ts?: unknown;
  rust?: unknown;
}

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
    for (const key of keysB) if (!(key in a)) out.push({ path: `${at}.${key}`, kind: "extra", rust: b[key] });
    if (JSON.stringify(keysA.filter((key) => key in b)) !== JSON.stringify(keysB.filter((key) => key in a))) {
      out.push({ path: at, kind: "keyOrder" });
    }
    for (const key of keysA.filter((key) => key in b)) diffValues(a[key], b[key], `${at}.${key}`, out);
    return;
  }
  if (a !== b && JSON.stringify(a) !== JSON.stringify(b)) out.push({ path: at, kind: "value", ts: a, rust: b });
};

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
}
/** Text equality, else a field diff. Only a collation reorder of a list is accepted (docs/NATIVE.md). */
const compareItems = (scenario: string, oracle: Items, current: Items, buckets: Map<string, Bucket>) => {
  let compared = 0;
  let identical = 0;
  const add = (id: string, accepted: boolean, item: string, diff: Diff) => {
    const bucket = buckets.get(id) ?? { accepted, count: 0, scenarios: new Set<string>(), examples: [] };
    bucket.count++;
    bucket.scenarios.add(scenario);
    if (bucket.examples.length < 3)
      bucket.examples.push({ item, path: diff.path, kind: diff.kind, ts: diff.ts, rust: diff.rust });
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
    if (oracle[key] === current[key]) {
      identical++;
      continue;
    }
    const diffs: Diff[] = [];
    diffValues(JSON.parse(oracle[key]), JSON.parse(current[key]), "", diffs);
    for (const diff of diffs) {
      const accepted = diff.kind === "order";
      add(
        `${key.split(":")[0]}${diff.path
          .replace(/\[\d+\]/g, "[]")
          .split(".")
          .slice(0, 3)
          .join(".")}|${diff.kind}`,
        accepted,
        key,
        diff,
      );
    }
  }
  return { compared, identical };
};

const collect = () => {
  try {
    v8.setFlagsFromString("--expose-gc");
    (vm.runInNewContext("gc") as () => void)();
  } catch {
    // no gc available: the run just relies on the automatic one
  }
};

const SAVE_SCENARIOS = new Set(["vanilla", "all"]);
const SECOND_CAMPAIGN = "wh3_main_chaos";

describeFidelity(
  "The campaign map on real data (the app's getEsfMap against the frozen golden and the pristine dumps)",
  () => {
    it(
      "matches the golden (and the pristine dumps when given)",
      async () => {
        const log = (line: string) => console.log(`[esfmap] ${line}`);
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
        const wanted = env.WHMM_ESFMAP_SCENARIOS?.split(",");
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
          ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as { scenarios: Record<string, Record<string, string>> })
          : { scenarios: {} };
        const next: Record<string, Record<string, string>> = {};
        const buckets = new Map<string, Bucket>();
        const mismatches: string[] = [];
        const problems: string[] = [];
        const timings: Record<string, Record<string, number>> = {};
        let compared = 0;
        let identical = 0;
        for (const scenario of scenarios) {
          const dir = path.join(WORK_ROOT, `run-${scenario.oracle}`);
          fs.cpSync(template, dir, { recursive: true });
          const both = SAVE_SCENARIOS.has(scenario.oracle);
          const scenarioTimings: Record<string, number> = {};
          const cold = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, {
            campaigns: both ? [DEFAULT_CAMPAIGN, SECOND_CAMPAIGN] : [DEFAULT_CAMPAIGN],
            saves: both,
            problems,
            name: scenario.name,
            userData: dir,
            timings: scenarioTimings,
          });
          collect();
          if (DUMP_DIR) writeDump(DUMP_DIR, scenario.oracle, cold);
          next[scenario.name] = digestOf(cold);
          if (env.WHMM_ESFMAP_SKIP_WARM !== "1") {
            await settle(dir);
            const warm = await drive(await loadFresh(dir, allVanillaPackNames), scenario.mods, {
              campaigns: [DEFAULT_CAMPAIGN],
              saves: false,
              problems,
              name: `${scenario.name} (warm)`,
              userData: dir,
              timings: {},
            });
            // Whether the payload came from the caches does not change the answer.
            for (const [key, text] of Object.entries(warm)) {
              if (cold[key] !== text) mismatches.push(`${scenario.name}: ${key} differs on a cache hit`);
            }
            collect();
          }
          timings[scenario.name] = scenarioTimings;
          log(
            `${scenario.name}: ${Object.keys(cold).length} items, ${Object.entries(scenarioTimings)
              .map(([k, v]) => `${k} ${v} ms`)
              .join(", ")}`,
          );
          if (ORACLE_DIR) {
            const oracle = readDump(ORACLE_DIR, scenario.oracle);
            if (oracle) {
              const result = compareItems(scenario.name, oracle, cold, buckets);
              compared += result.compared;
              identical += result.identical;
            } else log(`${scenario.name}: no oracle dump`);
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
        }));
        if (ORACLE_DIR) {
          fs.writeFileSync(
            REPORT,
            JSON.stringify({ compared, identical, timings, problems, buckets: bucketList }, null, 2),
          );
          log(
            `report: ${REPORT} (${compared} comparisons, ${identical} identical, ${bucketList.length} buckets, ${bucketList.filter((b) => !b.accepted).length} unexpected)`,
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
