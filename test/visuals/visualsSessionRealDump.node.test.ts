// S17-0: the real-data dump harness of the Visuals session (opt-in: WHMM_FIDELITY=1). Runs today's TypeScript handlers
// over the vanilla game and the 14 profiling mods and writes JSON lines (one canonical-JSON sha256 per item, full data
// where small) to WHMM_VS_DUMP_DIR. The first run is the TS oracle; S17-3 runs the same harness against the Rust path
// and compares the dumps with test/helpers/visualsSessionCompare.ts (`compareDumps`).
//
//   WHMM_FIDELITY=1          enables the harness
//   WHMM_VS_DUMP_DIR         output folder (required; all writes go there and to the temp folder below)
//   WHMM_VS_SCENARIOS        optional comma list of file-list scenarios: vanilla, all, or a mod file name
//                            (default: vanilla, each of the profiling mods alone, all). The other sections run
//                            only when `vanilla` / `all` are selected.
//   WHMM_VS_SECTIONS         optional comma list: filelists,resolve,catalogs,closures,extract,anim,masks,dds,packsdata
//   WHMM_PROFILE_USERDATA    the real userData the vanilla caches are copied from (default %APPDATA%/wh3mm); read only
//   WHMM_PROFILE_MODS        `;`-separated mod packs (default: the 14 profiling mods)
// Read only: the game folder, the Workshop and the real userData. Extract trees and per-run userData copies go to a
// temp folder and are deleted after hashing.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { createHash } from "node:crypto";
import { describe, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import {
  candidatesOf,
  completeRequest,
  isContested,
  resolveIn,
  tsOrder,
  type ModelPack,
  type ResolveOptions,
} from "../helpers/visualsSessionCompare";
import {
  canonicalJson,
  canonicalSha,
  decodePngRgba,
  hashTree,
  loadFresh,
  makeMod,
  parseAnswer,
  sha256,
  type DriverState,
  type Loaded,
  type Mod,
} from "../helpers/visualsSessionDriver";
import { readPackIndex, readPayload, type CorePackEntry } from "../../src/packCore";
import { sortByNameAndLoadOrder } from "../../src/modSortingHelpers";
import { inspectDdsLayout } from "../../src/utility/ddsLayout";
import { normalizeAssetPath } from "../../src/assetUrls";
import { normalizePackFilePath, normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";
import { buildVariantMeshCatalog } from "../../src/visuals/variantMesh";
import {
  collectVisualDependencyClosure,
  getSupportedVisualDependencyExtension,
  getSupportedVisualReferences,
  getVisualMaterialFactionTextures,
} from "../../src/visuals/dependencies";
import { extractBinAnimClipPaths, pickBinStandingEntry } from "../../src/visuals/twAnimBin";
import { parseTwAnimSkeleton } from "../../src/visuals/twAnimSkeleton";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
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
    protocol: {
      handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response> | Response) => {
        state.protocolHandler = fn;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});

// test/setup/node.ts stubs this module for every test; the handlers need the real one.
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
const describeDump = enabled ? describe : describe.skip;
const driverState = state as DriverState;

const csv = (value: string | undefined) => (value ? value.split(",").map((item) => item.trim()) : undefined);
const SCENARIO_FILTER = csv(env.WHMM_VS_SCENARIOS);
const SECTION_FILTER = csv(env.WHMM_VS_SECTIONS);
const wantSection = (name: string) => !SECTION_FILTER || SECTION_FILTER.includes(name);
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const WORK_ROOT = path.join(os.tmpdir(), "s17-0", `real-${process.pid}`);

/** The vanilla caches that exist for every user once the app has run (feature caches are never copied). */
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

// ---- the dump files ---------------------------------------------------------------------------------------------------
class Dump {
  readonly timings: Record<string, number> = {};
  readonly counts: Record<string, number> = {};
  constructor(readonly dir: string) {
    fs.mkdirSync(dir, { recursive: true });
  }
  write(file: string, record: Record<string, unknown>) {
    fs.appendFileSync(path.join(this.dir, `${file}.jsonl`), `${JSON.stringify(record)}\n`);
    this.counts[file] = (this.counts[file] ?? 0) + 1;
  }
  async time<T>(label: string, action: () => Promise<T>): Promise<T> {
    const start = performance.now();
    try {
      return await action();
    } finally {
      this.timings[label] = Math.round(performance.now() - start);
      console.log(`[s17-0] ${label}: ${this.timings[label]} ms`);
    }
  }
}

// ---- pack model --------------------------------------------------------------------------------------------------------
const VISUALS_NAME = /\.(xml\.material|variantmeshdefinition|wsmodel|rigid_model_v2|dds)$/i;
const UV_NAME = /\.(xml\.material|variantmeshdefinition|wsmodel|bin|anim)$/i;

interface Idx {
  packPath: string;
  names: string[];
  exact: Set<string>;
  byKey: Map<string, string>;
  entries: Map<string, CorePackEntry>;
  find: (target: string) => string | undefined;
}
const indexCaches = new Map<string, Map<string, Idx>>();
const loadIdx = (cacheName: string, packPath: string, filter: RegExp): Idx => {
  const cache = indexCaches.get(cacheName) ?? new Map<string, Idx>();
  indexCaches.set(cacheName, cache);
  const cached = cache.get(packPath);
  if (cached) return cached;
  const pack = readPackIndex(packPath, { game: "wh3" });
  const names: string[] = [];
  const exact = new Set<string>();
  const byKey = new Map<string, string>();
  const entries = new Map<string, CorePackEntry>();
  for (const entry of pack.entries) {
    if (!filter.test(entry.name)) continue;
    names.push(entry.name);
    exact.add(entry.name);
    if (!entries.has(entry.name)) entries.set(entry.name, entry);
    const key = normalizePackFilePathKey(entry.name);
    if (!byKey.has(key)) byKey.set(key, entry.name);
  }
  const idx: Idx = {
    packPath,
    names,
    exact,
    byKey,
    entries,
    find: (target) => (exact.has(target) ? target : byKey.get(normalizePackFilePathKey(target))),
  };
  cache.set(packPath, idx);
  return idx;
};
const toModel = (idx: Idx, isMod: boolean): ModelPack => ({
  packPath: idx.packPath,
  isMod,
  names: idx.names,
  find: idx.find,
});

const collator = new Intl.Collator("en");
const decodeText = (buffer: Buffer): string => {
  if (buffer.length >= 2 && buffer.subarray(0, 2).toString("hex") === "fffe")
    return buffer.subarray(2).toString("utf16le");
  if (buffer.length >= 3 && buffer.subarray(0, 3).toString("hex") === "efbbbf")
    return buffer.subarray(3).toString("utf8");
  return buffer.toString("utf8");
};

interface Setup {
  dataFolder: string;
  allVanillaPackNames: string[];
  mods: Mod[];
}

/** The Visuals session's pack list (low to high priority), exactly as `getVisualsUnitsData` builds it. */
const visualsPackList = (setup: Setup, mods: Mod[]): ModelPack[] => {
  const variants = setup.allVanillaPackNames
    .filter((name) => name.toLowerCase().startsWith("variants"))
    .map((name) => path.join(setup.dataFolder, name))
    .filter((packPath) => fs.existsSync(packPath))
    .toSorted((first, second) => collator.compare(path.basename(first), path.basename(second)));
  const dataPack = path.join(setup.dataFolder, "data.pack");
  const sorted = sortByNameAndLoadOrder(mods).map((mod) => mod.path);
  return [
    ...variants.map((packPath) => toModel(loadIdx("visuals", packPath, VISUALS_NAME), false)),
    ...(fs.existsSync(dataPack) ? [toModel(loadIdx("visuals", dataPack, VISUALS_NAME), false)] : []),
    ...sorted.map((packPath) => toModel(loadIdx("visuals", packPath, VISUALS_NAME), true)),
  ];
};

/** The Unit Viewer helpers' order, highest priority first: the first sorted mod, ..., then the vanilla packs backwards. */
const uvPackOrder = (setup: Setup, mods: Mod[]): ModelPack[] => {
  const vanilla = setup.allVanillaPackNames
    .filter((name) => !/^(audio_|movies|terrain|tile)/.test(name))
    .map((name) => path.join(setup.dataFolder, name))
    .filter((packPath) => fs.existsSync(packPath));
  const sorted = sortByNameAndLoadOrder(mods).map((mod) => mod.path);
  return [
    ...sorted.map((packPath) => toModel(loadIdx("uv", packPath, UV_NAME), true)),
    ...vanilla.toReversed().map((packPath) => toModel(loadIdx("uv", packPath, UV_NAME), false)),
  ];
};

const payloadTexts = new Map<string, string | undefined>();
const readTextAt = async (cacheName: string, packPath: string, name: string): Promise<string | undefined> => {
  const key = `${packPath}|${name}`;
  if (payloadTexts.has(key)) return payloadTexts.get(key);
  const entry = indexCaches.get(cacheName)?.get(packPath)?.entries.get(name);
  let text: string | undefined;
  if (entry) {
    try {
      text = decodeText(await readPayload({ path: packPath, game: "wh3" }, entry));
    } catch {
      text = undefined;
    }
  }
  payloadTexts.set(key, text);
  return text;
};

// ---- the run ------------------------------------------------------------------------------------------------------------
const pick = <T>(items: T[], count: number): T[] => {
  if (items.length <= count) return items;
  return Array.from({ length: count }, (_, index) => items[Math.floor((index * items.length) / count)]);
};

const uvMaskPath = (url: string) => decodeURIComponent(url.split("/").pop() ?? "");

/** The mask-binding walk of `getUnitPainterFactionMaskBindings`, over an in-memory reader. */
const maskBindings = async (root: string, read: (requested: string) => Promise<string | undefined>) => {
  const rootPath = normalizePackFilePath(root || "");
  const bindings: Array<{ baseColourSourcePath: string; baseColourPreviewFileNames: string[]; maskPath: string }> = [];
  if (!rootPath) return bindings;
  const queue = [rootPath];
  const seen = new Set<string>();
  const bindingKeys = new Set<string>();
  while (queue.length > 0) {
    const requestedPath = queue.shift()!;
    const key = normalizePackFilePathKey(requestedPath);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    const extension = getSupportedVisualDependencyExtension(requestedPath);
    if (extension !== "variantmeshdefinition" && extension !== "wsmodel" && extension !== "xml.material") continue;
    const text = await read(requestedPath);
    if (!text) continue;
    if (extension === "xml.material") {
      const textures = getVisualMaterialFactionTextures(text);
      if (textures?.baseColourPath && textures.maskPath) {
        const basePath = textures.baseColourPath;
        const bindingKey = `${normalizePackFilePathKey(basePath)}\0${normalizePackFilePathKey(textures.maskPath)}`;
        if (!bindingKeys.has(bindingKey)) {
          bindingKeys.add(bindingKey);
          const normalizedBasePath = basePath.replaceAll("\\", "/").trim().toLowerCase();
          const stem =
            basePath
              .split(/[\\/]/)
              .pop()
              ?.replace(/\.[^.]+$/, "") || "texture";
          const cacheKey = `${normalizedBasePath}|default|False|ktx2|srgb=True`;
          const hash = createHash("sha256").update(`${normalizedBasePath}|${cacheKey}`).digest("hex").slice(0, 10);
          bindings.push({
            baseColourSourcePath: basePath,
            baseColourPreviewFileNames: [`${stem}_${hash}.ktx2`, `${stem}.ktx2`],
            maskPath: normalizeAssetPath(textures.maskPath),
          });
        }
      }
    }
    for (const reference of getSupportedVisualReferences(text)) {
      const referenceExtension = getSupportedVisualDependencyExtension(reference);
      if (
        referenceExtension === "variantmeshdefinition" ||
        referenceExtension === "wsmodel" ||
        referenceExtension === "xml.material"
      ) {
        queue.push(reference);
      }
    }
  }
  return bindings;
};

describeDump("Visuals session real-data dump (TypeScript oracle)", () => {
  it(
    "dumps the Visuals session behaviour over the game and the profiling mods",
    async () => {
      const dumpDir = env.WHMM_VS_DUMP_DIR;
      if (!dumpDir) throw new Error("WHMM_VS_DUMP_DIR is required");
      const dump = new Dump(dumpDir);
      const log = (line: string) => console.log(`[s17-0] ${line}`);
      const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(log);
      const dataFolder = path.join(GAME_DIR, "data");
      const allMods = modPaths.map((modPath) => makeMod(modPath));
      const setup: Setup = { dataFolder, allVanillaPackNames, mods: allMods };
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
      fs.mkdirSync(WORK_ROOT, { recursive: true });

      // The vanilla caches, copied from the real userData (never written there); the vanilla DB cache is primed once
      // into the template when the user's folder does not hold it yet (untimed).
      const template = path.join(WORK_ROOT, "template");
      fs.mkdirSync(template);
      if (fs.existsSync(REAL_USER_DATA)) {
        for (const name of fs.readdirSync(REAL_USER_DATA)) {
          if (VANILLA_CACHE_FILES.some((pattern) => pattern.test(name))) {
            fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(template, name));
          }
        }
      }
      const open = (userData: string) => loadFresh(driverState, { userData, allVanillaPackNames, dataFolder });
      if (!fs.existsSync(path.join(template, "vanilla-db-cache-wh3.bin"))) {
        await open(template);
        const { getVanillaDbCacheReader } = await import("../../src/vanillaDbCache/store");
        await getVanillaDbCacheReader();
        log("primed the vanilla DB cache into the template");
      }
      let userDataCounter = 0;
      const freshUserData = (from: string) => {
        const dir = path.join(WORK_ROOT, `ud-${userDataCounter++}`);
        fs.cpSync(from, dir, { recursive: true });
        return dir;
      };

      // ---- scenarios
      const scenarios: Array<{ id: string; mods: Mod[] }> = [
        { id: "vanilla", mods: [] },
        ...allMods.map((mod) => ({ id: `mod:${mod.name}`, mods: [mod] })),
        { id: "all", mods: allMods },
      ];
      const selected = scenarios.filter(
        (scenario) =>
          !SCENARIO_FILTER ||
          SCENARIO_FILTER.includes(scenario.id) ||
          SCENARIO_FILTER.includes(scenario.id.replace(/^mod:/, "")),
      );
      const kept: Record<string, { loaded: Loaded; sessionId: string }> = {};

      // ---- 2. appData.packsData before and after a session's work
      const snapshot = (loaded: Loaded) =>
        (loaded.appData.packsData as Array<{ path: string; packedFiles: unknown[]; readTables: unknown }>)
          .map((pack) => ({
            path: pack.path,
            files: pack.packedFiles.length,
            readTables: Array.isArray(pack.readTables) ? pack.readTables.length : String(pack.readTables),
          }))
          .toSorted((first, second) => (first.path < second.path ? -1 : 1));

      const listAll = async (loaded: Loaded, sessionId: string) => {
        const results: Array<{ path: string; ext: string }> = [];
        for (let offset = 0; ; offset += 1000) {
          const page = await loaded.call("searchVisualsFiles", sessionId, "", offset, 1000);
          if (!page.success) throw new Error(`file list failed: ${page.error}`);
          results.push(...page.results);
          if (results.length >= page.total || page.results.length === 0) return results;
        }
      };

      // ---- 1. file lists, cold and warm
      // The `vanilla` and `all` sessions stay open for the later sections, even when the file lists are not requested.
      if (!wantSection("filelists")) {
        for (const scenario of selected.filter((item) => item.id === "vanilla" || item.id === "all")) {
          const loaded = await open(freshUserData(template));
          loaded.appData.enabledMods = scenario.mods;
          const answer = parseAnswer(await loaded.call("getVisualsUnitsData", scenario.mods));
          if (!answer.success) throw new Error(`${scenario.id}: open failed: ${answer.error}`);
          kept[scenario.id] = { loaded, sessionId: answer.sessionId };
        }
      }
      if (wantSection("filelists")) {
        for (const scenario of selected) {
          const userData = freshUserData(template);
          const loaded = await open(userData);
          loaded.appData.enabledMods = scenario.mods;
          let cold: Array<{ path: string; ext: string }> = [];
          let sessionId = "";
          const packsBefore = snapshot(loaded);
          const coldMs = await (async () => {
            const start = performance.now();
            const answer = parseAnswer(await loaded.call("getVisualsUnitsData", scenario.mods));
            if (!answer.success) throw new Error(`${scenario.id}: open failed: ${answer.error}`);
            sessionId = answer.sessionId;
            cold = await listAll(loaded, sessionId);
            return Math.round(performance.now() - start);
          })();
          if (scenario.id === "all") {
            // appData.packsData before the session, and after opening it and listing its files (appendPacksData's effect)
            const packsAfter = snapshot(loaded);
            dump.write("packsdata", {
              id: "packsdata/all/open-and-list",
              kind: "packsdata",
              before: { count: packsBefore.length, sha256: canonicalSha(packsBefore) },
              after: { count: packsAfter.length, sha256: canonicalSha(packsAfter) },
              added: packsAfter.filter((pack) => !packsBefore.some((old) => old.path === pack.path)),
              sha256: canonicalSha(packsAfter),
            });
          }
          const warmLoaded = await open(userData);
          warmLoaded.appData.enabledMods = scenario.mods;
          const warmStart = performance.now();
          const warmAnswer = parseAnswer(await warmLoaded.call("getVisualsUnitsData", scenario.mods));
          const warm = await listAll(warmLoaded, warmAnswer.sessionId);
          const warmMs = Math.round(performance.now() - warmStart);
          const warmEqualsCold = canonicalJson(warm) === canonicalJson(cold);
          const extCounts: Record<string, number> = {};
          for (const file of cold) extCounts[file.ext] = (extCounts[file.ext] ?? 0) + 1;
          const nonAscii = cold.filter((file) => /[^\x20-\x7e]/.test(file.path)).map((file) => file.path);
          // spelling that D-PRIORITY changes: names whose last-pack spelling differs from the first sorted mod's
          const model = visualsPackList(setup, scenario.mods);
          const contested = new Set<string>();
          const seenKeys = new Map<string, { ts: string; firstMod?: string }>();
          for (const pack of model) {
            for (const name of pack.names) {
              if (!VISUALS_NAME.test(name)) continue;
              const key = name.replace(/\//g, "\\").toLowerCase();
              const entry = seenKeys.get(key) ?? { ts: name };
              entry.ts = name;
              if (pack.isMod && entry.firstMod === undefined) entry.firstMod = name;
              seenKeys.set(key, entry);
            }
          }
          for (const [key, entry] of seenKeys)
            if (entry.firstMod !== undefined && entry.firstMod !== entry.ts) contested.add(key);
          const full = scenario.id === "vanilla" || scenario.id === "all";
          for (const [label, list, ms] of [
            ["cold", cold, coldMs],
            ["warm", warm, warmMs],
          ] as const) {
            dump.write("filelists", {
              id: `filelist/${scenario.id}/${label}`,
              kind: "filelist",
              sha256: canonicalSha(list),
              count: list.length,
              ms,
              extCounts,
              nonAsciiCount: nonAscii.length,
              nonAsciiSamples: nonAscii.slice(0, 20),
              warmEqualsCold,
              contested: [...contested].slice(0, 200),
              contestedCount: contested.size,
              head50: list.slice(0, 50),
              tail50: list.slice(-50),
              ...(full && label === "cold" ? { full: list } : {}),
            });
          }
          if (!warmEqualsCold) throw new Error(`${scenario.id}: the warm file list differs from the cold one`);
          log(`filelist ${scenario.id}: ${cold.length} files, cold ${coldMs} ms, warm ${warmMs} ms`);
          if (scenario.id === "all" || scenario.id === "vanilla") kept[scenario.id] = { loaded, sessionId };
        }
      }
      const all = kept.all;
      const vanilla = kept.vanilla;
      const allModel = visualsPackList(setup, allMods);
      const vanillaModel = visualsPackList(setup, []);

      // ---- 3. the resolve sample (needs the `all` session)
      const sampleInputs = (): string[] => {
        const inputs = new Set<string>();
        const listed = allModel.flatMap((pack) => pack.names.map((name) => ({ name, pack })));
        const vmds = listed.filter(({ name }) => /\.variantmeshdefinition$/i.test(name));
        const baseName = (name: string) =>
          name
            .split("\\")
            .pop()!
            .replace(/\.variantmeshdefinition$/i, "");
        for (const { name } of pick(vmds, 60)) {
          inputs.add(name);
          inputs.add(name.toUpperCase().replaceAll("\\", "/"));
        }
        for (const { name } of pick(vmds, 30)) inputs.add(baseName(name));
        for (const { name } of pick(vmds, 12)) inputs.add(`variantmeshes\\${baseName(name)}`);
        // files that more than one pack holds, and the ones a mod overrides in vanilla
        const holders = new Map<string, Set<string>>();
        for (const pack of allModel) {
          for (const name of pack.names) {
            const key = normalizePackFilePathKey(name);
            const set = holders.get(key) ?? new Set<string>();
            set.add(pack.packPath);
            holders.set(key, set);
          }
        }
        const modPacks = new Set(allModel.filter((pack) => pack.isMod).map((pack) => pack.packPath));
        const multi = [...holders.entries()].filter(([, packs]) => packs.size > 1);
        const contestedKeys = multi.filter(
          ([, packs]) => [...packs].filter((packPath) => modPacks.has(packPath)).length > 1,
        );
        const overridden = multi.filter(([, packs]) => [...packs].some((packPath) => modPacks.has(packPath)));
        const textual = (key: string) => /\.(variantmeshdefinition|wsmodel|xml\.material)$/.test(key);
        for (const [key] of pick(
          contestedKeys.filter(([key]) => textual(key)),
          40,
        ))
          inputs.add(key);
        for (const [key] of pick(
          overridden.filter(([key]) => textual(key)),
          40,
        ))
          inputs.add(key);
        for (const { name } of pick(
          listed.filter(({ name }) => /\.wsmodel$/i.test(name)),
          20,
        ))
          inputs.add(name);
        for (const { name } of pick(
          listed.filter(({ name }) => /\.xml\.material$/i.test(name)),
          20,
        ))
          inputs.add(name);
        for (const input of [
          "emp_ch_karl",
          "variantmeshes\\variantmeshdefinitions\\emp_ch_karl.variantmeshdefinition",
          "EMP_CH_KARL.VARIANTMESHDEFINITION",
          "variantmeshes/variantmeshdefinitions//emp_ch_karl",
          "\\emp_ch_karl",
          "a.b",
          "emp.ch.karl",
          "zz_missing_thing",
          "variantmeshes\\zz_missing.wsmodel",
          "",
          "   ",
          "\\",
        ]) {
          inputs.add(input);
        }
        return [...inputs];
      };

      if (all && wantSection("resolve")) {
        await dump.time("resolve", async () => {
          const before = snapshot(all.loaded);
          const modPackPaths = allModel.filter((pack) => pack.isMod).map((pack) => pack.packPath);
          const sessionPackPaths = allModel.map((pack) => pack.packPath);
          let mismatches = 0;
          const inputs = sampleInputs();
          for (const [index, input] of inputs.entries()) {
            const options: ResolveOptions = { variantMeshDefinitionFallback: true };
            const answer = await all.loaded.call("readVariantMeshDefinition", all.sessionId, input);
            const requested = completeRequest(input, options);
            const candidates = requested
              ? candidatesOf(allModel, requested, { ...options, variantMeshDefinitionFallback: false })
              : [];
            const modelWinner = requested
              ? resolveIn(tsOrder(allModel), requested, { variantMeshDefinitionFallback: false })
              : undefined;
            const result = answer.success
              ? { packPath: answer.resolved.packPath as string, fileName: answer.resolved.fileName as string }
              : undefined;
            if (canonicalJson(result) !== canonicalJson(modelWinner) && !(answer.success === false && !modelWinner)) {
              mismatches += 1;
              log(
                `resolve self-check mismatch for "${input}": handler ${JSON.stringify(result)} model ${JSON.stringify(modelWinner)}`,
              );
            }
            const candidateTextSha256: Record<string, string> = {};
            if (/\.(variantmeshdefinition|wsmodel|xml\.material)$/i.test(requested) && candidates.length <= 6) {
              for (const candidate of candidates) {
                const text = await readTextAt("visuals", candidate.packPath, candidate.fileName);
                if (text !== undefined) candidateTextSha256[candidate.packPath] = sha256(text);
              }
            }
            const record = {
              id: `resolve/${index}`,
              kind: "resolve",
              input,
              options: {},
              requested,
              result,
              error: answer.success ? undefined : answer.error,
              textSha256: answer.success ? sha256(answer.text) : undefined,
              candidateTextSha256,
              candidates,
              modPackPaths,
              sessionPackPaths,
              sha256: canonicalSha({
                input,
                result,
                error: answer.success ? undefined : answer.error,
                text: answer.success ? sha256(answer.text) : undefined,
              }),
            };
            dump.write("resolve", record);
          }
          // preferredPackPath: only reachable through extract, so the winner is identified by the extracted bytes
          // every path of the five Visuals types that two or more packs of the session hold (any type: bytes identify the winner)
          const holders = new Map<string, string[]>();
          for (const pack of allModel) {
            for (const name of pack.names) {
              const key = normalizePackFilePathKey(name);
              holders.set(key, [...(holders.get(key) ?? []), pack.packPath]);
            }
          }
          const preferredTargets = [...holders.entries()]
            .filter(([, packs]) => new Set(packs).size >= 2 && new Set(packs).size <= 6)
            .map(([key]) => key)
            .toSorted()
            .map((requested) => ({ requested, candidates: candidatesOf(allModel, requested) }))
            .filter(({ candidates }) => candidates.length >= 2 && candidates.length <= 6);
          let preferredCount = 0;
          for (const { requested, candidates } of pick(preferredTargets, 80)) {
            if (preferredCount >= 12) break;
            const shas = new Set<string>();
            let readable = true;
            for (const candidate of candidates) {
              const entry = indexCaches.get("visuals")?.get(candidate.packPath)?.entries.get(candidate.fileName);
              if (!entry || entry.file_size > 4 * 1024 * 1024) {
                readable = false;
                break;
              }
              shas.add(sha256(await readPayload({ path: candidate.packPath, game: "wh3" }, entry)));
            }
            if (!readable || shas.size !== candidates.length) continue;
            preferredCount += 1;
            for (const preferred of [...candidates.map((candidate) => candidate.packPath), "C:\\no\\such\\pack.pack"]) {
              const outDir = path.join(WORK_ROOT, "pref");
              fs.rmSync(outDir, { recursive: true, force: true });
              await all.loaded.call(
                "extractVisualsFilesToDirectory",
                all.sessionId,
                outDir,
                [requested],
                true,
                preferred,
                false,
                false,
              );
              const tree = hashTree(outDir);
              fs.rmSync(outDir, { recursive: true, force: true });
              const extractedSha = tree[0]?.[2];
              // the vmd text is decoded for the sha above, so compare raw bytes through the candidate payload instead
              let identified: { packPath: string; fileName: string } | undefined;
              for (const candidate of candidates) {
                const idx = indexCaches.get("visuals")?.get(candidate.packPath);
                const entry = idx?.entries.get(candidate.fileName);
                if (!entry) continue;
                const bytes = await readPayload({ path: candidate.packPath, game: "wh3" }, entry);
                if (sha256(bytes) === extractedSha) identified = candidate;
              }
              dump.write("resolve", {
                id: `resolve/preferred/${preferredCount}/${path.basename(preferred)}`,
                kind: "resolve",
                input: requested,
                options: { preferredPackPath: preferred },
                requested,
                result: identified,
                candidates,
                modPackPaths,
                sessionPackPaths,
                sha256: canonicalSha({ requested, preferred, identified }),
              });
            }
          }
          const after = snapshot(all.loaded);
          if (mismatches > 0)
            throw new Error(
              `${mismatches} resolve self-check mismatch(es): the pack model does not reproduce the handler`,
            );
          dump.write("packsdata", {
            id: "packsdata/all/after-resolve",
            kind: "packsdata",
            before: { count: before.length, sha256: canonicalSha(before) },
            after: { count: after.length, sha256: canonicalSha(after) },
            added: after.filter((pack) => !before.some((old) => old.path === pack.path)),
            changed: after.filter((pack) =>
              before.some((old) => old.path === pack.path && canonicalJson(old) !== canonicalJson(pack)),
            ),
            sha256: canonicalSha(after),
          });
        });
      }

      // ---- 4. vmd catalogs (every vanilla and mod vmd), closures
      const vanillaVmds = vanillaModel.flatMap((pack) =>
        pack.names.filter((name) => /\.variantmeshdefinition$/i.test(name)),
      );
      const rootsOf = (model: ModelPack[]) =>
        [
          ...new Map(
            model
              .flatMap((pack) => pack.names.filter((name) => /\.variantmeshdefinition$/i.test(name)))
              .map((name) => [normalizePackFilePathKey(name), name]),
          ).values(),
        ].toSorted();
      const modelReader =
        (model: ModelPack[], touched?: Set<string>) =>
        async (requestedPath: string): Promise<string | undefined> => {
          const resolved = resolveIn(tsOrder(model), requestedPath, { variantMeshDefinitionFallback: true });
          if (!resolved) return undefined;
          touched?.add(
            normalizePackFilePathKey(completeRequest(requestedPath, { variantMeshDefinitionFallback: true })),
          );
          return readTextAt("visuals", resolved.packPath, resolved.fileName);
        };
      const contestedOf = (model: ModelPack[], touched: Set<string>) =>
        [...touched].filter((key) => isContested(model, key)).toSorted();
      void vanillaVmds;

      if (wantSection("catalogs")) {
        for (const [label, model, session] of [
          ["vanilla", vanillaModel, vanilla],
          ["all", allModel, all],
        ] as const) {
          if (!session && SCENARIO_FILTER) continue;
          await dump.time(`catalogs/${label}`, async () => {
            const roots = rootsOf(model);
            let index = 0;
            for (const root of roots) {
              const touched = new Set<string>();
              const reader = modelReader(model, touched);
              let catalog: unknown;
              let error: string | undefined;
              try {
                catalog = await buildVariantMeshCatalog(root, reader);
              } catch (caught) {
                error = caught instanceof Error ? caught.message : String(caught);
              }
              const record = {
                id: `catalog/${label}/${normalizePackFilePathKey(root)}`,
                kind: "catalog",
                sha256: canonicalSha({ catalog, error }),
                slots: (catalog as { slots?: unknown[] } | undefined)?.slots?.length,
                diagnostics: (catalog as { diagnostics?: unknown[] } | undefined)?.diagnostics?.length,
                contested: contestedOf(model, touched),
                ...(index < 50 ? { catalog, error } : {}),
              };
              dump.write("catalogs", record);
              index += 1;
            }
            // self-check: the real handler on a sample gives the same catalog as the in-memory reader
            if (session) {
              let mismatches = 0;
              for (const root of pick(roots, 120)) {
                const touched = new Set<string>();
                const expected = await buildVariantMeshCatalog(root, modelReader(model, touched));
                const answer = await session.loaded.call("getVisualsVariantMeshCatalog", session.sessionId, root);
                if (!answer.success || canonicalJson(answer.catalog) !== canonicalJson(expected)) {
                  mismatches += 1;
                  log(`catalog self-check mismatch for ${root}`);
                }
              }
              dump.write("catalogs", {
                id: `catalog/${label}/self-check`,
                kind: "selfcheck",
                sha256: String(mismatches),
                mismatches,
                sampled: 120,
              });
              if (mismatches > 0) throw new Error(`${label}: ${mismatches} catalog self-check mismatch(es)`);
            }
          });
        }
      }

      if (wantSection("closures")) {
        for (const [label, model, session] of [
          ["vanilla", vanillaModel, vanilla],
          ["all", allModel, all],
        ] as const) {
          if (!session && SCENARIO_FILTER) continue;
          await dump.time(`closures/${label}`, async () => {
            const roots = rootsOf(model);
            const closureOf = async (
              root: string,
              reader: (requestedPath: string) => Promise<{ resolvedPath: string; text?: string } | undefined>,
            ) => collectVisualDependencyClosure(root, reader);
            const memoryReader = (touched: Set<string>) => async (requestedPath: string) => {
              const extension = getSupportedVisualDependencyExtension(requestedPath);
              const resolved = resolveIn(tsOrder(model), requestedPath, {
                variantMeshDefinitionFallback: extension === "variantmeshdefinition",
              });
              if (!resolved) return undefined;
              touched.add(normalizePackFilePathKey(resolved.fileName));
              const resolvedExtension = getSupportedVisualDependencyExtension(resolved.fileName);
              const text =
                resolvedExtension === "variantmeshdefinition" ||
                resolvedExtension === "wsmodel" ||
                resolvedExtension === "xml.material"
                  ? await readTextAt("visuals", resolved.packPath, resolved.fileName)
                  : undefined;
              return { resolvedPath: resolved.fileName, text };
            };
            let index = 0;
            const closures = new Map<string, unknown>();
            for (const root of roots) {
              const touched = new Set<string>();
              const closure = await closureOf(root, memoryReader(touched));
              closures.set(root, closure);
              dump.write("closures", {
                id: `closure/${label}/${normalizePackFilePathKey(root)}`,
                kind: "closure",
                sha256: canonicalSha(closure),
                paths: closure.paths.length,
                missing: closure.missing.length,
                contested: contestedOf(model, touched),
                ...(index < 50 ? { closure } : {}),
              });
              index += 1;
            }
            // 40 roots through the real resolver (text through `readVariantMeshDefinition`, the rest through the model)
            if (session) {
              let mismatches = 0;
              for (const root of pick(roots, 40)) {
                const touched = new Set<string>();
                const viaHandler = await closureOf(root, async (requestedPath) => {
                  const extension = getSupportedVisualDependencyExtension(requestedPath);
                  if (
                    extension !== "variantmeshdefinition" &&
                    extension !== "wsmodel" &&
                    extension !== "xml.material"
                  ) {
                    return memoryReader(touched)(requestedPath);
                  }
                  const answer = await session.loaded.call(
                    "readVariantMeshDefinition",
                    session.sessionId,
                    requestedPath,
                  );
                  if (!answer.success) return undefined;
                  return { resolvedPath: answer.resolved.fileName as string, text: answer.text as string };
                });
                if (canonicalJson(viaHandler) !== canonicalJson(closures.get(root))) {
                  mismatches += 1;
                  log(`closure self-check mismatch for ${root}`);
                }
                dump.write("closures", {
                  id: `closure-real/${label}/${normalizePackFilePathKey(root)}`,
                  kind: "closure",
                  sha256: canonicalSha(viaHandler),
                  paths: viaHandler.paths.length,
                  missing: viaHandler.missing.length,
                  contested: contestedOf(
                    model,
                    new Set([...touched, ...viaHandler.paths.map(normalizePackFilePathKey)]),
                  ),
                });
              }
              if (mismatches > 0) throw new Error(`${label}: ${mismatches} closure self-check mismatch(es)`);
            }
          });
        }
      }

      // ---- 5. extract trees (six roots, real handler, temp folder)
      if (all && wantSection("extract")) {
        await dump.time("extract", async () => {
          const karl = "variantmeshes\\variantmeshdefinitions\\emp_ch_karl.variantmeshdefinition";
          const modOnlyVmd = (() => {
            const vanillaKeys = new Set(vanillaModel.flatMap((pack) => pack.names.map(normalizePackFilePathKey)));
            for (const pack of allModel.filter((candidate) => candidate.isMod)) {
              const name = pack.names.find(
                (entry) => /\.variantmeshdefinition$/i.test(entry) && !vanillaKeys.has(normalizePackFilePathKey(entry)),
              );
              if (name) return name;
            }
            return undefined;
          })();
          const sampleFiles = pick(
            allModel
              .flatMap((pack) => pack.names)
              .filter((name) => /\.(variantmeshdefinition|wsmodel|xml\.material)$/i.test(name)),
            10,
          ).concat(
            pick(
              vanillaModel.flatMap((pack) => pack.names).filter((name) => /\.dds$/i.test(name)),
              3,
            ),
          );
          const baseNames = new Map<string, string[]>();
          for (const name of vanillaModel.flatMap((pack) => pack.names)) {
            if (!/\.(wsmodel|xml\.material)$/i.test(name)) continue;
            const flat = name.split("\\").pop()!.toLowerCase();
            baseNames.set(flat, [...(baseNames.get(flat) ?? []), name]);
          }
          const collisionPair = [...baseNames.values()].find(
            (names) => new Set(names.map((name) => name.toLowerCase())).size >= 2,
          );
          const allKeys = new Set(allModel.flatMap((pack) => pack.names.map(normalizePackFilePathKey)));
          const cases: Array<{ id: string; files: string[]; preserve: boolean; exclude: boolean; recursive: boolean }> =
            [
              { id: "karl-recursive-folder", files: [karl], preserve: true, exclude: false, recursive: true },
              { id: "karl-recursive-flat", files: [karl], preserve: false, exclude: false, recursive: true },
              { id: "karl-recursive-exclude-common", files: [karl], preserve: true, exclude: true, recursive: true },
              ...(modOnlyVmd
                ? [{ id: "mod-vmd-recursive", files: [modOnlyVmd], preserve: true, exclude: false, recursive: true }]
                : []),
              { id: "multi-file-non-recursive", files: sampleFiles, preserve: true, exclude: false, recursive: false },
              ...(collisionPair
                ? [
                    {
                      id: "flat-collision",
                      files: collisionPair.slice(0, 3),
                      preserve: false,
                      exclude: false,
                      recursive: false,
                    },
                  ]
                : []),
            ];
          for (const extractCase of cases) {
            const outDir = path.join(WORK_ROOT, "extract", extractCase.id);
            fs.rmSync(outDir, { recursive: true, force: true });
            const start = performance.now();
            const answer = await all.loaded.call(
              "extractVisualsFilesToDirectory",
              all.sessionId,
              outDir,
              extractCase.files,
              extractCase.preserve,
              undefined,
              extractCase.exclude,
              extractCase.recursive,
            );
            const ms = Math.round(performance.now() - start);
            const tree = hashTree(outDir);
            fs.rmSync(outDir, { recursive: true, force: true });
            const wantedBase = new Set(tree.map(([relative]) => relative.split("/").pop()!.toLowerCase()));
            const contested = [...allKeys].filter(
              (key) => wantedBase.has(key.split("\\").pop()!) && isContested(allModel, key),
            );
            const result = JSON.parse(JSON.stringify(answer).split(JSON.stringify(outDir).slice(1, -1)).join("<out>"));
            dump.write("extract", {
              id: `extract/${extractCase.id}`,
              kind: "extract",
              sha256: canonicalSha({ result, tree }),
              ms,
              files: tree.length,
              bytes: tree.reduce((sum, [, size]) => sum + size, 0),
              result,
              tree,
              contested,
            });
            log(`extract ${extractCase.id}: ${tree.length} files in ${ms} ms`);
          }
        });
      }

      // ---- 6. bin clips and skeletons, parsed from pack bytes; a UV session for the self-check and the masks
      const uvOrderAll = wantSection("anim") || wantSection("masks") ? uvPackOrder(setup, allMods) : [];
      if (wantSection("anim") && all) {
        await dump.time("anim", async () => {
          const wanted = (name: string) =>
            /^animations\\database\\battle\\bin\\[^\\]+\.bin$/i.test(name) ||
            /^animations\\skeletons\\[^\\]+\.anim$/i.test(name) ||
            /\\tech\\[^\\]+\.anim$/i.test(name);
          const winners = new Map<string, { packPath: string; name: string }>();
          for (const pack of uvOrderAll.toReversed()) {
            for (const name of pack.names)
              if (wanted(name)) winners.set(normalizePackFilePathKey(name), { packPath: pack.packPath, name });
          }
          const keys = [...winners.keys()].toSorted();
          let bins = 0;
          let skeletons = 0;
          for (const key of keys) {
            const { packPath, name } = winners.get(key)!;
            const entry = indexCaches.get("uv")?.get(packPath)?.entries.get(name);
            if (!entry) continue;
            let bytes: Buffer;
            try {
              bytes = await readPayload({ path: packPath, game: "wh3" }, entry);
            } catch (caught) {
              dump.write("anim", {
                id: `read-error/${key}`,
                kind: "read-error",
                sha256: sha256(String(caught)),
                error: String(caught),
              });
              continue;
            }
            if (/\.bin$/i.test(name)) {
              bins += 1;
              const clips = extractBinAnimClipPaths(bytes);
              const standing = Object.fromEntries(
                (["ground", "rider", "flying", "riderFlying"] as const).map((profile) => [
                  profile,
                  pickBinStandingEntry(bytes, profile) ?? null,
                ]),
              );
              dump.write("anim", {
                id: `bin/${key}`,
                kind: "bin",
                sha256: canonicalSha({ clips, standing }),
                packPath,
                clipCount: clips.length,
                standing,
                ...(bins <= 20 ? { clips } : {}),
              });
            } else {
              skeletons += 1;
              try {
                const bones = parseTwAnimSkeleton(bytes);
                const sums = [0, 0, 0, 0, 0, 0, 0];
                for (const bone of bones) {
                  for (let i = 0; i < 3; i++) sums[i] += bone.translation[i];
                  for (let i = 0; i < 4; i++) sums[3 + i] += bone.rotation[i];
                }
                dump.write("anim", {
                  id: `skeleton/${key}`,
                  kind: "skeleton",
                  sha256: canonicalSha(bones),
                  packPath,
                  boneCount: bones.length,
                  first: bones[0]?.name,
                  last: bones.at(-1)?.name,
                  structureSha256: canonicalSha(bones.map((bone) => [bone.name, bone.parent])),
                  floatSums: sums,
                  ...(skeletons <= 20 ? { bones } : {}),
                });
              } catch (caught) {
                dump.write("anim", {
                  id: `skeleton/${key}`,
                  kind: "skeleton",
                  sha256: canonicalSha({ error: caught instanceof Error ? caught.message : String(caught) }),
                  packPath,
                  error: caught instanceof Error ? caught.message : String(caught),
                });
              }
            }
          }
          log(`anim: ${bins} bins, ${skeletons} skeletons`);
        });
      }

      let uvSession: { sessionId: string } | undefined;
      const openUv = async () => {
        if (uvSession || !all) return uvSession;
        const uv = parseAnswer(await all.loaded.call("getUnitViewerCatalog", allMods));
        if (!uv.success) throw new Error(`Unit Viewer session failed: ${uv.error}`);
        uvSession = { sessionId: uv.sessionId as string };
        return uvSession;
      };

      if (wantSection("anim") && all) {
        // a sample through the real UV handlers must give the directly parsed result
        const session = await openUv();
        if (session) {
          const records = fs
            .readFileSync(path.join(dumpDir, "anim.jsonl"), "utf8")
            .split("\n")
            .filter(Boolean)
            .map(
              (line) =>
                JSON.parse(line) as {
                  id: string;
                  kind: string;
                  sha256: string;
                  clips?: string[];
                  standing?: Record<string, unknown>;
                },
            );
          let mismatches = 0;
          for (const record of pick(
            records.filter((item) => item.kind === "bin"),
            20,
          )) {
            const table = path.basename(record.id.replace(/^bin\//, ""), ".bin");
            const answer = await all.loaded.call("getUnitViewerAnimationBinClips", session.sessionId, table, "ground");
            const standing = (record.standing as { ground: { clip: string } | null }).ground;
            if (!answer.success || answer.standingClip !== (standing?.clip ?? undefined)) {
              mismatches += 1;
              log(`bin self-check mismatch for ${record.id}`);
            }
          }
          for (const record of pick(
            records.filter((item) => item.kind === "skeleton"),
            20,
          )) {
            const answer = await all.loaded.call(
              "getUnitViewerSkeletonAnim",
              session.sessionId,
              record.id.replace(/^skeleton\//, ""),
            );
            const expectedError = (record as { error?: string }).error;
            if (expectedError ? answer.success : !answer.success || canonicalSha(answer.bones) !== record.sha256) {
              mismatches += 1;
              log(`skeleton self-check mismatch for ${record.id}`);
            }
          }
          dump.write("anim", { id: "anim/self-check", kind: "selfcheck", sha256: String(mismatches), mismatches });
          if (mismatches > 0) throw new Error(`${mismatches} bin/skeleton self-check mismatch(es)`);
        }
      }

      // ---- 7. faction mask bindings: every vmd root over the in-memory reader, plus a handler sample
      if (wantSection("masks") && all) {
        await dump.time("masks", async () => {
          const uvModel = uvOrderAll;
          const reader = async (requestedPath: string) => {
            const resolved = resolveIn(uvModel, normalizePackFilePath(requestedPath).toLowerCase());
            return resolved ? readTextAt("uv", resolved.packPath, resolved.fileName) : undefined;
          };
          const roots = [...new Set([...rootsOf(vanillaModel), ...rootsOf(allModel)])].toSorted();
          let index = 0;
          const byRoot = new Map<string, unknown>();
          for (const root of roots) {
            const bindings = await maskBindings(root, reader);
            byRoot.set(root, bindings);
            dump.write("masks", {
              id: `masks/${normalizePackFilePathKey(root)}`,
              kind: "masks",
              sha256: canonicalSha(bindings),
              count: bindings.length,
              ...(index < 50 ? { bindings } : {}),
            });
            index += 1;
          }
          const session = await openUv();
          if (session) {
            let mismatches = 0;
            const sample = [
              ...new Set([
                "variantmeshes\\variantmeshdefinitions\\emp_ch_karl.variantmeshdefinition",
                ...pick(roots, 30),
              ]),
            ];
            for (const root of sample) {
              const answer = await all.loaded.call("getUnitPainterFactionMaskBindings", session.sessionId, root);
              const expected = byRoot.get(root) ?? (await maskBindings(root, reader));
              const viaHandler = (answer.bindings ?? []).map(
                (binding: { baseColourSourcePath: string; baseColourPreviewFileNames: string[]; maskUrl: string }) => ({
                  baseColourSourcePath: binding.baseColourSourcePath,
                  baseColourPreviewFileNames: binding.baseColourPreviewFileNames,
                  maskPath: uvMaskPath(binding.maskUrl),
                }),
              );
              if (!answer.success || canonicalJson(viaHandler) !== canonicalJson(expected)) {
                mismatches += 1;
                log(`masks self-check mismatch for ${root}`);
              }
              if (root.endsWith("emp_ch_karl.variantmeshdefinition")) {
                dump.write("masks", {
                  id: "masks-real/emp_ch_karl",
                  kind: "masks",
                  sha256: canonicalSha(viaHandler),
                  count: viaHandler.length,
                  bindings: viaHandler,
                });
              }
            }
            dump.write("masks", {
              id: "masks/self-check",
              kind: "selfcheck",
              sha256: String(mismatches),
              mismatches,
              sampled: sample.length,
            });
            if (mismatches > 0) throw new Error(`${mismatches} mask-binding self-check mismatch(es)`);
          }
        });
      }

      // ---- 8. the DDS sample: hover through the real protocol, decoded RGBA hashed
      if (vanilla && wantSection("dds")) {
        await dump.time("dds", async () => {
          // ascending collator order = low to high priority: a later pack's file shadows an earlier one's
          const ddsPacks = allVanillaPackNames
            .filter((name) => /^variants_dds/i.test(name))
            .toSorted((first, second) => collator.compare(first, second))
            .map((name) => path.join(dataFolder, name))
            .filter((packPath) => fs.existsSync(packPath));
          interface Header {
            path: string;
            packPath: string;
            format: string;
            supported: boolean;
            mips: number;
            width: number;
            height: number;
            group: string;
          }
          // The winner of every path (a later pack shadows an earlier one). The vanilla DDS are compressed, and reading a
          // header needs the decompressed bytes, so classification covers an evenly spread pool, not every file.
          const winners = new Map<string, { name: string; packPath: string; entry: CorePackEntry }>();
          for (const packPath of ddsPacks) {
            const idx = loadIdx("dds", packPath, /\.dds$/i);
            for (const [name, entry] of idx.entries)
              winners.set(normalizePackFilePathKey(name), { name, packPath, entry });
          }
          const keys = [...winners.keys()].toSorted();
          const POOL = Number.MAX_SAFE_INTEGER;
          const MAX_STORED_BYTES = 16 * 1024 * 1024;
          const pool = pick(keys, POOL);
          const headersByKey = new Map<string, Header>();
          let tooLarge = 0;
          let unreadable = 0;
          for (const key of pool) {
            const { name, packPath, entry } = winners.get(key)!;
            if (entry.file_size > MAX_STORED_BYTES) {
              tooLarge += 1;
              continue;
            }
            try {
              const bytes = await readPayload({ path: packPath, game: "wh3" }, entry);
              const layout = inspectDdsLayout(bytes);
              const mipClass = layout.declaredMipCount <= 1 ? "1" : layout.declaredMipCount <= 4 ? "2-4" : "5+";
              const aspect = layout.width === layout.height ? "square" : layout.width > layout.height ? "wide" : "tall";
              headersByKey.set(key, {
                path: name,
                packPath,
                format: layout.format,
                supported: layout.previewSupported,
                mips: layout.declaredMipCount,
                width: layout.width,
                height: layout.height,
                group: `${layout.format}|${mipClass}|${aspect}|${layout.resourceDimension}`,
              });
            } catch {
              unreadable += 1;
            }
          }
          const compressedSkipped = tooLarge;
          const headers = [...headersByKey.values()];
          const groups = new Map<string, Header[]>();
          for (const header of headers.toSorted((first, second) => (first.path < second.path ? -1 : 1))) {
            groups.set(header.group, [...(groups.get(header.group) ?? []), header]);
          }
          const sample = [...groups.values()].flatMap((items) => pick(items, 3));
          dump.write("dds", {
            id: "dds/enumeration",
            kind: "enumeration",
            sha256: canonicalSha([...groups.keys()].toSorted()),
            headers: headers.length,
            groups: [...groups.entries()].map(([group, items]) => [group, items.length]),
            totalDdsPaths: keys.length,
            pool: pool.length,
            skippedAboveStoredCap: compressedSkipped,
            unreadable,
            sampled: sample.length,
          });
          let hovered = 0;
          for (const header of sample) {
            const url = `whmm://visuals-dds/${encodeURIComponent(vanilla.sessionId)}/${encodeURIComponent(header.path)}`;
            const response = await vanilla.loaded.fetchProtocol(url);
            const body = Buffer.from(await response.arrayBuffer());
            const png = response.status === 200 ? decodePngRgba(body) : undefined;
            dump.write("dds", {
              id: `dds/${normalizePackFilePathKey(header.path)}`,
              kind: "dds",
              sha256: canonicalSha({
                status: response.status,
                width: png?.width,
                height: png?.height,
                rgbaSha256: png?.rgbaSha256,
              }),
              path: header.path,
              format: header.format,
              group: header.group,
              mips: header.mips,
              status: response.status,
              width: png?.width,
              height: png?.height,
              rgbaSha256: png?.rgbaSha256,
              pngSha256: png?.pngSha256,
              pngBytes: png?.pngBytes,
              cacheControl: response.headers.get("cache-control"),
            });
            hovered += 1;
          }
          log(`dds: ${headers.length} headers, ${groups.size} groups, ${hovered} hovered`);
        });
      }

      if (all && wantSection("packsdata")) {
        const final = snapshot(all.loaded);
        dump.write("packsdata", {
          id: "packsdata/all/final",
          kind: "packsdata",
          sha256: canonicalSha(final),
          count: final.length,
          packs: final,
        });
      }

      fs.writeFileSync(
        path.join(dumpDir, "meta.json"),
        JSON.stringify(
          {
            commit: "1736003b",
            mods: modPaths.map((modPath) => path.basename(modPath)),
            scenarios: selected.map((scenario) => scenario.id),
            counts: dump.counts,
            timingsMs: dump.timings,
            node: process.version,
          },
          null,
          1,
        ),
      );
      fs.rmSync(WORK_ROOT, { recursive: true, force: true });
    },
    6 * 3600 * 1000,
  );
});
