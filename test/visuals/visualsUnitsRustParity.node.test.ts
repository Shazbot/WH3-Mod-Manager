// Opt-in (WHMM_FIDELITY=1) end-to-end check of `getVisualsUnitsData` on real data (S3a). Read-only against the game and
// Workshop folders; every cache write goes to a temp userData folder. The handler runs in-process under a mocked
// `electron` (the S3-0 harness approach, test/profiling/featureBuilders.node.test.ts) and builds the unit list with
// the Rust `visuals_units` command. The result is compared with
//   * test/fixtures/visualsUnitsNativeGolden.json: sha256 of the normalised unit list of every scenario (the vanilla
//     game, each profiling mod alone, all of them), frozen from the Rust output once it matched the retired
//     TypeScript build (WHMM_UPDATE_GOLDEN=1 rewrites it), and
//   * with WHMM_VISUALS_ORACLE=<dir>, the dumps of the TypeScript build (`<scenario>.json`, scenarios `vanilla`,
//     `m00`..`mNN` for the profiling mods in order, `all`): every difference is reported (the report goes to
//     WHMM_VISUALS_REPORT, default %TEMP%/visuals-units-parity.json).
import * as fs from "node:fs";
import * as os from "node:os";
import { createHash } from "node:crypto";
import * as path from "node:path";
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
const ORACLE_DIR = env.WHMM_VISUALS_ORACLE;
const REPORT = env.WHMM_VISUALS_REPORT ?? path.join(os.tmpdir(), "visuals-units-parity.json");
const GOLDEN_PATH = path.resolve(__dirname, "../fixtures/visualsUnitsNativeGolden.json");
const WORK_ROOT = path.join(os.tmpdir(), `whmm-visuals-units-${process.pid}`);
const VANILLA_CACHE_FILES = [/^vanilla-db-cache-wh3\.bin$/, /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/];

type Unit = Record<string, unknown>;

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

/** Paths differ per machine and the spelling of the case; the origin pack is compared by lower cased file name. */
const normalise = (units: Unit[]): Unit[] =>
  units.map((unit) => ({ ...unit, originPackPath: path.basename(String(unit.originPackPath)).toLowerCase() }));
const digest = (units: Unit[]) =>
  createHash("sha256")
    .update(JSON.stringify(normalise(units)))
    .digest("hex");

interface Difference {
  kind: "onlyTypeScript" | "onlyRust" | "order" | "field";
  /** Present for the order differences that are NOT explained by non-ASCII names. */
  field?: string;
  count: number;
  examples: unknown[];
}

/** Every difference between two unit lists, grouped by kind and field. */
const compareUnits = (typescript: Unit[], rust: Unit[]): Difference[] => {
  const keyOf = (unit: Unit) => `${unit.unitKey as string}\u0000${unit.faction as string}`;
  const ts = normalise(typescript);
  const rs = normalise(rust);
  const tsByKey = new Map(ts.map((unit) => [keyOf(unit), unit]));
  const rustByKey = new Map(rs.map((unit) => [keyOf(unit), unit]));
  const differences = new Map<string, Difference>();
  const add = (id: string, difference: Omit<Difference, "count" | "examples">, example: unknown) => {
    const entry = differences.get(id) ?? { ...difference, count: 0, examples: [] };
    entry.count++;
    if (entry.examples.length < 3) entry.examples.push(example);
    differences.set(id, entry);
  };
  for (const [key, unit] of tsByKey) {
    const other = rustByKey.get(key);
    if (!other) {
      add("onlyTypeScript", { kind: "onlyTypeScript" }, key.replace("\u0000", " / "));
      continue;
    }
    for (const field of new Set([...Object.keys(unit), ...Object.keys(other)])) {
      if (JSON.stringify(unit[field]) !== JSON.stringify(other[field])) {
        add(
          `field:${field}`,
          { kind: "field", field },
          { unit: key.replace("\u0000", " / "), typescript: unit[field], rust: other[field] },
        );
      }
    }
    if (JSON.stringify(Object.keys(unit)) !== JSON.stringify(Object.keys(other))) {
      add(
        "field:<key order>",
        { kind: "field", field: "<key order>" },
        { unit: key.replace("\u0000", " / "), typescript: Object.keys(unit), rust: Object.keys(other) },
      );
    }
  }
  for (const key of rustByKey.keys()) {
    if (!tsByKey.has(key)) add("onlyRust", { kind: "onlyRust" }, key.replace("\u0000", " / "));
  }
  // Two units whose names are all ASCII compare the same under both collations, so their relative order must agree:
  // anything else in the order is not the intended non-ASCII collation difference.
  const isAscii = (unit: Unit) =>
    [unit.localizedName, unit.unitKey, unit.faction].every((v) => [...String(v)].every((ch) => ch.charCodeAt(0) < 128));
  const asciiTs = ts.filter(isAscii).map(keyOf);
  const asciiRust = rs.filter(isAscii).map(keyOf);
  asciiTs.forEach((key, i) => {
    if (key !== asciiRust[i])
      add("orderAsciiOnly", { kind: "order" }, { index: i, typescript: key, rust: asciiRust[i] });
  });
  const length = Math.min(ts.length, rs.length);
  for (let i = 0; i < length; i++) {
    if (keyOf(ts[i]) !== keyOf(rs[i]))
      add(
        "order",
        { kind: "order" },
        { index: i, typescript: keyOf(ts[i]).replace("\u0000", " / "), rust: keyOf(rs[i]).replace("\u0000", " / ") },
      );
  }
  return [...differences.values()];
};

describeFidelity("getVisualsUnitsData on real data (Rust visuals_units)", () => {
  it(
    "matches the golden (and the TypeScript dumps when given)",
    async () => {
      const log = (line: string) => console.log(`[visuals-units] ${line}`);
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
      const scenarios: Array<{ name: string; oracle: string; mods: Mod[] }> = [
        { name: "vanilla", oracle: "vanilla", mods: [] },
        ...allMods.map((mod, index) => ({
          name: path.basename(mod.path).toLowerCase(),
          oracle: `m${String(index).padStart(2, "0")}`,
          mods: [mod],
        })),
        { name: "all", oracle: "all", mods: allMods },
      ];
      const golden = fs.existsSync(GOLDEN_PATH)
        ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as {
            scenarios: Record<string, { count: number; sha256: string }>;
          })
        : { scenarios: {} };
      const next: Record<string, { count: number; sha256: string }> = {};
      const report: Record<string, Difference[]> = {};
      const mismatches: string[] = [];
      for (const scenario of scenarios) {
        const dir = path.join(WORK_ROOT, `run-${scenario.oracle}`);
        copyDir(template, dir);
        const loaded = await loadFresh(dir, allVanillaPackNames);
        loaded.appData.enabledMods = scenario.mods;
        const start = performance.now();
        const response = await loaded.call("getVisualsUnitsData", scenario.mods);
        const ms = Math.round(performance.now() - start);
        // The handler answers with a JSON string on success (the preload wrapper parses it).
        const parsed = typeof response === "string" ? JSON.parse(response) : response;
        if (!parsed?.success) throw new Error(`${scenario.name}: ${parsed?.error}`);
        const units = parsed.units as Unit[];
        next[scenario.name] = { count: units.length, sha256: digest(units) };
        log(`${scenario.name}: ${units.length} units in ${ms} ms`);
        if (ORACLE_DIR) {
          const typescript = JSON.parse(
            fs.readFileSync(path.join(ORACLE_DIR, `${scenario.oracle}.json`), "utf8"),
          ) as Unit[];
          report[scenario.name] = compareUnits(typescript, units);
          log(
            `${scenario.name}: ${report[scenario.name].length ? JSON.stringify(report[scenario.name].map((d) => `${d.kind}${d.field ? ":" + d.field : ""} x${d.count}`)) : "identical"}`,
          );
        }
        const expected = golden.scenarios[scenario.name];
        if (expected && (expected.sha256 !== next[scenario.name].sha256 || expected.count !== units.length)) {
          mismatches.push(scenario.name);
        }
        fs.rmSync(dir, { recursive: true, force: true });
      }
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      if (ORACLE_DIR) fs.writeFileSync(REPORT, JSON.stringify(report, null, 2));
      if (env.WHMM_UPDATE_GOLDEN === "1") {
        fs.writeFileSync(GOLDEN_PATH, `${JSON.stringify({ scenarios: next }, null, 2)}\n`);
        log(`golden written: ${Object.keys(next).length} scenarios`);
        return;
      }
      expect(Object.keys(golden.scenarios).length, "no golden: run once with WHMM_UPDATE_GOLDEN=1").toBeGreaterThan(0);
      expect(mismatches).toEqual([]);
    },
    3600 * 1000,
  );
});
