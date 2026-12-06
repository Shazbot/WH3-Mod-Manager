/** Main-process adapter for the native vanilla pack index, with the original TS store as addon-off fallback. */
import { app } from "electron";
import * as fs from "fs";
import * as nodePath from "path";
import type { VanillaPackIndexArg, VanillaPackIndexEnsureResult, PackIndexIdentityArgs } from "../backend/bindings";
import { createMainCommands, subscribeBackendEvents } from "../backend/main";
import { getNativeBinding } from "../native/loader";
import { reportVanillaDbCacheBuildProgress } from "../vanillaDbCache/progress";
import { captureVanillaPackIndexRequest, getConfirmedVanillaPackIndexNumber, resolveVanillaPackIndex, type VanillaPackIndexRequest } from "./store";
import { computeVanillaPackPaths } from "../utility/vanillaPackPaths";

export type MainVanillaPackIndexResolution = {
  arg: VanillaPackIndexArg | null;
  confirmation: number | undefined;
};

type CaptureMetadata = { generation: number; userDataPath: string };
const captureMetadata = new WeakMap<VanillaPackIndexRequest, CaptureMetadata>();

type Stamp = { size: number; mtimeMs: number };
type Confirmed = { identity: PackIndexIdentityArgs; generation: number; path: string; stamp: Stamp; confirmation: number };
const confirmed = new Map<string, Confirmed>();
let lastGeneration = 0;
let generationKey: string | undefined;
let progressSubscribed = false;

const stampOf = (path: string): Stamp | undefined => {
  try {
    const stat = fs.statSync(path);
    return { size: stat.size, mtimeMs: stat.mtimeMs };
  } catch {
    return undefined;
  }
};
const sameStamp = (a: Stamp | undefined, b: Stamp | undefined) =>
  !!a && !!b && a.size === b.size && a.mtimeMs === b.mtimeMs;
const subscribeProgress = () => {
  if (progressSubscribed) return;
  progressSubscribed = true;
  subscribeBackendEvents((name, payloadJson) => {
    if (name !== "vanilla_pack_index_build_progress") return;
    try {
      const event = JSON.parse(payloadJson) as {
        buildId: string; game: string; phase: string; percent: number | null; status: string; detail: string | null;
      };
      const phases = new Set(["reading-packs", "encoding", "validating", "writing", "complete"]);
      const statuses = new Set(["running", "complete", "failed", "cancelled"]);
      if (!phases.has(event.phase) || !statuses.has(event.status)) return;
      reportVanillaDbCacheBuildProgress({
        buildId: event.buildId,
        game: event.game,
        kind: "packIndex",
        phase: event.phase as "reading-packs" | "encoding" | "validating" | "writing" | "complete",
        percent: Math.max(0, Math.min(100, event.percent ?? 0)),
        status: event.status as "running" | "complete" | "failed" | "cancelled",
        detail: event.detail ?? undefined,
      });
    } catch (error) {
      console.warn("Could not parse native vanilla pack index progress:", error);
    }
  });
};

const captureGeneration = (request: VanillaPackIndexRequest): number => {
  const key = JSON.stringify([request.game, request.dataFolder, request.packNames]);
  if (key !== generationKey) {
    generationKey = key;
    lastGeneration += 1;
  }
  return lastGeneration;
};

/** Captures the native generation and userData path in the same synchronous tick as game and pack names. */
export const captureMainVanillaPackIndexRequest = (): VanillaPackIndexRequest => {
  const request = captureVanillaPackIndexRequest();
  captureMetadata.set(request, { generation: captureGeneration(request), userDataPath: app.getPath("userData") });
  return request;
};

/** Paths for the captured names. Addon-on callers bypass the legacy game/folder/count memo. */
export const getMainVanillaPackPaths = (request: VanillaPackIndexRequest): string[] =>
  getNativeBinding()
    ? request.dataFolder
      ? computeVanillaPackPaths(request.dataFolder, request.packNames)
      : []
    : [...request.packPaths()];

/** Resolve the exact captured request. Native work owns addon-on building; TS store is only the addon-off path. */
export const resolveMainVanillaPackIndex = async (
  request: VanillaPackIndexRequest,
  options: { retryFailedSave?: boolean } = {},
): Promise<MainVanillaPackIndexResolution> => {
  try {
    if (!getNativeBinding()) {
      const resolved = await resolveVanillaPackIndex(request, options);
      return { arg: resolved.arg, confirmation: resolved.confirmation };
    }
    subscribeProgress();
    if (!request.dataFolder || !captureMetadata.has(request)) return { arg: null, confirmation: undefined };
    const metadata = captureMetadata.get(request)!;
    const commands = createMainCommands();
    const result: VanillaPackIndexEnsureResult = await commands.vanillaPackIndexEnsure({
      game: request.game,
      dataFolder: request.dataFolder,
      packNames: [...request.packNames],
      userDataPath: metadata.userDataPath,
      generation: metadata.generation,
      retryFailedSave: options.retryFailedSave,
    });
    if (!result.identity || !result.path || result.confirmation == null) {
      return { arg: result.identity ? { identity: result.identity, path: null } : null, confirmation: undefined };
    }
    const beforeOpen = stampOf(result.path);
    const opened = await commands.vanillaPackIndexOpen({ path: result.path, identity: result.identity });
    const afterOpen = stampOf(result.path);
    if (opened.status !== "ready" || !sameStamp(beforeOpen, afterOpen))
      return { arg: { identity: result.identity, path: null }, confirmation: undefined };
    const stamp = afterOpen;
    if (!stamp) return { arg: { identity: result.identity, path: null }, confirmation: undefined };
    confirmed.set(request.game, { identity: result.identity, generation: metadata.generation, path: result.path, stamp, confirmation: result.confirmation });
    return { arg: { identity: result.identity, path: result.path }, confirmation: result.confirmation };
  } catch (error) {
    console.warn("vanilla pack index: native ensure failed; callers use the db pack", error);
    try {
      const identity = request.identity();
      return { arg: identity ? { identity, path: null } : null, confirmation: undefined };
    } catch {
      return { arg: null, confirmation: undefined };
    }
  }
};

/** Synchronous degraded-model check. It never ensures or retries a cache build. */
export const getConfirmedMainVanillaPackIndexNumber = (request = captureMainVanillaPackIndexRequest()): number | undefined => {
  if (!getNativeBinding()) return getConfirmedVanillaPackIndexNumber();
  const metadata = captureMetadata.get(request);
  const record = confirmed.get(request.game);
  if (!metadata || !record || record.generation !== metadata.generation) return undefined;
  if (!request.dataFolder || record.identity.game !== request.game || record.identity.dataFolder !== request.dataFolder) return undefined;
  let manifest: Stamp | undefined;
  try { const stat = fs.statSync(nodePath.join(request.dataFolder, "manifest.txt")); manifest = { size: stat.size, mtimeMs: stat.mtimeMs }; } catch { return undefined; }
  if (record.identity.manifestSize !== manifest.size || record.identity.manifestMtimeMs !== manifest.mtimeMs) return undefined;
  if (record.identity.packCount !== computeVanillaPackPaths(request.dataFolder, request.packNames).length) return undefined;
  const expectedPath = nodePath.join(metadata.userDataPath, `vanilla-pack-index-${request.game}.bin`);
  if (nodePath.resolve(expectedPath).toLowerCase() !== nodePath.resolve(record.path).toLowerCase()) return undefined;
  if (!sameStamp(record.stamp, stampOf(record.path))) {
    confirmed.delete(request.game);
    return undefined;
  }
  return record.confirmation;
};

export const selectMainVanillaPackPathsToSearch = async (
  request: VanillaPackIndexRequest,
  files: string[],
  packPathsByPriority: string[],
  vanillaPackNames: string[] = request.packNames.map((name) => name.toLowerCase()),
  knownResolution?: MainVanillaPackIndexResolution,
): Promise<string[]> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { selectPackPathsToSearch } = await import("./select");
    const index = await getVanillaPackIndex();
    return index
      ? selectPackPathsToSearch(index, files, packPathsByPriority, new Set(vanillaPackNames))
      : packPathsByPriority;
  }
  const resolved = knownResolution ?? await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return packPathsByPriority;
  try {
    return (await createMainCommands().vanillaPackIndexSelectPackPathsToSearch({ path: resolved.arg.path, files, packPathsByPriority, vanillaPackNames })).packPaths;
  } catch { return packPathsByPriority; }
};

export const filesUnderPrefixMainVanillaPackIndex = async (
  request: VanillaPackIndexRequest,
  prefix: string,
): Promise<Array<{ path: string; packName: string }> | undefined> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { collectVanillaFilesUnderPrefix } = await import("./format");
    const index = await getVanillaPackIndex();
    return index ? Array.from(collectVanillaFilesUnderPrefix(index, prefix), ([path, packName]) => ({ path, packName })) : undefined;
  }
  const resolved = await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return undefined;
  try { return (await createMainCommands().vanillaPackIndexFilesUnderPrefix({ path: resolved.arg.path, prefix })).files; }
  catch { return undefined; }
};

export const selectMainVanillaPacksHoldingTables = async (
  request: VanillaPackIndexRequest,
  prefixes: string[],
  packPaths: string[],
  knownResolution?: MainVanillaPackIndexResolution,
): Promise<string[]> => {
  if (!getNativeBinding()) {
    const { getVanillaPackIndex } = await import("./store");
    const { selectVanillaPacksHoldingTables } = await import("./select");
    const index = await getVanillaPackIndex();
    return index ? selectVanillaPacksHoldingTables(index, prefixes, packPaths) : [];
  }
  const resolved = knownResolution ?? await resolveMainVanillaPackIndex(request);
  if (!resolved.arg?.path) return packPaths;
  try { return (await createMainCommands().vanillaPackIndexSelectPacksHoldingTables({ path: resolved.arg.path, prefixes, packPaths })).packPaths; }
  catch { return packPaths; }
};
