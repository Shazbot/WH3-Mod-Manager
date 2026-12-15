import { mkdir, mkdtemp, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { monitorEventLoopDelay, performance } from "node:perf_hooks";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { constants, zstdCompress } from "node:zlib";
import hash from "object-hash";
import { expect } from "vitest";
import appData from "../../../src/appData";
import { createFlowExecutionContext } from "../../../src/flowExecutionSupport";
import { captureFlowOutputStamps, checkCachedFlowOutputs } from "../../../src/launchFlowOutputs";
import { deserializeNodeGraph, prepareGraphForExecution } from "../../../src/nodeGraph/graphSerialization";
import { isPackedFlowName } from "../../../src/nodeGraph/flowPackOperations";
import { executeNodeGraph } from "../../../src/nodeGraphExecutor";
import { readPackIndex, readPayload } from "../../../src/packCore";
import { gameToVanillaPacksData } from "../../../src/supportedGames";
import { getDefaultTableVersions } from "../../../src/packsDataLoader";
import { getSchemaForGame } from "../../../src/schema";
import { executeManualGraphNatively, flowsNative, runLaunchFlows } from "../../../src/utility/flowsNative";
import { CORPUS_CASES, DATA_FOLDER, listWatchedFolders, readVanillaPackNames } from "./corpus";
import { tsDeepCloneReferences } from "../cacheParity/deepCloneRequest";
import { runLaunchSection } from "./launchDriver";
import { writableAppData } from "../writableAppData";

import { asWritable } from "../writableAppData";
const resolutionMs = 5;

/** Writes the TypeScript (v16) cache file the way `saveFlowExecutionCache` does. */
async function writeTsCacheFile(directory: string, cache: unknown) {
  const bytes = await promisify(zstdCompress)(Buffer.from(JSON.stringify(cache), "utf8"), {
    params: { [constants.ZSTD_c_compressionLevel]: 1 },
  });
  await writeFile(path.join(directory, "flow-execution-cache.bin"), bytes);
}

async function measure<T>(execute: () => Promise<T>) {
  const lag = monitorEventLoopDelay({ resolution: resolutionMs });
  const startRss = process.memoryUsage.rss();
  let peakRss = startRss;
  const sample = () => {
    peakRss = Math.max(peakRss, process.memoryUsage.rss());
  };
  const timer = setInterval(sample, resolutionMs);
  lag.enable();
  await delay(2 * resolutionMs);
  lag.reset();
  const start = performance.now();
  try {
    const result = await execute();
    const elapsedMs = performance.now() - start;
    sample();
    await delay(resolutionMs);
    return {
      result,
      elapsedMs,
      maxTimerDelayMs: lag.max / 1e6,
      startRssMiB: startRss / 1024 ** 2,
      peakRssMiB: peakRss / 1024 ** 2,
    };
  } finally {
    clearInterval(timer);
    lag.disable();
  }
}

const withoutValue = <T>(measurement: Awaited<ReturnType<typeof measure<T>>>) => {
  const { result: _result, ...numbers } = measurement;
  return numbers;
};

const identity = { normalizeText: (text: string) => text, normalizeJson: <T>(value: T) => value };
const optionsForMiss = { "__benchmark_unused__.pack": {} };

async function largestFlow() {
  let largest;
  for (const corpusCase of CORPUS_CASES) {
    for (const mod of corpusCase.mods) {
      const pack = readPackIndex(mod.path, { game: "wh3" });
      for (const entry of pack.entries.filter((item) => isPackedFlowName(item.name))) {
        if (largest && entry.file_size <= largest.entry.file_size) continue;
        largest = { corpusCase, mod, entry, pack };
      }
    }
  }
  if (!largest) throw new Error("No benchmark flow packs were found");
  return { ...largest, text: (await readPayload(largest.pack, largest.entry)).toString("utf8") };
}

/** Measures the flow section through the production adapter and the TypeScript launch harness, with no game launch. */
export async function benchmarkLaunchFlows(userDataPath: string, caseName = "corpus-all-seven-launch") {
  const corpusCase = CORPUS_CASES.find((item) => item.name === caseName)!;
  const watched = {
    ...corpusCase,
    mods: [...new Map(CORPUS_CASES.flatMap((item) => item.mods).map((mod) => [mod.path, mod])).values()],
  };
  const before = listWatchedFolders(watched);
  const root = await mkdtemp(path.join(tmpdir(), "whmm-flow-launch-bench-"));
  const folders = appData.gamesToGameFolderPaths.wh3;
  const previous = {
    game: appData.currentGame,
    gamePath: folders.gamePath,
    dataFolder: folders.dataFolder,
    enabled: appData.enabledMods,
    all: appData.allMods,
    vanilla: appData.allVanillaPackNames,
  };
  writableAppData().currentGame = "wh3";
  folders.dataFolder = DATA_FOLDER;
  asWritable(appData).allVanillaPackNames = new Set(readVanillaPackNames());
  const setMods = (mods: typeof corpusCase.mods) => {
    asWritable(appData).enabledMods = mods as Mod[];
    asWritable(appData).allMods = appData.enabledMods;
  };
  setMods(corpusCase.mods);
  try {
    const [tsGame, rustGame, tsCache, rustCache] = ["game-ts", "game-rust", "cache-ts", "cache-rust"].map((item) =>
      path.join(root, item),
    );
    await Promise.all([tsGame, rustGame, tsCache, rustCache].map((dir) => mkdir(dir)));
    // Both sides use the same installed packs and the same prebuilt vanilla cache files.
    folders.gamePath = tsGame;
    await getSchemaForGame("wh3");
    await flowsNative.ensureVanillaCaches();
    await getDefaultTableVersions();
    await tsDeepCloneReferences("wh3");

    const signature = async (userFlowOptions: UserFlowOptions) => {
      const stamp = async (file: string) => {
        const { size, mtimeMs } = await stat(file);
        return { path: file, size, mtimeMs };
      };
      const sorted = (a: { path: string }, b: { path: string }) => a.path.localeCompare(b.path);
      const enabledMods = await Promise.all(
        corpusCase.mods.map(async (mod) => ({
          ...(await stamp(mod.path)),
          name: mod.name,
          loadOrder: null,
        })),
      );
      const vanillaPacks = [];
      for (const pack of gameToVanillaPacksData.wh3) vanillaPacks.push(await stamp(path.join(DATA_FOLDER, pack.name)));
      return hash({
        cacheVersion: 16,
        game: "wh3",
        gamePath: tsGame,
        enabledMods: enabledMods.sort(sorted),
        vanillaPacks: vanillaPacks.sort(sorted),
        userFlowOptions,
        packDataOverwrites: {},
      });
    };
    let tsEntry: { signatureHash: string; createdFlowPackFiles: unknown } | undefined;
    const runTs = async (userFlowOptions: UserFlowOptions) => {
      folders.gamePath = tsGame;
      const signatureHash = await signature(userFlowOptions);
      const outputDir = path.join(tsGame, "whmm_flows");
      if (tsEntry?.signatureHash === signatureHash) {
        const check = checkCachedFlowOutputs(outputDir, tsEntry.createdFlowPackFiles);
        if (check.reusable) return { paths: check.packPaths, hit: true };
      }
      const result = await runLaunchSection(
        { userFlowOptions },
        corpusCase.mods,
        {
          root,
          gamePath: tsGame,
          dataFolder: DATA_FOLDER,
          modsFolder: "",
          modPath: (name) => name,
          dispose: async () => {},
        },
        identity,
      );
      if (result.launchError) throw new Error(`The TypeScript benchmark failed: ${result.launchError}`);
      const paths = result.finalize?.createdFlowPacks ?? [];
      // A flow with errors stores no cache entry (the case is not cacheable), so a repeat is a full run again.
      if (result.cache?.action !== "stored") return { paths, hit: false };
      tsEntry = {
        ...(result.cache.entry as { signatureHash: string; createdFlowPackFiles: unknown }),
        signatureHash,
        createdFlowPackFiles: captureFlowOutputStamps(outputDir, paths),
      };
      await writeTsCacheFile(tsCache, { version: 16, byGame: { wh3: tsEntry } });
      return { paths, hit: false };
    };
    const runRust = async (userFlowOptions: UserFlowOptions) => {
      folders.gamePath = rustGame;
      const messages: string[] = [];
      const result = await runLaunchFlows({
        mods: corpusCase.mods,
        gamePath: rustGame,
        dataFolder: DATA_FOLDER,
        userDataPath: rustCache,
        appVersion: "0.0.0-flow-bench",
        legacyVanillaNames: gameToVanillaPacksData.wh3.map((pack) => pack.name),
        userFlowOptions,
        packDataOverwrites: {},
        packPathSubstitutes: new Map(),
        onProgress: ({ message }) => {
          if (message) messages.push(message);
        },
      });
      if (!result || result.launchError)
        throw new Error(result?.launchError ?? "The Rust launch adapter was unavailable");
      return { paths: result.createdFlowPacks, hit: messages.includes("Using cached flow output...") };
    };

    const tsCold = await measure(() => runTs({}));
    const cacheable = tsEntry !== undefined;
    const rustCold = await measure(() => runRust({}));
    const tsHit = await measure(() => runTs({}));
    const rustHit = await measure(() => runRust({}));
    const tsMiss = await measure(() => runTs(optionsForMiss));
    const rustMiss = await measure(() => runRust(optionsForMiss));
    for (const [ts, rust, hit] of [
      [tsCold, rustCold, false],
      [tsHit, rustHit, true],
      [tsMiss, rustMiss, false],
    ] as const) {
      const expected = hit && cacheable;
      expect(ts.result.hit).toBe(expected);
      expect(rust.result.hit).toBe(expected);
      // Text flows stamp their file name with the clock (`textflow_DDMMYY_HHMMSS`).
      const names = (paths: string[]) => paths.map((file) => path.basename(file).replace(/_\d{6}_\d{6}/, "_<time>"));
      expect(names(rust.result.paths)).toEqual(names(ts.result.paths));
    }

    const selected = await largestFlow();
    setMods(selected.corpusCase.mods);
    const graph = deserializeNodeGraph(selected.text);
    const flowExecution = {
      flowFileName: selected.entry.name,
      flowSourcePackPath: selected.mod.path,
      flowSourcePackName: selected.mod.name,
    };
    const prepared = () =>
      prepareGraphForExecution({
        nodes: graph.nodes,
        edges: graph.edges,
        flowSourcePack: selected.mod.path,
        flowOptions: graph.serializedGraph.options,
      });
    folders.gamePath = tsGame;
    const tsManual = await measure(async () => {
      const executionContext = createFlowExecutionContext();
      Object.assign(executionContext, { ...flowExecution, isManualRun: true });
      const result = await executeNodeGraph({ ...prepared(), executionContext });
      return { success: result.success, totalExecuted: result.totalExecuted, successCount: result.successCount };
    });
    folders.gamePath = rustGame;
    const rustManual = await measure(async () => {
      const result = await executeManualGraphNatively({ ...prepared(), flowExecution });
      if (!result) throw new Error("The Rust manual flow adapter was unavailable");
      return { success: result.success, totalExecuted: result.totalExecuted, successCount: result.successCount };
    });
    expect(rustManual.result).toEqual(tsManual.result);

    return {
      launchCase: corpusCase.name,
      cacheable,
      manualFlow: {
        mod: selected.mod.name,
        name: selected.entry.name,
        storedBytes: selected.entry.file_size,
        ...tsManual.result,
      },
      ts: {
        cold: withoutValue(tsCold),
        warmHit: withoutValue(tsHit),
        warmMiss: withoutValue(tsMiss),
        manual: withoutValue(tsManual),
      },
      rust: {
        cold: withoutValue(rustCold),
        warmHit: withoutValue(rustHit),
        warmMiss: withoutValue(rustMiss),
        manual: withoutValue(rustManual),
      },
    };
  } finally {
    writableAppData().currentGame = previous.game;
    folders.gamePath = previous.gamePath;
    folders.dataFolder = previous.dataFolder;
    asWritable(appData).enabledMods = previous.enabled;
    asWritable(appData).allMods = previous.all;
    asWritable(appData).allVanillaPackNames = previous.vanilla;
    await rm(root, { recursive: true, force: true });
    expect(listWatchedFolders(watched), "a real folder changed during the benchmark").toEqual(before);
  }
}
