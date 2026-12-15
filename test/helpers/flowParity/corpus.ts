import { defaultRustFlowCommands, RustEngineMarkerError } from "./engine";
import { createHash } from "node:crypto";
import { createReadStream, existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import appData from "../../../src/appData";
import { getDefaultTableVersions } from "../../../src/packsDataLoader";
import { DBNameToDBVersions, getSchemaFilePath, getSchemaForGame } from "../../../src/schema";
import { getVanillaPackIndex } from "../../../src/vanillaPackIndex/store";
import { readPackIndex, readPayload } from "../../../src/packCore";
import { flowsNative, modLoadOrderPaths } from "../../../src/utility/flowsNative";
import { DEFAULT_DETERMINISM, installDeterminism } from "./determinism";
import { findMismatch } from "./fixtures";
import {
  pruneToCovered,
  relaxEngineText,
  runRustLive,
  runTsLive,
  type LiveObservation,
  type PrunedGraph,
} from "./liveData";
import { runLaunchSection } from "./launchDriver";
import { createPathNormalizer, describeOutputFiles, snapshotFolder } from "./normalize";
import type { FlowOutputFile, FlowParityObservation } from "./types";
import { writableAppData } from "../writableAppData";

import { asWritable } from "../writableAppData";
/**
 * Real-corpus goldens (S7-0 step 3). Opt-in (`WHMM_FLOW_CORPUS=1`), read only: the installed mods and the real game's
 * vanilla packs are read in place; every output goes to a temp game folder; the vanilla caches and the default table
 * version cache go to a temp userData folder (the test mocks `electron.app.getPath`).
 */
export const GAME_ROOT =
  process.env.WHMM_FLOW_CORPUS_GAME ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III";
export const WORKSHOP_ROOT =
  process.env.WHMM_FLOW_CORPUS_WORKSHOP ?? "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710";
export const APPDATA_FOLDER = path.join(process.env.APPDATA ?? "", "wh3mm");
export const DATA_FOLDER = path.join(GAME_ROOT, "data");

export const CORPUS_GOLDEN_ROOT =
  process.env.WHMM_FLOW_CORPUS_GOLDEN_DIR ?? path.resolve(__dirname, "../../fixtures/flowParityCorpus");

interface CorpusMod {
  name: string;
  /** Absolute path of the pack, read in place. */
  path: string;
}

const workshopMod = (id: string, name: string): CorpusMod => ({ name, path: path.join(WORKSHOP_ROOT, id, name) });

/** The packs of audit section 6 that carry flows (the data-folder copies of the Workshop packs are the same files). */
export const CORPUS_MODS = {
  garrison: workshopMod("3249979615", "bjg_basic_custom_garrison.pack"),
  unitMultiplierSemHp: workshopMod("3630614272", "pj_unitmultiplier_sem_hp.pack"),
  unitMultiplier: workshopMod("3624585761", "pj_unitmultiplier.pack"),
  autoSkillDump: workshopMod("3635962584", "pj_auto_skill_dump.pack"),
  coreLib: workshopMod("3617792711", "bjg_core_lib.pack"),
  variantSelector: workshopMod("3629192206", "pj_automatic_variant_selector.pack"),
  vpUiPanel: { name: "bjg_vp_ui_panel.pack", path: path.join(DATA_FOLDER, "bjg_vp_ui_panel.pack") },
} as const satisfies Record<string, CorpusMod>;

/** Third-party unit mods (read only, digests only in the golden): they give the garrison generator rows to work on. */
const UNIT_MODS = {
  sigmarsHeirs: workshopMod("3179981583", "!!!Sigmars_Heirs_LITE.pack"),
  dogsOfWar: workshopMod("3400152543", "@xou_dogs_of_war.pack"),
} as const satisfies Record<string, CorpusMod>;

/** Flow packs that live in the data folder (read only), added to the corpus with the lookups and Native Patch (S7-3). */
const DATA_MODS = {
  srtarst: { name: "srtarst.pack", path: path.join(DATA_FOLDER, "srtarst.pack") },
  unitmultiplierData: { name: "unitmultiplier.pack", path: path.join(DATA_FOLDER, "unitmultiplier.pack") },
  // The one corpus pack with a Native Patch node (S7-3 step 4).
  targetTestFlow: { name: "target_test_flow.pack", path: path.join(DATA_FOLDER, "target_test_flow.pack") },
} as const satisfies Record<string, CorpusMod>;

export interface CorpusCase {
  name: string;
  description: string;
  /** Enabled mods in load order. */
  mods: CorpusMod[];
}

export const CORPUS_CASES: CorpusCase[] = [
  ...Object.values(CORPUS_MODS).map((mod) => ({
    name: `corpus-${mod.name.replace(/\.pack$/, "")}`,
    description: `${mod.name} alone, enabled with the vanilla packs of the real game.`,
    mods: [mod as CorpusMod],
  })),
  ...Object.values(DATA_MODS).map((mod) => ({
    name: `corpus-${mod.name.replace(/\.pack$/, "")}`,
    description: `${mod.name} alone (a copy in the game's data folder, read in place), enabled with the vanilla packs of the real game.`,
    mods: [mod as CorpusMod],
  })),
  {
    name: "corpus-garrison-with-unit-mods",
    description:
      "The garrison generator with two third-party unit mods enabled before it (it generates rows for units the vanilla game does not have; alone it fails with No input tables found).",
    mods: [UNIT_MODS.sigmarsHeirs, UNIT_MODS.dogsOfWar, CORPUS_MODS.garrison],
  },
  {
    name: "corpus-all-seven-launch",
    description:
      "All seven corpus packs enabled together, in the order of audit section 6 (one launch: counters and outputs shared).",
    mods: Object.values(CORPUS_MODS) as CorpusMod[],
  },
];

const sha256File = (file: string): Promise<string> =>
  new Promise((resolve, reject) => {
    const hash = createHash("sha256");
    createReadStream(file)
      .on("data", (chunk) => hash.update(chunk))
      .on("end", () => resolve(hash.digest("hex")))
      .on("error", reject);
  });

/** The vanilla pack names, the way the app's mod scan reads them from manifest.txt (first token that ends in .pack). */
export const readVanillaPackNames = (): string[] => {
  const names: string[] = [];
  for (const line of readFileSync(path.join(DATA_FOLDER, "manifest.txt"), "utf8").split("\n")) {
    const found = line.match(/([^\s]+)/);
    if (found && found[1].endsWith(".pack")) names.push(found[1]);
  }
  return names;
};

const VANILLA_HASH_LIMIT_BYTES = 32_000_000;

export interface InputPackRecord {
  name: string;
  size: number;
  mtimeMs: number;
  sha256?: string;
}

export interface CorpusInputs {
  mods: InputPackRecord[];
  vanillaPackCount: number;
  /** Every vanilla pack in manifest order that exists. SHA-256 only up to 32 MB each (the packs total 99 GB). */
  vanilla: InputPackRecord[];
}

const record = async (name: string, file: string, hash: boolean): Promise<InputPackRecord> => {
  const stat = statSync(file);
  return { name, size: stat.size, mtimeMs: stat.mtimeMs, ...(hash ? { sha256: await sha256File(file) } : {}) };
};

export const readCorpusInputs = async (corpusCase: CorpusCase): Promise<CorpusInputs> => {
  const mods: InputPackRecord[] = [];
  for (const mod of corpusCase.mods) mods.push(await record(mod.name, mod.path, true));
  const vanilla: InputPackRecord[] = [];
  for (const name of readVanillaPackNames()) {
    const file = path.join(DATA_FOLDER, name);
    if (!existsSync(file)) continue;
    vanilla.push(await record(name, file, statSync(file).size <= VANILLA_HASH_LIMIT_BYTES));
  }
  return { mods, vanillaPackCount: vanilla.length, vanilla };
};

/** The first input that differs from the recorded one (a Steam update, a changed mod), or undefined. */
export const findChangedInput = (recorded: CorpusInputs, current: CorpusInputs): string | undefined => {
  const compare = (kind: string, before: InputPackRecord[], now: InputPackRecord[]) => {
    const byName = new Map(now.map((entry) => [entry.name, entry]));
    for (const entry of before) {
      const other = byName.get(entry.name);
      if (!other) return `${kind} pack ${entry.name} is missing`;
      if (other.size !== entry.size) return `${kind} pack ${entry.name} changed size (${entry.size} -> ${other.size})`;
      if (other.mtimeMs !== entry.mtimeMs) return `${kind} pack ${entry.name} changed its modified time`;
      if (entry.sha256 && other.sha256 !== entry.sha256) return `${kind} pack ${entry.name} changed content`;
    }
    return before.length === now.length
      ? undefined
      : `the ${kind} pack list changed (${before.length} -> ${now.length})`;
  };
  return compare("mod", recorded.mods, current.mods) ?? compare("vanilla", recorded.vanilla, current.vanilla);
};

export interface FolderListing {
  folder: string;
  entries: Array<{ path: string; size: number; mtimeMs: number }>;
}

/** Names, sizes and mtimes under `folder` down to `depth` levels; missing folders list as empty. */
export const listFolder = (folder: string, depth = 1): FolderListing => {
  const entries: FolderListing["entries"] = [];
  const walk = (current: string, level: number) => {
    let names: string[];
    try {
      names = readdirSync(current).sort();
    } catch {
      return;
    }
    for (const name of names) {
      const full = path.join(current, name);
      let stat;
      try {
        stat = statSync(full);
      } catch {
        continue;
      }
      entries.push({ path: path.relative(folder, full).replace(/\\/g, "/"), size: stat.size, mtimeMs: stat.mtimeMs });
      if (stat.isDirectory() && level < depth) walk(full, level + 1);
    }
  };
  walk(folder, 1);
  return { folder, entries };
};

/** The real folders the run must leave untouched: game data, game whmm_flows, each pack's Workshop folder, `%APPDATA%\wh3mm`. */
export const listWatchedFolders = (corpusCase: CorpusCase): FolderListing[] => [
  listFolder(DATA_FOLDER, 1),
  listFolder(path.join(GAME_ROOT, "whmm_flows"), 1),
  ...[...new Set(corpusCase.mods.map((mod) => path.dirname(mod.path)))]
    .filter((folder) => folder.toLowerCase().startsWith(WORKSHOP_ROOT.toLowerCase()))
    .map((folder) => listFolder(folder, 1)),
  listFolder(APPDATA_FOLDER, 3),
];

/** Runs one case read only and returns its digest-only observation. `userData` must be a temp folder. */
export const runCorpusCase = async (
  corpusCase: CorpusCase,
  engine: "ts" | "rust" = "ts",
): Promise<FlowParityObservation> => {
  const root = await mkdtemp(path.join(tmpdir(), "whmm-flowcorpus-"));
  const gamePath = path.join(root, "game");
  await mkdir(gamePath, { recursive: true });
  const folders = appData.gamesToGameFolderPaths.wh3;
  const previous = {
    currentGame: appData.currentGame,
    gamePath: folders.gamePath,
    dataFolder: folders.dataFolder,
    enabledMods: appData.enabledMods,
    allMods: appData.allMods,
    allVanillaPackNames: appData.allVanillaPackNames,
  };
  writableAppData().currentGame = "wh3";
  folders.gamePath = gamePath;
  folders.dataFolder = DATA_FOLDER;
  asWritable(appData).enabledMods = corpusCase.mods.map((mod) => ({ name: mod.name, path: mod.path })) as any;
  asWritable(appData).allMods = appData.enabledMods;
  asWritable(appData).allVanillaPackNames = new Set(readVanillaPackNames());
  let restoreDeterminism: (() => void) | undefined;
  try {
    // Everything the flows lazily load is warmed up first (the clock is pinned only for the flows): the real schema, the
    // default table versions, the vanilla pack index and the vanilla DB cache, all cached under the temp userData.
    const schemas = await getSchemaForGame("wh3");
    const defaultTableVersions = await getDefaultTableVersions();
    const caches = await flowsNative.ensureVanillaCaches();

    restoreDeterminism = installDeterminism(DEFAULT_DETERMINISM);
    const normalizer = createPathNormalizer({ gamePath, root }, [
      [DATA_FOLDER, "<DATA>"],
      [WORKSHOP_ROOT, "<WORKSHOP>"],
      [GAME_ROOT, "<REALGAME>"],
    ]);
    const before = await snapshotFolder(root);
    const roots = {
      root,
      gamePath,
      dataFolder: DATA_FOLDER,
      modsFolder: "",
      modPath: (name: string) => name,
      dispose: async () => {},
    };
    let launch;
    if (engine === "rust") {
      const response = await defaultRustFlowCommands.flows_run_launch({
        context: "launch",
        gamePath,
        dataFolder: DATA_FOLDER,
        modsFolder: "",
        appData: {
          currentGame: "wh3",
          enabledMods: corpusCase.mods,
          allMods: corpusCase.mods,
          allVanillaPackNames: [...appData.allVanillaPackNames],
          moddersPrefix: appData.moddersPrefix ?? "",
        },
        schemaPath: getSchemaFilePath("wh3"),
        userDataPath: root,
        modLoadOrder: modLoadOrderPaths(corpusCase.mods),
        vanillaDbCachePath: caches.dbCachePath,
        vanillaPackIndex: caches.vanillaPackIndex,
        onnxRuntimePath: flowsNative.onnxRuntimePath(),
        nativePatchPacks: corpusCase.mods,
        deterministic: DEFAULT_DETERMINISM,
        utcOffsetMinutes: -new Date(DEFAULT_DETERMINISM.nowIso).getTimezoneOffset(),
        launch: {},
        mods: corpusCase.mods,
      });
      if (response.engine !== "rust") throw new RustEngineMarkerError();
      launch = normalizer.normalizeJson(response.launch);
    } else {
      launch = await runLaunchSection({}, corpusCase.mods, roots, normalizer);
    }
    const after = await snapshotFolder(root);
    const files = await describeOutputFiles(
      {
        root,
        gamePath,
        dataFolder: DATA_FOLDER,
        modsFolder: "",
        modPath: (name: string) => name,
        dispose: async () => {},
      },
      before,
      after,
      normalizer,
      true,
    );
    return { runs: [], launch, files };
  } finally {
    restoreDeterminism?.();
    writableAppData().currentGame = previous.currentGame;
    folders.gamePath = previous.gamePath;
    folders.dataFolder = previous.dataFolder;
    asWritable(appData).enabledMods = previous.enabledMods;
    asWritable(appData).allMods = previous.allMods;
    asWritable(appData).allVanillaPackNames = previous.allVanillaPackNames;
    await rm(root, { recursive: true, force: true });
  }
};

export interface CorpusLiveFlow {
  mod: string;
  flow: string;
  pruned: PrunedGraph;
  ts: LiveObservation;
  rust: LiveObservation;
  /** What the flow wrote under its engine's own temp game folder (digests and decoded rows, `<GAME>`-relative). */
  files: { ts: FlowOutputFile[]; rust: FlowOutputFile[] };
  /** Every node type of the flow is covered: the flow ran end to end on both engines. */
  fullyCovered: boolean;
  /**
   * The first difference of the node results, either way round, with the values around it. The node data is dropped
   * after the comparison (a real flow holds hundreds of megabytes of it), so the comparison happens here.
   */
  mismatch?: { forward?: string; reverse?: string; detail: string };
}

const dropNodeData = (observation: LiveObservation) => {
  for (const node of Object.values(observation.nodes)) {
    node.data = undefined;
    node.elseData = undefined;
    node.multiOutputs = undefined;
  }
};

/** The values at a mismatch path in both observations, and the neighbours of an array element. */
const describeMismatch = (path: string, rust: unknown, ts: unknown): string => {
  const keys = path
    .slice(2)
    .split(/\.|(?=\[)/)
    .map((key) => key.replace(/^\[|\]$/g, ""));
  const walk = (root: unknown, parts: string[]) =>
    parts.reduce<any>((value, key) => (value === undefined || value === null ? undefined : value[key]), root);
  const show = (value: unknown) => JSON.stringify(value)?.slice(0, 400);
  const lines = [`MISMATCH ${path}`, ` RUST ${show(walk(rust, keys))}`, ` TS ${show(walk(ts, keys))}`];
  const adjusted = keys.indexOf("adjustedInputData");
  if (adjusted >= 0) {
    const counterpart = [...keys.slice(0, adjusted), "originalData", ...keys.slice(adjusted + 1)];
    lines.push(` ORIGINAL RUST ${show(walk(rust, counterpart))} TS ${show(walk(ts, counterpart))}`);
  }
  const arrayAt = keys.findLastIndex((key) => /^\d+$/.test(key));
  if (arrayAt > 0) {
    const index = Number(keys[arrayAt]);
    for (const neighbour of [index - 1, index, index + 1]) {
      const parts = [...keys.slice(0, arrayAt), String(neighbour)];
      lines.push(` [${neighbour}] RUST ${show(walk(rust, parts))} TS ${show(walk(ts, parts))}`);
    }
  }
  return lines.join("\n");
};

/**
 * Live node-data comparison on the real corpus (S7-1 step 2): every `whmmflows\\` flow of every mod of the case is
 * prepared the way a launch prepares it (default option values), pruned to the covered node types, and run on the TS
 * engine and on the Rust command in the same read-only environment (real mods and vanilla packs, temp game folder).
 */
export const compareCorpusFlowsLive = async (
  corpusCase: CorpusCase,
  options: { cache: boolean } = { cache: true },
): Promise<CorpusLiveFlow[]> => {
  const root = await mkdtemp(path.join(tmpdir(), "whmm-flowcorpus-live-"));
  // Two temp game folders: a flow that saves must not find the other engine's output pack.
  const gamePath = path.join(root, "game");
  const rustGamePath = path.join(root, "game-rust");
  await mkdir(gamePath, { recursive: true });
  await mkdir(rustGamePath, { recursive: true });
  const folders = appData.gamesToGameFolderPaths.wh3;
  const previous = {
    currentGame: appData.currentGame,
    gamePath: folders.gamePath,
    dataFolder: folders.dataFolder,
    enabledMods: appData.enabledMods,
    allMods: appData.allMods,
    allVanillaPackNames: appData.allVanillaPackNames,
  };
  const vanillaNames = readVanillaPackNames();
  writableAppData().currentGame = "wh3";
  folders.gamePath = gamePath;
  folders.dataFolder = DATA_FOLDER;
  asWritable(appData).enabledMods = corpusCase.mods.map((mod) => ({ name: mod.name, path: mod.path })) as any;
  asWritable(appData).allMods = appData.enabledMods;
  asWritable(appData).allVanillaPackNames = new Set(vanillaNames);
  const restoreDeterminism = installDeterminism(DEFAULT_DETERMINISM);
  (globalThis as { __whmmFlowLiveNoCache?: boolean }).__whmmFlowLiveNoCache = !options.cache;
  try {
    // The schema and the vanilla pack index are loaded lazily by the TS flow code.
    await getSchemaForGame("wh3");
    await getDefaultTableVersions();
    await getVanillaPackIndex();
    // TS ensures (builds) the vanilla DB cache and pack index in the temp userData; Rust reads those same files.
    const caches = options.cache ? await flowsNative.ensureVanillaCaches() : {};
    const labels = [
      [DATA_FOLDER, "<DATA>"],
      [WORKSHOP_ROOT, "<WORKSHOP>"],
      [GAME_ROOT, "<REALGAME>"],
    ] as const;
    const normalizer = createPathNormalizer({ gamePath, root }, labels);
    const rustNormalizer = createPathNormalizer({ gamePath: rustGamePath, root }, labels);
    const roots = {
      gamePath,
      dataFolder: DATA_FOLDER,
      modsFolder: "",
      modPath: (name: string) => corpusCase.mods.find((mod) => mod.name === name)?.path ?? name,
    };
    const rustRoots = { ...roots, gamePath: rustGamePath };
    const environment = {
      modPacks: corpusCase.mods.map((mod) => mod.name),
      vanillaPackNames: vanillaNames,
      schemas: DBNameToDBVersions.wh3,
    };
    const results: CorpusLiveFlow[] = [];
    for (const mod of corpusCase.mods) {
      const pack = readPackIndex(mod.path, { game: "wh3" });
      for (const entry of pack.entries.filter((candidate) => candidate.name.toLowerCase().startsWith("whmmflows\\"))) {
        const flow = JSON.parse((await readPayload(pack, entry)).toString("utf8"));
        const pruned = pruneToCovered({
          nodes: flow.nodes,
          connections: flow.connections,
          prepare: { packName: mod.name, options: flow.options ?? [] },
          flowFileName: entry.name,
          flowSourcePackName: mod.name,
        });
        // The TS `prepareFlow` of the corpus reads the real schema; the pruned graph holds no schema-aware node.
        const tsBefore = await snapshotFolder(gamePath);
        // Each Rust request starts its random stream from the seed, so the TypeScript stream starts over for every flow too.
        const restartRandom = installDeterminism(DEFAULT_DETERMINISM);
        let ts: LiveObservation;
        try {
          ts = await runTsLive(pruned, "launch", normalizer.normalizeText, roots);
        } finally {
          restartRandom();
        }
        const tsAfter = await snapshotFolder(gamePath);
        const rustBefore = await snapshotFolder(rustGamePath);
        const rust = await runRustLive(
          pruned,
          "launch",
          environment,
          rustRoots,
          DEFAULT_DETERMINISM,
          rustNormalizer.normalizeText,
          caches,
        );
        const rustAfter = await snapshotFolder(rustGamePath);
        const files = {
          ts: await describeOutputFiles(
            { ...roots, root: gamePath, dispose: async () => {} },
            tsBefore,
            tsAfter,
            normalizer,
            true,
          ),
          rust: await describeOutputFiles(
            { ...rustRoots, root: rustGamePath, dispose: async () => {} },
            rustBefore,
            rustAfter,
            rustNormalizer,
            true,
          ),
        };
        const relaxedTs = relaxEngineText(ts);
        const relaxedRust = relaxEngineText(rust);
        const forward = findMismatch(relaxedRust, relaxedTs);
        const reverse = findMismatch(relaxedTs, relaxedRust);
        const mismatch =
          forward || reverse
            ? { forward, reverse, detail: describeMismatch((forward ?? reverse) as string, relaxedRust, relaxedTs) }
            : undefined;
        dropNodeData(ts);
        dropNodeData(rust);
        results.push({
          mismatch,
          mod: mod.name,
          flow: entry.name,
          pruned,
          ts,
          rust,
          files,
          fullyCovered: pruned.dropped.length === 0,
        });
      }
    }
    return results;
  } finally {
    (globalThis as { __whmmFlowLiveNoCache?: boolean }).__whmmFlowLiveNoCache = false;
    restoreDeterminism();
    writableAppData().currentGame = previous.currentGame;
    folders.gamePath = previous.gamePath;
    folders.dataFolder = previous.dataFolder;
    asWritable(appData).enabledMods = previous.enabledMods;
    asWritable(appData).allMods = previous.allMods;
    asWritable(appData).allVanillaPackNames = previous.allVanillaPackNames;
    await rm(root, { recursive: true, force: true });
  }
};

export interface CacheCheckResult {
  tables: string[];
  fromCache: Array<{ fileName: string; schemaFields: unknown[] | undefined }>;
  fromParse: Array<{ fileName: string; schemaFields: unknown[] | undefined }>;
  /** The same read with one byte flipped in a copy of the cache file. */
  corrupted: { flagged: boolean; reason?: string; fromParse: boolean; tables: CacheCheckResult["fromParse"] };
}

/**
 * Check (d) of S7-1 step 2c: rows from the vanilla DB cache against a full parse of the same tables of the real
 * `db.pack`. TS builds the cache in the temp userData (never in `%APPDATA%`); Rust reads it, then reads the same tables
 * with no cache, then with a copy of the cache whose payload has a flipped byte (it must report the corruption and fall
 * back to the pack). Read only, like the corpus runs.
 */
export const checkVanillaCacheAgainstParse = async (tableNames: string[]): Promise<CacheCheckResult> => {
  const root = await mkdtemp(path.join(tmpdir(), "whmm-flowcache-"));
  const gamePath = path.join(root, "game");
  await mkdir(gamePath, { recursive: true });
  const folders = appData.gamesToGameFolderPaths.wh3;
  const previous = {
    currentGame: appData.currentGame,
    gamePath: folders.gamePath,
    dataFolder: folders.dataFolder,
    enabledMods: appData.enabledMods,
    allMods: appData.allMods,
    allVanillaPackNames: appData.allVanillaPackNames,
  };
  const vanillaNames = readVanillaPackNames();
  writableAppData().currentGame = "wh3";
  folders.gamePath = gamePath;
  folders.dataFolder = DATA_FOLDER;
  asWritable(appData).enabledMods = [] as any;
  asWritable(appData).allMods = [] as any;
  asWritable(appData).allVanillaPackNames = new Set(vanillaNames);
  try {
    await getSchemaForGame("wh3");
    await getDefaultTableVersions();
    await getVanillaPackIndex();
    const caches = await flowsNative.ensureVanillaCaches();
    if (!caches.dbCachePath) throw new Error("TS did not produce a vanilla DB cache");
    const corruptPath = path.join(root, "corrupt-cache.bin");
    const bytes = readFileSync(caches.dbCachePath);
    // The column blocks are checksummed one by one and read lazily. The header, metadata, string pool and checkpoints sit
    // at the front and a damaged one is a miss at open (TS rebuilds): damage the column data from 60% on, so the cache
    // opens and the tables the check reads hit bad blocks.
    const flipped = Buffer.from(bytes);
    for (let at = Math.floor(flipped.length * 0.6); at < flipped.length; at += 997) flipped[at] ^= 0xff;
    writeFileSync(corruptPath, flipped);
    const commands = flowsNative.commands();
    if (!commands) throw new Error("The Rust flow engine needs the WHMM native addon");
    const graph = {
      nodes: [
        {
          id: "pack",
          type: "packfilesdropdown",
          data: { label: "p", type: "packfilesdropdown", selectedPack: "db.pack" },
        },
        {
          id: "tables",
          type: "tableselection",
          data: { label: "t", type: "tableselection", textValue: tableNames.join("\n") },
        },
      ],
      connections: [{ id: "c", sourceId: "pack", targetId: "tables" }],
    };
    const read = async (dbCachePath: string | undefined) => {
      const response = await commands.flowsExecuteGraph({
        context: "manual",
        gamePath,
        dataFolder: DATA_FOLDER,
        modsFolder: "",
        appData: {
          currentGame: "wh3",
          enabledMods: [],
          allMods: [],
          allVanillaPackNames: vanillaNames,
          moddersPrefix: "",
        },
        schemaPath: getSchemaFilePath("wh3"),
        userDataPath: root,
        deterministic: DEFAULT_DETERMINISM,
        includeNodeData: true,
        ...(dbCachePath ? { vanillaDbCachePath: dbCachePath } : {}),
        runs: [
          {
            nodes: graph.nodes,
            connections: graph.connections,
            resetCounters: true,
            freshContext: true,
            flowFileName: "check",
          },
        ],
      } as never);
      const run = response.runs[0] as {
        nodes: Record<string, { success: boolean; error?: string; data?: { tables: any[] } }>;
      };
      const node = run.nodes.tables;
      if (!node?.success) throw new Error(`tableselection failed: ${node?.error}`);
      return {
        response,
        tables: node.data!.tables.map((entry: any) => ({
          fileName: entry.fileName,
          schemaFields: entry.table.schemaFields,
        })),
      };
    };
    const cached = await read(caches.dbCachePath);
    const parsed = await read(undefined);
    const damaged = await read(corruptPath);
    return {
      tables: tableNames,
      fromCache: cached.tables,
      fromParse: parsed.tables,
      corrupted: {
        flagged: damaged.response.vanillaDbCacheCorrupt === true,
        reason: damaged.response.vanillaDbCacheCorruptReason ?? undefined,
        fromParse: JSON.stringify(damaged.tables) === JSON.stringify(parsed.tables),
        tables: damaged.tables,
      },
    };
  } finally {
    writableAppData().currentGame = previous.currentGame;
    folders.gamePath = previous.gamePath;
    folders.dataFolder = previous.dataFolder;
    asWritable(appData).enabledMods = previous.enabledMods;
    asWritable(appData).allMods = previous.allMods;
    asWritable(appData).allVanillaPackNames = previous.allVanillaPackNames;
    await rm(root, { recursive: true, force: true });
  }
};
