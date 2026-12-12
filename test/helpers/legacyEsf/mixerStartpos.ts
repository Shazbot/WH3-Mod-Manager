// Frozen copy of src/mixerStartpos/index.ts (S22-0, HEAD d45b13fa). Only changed: the worker fork is the injected
// `runWorker`, `console.log` / `console.error` are `options.log` / `options.logError`, and `terminateMixerStartposWorker`
// and the timeout are gone. Logic, texts and their order are verbatim. Do not edit.
import * as crypto from "crypto";
import * as fs from "fs";
import * as nodePath from "path";
import { chunkSchemaIntoRows, getDBVersion, resolveKeyValue } from "../../../src/packFileSerializer";
import { readPackIndex, readPayload } from "../../../src/packCore/packFile";
import type { Pack } from "../../../src/packFileTypes";
import { isMixerPackName } from "../../../src/mixerStartpos/mixerPack";
import { requireNativeBinding } from "../../../src/native/loader";

export const MIXER_STARTPOS_CACHE_VERSION = 1;
export const ESF_EDITOR_REVISION = 1;
const CAMPAIGN = "wh3_main_combi";
const STARTPOS_PATH = `campaigns\\${CAMPAIGN}\\startpos.esf`;
const FACTIONS_TABLES_PREFIX = "db\\factions_tables\\";
const CACHE_DIR_NAME = "mixer-startpos";
const KEEP_CACHE_FILES = 3;

export interface LegacyWorkerRequest {
  inputPath: string;
  outputPath: string;
  keys: string[];
}
export interface LegacyWorkerResult {
  removedCount: number;
  keptRegionOwners: string[];
}

/** What the removed `mixerStartposWorker` did, in-process (the napi call it wrapped; `removal.ts`). */
export const legacyNativeWorker = async (request: LegacyWorkerRequest): Promise<LegacyWorkerResult> => {
  const binding = requireNativeBinding("Removing factions from the startpos") as unknown as {
    removeFactionsFromStartposFile: (
      input: string,
      output: string,
      keys: string[],
      options: { keepRegionOwners: boolean },
    ) => Promise<{ removedKeys: string[]; keptRegionOwners: string[] }>;
  };
  const report = await binding.removeFactionsFromStartposFile(request.inputPath, request.outputPath, request.keys, {
    keepRegionOwners: true,
  });
  return { removedCount: report.removedKeys.length, keptRegionOwners: report.keptRegionOwners };
};

export const buildRemovalSet = (
  mixerKeys: Iterable<string>,
  otherModKeys: Iterable<string>,
  vanillaKeys: Iterable<string>,
): string[] => {
  const used = new Set([...otherModKeys, ...vanillaKeys]);
  return [...new Set(mixerKeys)].filter((key) => !used.has(key)).sort();
};

export const readFactionKeys = (pack: Pack | undefined): Set<string> => {
  const keys = new Set<string>();
  for (const packedFile of pack?.packedFiles ?? []) {
    if (!packedFile.name.startsWith(FACTIONS_TABLES_PREFIX) || !packedFile.schemaFields) continue;
    const dbVersion = getDBVersion(packedFile);
    const keyIndex = dbVersion?.fields.findIndex((field) => field.name === "key") ?? -1;
    if (!dbVersion || keyIndex < 0) continue;
    const keyType = dbVersion.fields[keyIndex].field_type;
    for (const row of chunkSchemaIntoRows(packedFile.schemaFields, dbVersion)) {
      const fields = row[keyIndex]?.fields;
      const value = fields && resolveKeyValue(keyType, fields);
      if (value) keys.add(value);
    }
  }
  return keys;
};

/** The cache key text and hash of index.ts (the array handed to `JSON.stringify`). */
export const legacyCacheKey = (parts: {
  path: string;
  size: number;
  lastChangedLocal: number | null | undefined;
  mtimeMs: number;
  keys: string[];
}) => {
  const json = JSON.stringify([
    MIXER_STARTPOS_CACHE_VERSION,
    ESF_EDITOR_REVISION,
    parts.path,
    parts.size,
    parts.lastChangedLocal ?? parts.mtimeMs,
    CAMPAIGN,
    parts.keys,
  ]);
  return { json, sha256: crypto.createHash("sha256").update(json).digest("hex") };
};

interface TrimOptions {
  sortedMods: Mod[];
  vanillaMods: Mod[];
  packsData: Pack[];
  userDataPath: string;
  notify: (message: string, type?: ToastType) => void;
  log: (message: string) => void;
  logError: (message: string, error: unknown) => void;
  runWorker: (request: LegacyWorkerRequest) => Promise<LegacyWorkerResult>;
}

const inFlight = new Map<string, Promise<Buffer | undefined>>();

const packHasFile = (modPath: string, fileName: string) =>
  readPackIndex(modPath, { game: "wh3" }).entries.some(
    (entry) => entry.name.replaceAll("/", "\\").toLowerCase() === fileName,
  );

const pruneCache = async (cacheDir: string, keepFile: string) => {
  const files = await Promise.all(
    (await fs.promises.readdir(cacheDir))
      .filter((name) => name.endsWith(".esf"))
      .map(async (name) => ({ name, mtimeMs: (await fs.promises.stat(nodePath.join(cacheDir, name))).mtimeMs })),
  );
  const stale = files
    .filter((file) => file.name !== keepFile)
    .sort((a, b) => b.mtimeMs - a.mtimeMs)
    .slice(KEEP_CACHE_FILES - 1);
  await Promise.all(stale.map((file) => fs.promises.rm(nodePath.join(cacheDir, file.name), { force: true })));
};

const buildTrimmedStartpos = async (
  options: TrimOptions,
  mixerMod: Mod,
  keys: string[],
  cacheFile: string,
): Promise<Buffer> => {
  const cacheDir = nodePath.dirname(cacheFile);
  await fs.promises.mkdir(cacheDir, { recursive: true });
  options.notify(`Removing ${keys.length} unused Mixer factions (first time takes ~15 s)`);
  const pack = readPackIndex(mixerMod.path, { game: "wh3" });
  const entry = pack.entries.find((e) => e.name.replaceAll("/", "\\").toLowerCase() === STARTPOS_PATH);
  if (!entry) throw new Error(`${mixerMod.name} has no ${STARTPOS_PATH}`);
  const inputPath = `${cacheFile}.input`;
  const tempOutput = `${cacheFile}.tmp`;
  try {
    await fs.promises.writeFile(inputPath, await readPayload(pack, entry));
    const result = await options.runWorker({ inputPath, outputPath: tempOutput, keys });
    options.log(
      `Mixer startpos: removed ${result.removedCount} factions, kept ${result.keptRegionOwners.length} region owners`,
    );
    await fs.promises.rename(tempOutput, cacheFile);
  } finally {
    await fs.promises.rm(inputPath, { force: true });
    await fs.promises.rm(tempOutput, { force: true });
  }
  await pruneCache(cacheDir, nodePath.basename(cacheFile)).catch((error) => options.logError("", error));
  return fs.promises.readFile(cacheFile);
};

export const getTrimmedMixerStartpos = async (options: TrimOptions): Promise<Buffer | undefined> => {
  try {
    const mixerIndex = options.sortedMods.findIndex((mod) => isMixerPackName(mod.name));
    if (mixerIndex < 0) return undefined;
    const mixerMod = options.sortedMods[mixerIndex];

    const overridingMod = options.sortedMods
      .slice(0, mixerIndex)
      .find((mod) => mod.hasStartpos && packHasFile(mod.path, STARTPOS_PATH));
    if (overridingMod) {
      options.notify(`Not removing unused factions: ${overridingMod.name} overrides Mixer's startpos`);
      return undefined;
    }

    const packByPath = new Map(options.packsData.map((pack) => [pack.path, pack]));
    const mixerKeys = readFactionKeys(packByPath.get(mixerMod.path));
    const otherKeys = options.sortedMods
      .filter((mod) => mod.path !== mixerMod.path)
      .flatMap((mod) => [...readFactionKeys(packByPath.get(mod.path))]);
    const vanillaKeys = options.vanillaMods.flatMap((mod) => [...readFactionKeys(packByPath.get(mod.path))]);
    if (mixerKeys.size === 0) {
      options.log(`Mixer startpos: no factions_tables keys read from ${mixerMod.name}; skipping`);
      return undefined;
    }
    const keys = buildRemovalSet(mixerKeys, otherKeys, vanillaKeys);
    options.log(`Mixer startpos: ${mixerKeys.size} Mixer factions, ${keys.length} unused`);
    if (keys.length === 0) return undefined;

    const mixerStat = await fs.promises.stat(mixerMod.path);
    const hash = legacyCacheKey({
      path: mixerMod.path,
      size: mixerStat.size,
      lastChangedLocal: mixerMod.lastChangedLocal,
      mtimeMs: mixerStat.mtimeMs,
      keys,
    }).sha256;
    const cacheFile = nodePath.join(options.userDataPath, CACHE_DIR_NAME, `${hash}.esf`);
    const hit = await fs.promises.readFile(cacheFile).catch(() => undefined);
    if (hit) return hit;

    let pending = inFlight.get(cacheFile);
    if (!pending) {
      pending = buildTrimmedStartpos(options, mixerMod, keys, cacheFile).finally(() => inFlight.delete(cacheFile));
      inFlight.set(cacheFile, pending);
    }
    return await pending;
  } catch (error) {
    options.logError("Failed to trim Mixer startpos:", error);
    options.notify("Couldn't trim Mixer startpos; launching with Mixer's original", "warning");
    return undefined;
  }
};
