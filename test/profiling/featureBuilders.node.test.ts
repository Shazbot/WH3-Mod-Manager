// Opt-in profile of the S3 feature data builders (WHMM_PROFILE=1). Read-only against the game and Workshop folders;
// every cache write goes to a temp userData folder. The builders are closures inside `registerIpcMainListeners`, so
// the harness loads that module under a mocked `electron`, registers the listeners against a recording `ipcMain` and
// calls the same handlers the renderer does. Each timed run uses a fresh module graph (`vi.resetModules`) so no
// in-memory cache of an earlier run is visible.
//
// WHMM_PROFILE_FEATURES   comma list (default: all)         skills,tech,buildings,ancillaries,unitviewer,visuals,esfmap
// WHMM_PROFILE_SCENARIOS  comma list (default: all)         scratch,cold,warm,hot,toggle,togglelive
// WHMM_PROFILE_REPS       repeats per scenario (default 3)
// WHMM_PROFILE_SCRATCH_REPS  repeats of the from-scratch scenario (default 1)
// WHMM_PROFILE_TOGGLE     file name of the mod to leave out of the pre-built state (default ovn_araby.pack)
// WHMM_PROFILE_OUT        where to write the JSON results (default %TEMP%/whmm-s3-profile.json)
// WHMM_PROFILE_USERDATA   the real userData to copy vanilla caches from (default %APPDATA%/wh3mm)
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { monitorEventLoopDelay } from "node:perf_hooks";
import { describe, it, vi } from "vitest";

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
const enabled = env.WHMM_PROFILE === "1";
const describeProfile = enabled ? describe : describe.skip;

const ALL_FEATURES = ["skills", "tech", "buildings", "ancillaries", "unitviewer", "visuals", "esfmap"] as const;
type Feature = (typeof ALL_FEATURES)[number];
const ALL_SCENARIOS = ["scratch", "cold", "warm", "hot", "toggle", "togglelive"] as const;
type Scenario = (typeof ALL_SCENARIOS)[number];

const list = (value: string | undefined, all: readonly string[]) =>
  value ? value.split(",").map((item) => item.trim()) : [...all];
const features = list(env.WHMM_PROFILE_FEATURES, ALL_FEATURES) as Feature[];
const scenarios = list(env.WHMM_PROFILE_SCENARIOS, ALL_SCENARIOS) as Scenario[];
const REPS = Number(env.WHMM_PROFILE_REPS ?? 3);
const SCRATCH_REPS = Number(env.WHMM_PROFILE_SCRATCH_REPS ?? 1);
const TOGGLE_MOD = (env.WHMM_PROFILE_TOGGLE ?? "ovn_araby.pack").toLowerCase();
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const OUT = env.WHMM_PROFILE_OUT ?? path.join(os.tmpdir(), "whmm-s3-profile.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-s3-profile-${process.pid}`);

/** The vanilla caches that exist for every user once the app has run (feature caches are never copied). */
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

interface RunResult {
  ms: number;
  /** Sum of event-loop stalls above 10 ms while the run was in flight (main-thread time that blocked the UI). */
  blockedMs: number;
  maxStallMs: number;
  peakHeapMb: number;
  peakRssMb: number;
  jsonBytes: number;
  detail?: Record<string, number | string>;
}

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

const dirBytes = (dir: string): number => {
  let total = 0;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    try {
      total += entry.isDirectory() ? dirBytes(full) : fs.statSync(full).size;
    } catch {
      // A temp file renamed away while listing.
    }
  }
  return total;
};
/** Background cache writes finish after the handler returns; wait until the folder stops changing (untimed). */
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
const copyDir = (from: string, to: string) => fs.cpSync(from, to, { recursive: true });
const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const mid = sorted.length >> 1;
  return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
};

interface Loaded {
  call: (channel: string, ...args: unknown[]) => Promise<any>;
  send: (channel: string, ...args: unknown[]) => void;
  sent: { channel: string; bytes: number }[];
  appData: any;
  /** Drops this run's models and readers: a backend of an earlier module graph stays reachable for the whole process. */
  release: () => Promise<void>;
}

/** A fresh module graph with the listeners registered, as at app start but with no feature data built. */
const loadFresh = async (userData: string, allVanillaPackNames: string[]): Promise<Loaded> => {
  state.userData = userData;
  state.handlers.clear();
  state.listeners.clear();
  vi.resetModules();
  const { default: appData } = await import("../../src/appData");
  const { registerIpcMainListeners } = await import("../../src/ipcMainListeners");
  // The app loads the schema at startup, not when a tab opens, so it is outside every timed region.
  await (await import("../../src/schema")).initializeAllSchemaForGame("wh3");
  const dataFolder = path.join(GAME_DIR, "data");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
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
  registerIpcMainListeners(mainWindow as never, false);
  const event = { sender: webContents, reply: () => undefined };
  return {
    appData,
    sent,
    release: async () => {
      const { getMainBackend } = await import("../../src/backend/main");
      getMainBackend().releaseMemory?.();
    },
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

const jsonSize = (value: unknown) => {
  try {
    return JSON.stringify(value)?.length ?? 0;
  } catch {
    return -1;
  }
};

/** Times one async action with event-loop stall and memory sampling. */
const measure = async (action: () => Promise<{ json: number; detail?: RunResult["detail"] }>): Promise<RunResult> => {
  const delay = monitorEventLoopDelay({ resolution: 5 });
  let peakHeap = 0;
  let peakRss = 0;
  const sample = () => {
    const usage = process.memoryUsage();
    peakHeap = Math.max(peakHeap, usage.heapUsed);
    peakRss = Math.max(peakRss, usage.rss);
  };
  // A stall is a timer that fires late: the gap beyond its period is time the main thread was busy.
  let blocked = 0;
  let maxStall = 0;
  let last = performance.now();
  const timer = setInterval(() => {
    const now = performance.now();
    const stall = now - last - 5;
    if (stall > 10) {
      blocked += stall;
      maxStall = Math.max(maxStall, stall);
    }
    last = now;
    sample();
  }, 5);
  global.gc?.();
  sample();
  delay.enable();
  const start = performance.now();
  let result: { json: number; detail?: RunResult["detail"] };
  try {
    result = await action();
  } finally {
    clearInterval(timer);
    delay.disable();
  }
  const ms = performance.now() - start;
  sample();
  return {
    ms: Math.round(ms),
    blockedMs: Math.round(blocked),
    maxStallMs: Math.round(maxStall),
    peakHeapMb: Math.round(peakHeap / 1048576),
    peakRssMb: Math.round(peakRss / 1048576),
    jsonBytes: result.json,
    detail: result.detail,
  };
};

type Driver = (loaded: Loaded, mods: Mod[]) => Promise<{ json: number; detail?: RunResult["detail"] }>;

const waitFor = async (condition: () => boolean, label: string, timeoutMs = 600_000) => {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > timeoutMs) throw new Error(`timed out waiting for ${label}`);
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
};

const fail = (channel: string, response: any) => {
  if (response && response.success === false) throw new Error(`${channel} failed: ${response.error}`);
};

/** One driver per feature: the IPC calls the renderer makes to show that feature, in order. */
const drivers: Record<Feature, Driver> = {
  async skills(loaded, mods) {
    // The Skills window asks the main process to build the data, then for one tree.
    const before = loaded.appData.lastSkillsDataSignature;
    loaded.send("requestSkillsData", mods);
    // A repeat call in the same process only re-sends the selected tree, so the signature does not change.
    if (before === undefined) {
      await waitFor(() => !!loaded.appData.skillsData && !!loaded.appData.lastSkillsDataSignature, "skills data");
    } else {
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    // Since S3b-1 the model lives in the Rust backend and the answers are JSON text; the TypeScript build kept the
    // whole model in `appData.skillsData` and answered objects. Both shapes are read here.
    const data = loaded.appData.skillsData;
    const firstSubtype = data.defaultSubtype ?? Object.keys(data.subtypesToSet)[0];
    const treeAnswer = await loaded.call("prefetchSkillsForSubtype", firstSubtype, data.defaultIndex ?? 0);
    const tree = typeof treeAnswer === "string" ? JSON.parse(treeAnswer) : treeAnswer;
    const treeBytes = typeof treeAnswer === "string" ? treeAnswer.length : jsonSize(treeAnswer);
    return {
      json: treeBytes,
      detail: {
        subtypes: tree.subtypes.length,
        sets: tree.subtypeAndSets.length,
        skills: tree.currentSkills.length,
        icons: Object.keys(tree.icons).length,
        firstTreeJsonBytes: treeBytes,
        sentBytes: loaded.sent.reduce((sum, message) => sum + message.bytes, 0),
      },
    };
  },
  async tech(loaded, mods) {
    loaded.appData.enabledMods = mods;
    // Since S3b-2 the answers are the backend's JSON text and the three catalogs have their own request, fetched once
    // per model; the TypeScript build answered objects with the catalogs inside every tree.
    const textSize = (answer: unknown) => (typeof answer === "string" ? answer.length : jsonSize(answer));
    const setsAnswer = await loaded.call("getTechnologyNodeSets");
    const sets = (typeof setsAnswer === "string" ? JSON.parse(setsAnswer) : setsAnswer) as { key: string }[];
    const start = performance.now();
    let total = 0;
    let largest = 0;
    // A tree's JSON can reach tens of MB, so only the first few sets are built (all of them took minutes).
    const sampled = sets.slice(0, Number(env.WHMM_PROFILE_TECH_SETS ?? 3));
    for (const set of sampled) {
      const size = textSize(await loaded.call("getTechnologyTree", set.key));
      total += size;
      largest = Math.max(largest, size);
    }
    const treesMs = Math.round(performance.now() - start);
    let catalogBytes = 0;
    let catalogMs = 0;
    if (state.handlers.has("getTechnologyCatalog")) {
      const catalogStart = performance.now();
      catalogBytes = textSize(await loaded.call("getTechnologyCatalog"));
      catalogMs = Math.round(performance.now() - catalogStart);
    }
    return {
      json: textSize(setsAnswer) + total + catalogBytes,
      detail: {
        sets: sets.length,
        setsSampled: sampled.length,
        setsJsonBytes: textSize(setsAnswer),
        treesJsonBytes: total,
        largestTreeJsonBytes: largest,
        allTreesMs: treesMs,
        perTreeMs: sampled.length ? Math.round(treesMs / sampled.length) : 0,
        catalogJsonBytes: catalogBytes,
        catalogMs,
      },
    };
  },
  async buildings(loaded, mods) {
    // Since S3d-2 the catalog is the JSON text of the response (parsed by the preload in the app) and the region view
    // carries no catalog (the TypeScript's did). Both shapes are read here.
    const rawCatalog = await loaded.call("getBuildingsCatalog", mods);
    const catalog = typeof rawCatalog === "string" ? JSON.parse(rawCatalog) : rawCatalog;
    fail("getBuildingsCatalog", catalog);
    const region = catalog.catalog.regions[0];
    const campaign = catalog.catalog.campaigns[0];
    const view = await loaded.call("getBuildingsRegionView", mods, {
      campaign: campaign?.key ?? campaign?.campaign ?? "",
      region: region?.key ?? region?.region ?? "",
    });
    const catalogSize = typeof rawCatalog === "string" ? rawCatalog.length : jsonSize(rawCatalog);
    return {
      json: catalogSize + jsonSize(view),
      detail: {
        catalogJsonBytes: catalogSize,
        regionViewJsonBytes: jsonSize(view),
        viewOk: String(view?.success),
      },
    };
  },
  async ancillaries(loaded, mods) {
    // Since S3d-1 the catalog is the JSON text of the response (parsed by the preload in the app) and the detail
    // carries no catalog (the TypeScript's detail did).
    const rawCatalog = await loaded.call("getAncillariesCatalog", mods);
    const catalog = typeof rawCatalog === "string" ? JSON.parse(rawCatalog) : rawCatalog;
    fail("getAncillariesCatalog", catalog);
    const first = catalog.catalog.ancillaries?.[0];
    const detail = first ? await loaded.call("getAncillariesDetail", mods, first.key) : undefined;
    const catalogSize = typeof rawCatalog === "string" ? rawCatalog.length : jsonSize(rawCatalog);
    return {
      json: catalogSize + jsonSize(detail),
      detail: {
        catalogJsonBytes: catalogSize,
        detailJsonBytes: jsonSize(detail),
        detailOk: String(detail?.success),
      },
    };
  },
  async unitviewer(loaded, mods) {
    loaded.appData.enabledMods = mods;
    // Since S3c the catalog and the part list are the JSON text of the response (parsed by the preload in the app).
    const rawCatalog = await loaded.call("getUnitViewerCatalog", mods);
    const catalog = typeof rawCatalog === "string" ? JSON.parse(rawCatalog) : rawCatalog;
    fail("getUnitViewerCatalog", catalog);
    const firstGroup = catalog.groups?.[0];
    const unitKey: string | undefined = firstGroup?.units?.[0]?.key ?? firstGroup?.units?.[0]?.unitKey;
    const details = unitKey ? await loaded.call("getUnitViewerDetails", catalog.sessionId, unitKey) : undefined;
    const parts = await loaded.call("getVisualsUnitParts", mods);
    const partsSize = typeof parts === "string" ? parts.length : jsonSize(parts);
    const catalogSize = typeof rawCatalog === "string" ? rawCatalog.length : jsonSize(rawCatalog);
    return {
      json: catalogSize + jsonSize(details) + partsSize,
      detail: {
        catalogJsonBytes: catalogSize,
        detailsJsonBytes: jsonSize(details),
        partsJsonBytes: partsSize,
        detailsOk: String(details?.success),
      },
    };
  },
  async visuals(loaded, mods) {
    loaded.appData.enabledMods = mods;
    const result = await loaded.call("getVisualsUnitsData", mods);
    // Since S3a a success is the JSON text of the response (the preload wrapper parses it in the renderer), so it is
    // measured as it leaves the handler: parsing is not part of the main process's cost.
    if (typeof result === "string") {
      if (!result.startsWith('{"success":true')) throw new Error(`getVisualsUnitsData failed: ${result.slice(0, 200)}`);
      return { json: result.length, detail: { keys: "string" } };
    }
    fail("getVisualsUnitsData", result);
    return { json: jsonSize(result), detail: { keys: Object.keys(result ?? {}).join("|") } };
  },
  async esfmap(loaded, mods) {
    loaded.appData.enabledMods = mods;
    const result = await loaded.call("getEsfMap", mods);
    // Since S3e a success is the JSON text of the response (the preload wrapper parses it in the renderer).
    if (typeof result === "string") {
      if (!result.startsWith('{"success":true')) throw new Error(`getEsfMap failed: ${result.slice(0, 200)}`);
      return { json: result.length };
    }
    fail("getEsfMap", result);
    return { json: jsonSize(result) };
  },
};

describeProfile("S3 feature builders profile", () => {
  it(
    "profiles every feature builder",
    async () => {
      const log = (line: string) => console.log(`[s3-profile] ${line}`);
      const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(log);
      const allMods = modPaths.map((modPath, index) => makeMod(modPath, index));
      const toggledOut = allMods.find((mod) => path.basename(mod.path).toLowerCase() === TOGGLE_MOD);
      const baseMods = toggledOut ? allMods.filter((mod) => mod !== toggledOut) : allMods;
      log(`mods: ${allMods.length}, toggle mod: ${toggledOut ? path.basename(toggledOut.path) : "none"}`);

      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      fs.mkdirSync(WORK_ROOT, { recursive: true });
      // The vanilla caches, copied from the real userData (never written there), plus the vanilla DB cache which
      // the app builds lazily and a user's folder may not hold yet: it is built once here, into the template.
      const template = path.join(WORK_ROOT, "template");
      fs.mkdirSync(template);
      for (const name of fs.readdirSync(REAL_USER_DATA)) {
        if (VANILLA_CACHE_FILES.some((pattern) => pattern.test(name))) {
          fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(template, name));
        }
      }
      if (!fs.existsSync(path.join(template, "vanilla-db-cache-wh3.bin"))) {
        const priming = await loadFresh(template, allVanillaPackNames);
        const start = performance.now();
        const { getVanillaDbCacheReader } = await import("../../src/vanillaDbCache/store");
        await getVanillaDbCacheReader();
        log(`primed the vanilla DB cache into the template in ${Math.round(performance.now() - start)} ms`);
        void priming;
      }
      log(`template: ${fs.readdirSync(template).join(", ")}`);

      const results: Record<string, Record<string, RunResult[]>> = {};
      const record = (feature: Feature, scenario: Scenario, result: RunResult) => {
        ((results[feature] ??= {})[scenario] ??= []).push(result);
        log(
          `${feature}/${scenario}: ${result.ms} ms (blocked ${result.blockedMs}, max stall ${result.maxStallMs}, heap ${result.peakHeapMb} MB, json ${result.jsonBytes})`,
        );
        fs.writeFileSync(OUT, JSON.stringify(results, null, 2));
      };

      let counter = 0;
      const freshDir = (from: string | undefined) => {
        const dir = path.join(WORK_ROOT, `run-${counter++}`);
        if (from) copyDir(from, dir);
        else fs.mkdirSync(dir);
        return dir;
      };
      const timedRun = async (feature: Feature, dir: string, mods: Mod[], repeatInSameProcess = 0) => {
        const loaded = await loadFresh(dir, allVanillaPackNames);
        const first = await measure(() => drivers[feature](loaded, mods));
        const hot: RunResult[] = [];
        for (let i = 0; i < repeatInSameProcess; i++) hot.push(await measure(() => drivers[feature](loaded, mods)));
        await settle(dir);
        await loaded.release();
        return { first, hot };
      };

      for (const feature of features) {
        log(`=== ${feature}`);
        try {
          let warmSource: string | undefined;
          if (scenarios.includes("scratch")) {
            for (let i = 0; i < SCRATCH_REPS; i++) {
              const dir = freshDir(undefined);
              record(feature, "scratch", (await timedRun(feature, dir, allMods)).first);
              fs.rmSync(dir, { recursive: true, force: true });
            }
          }
          if (scenarios.includes("cold") || scenarios.includes("warm") || scenarios.includes("hot")) {
            for (let i = 0; i < REPS; i++) {
              const dir = freshDir(template);
              const { first } = await timedRun(feature, dir, allMods);
              if (scenarios.includes("cold")) record(feature, "cold", first);
              if (i === 0) warmSource = dir;
              else fs.rmSync(dir, { recursive: true, force: true });
            }
          }
          if (warmSource && (scenarios.includes("warm") || scenarios.includes("hot"))) {
            for (let i = 0; i < REPS; i++) {
              const dir = freshDir(warmSource);
              const { first, hot } = await timedRun(feature, dir, allMods, scenarios.includes("hot") ? 1 : 0);
              if (scenarios.includes("warm")) record(feature, "warm", first);
              if (hot[0]) record(feature, "hot", hot[0]);
              fs.rmSync(dir, { recursive: true, force: true });
            }
          }
          if ((scenarios.includes("toggle") || scenarios.includes("togglelive")) && toggledOut) {
            // Populate with every mod but one, then enable that one.
            const populated = freshDir(template);
            await timedRun(feature, populated, baseMods);
            for (let i = 0; i < REPS; i++) {
              const dir = freshDir(populated);
              if (scenarios.includes("toggle"))
                record(feature, "toggle", (await timedRun(feature, dir, allMods)).first);
              fs.rmSync(dir, { recursive: true, force: true });
            }
            // The toggle inside a running app: the process already built the model for the other mods.
            for (let i = 0; scenarios.includes("togglelive") && i < REPS; i++) {
              const dir = freshDir(populated);
              const loaded = await loadFresh(dir, allVanillaPackNames);
              await drivers[feature](loaded, baseMods);
              record(feature, "togglelive", await measure(() => drivers[feature](loaded, allMods)));
              await settle(dir);
              await loaded.release();
              fs.rmSync(dir, { recursive: true, force: true });
            }
            fs.rmSync(populated, { recursive: true, force: true });
          }
          if (warmSource) fs.rmSync(warmSource, { recursive: true, force: true });
        } catch (error) {
          log(`${feature} FAILED: ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`);
          ((results[feature] ??= {}).error ??= []).push({ message: String(error) } as never);
          fs.writeFileSync(OUT, JSON.stringify(results, null, 2));
        }
      }

      const summary = Object.entries(results).flatMap(([feature, byScenario]) =>
        Object.entries(byScenario)
          .filter(([scenario]) => scenario !== "error")
          .map(([scenario, runs]) => {
            const ms = runs.map((run) => run.ms);
            return `${feature}\t${scenario}\tmin ${Math.min(...ms)}\tmedian ${median(ms)}\tn=${ms.length}`;
          }),
      );
      log(`summary\n${summary.join("\n")}`);
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
    },
    6 * 3600 * 1000,
  );
});
