// Opt-in S9 TS cache baseline. Cache writes and raw samples stay under %TEMP%\s9bench.
// Invoke test/profiling/step4CacheBenchRunner.cjs for three fresh Windows Node/Vitest processes per scenario.
// Header/customizable IPC closures are private, so those two scenarios use source-pinned test equivalents below.
import { createHash } from "node:crypto";
import * as fs from "node:fs/promises";
import * as fsSync from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { monitorEventLoopDelay } from "node:perf_hooks";
import { afterEach, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import { computeVanillaPackPaths } from "../../src/utility/vanillaPackPaths";
import { asWritable } from "../helpers/writableAppData";

const state = vi.hoisted(() => ({ userData: "" }));
vi.mock("electron", () => ({ app: { getPath: () => state.userData } }));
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

const enabled = process.env.WHMM_S9_BENCH === "1";
const scenario = process.env.WHMM_S9_BENCH_CASE ?? "";
const tempBenchRoot = path.resolve(os.tmpdir(), "s9-5-wvfc");
const isUnderBenchRoot = (candidate: string) => {
  const relative = path.relative(tempBenchRoot, path.resolve(candidate));
  return relative !== "" && relative !== ".." && !relative.startsWith(`..${path.sep}`) && !path.isAbsolute(relative);
};
const benchRoot = process.env.WHMM_S9_BENCH_ROOT ?? path.join(tempBenchRoot, `manual-${process.pid}`);
if (enabled && !isUnderBenchRoot(benchRoot)) throw new Error("WHMM_S9_BENCH_ROOT must be beneath %TEMP%\\s9bench");
const samplePath = process.env.WHMM_S9_BENCH_SAMPLE ?? "";
if (enabled && !isUnderBenchRoot(samplePath)) throw new Error("WHMM_S9_BENCH_SAMPLE must be beneath %TEMP%\\s9bench");
let userData = "";
let preservedWvfcPath: string | undefined;
const keepBenchUserData = process.env.WHMM_S9_BENCH_KEEP_USER_DATA === "1";
const dataFolder = path.join(GAME_DIR, "data");
const corpusFixture = path.join(process.cwd(), "test/fixtures/cacheParity/headers/real-corpus/golden.json");
let allVanillaPackNames: string[] = [];
let vanillaPackPaths: string[] = [];
let existingManifestPackPaths: string[] = [];
let modPaths: string[] = [];
const readCorpus = () =>
  JSON.parse(fsSync.readFileSync(corpusFixture, "utf8")) as Array<{
    root: "data" | "workshop" | "modding";
    records: Array<{ path: string; size: number; mtimeMs: number }>;
  }>;
const corpusRoots = {
  data: dataFolder,
  modding: path.join(dataFolder, "modding"),
  workshop: "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
};
const customizableTableNames = [
  "units_to_groupings_military_permissions_tables",
  "building_culture_variants_tables",
  "faction_agent_permitted_subtypes_tables",
  "campaign_group_unique_agents_tables",
];
const fingerprintCacheEntries = (
  entries: Record<string, import("../../src/vanillaPackFilesCacheFormat").VanillaPackFilesCacheEntry>,
) =>
  Object.fromEntries(
    Object.entries(entries)
      .sort(([a], [b]) => a.localeCompare(b))
      .map(([packPath, entry]) => {
        const digest = (value: unknown) => createHash("sha256").update(JSON.stringify(value)).digest("hex");
        const header = entry.packHeader;
        return [
          packPath,
          {
            size: entry.size,
            lastChangedLocal: entry.lastChangedLocal,
            packedFilesCount: entry.packedFiles?.length ?? null,
            packedFilesSha256: entry.packedFiles ? digest(entry.packedFiles) : null,
            packedFileNamesSha256: entry.packedFileNames ? digest(entry.packedFileNames) : null,
            dependencyPacksSha256: entry.dependencyPacks ? digest(entry.dependencyPacks) : null,
            packHeader: header
              ? {
                  headerSha256: createHash("sha256").update(header.header).digest("hex"),
                  headerBufferSha256: createHash("sha256").update(header.header_buffer).digest("hex"),
                  byteMask: header.byteMask,
                  refFileCount: header.refFileCount,
                  pack_file_index_size: header.pack_file_index_size,
                  pack_file_count: header.pack_file_count,
                }
              : null,
          },
        ];
      }),
  );
const prepareInputs = () => {
  const vanilla = resolveCompatPackPaths();
  allVanillaPackNames = vanilla.allVanillaPackNames;
  vanillaPackPaths = vanilla.vanillaPackPaths;
  existingManifestPackPaths = computeVanillaPackPaths(dataFolder, allVanillaPackNames);
  const vanillaNames = new Set(allVanillaPackNames.map((name) => name.toLowerCase()));
  modPaths = readCorpus().flatMap((group) =>
    group.records
      .filter(
        ({ path: relative }) => group.root !== "data" || !vanillaNames.has(path.posix.basename(relative).toLowerCase()),
      )
      .map(({ path: relative }) => path.join(corpusRoots[group.root], ...relative.split("/").slice(1))),
  );
};

const dirBytes = (directory: string): number => {
  if (!fsSync.existsSync(directory)) return 0;
  let bytes = 0;
  for (const entry of fsSync.readdirSync(directory, { withFileTypes: true })) {
    const file = path.join(directory, entry.name);
    try {
      bytes += entry.isDirectory() ? dirBytes(file) : fsSync.statSync(file).size;
    } catch {
      // An atomic temporary file may disappear between readdir and stat.
    }
  }
  return bytes;
};

const configure = async (keepUserData = false) => {
  vi.resetModules();
  await fs.mkdir(tempBenchRoot, { recursive: true });
  if (!keepUserData) userData = await fs.mkdtemp(path.join(tempBenchRoot, "s9-userData-"));
  state.userData = userData;
  const appData = (await import("../../src/appData")).default;
  asWritable(appData).currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder,
    contentFolder: "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  appData.packsData = [];
  const schema = await import("../../src/schema");
  await schema.initializeAllSchemaForGame("wh3");
  return appData;
};

const measure = async (operation: () => Promise<unknown>) => {
  const bytesBefore = dirBytes(userData);
  let peakRss = process.memoryUsage().rss;
  let lastTick = performance.now();
  let timerGap = 0;
  const delay = monitorEventLoopDelay({ resolution: 10 });
  delay.enable();
  const sampleTimer = setInterval(() => {
    const now = performance.now();
    timerGap = Math.max(timerGap, now - lastTick);
    lastTick = now;
    peakRss = Math.max(peakRss, process.memoryUsage().rss);
  }, 10);
  // `setInterval` and `monitorEventLoopDelay` never fire during a synchronous stall that ends before the first tick, so a
  // `setImmediate` chain also records the longest gap between two turns of the loop (the real main-thread stall).
  let immediateGap = 0;
  let lastImmediate = performance.now();
  let chasing = true;
  const chase = () => {
    const now = performance.now();
    immediateGap = Math.max(immediateGap, now - lastImmediate);
    lastImmediate = now;
    if (chasing) setImmediate(chase);
  };
  setImmediate(chase);
  const started = performance.now();
  let result: unknown;
  try {
    result = await operation();
    await new Promise<void>((resolve) => setImmediate(resolve));
  } finally {
    chasing = false;
    clearInterval(sampleTimer);
    delay.disable();
  }
  const ms = performance.now() - started;
  const eventLoopMaxMs = Number(delay.max) / 1e6;
  const resultSummary = (value: unknown): unknown => {
    if (value === null || typeof value !== "object") return value;
    const record = value as Record<string, unknown>;
    const counts: Record<string, number> = {};
    const values: Record<string, unknown> = {};
    for (const [key, item] of Object.entries(record)) {
      if (Array.isArray(item)) counts[key] = item.length;
      else if (ArrayBuffer.isView(item)) counts[key] = item.byteLength;
      else if (item === null || ["string", "number", "boolean"].includes(typeof item)) values[key] = item;
    }
    const block = record.block as { count?: unknown } | undefined;
    if (block && typeof block.count === "number") counts.indexedFiles = block.count;
    return { type: value.constructor?.name ?? "Object", keys: Object.keys(record), counts, values };
  };
  return {
    result: resultSummary(result),
    ms,
    timerMaxGapMs: timerGap,
    immediateGapMs: immediateGap,
    monitorEventLoopDelayMaxMs: Number.isFinite(eventLoopMaxMs) ? eventLoopMaxMs : 0,
    monitorEventLoopDelayP99Ms: Number(delay.percentile(99)) / 1e6,
    maxMainThreadGapMs: Math.max(timerGap, Number.isFinite(eventLoopMaxMs) ? eventLoopMaxMs : 0),
    peakRssBytes: peakRss,
    processMaxRss: process.resourceUsage().maxRSS,
    netCacheGrowthBytes: Math.max(0, dirBytes(userData) - bytesBefore),
    outputBytes: dirBytes(userData),
  };
};

const sourcePinPrivateClosures = () => {
  const source = fsSync.readFileSync(path.join(process.cwd(), "src/ipcMainListeners.ts"), "utf8");
  for (const marker of [
    "const readPackHeaderCached = async (path: string)",
    "entry.size === stat.size",
    "const getPackSignatureCached = async (",
    'ipcMain.on(\n    "getCustomizableMods"',
    "const tablesForMatching = tables.map((table) => `db\\\\${table}\\\\`)",
    "if (hash(appData.customizableMods) == customizableModsHash)",
  ]) {
    expect(source).toContain(marker);
  }
  const rendererSource = fsSync.readFileSync(path.join(process.cwd(), "src/rendererMain.ts"), "utf8");
  for (const table of customizableTableNames) expect(rendererSource).toContain(`"${table}"`);
};

const scanHeadersSourcePinned = async () => {
  sourcePinPrivateClosures();
  const { readPackHeader } = await import("../../src/packFileHandler");
  const { decodePackedTextBuffer } = await import("../../src/utility/packFileViewing");
  const { isLoadOrderRulesPackedFilePath, parseLoadOrderRulesFile } =
    await import("../../src/utility/loadOrderRulesFile");
  const { compress, decompress } = await import("../../src/native/zstd");
  const cachePath = path.join(userData, "pack-headers-cache.bin");
  let cache: Record<string, Record<string, unknown>> = {};
  try {
    cache = JSON.parse((await decompress(await fs.readFile(cachePath))).toString("utf8"));
  } catch {
    cache = {};
  }
  const found: Array<{ path: string; header: unknown }> = [];
  const skipped: string[] = [];
  let next = 0;
  const workers = Array.from({ length: 4 }, async () => {
    while (next < modPaths.length) {
      const packPath = modPaths[next++];
      try {
        const stat = await fs.stat(packPath);
        const entry = cache[packPath];
        let header: Awaited<ReturnType<typeof readPackHeader>>;
        if (
          entry &&
          entry.size === stat.size &&
          entry.lastChangedLocal === stat.mtimeMs &&
          ["hasStartpos", "hasLoadOrderRules", "hasNativePatches", "hasFlows"].every(
            (key) => typeof entry[key] === "boolean",
          )
        ) {
          header = {
            path: packPath,
            isMovie: Boolean(entry.isMovie),
            hasStartpos: Boolean(entry.hasStartpos),
            hasLoadOrderRules: Boolean(entry.hasLoadOrderRules),
            hasNativePatches: Boolean(entry.hasNativePatches),
            hasFlows: Boolean(entry.hasFlows),
            loadOrderRulesFileName: entry.loadOrderRulesFileName as string | undefined,
            dependencyPacks: entry.dependencyPacks as string[],
          };
        } else {
          header = await readPackHeader(packPath, true);
          cache[packPath] = {
            size: stat.size,
            lastChangedLocal: stat.mtimeMs,
            isMovie: header.isMovie,
            hasStartpos: header.hasStartpos,
            hasLoadOrderRules: header.hasLoadOrderRules ?? false,
            hasNativePatches: header.hasNativePatches ?? false,
            hasFlows: header.hasFlows ?? false,
            loadOrderRulesFileName: header.loadOrderRulesFileName,
            dependencyPacks: header.dependencyPacks,
          };
        }
        if (header.hasLoadOrderRules) {
          const { readPack } = await import("../../src/packFileSerializer");
          const packed = await readPack(packPath, {
            filesToRead: [header.loadOrderRulesFileName ?? "whmm\\load_order.whmm"],
            skipParsingTables: true,
          });
          const file = packed.packedFiles.find(({ name }) => isLoadOrderRulesPackedFilePath(name));
          if (file?.buffer) parseLoadOrderRulesFile(decodePackedTextBuffer(file.buffer), path.basename(packPath));
        }
        found.push({ path: packPath, header });
      } catch {
        skipped.push(packPath);
      }
    }
  });
  await Promise.all(workers);
  await fs.writeFile(cachePath, await compress(Buffer.from(JSON.stringify(cache), "utf8"), 1));
  return { packs: found.length, skipped: skipped.length, cacheEntries: Object.keys(cache).length };
};

const scanCustomizableModsSourcePinned = async () => {
  sourcePinPrivateClosures();
  const { readPack } = await import("../../src/packFileSerializer");
  const cachePath = path.join(userData, "customizable-mods-cache.json");
  let cache: Record<string, { size: number; lastChangedLocal: number; customizableTables: string[] }> = {};
  try {
    cache = JSON.parse(await fs.readFile(cachePath, "utf8"));
  } catch {
    cache = {};
  }
  const patterns = customizableTableNames.map((table) => `db\\${table}\\`);
  patterns.push("whmmflows\\");
  const result: Record<string, string[]> = {};
  const ordered = [...modPaths].sort((a, b) => a.localeCompare(b));
  let readCount = 0;
  let failedPackCount = 0;
  for (const packPath of ordered) {
    const stat = await fs.stat(packPath);
    const cached = cache[packPath];
    if (cached && cached.size === stat.size && cached.lastChangedLocal === stat.mtimeMs) {
      result[packPath] = cached.customizableTables;
      continue;
    }
    let pack;
    try {
      pack = await readPack(packPath, { skipParsingTables: true });
    } catch {
      // The installed corpus includes a malformed dbclone pack that production's
      // readModsByPath omits after parser failure. Keep the exception count visible separately.
      failedPackCount++;
      continue;
    }
    const found = patterns.filter((pattern) =>
      pattern === "whmmflows\\"
        ? pack.packedFiles.some(({ name }) => name.trim().replaceAll("/", "\\").toLowerCase().startsWith(pattern))
        : pack.packedFiles.some(({ name }) => name.startsWith(pattern)),
    );
    cache[packPath] = { size: stat.size, lastChangedLocal: stat.mtimeMs, customizableTables: found };
    readCount++;
    if (found.length > 0) result[packPath] = found;
  }
  if (readCount > 0) await fs.writeFile(cachePath, JSON.stringify(cache, null, 2), "utf8");
  createHash("sha256").update(JSON.stringify(result)).digest("hex");
  return {
    packs: ordered.length,
    readCount,
    failedPackCount,
    cachedCount: ordered.length - readCount - failedPackCount,
    results: Object.keys(result).length,
  };
};

const resetIntoFreshUserData = async (clear = true) => {
  if (clear) await fs.rm(userData, { recursive: true, force: true });
  await configure();
};

const runScenario = async () => {
  prepareInputs();
  await resetIntoFreshUserData();
  switch (scenario) {
    case "wvpi-cold":
    case "wvpi-warm": {
      const store = await import("../../src/vanillaPackIndex/store");
      const packFilesCache = await import("../../src/vanillaPackFilesCache");
      const request = store.captureVanillaPackIndexRequest();
      const cachePath = store.getVanillaPackIndexFilePath("wh3");
      let before: Awaited<ReturnType<typeof fs.stat>> | undefined;
      if (scenario.endsWith("warm")) {
        const primed = await store.resolveVanillaPackIndex(request);
        expect(primed.arg?.path).toBe(cachePath);
        await packFilesCache.saveVanillaPackFilesCache();
        packFilesCache.releasePackFileCachesAfterLaunch();
        store.clearVanillaPackIndexCache();
        before = await fs.stat(cachePath);
      }
      const measured = await measure(async () => {
        const resolved = await store.resolveVanillaPackIndex(request);
        expect(resolved.arg?.path).toBe(cachePath);
        expect(resolved.index).toBeTruthy();
        return {
          diskHit: scenario.endsWith("warm"),
          indexedFiles: resolved.index?.block.count,
          persisted: resolved.arg?.path === cachePath,
        };
      });
      if (before) {
        const after = await fs.stat(cachePath);
        expect(after.size).toBe(before.size);
        expect(after.mtimeMs).toBe(before.mtimeMs);
        expect(measured.netCacheGrowthBytes).toBe(0);
      } else {
        // resolveVanillaPackIndex can queue a separate WVFC write while reading pack indexes.
        // Flush that side effect after timing so cold WVPI latency only covers resolve + persistence.
        await packFilesCache.saveVanillaPackFilesCache();
        packFilesCache.releasePackFileCachesAfterLaunch();
      }
      return { ...measured, outOfBandWvfcFlush: !before };
    }
    case "wdbc-cold":
    case "wdbc-warm": {
      // `WHMM_S9_BENCH_IMPL=ts` times the TypeScript store through a copy of the pre-S9-4 module (the path in
      // `WHMM_S9_BENCH_TS_DB_STORE`), `rust` (the default) times the adapter the app uses now.
      const rust = process.env.WHMM_S9_BENCH_IMPL !== "ts";
      if (rust) {
        const main = await import("../../src/vanillaDbCache/main");
        const native = await import("../../src/vanillaCacheNative");
        if (scenario.endsWith("warm")) {
          expect(await main.getMainVanillaDbCachePath("wh3")).toBeTruthy();
          native.vanillaCacheGeneration.invalidate(); // a disk hit: the confirmed pair is dropped
        }
        const sample = await measure(async () => {
          const filePath = await main.getMainVanillaDbCachePath("wh3");
          expect(filePath).toBeTruthy();
          return { diskHit: scenario.endsWith("warm"), readerOpened: !!filePath };
        });
        return sample;
      }
      const store = (await import(
        process.env.WHMM_S9_BENCH_TS_DB_STORE!
      )) as typeof import("../../src/vanillaDbCache/store");
      if (scenario.endsWith("warm")) {
        expect(await store.getVanillaDbCacheReader()).toBeTruthy();
        expect(fsSync.existsSync(store.getVanillaDbCacheFilePath("wh3"))).toBe(true);
        store.closeVanillaDbCacheReaders();
      }
      const sample = await measure(async () => {
        const reader = await store.getVanillaDbCacheReader();
        expect(reader).toBeTruthy();
        return { diskHit: scenario.endsWith("warm"), readerOpened: !!reader };
      });
      store.closeVanillaDbCacheReaders();
      return sample;
    }
    case "wlcc-cold":
    case "wlcc-warm": {
      const packs = await import("../../src/vanillaLocCache/packs");
      const packPaths = packs.getVanillaLocalisationPackPaths(allVanillaPackNames, "en", dataFolder);
      if (process.env.WHMM_S9_BENCH_IMPL !== "ts") {
        const main = await import("../../src/vanillaLocCache/main");
        const native = await import("../../src/vanillaCacheNative");
        const request = { game: "wh3", packPaths } as const;
        if (scenario.endsWith("warm")) {
          const warmed = await main.ensureMainVanillaLocCachePath(request);
          expect(warmed).toBeTruthy();
          // A disk hit: the confirmed pair and Rust's open handle are dropped, so the `.id` and the whole-file hash run.
          native.vanillaCacheGeneration.invalidate();
          await (await import("../../src/backend/main")).createMainCommands().vanillaCacheClose({ path: warmed! });
        }
        return measure(async () => {
          const filePath = await main.ensureMainVanillaLocCachePath(request);
          expect(filePath).toBeTruthy();
          return { diskHit: scenario.endsWith("warm"), readerOpened: !!filePath };
        });
      }
      const source = await import("../../src/vanillaLocCache/exactSource");
      const store = await import("../../src/vanillaLocCache/store");
      // The pack set is indexed inside the timing: the Rust ensure indexes it too.
      const open = async () => {
        const packSet = source.indexExactVanillaLocPackSet(packPaths, "wh3", "gui");
        return store.openOrBuildVanillaLocCache({
          userDataPath: userData,
          game: "wh3",
          packPaths,
          sourceFormat: source.VANILLA_LOC_CACHE_EXACT_SOURCE_FORMAT,
          decoderRevision: source.VANILLA_LOC_CACHE_DECODER_REVISION,
          orderFingerprint: packSet.orderFingerprint,
          packSet,
        });
      };
      if (scenario.endsWith("warm")) {
        expect(await open()).toBeTruthy();
        store.closeVanillaLocCaches();
      }
      const sample = await measure(async () => {
        const reader = await open();
        expect(reader).toBeTruthy();
        return { diskHit: scenario.endsWith("warm"), readerOpened: !!reader };
      });
      store.closeVanillaLocCaches();
      return sample;
    }
    case "wvfc-empty":
    case "wvfc-full":
    case "wvfc-data-packs": {
      const { ensureWh3AssetHostVanillaCache } = await import("../../src/wh3AssetHostVanillaCache");
      const packFilesCache = await import("../../src/vanillaPackFilesCache");
      if (scenario === "wvfc-data-packs") {
        const appData = (await import("../../src/appData")).default;
        const { gameToVanillaPacksData } = await import("../../src/supportedGames");
        const { ensureNativeVanillaPackFilesCache } = await import("../../src/vanillaCacheNative");
        const { readPack } = await import("../../src/packFileSerializer");
        const manifestNames = [...appData.allVanillaPackNames];
        const manifestLower = new Set(manifestNames.map((name) => name.toLowerCase()));
        const packPaths = gameToVanillaPacksData.wh3
          .map(({ name }) => name)
          .filter((name) => manifestLower.has(name.toLowerCase()))
          .map((name) => path.join(dataFolder, name))
          .filter((packPath) => fsSync.existsSync(packPath));
        const measured = await measure(async () => {
          for (const packPath of packPaths) {
            await readPack(packPath, { skipParsingTables: true });
          }
          if (packFilesCache.shouldUseVanillaPackFilesCacheWriter()) {
            await packFilesCache.saveVanillaPackFilesCache();
            return { engine: "typescript", refreshedPacks: packPaths.length };
          }
          const ensured = await ensureNativeVanillaPackFilesCache({
            game: "wh3",
            dataFolder,
            packNames: manifestNames,
            packPaths,
          });
          expect(ensured?.result.status).toMatch(/^(hit|written)$/);
          return { engine: "rust", refreshedPacks: ensured?.result.refreshed ?? 0 };
        });
        const cachePath = packFilesCache.getVanillaPackFilesCachePath();
        expect(cachePath).toBeTruthy();
        if (keepBenchUserData) preservedWvfcPath = cachePath;
        const compressed = await fs.readFile(cachePath!);
        const { decompress } = await import("../../src/native/zstd");
        const decodedBytes = Buffer.from(await decompress(compressed));
        const { decodeVanillaPackFilesCache } = await import("../../src/vanillaPackFilesCacheFormat");
        const decoded = decodeVanillaPackFilesCache(decodedBytes);
        expect(decoded).toBeTruthy();
        const cacheRecordCount = Object.keys(decoded!.entries).length;
        if (process.env.WHMM_FIDELITY === "1") expect(cacheRecordCount).toBe(packPaths.length);
        return {
          ...measured,
          measuredPath: "runModScan vanilla data-pack reads and flush",
          expectedCacheRecordCount: packPaths.length,
          cacheRecordCount,
          cacheCompressedSha256: createHash("sha256").update(compressed).digest("hex"),
          cacheDecodedSha256: createHash("sha256").update(decodedBytes).digest("hex"),
          cacheRecordFingerprints: fingerprintCacheEntries(decoded!.entries),
          cacheRecordOrder: Object.keys(decoded!.entries),
        };
      }
      if (scenario === "wvfc-full") {
        const primed = await ensureWh3AssetHostVanillaCache();
        expect(primed.rebuiltPacks).toBeGreaterThan(0);
        await packFilesCache.saveVanillaPackFilesCache();
        packFilesCache.releasePackFileCachesAfterLaunch();
      }
      if (scenario === "wvfc-empty") expect(allVanillaPackNames).toHaveLength(271);
      const cachePath = packFilesCache.getVanillaPackFilesCachePath();
      const before = scenario === "wvfc-full" && cachePath ? await fs.stat(cachePath) : undefined;
      const measured = await measure(async () => {
        const result = await ensureWh3AssetHostVanillaCache();
        if (scenario === "wvfc-full") {
          expect(result.cacheHits).toBeGreaterThan(0);
          expect(result.rebuiltPacks).toBe(0);
        } else expect(result.rebuiltPacks).toBeGreaterThan(0);
        return result;
      });
      if (before && cachePath) {
        const after = await fs.stat(cachePath);
        expect(after.size).toBe(before.size);
        expect(after.mtimeMs).toBe(before.mtimeMs);
        expect(measured.netCacheGrowthBytes).toBe(0);
      }
      expect(cachePath).toBeTruthy();
      if (keepBenchUserData) preservedWvfcPath = cachePath;
      const compressed = await fs.readFile(cachePath!);
      const { decompress } = await import("../../src/native/zstd");
      const decodedBytes = Buffer.from(await decompress(compressed));
      const { decodeVanillaPackFilesCache } = await import("../../src/vanillaPackFilesCacheFormat");
      const decoded = decodeVanillaPackFilesCache(decodedBytes);
      expect(decoded).toBeTruthy();
      const cacheRecordCount = Object.keys(decoded!.entries).length;
      const expectedCacheRecordCount = allVanillaPackNames.length;
      if (process.env.WHMM_FIDELITY === "1") expect(cacheRecordCount).toBe(expectedCacheRecordCount);
      return {
        ...measured,
        expectedCacheRecordCount,
        manifestPackCount: allVanillaPackNames.length,
        existingManifestPackCount: existingManifestPackPaths.length,
        cacheRecordCount,
        cacheCompressedSha256: createHash("sha256").update(compressed).digest("hex"),
        cacheDecodedSha256: createHash("sha256").update(decodedBytes).digest("hex"),
        cacheRecordFingerprints: fingerprintCacheEntries(decoded!.entries),
        cacheRecordOrder: Object.keys(decoded!.entries),
      };
    }
    case "default-versions-cold":
    case "default-versions-disk": {
      const loader = await import("../../src/packsDataLoader");
      if (scenario.endsWith("disk")) {
        expect(await loader.getDefaultTableVersions()).toBeTruthy();
        const packFilesCache = await import("../../src/vanillaPackFilesCache");
        await packFilesCache.saveVanillaPackFilesCache();
        packFilesCache.releasePackFileCachesAfterLaunch();
        const cachePath = path.join(userData, "default-table-versions-cache.bin");
        const before = await fs.stat(cachePath);
        await configure(true);
        const currentLoader = await import("../../src/packsDataLoader");
        const measured = await measure(async () => {
          const versions = await currentLoader.getDefaultTableVersions();
          expect(versions && Object.keys(versions).length).toBeGreaterThan(0);
          return { diskHit: true, tables: Object.keys(versions ?? {}).length };
        });
        const after = await fs.stat(cachePath);
        expect(after.size).toBe(before.size);
        expect(after.mtimeMs).toBe(before.mtimeMs);
        expect(measured.netCacheGrowthBytes).toBe(0);
        return measured;
      }
      return measure(async () => {
        const versions = await loader.getDefaultTableVersions();
        expect(versions && Object.keys(versions).length).toBeGreaterThan(0);
        return { diskHit: false, tables: Object.keys(versions ?? {}).length };
      });
    }
    case "header-scan-cold":
    case "header-scan-warm": {
      if (scenario.endsWith("warm")) await scanHeadersSourcePinned();
      return measure(async () => {
        const result = await scanHeadersSourcePinned();
        if (scenario.endsWith("warm")) expect(result.cacheEntries).toBe(modPaths.length);
        return result;
      });
    }
    case "customizable-cold":
    case "customizable-warm": {
      if (scenario.endsWith("warm")) await scanCustomizableModsSourcePinned();
      return measure(async () => {
        const result = await scanCustomizableModsSourcePinned();
        if (scenario.endsWith("warm")) expect(result.readCount).toBe(0);
        return result;
      });
    }
    default:
      throw new Error(`Unknown WHMM_S9_BENCH_CASE=${scenario}`);
  }
};

afterEach(async () => {
  if (!userData) return;
  try {
    const cache = await import("../../src/vanillaPackFilesCache");
    await cache.saveVanillaPackFilesCache();
  } finally {
    if (!keepBenchUserData) await fs.rm(userData, { recursive: true, force: true });
  }
});

const benchIt = enabled ? it : it.skip;
benchIt(
  `S9 Step 4 cache benchmark: ${scenario || "set WHMM_S9_BENCH_CASE"}`,
  async () => {
    if (!enabled) return;
    expect(scenario).not.toBe("");
    const sample = await runScenario();
    const output = samplePath;
    await fs.mkdir(path.dirname(output), { recursive: true });
    let preservedWvpiPath: string | undefined;
    if (scenario === "wvpi-cold" && process.env.WHMM_S9_BENCH_PRESERVE_WVPI === "1") {
      const store = await import("../../src/vanillaPackIndex/store");
      const cachePath = store.getVanillaPackIndexFilePath("wh3");
      preservedWvpiPath = `${output}.wvpi`;
      await fs.copyFile(cachePath, preservedWvpiPath);
    }
    await fs.writeFile(
      output,
      JSON.stringify(
        {
          scenario,
          processId: process.pid,
          date: new Date().toISOString(),
          gameData: dataFolder,
          installedPackCount: vanillaPackPaths.length,
          installedModScanPackCount: modPaths.length,
          customizableInput:
            "four renderer tables plus whmmflows; all installed non-vanilla mod paths are used as a stress corpus",
          userData: "temporary",
          preservedWvpiPath,
          preservedWvfcPath,
          engine: "typescript-store-path; WLCC and WDBC delegate payload construction to the existing native builder",
          privateClosures: ["header-scan-cold/warm", "customizable-cold/warm"],
          coldDiskCaveat: "Cold means an empty temporary cache; Windows OS file cache may be warm.",
          cacheTimingNote:
            scenario === "wvpi-cold"
              ? "Any separately queued WVFC companion-cache write is flushed after the measured resolve interval."
              : scenario === "wvfc-full"
                ? "WVFC is primed, flushed, and released before timing; the measured run is the disk-hit path."
                : undefined,
          ...sample,
        },
        null,
        2,
      ),
    );
  },
  180_000,
);
