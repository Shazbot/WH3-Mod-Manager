/**
 * Main-process entry for the vanilla localisation cache. With the addon Rust owns the file (pack-set indexing,
 * identity, build, `.bin` then `.bin.id` publish, abandon set), and callers get the confirmed path. Without it the TS
 * store runs as before.
 */
import { app } from "electron";
import type { SupportedGames } from "../supportedGames";
import { getNativeBinding } from "../native/loader";
import { ensureNativeVanillaLocCache } from "../vanillaCacheNative";
import {
  EXACT_VANILLA_LOC_DECODER_REVISION,
  EXACT_VANILLA_LOC_SOURCE_FORMAT,
  indexExactVanillaLocPackSet,
} from "./exactSource";
import { getVanillaLocCacheFilePath } from "./identity";
import { createFileSource, openVanillaLocCache, type VanillaLocCacheReader } from "./read";
import { openOrBuildVanillaLocCache } from "./store";

export interface MainVanillaLocCacheRequest {
  game: SupportedGames;
  /** The pack set in load order (the localisation packs, English first). */
  packPaths: string[];
  /** Stops the build when it returns true. */
  shouldCancel?: () => boolean;
}

interface Ensured {
  path: string;
  /** What the confirmed file was built from, so a reopened pack set is noticed. */
  stamp: string;
}

const ensureNative = async (request: MainVanillaLocCacheRequest): Promise<Ensured | undefined> => {
  try {
    const result = await ensureNativeVanillaLocCache({
      game: request.game,
      packPaths: request.packPaths,
      order: "gui",
      shouldCancel: request.shouldCancel,
    });
    return result.path ? { path: result.path, stamp: `${result.identity}|${result.orderFingerprint}` } : undefined;
  } catch (error) {
    if (!request.shouldCancel?.()) console.log("vanilla loc cache: exact source unavailable", error);
    return undefined;
  }
};

/** The confirmed cache path for the pack set, built first if needed; undefined means use the live path. */
export const ensureMainVanillaLocCachePath = async (
  request: MainVanillaLocCacheRequest,
): Promise<string | undefined> => {
  if (getNativeBinding()) return (await ensureNative(request))?.path;
  const userDataPath = app.getPath("userData");
  try {
    const exactPackSet = indexExactVanillaLocPackSet(request.packPaths, request.game, "gui");
    const reader = request.shouldCancel?.()
      ? undefined
      : await openOrBuildVanillaLocCache({
          userDataPath,
          game: request.game,
          packPaths: request.packPaths,
          sourceFormat: EXACT_VANILLA_LOC_SOURCE_FORMAT,
          decoderRevision: EXACT_VANILLA_LOC_DECODER_REVISION,
          orderFingerprint: exactPackSet.orderFingerprint,
          shouldCancel: request.shouldCancel,
          packSet: exactPackSet,
        });
    return reader ? getVanillaLocCacheFilePath(userDataPath, request.game, request.packPaths) : undefined;
  } catch (error) {
    if (!request.shouldCancel?.()) console.log("vanilla loc cache: exact source unavailable", error);
    return undefined;
  }
};

const nativeReaders = new Map<string, { stamp: string; reader: VanillaLocCacheReader }>();

/**
 * A reader for the pack set, for TS code that looks keys up itself (the TS flow executor). Addon-on, it opens the file
 * Rust confirmed and reopens it when Rust published a different build; Rust can rename over it while it is open.
 */
export const openMainVanillaLocReader = async (
  request: MainVanillaLocCacheRequest,
): Promise<{ reader: VanillaLocCacheReader; path: string } | undefined> => {
  if (!getNativeBinding()) {
    const userDataPath = app.getPath("userData");
    try {
      const exactPackSet = indexExactVanillaLocPackSet(request.packPaths, request.game, "gui");
      const reader = await openOrBuildVanillaLocCache({
        userDataPath,
        game: request.game,
        packPaths: request.packPaths,
        sourceFormat: EXACT_VANILLA_LOC_SOURCE_FORMAT,
        decoderRevision: EXACT_VANILLA_LOC_DECODER_REVISION,
        orderFingerprint: exactPackSet.orderFingerprint,
        packSet: exactPackSet,
      });
      return reader
        ? { reader, path: getVanillaLocCacheFilePath(userDataPath, request.game, request.packPaths) }
        : undefined;
    } catch (error) {
      console.log("vanilla loc cache: exact source unavailable", error);
      return undefined;
    }
  }
  const ensured = await ensureNative(request);
  if (!ensured) return undefined;
  const held = nativeReaders.get(ensured.path);
  if (held && held.stamp === ensured.stamp) return { reader: held.reader, path: ensured.path };
  const reader = openVanillaLocCache(createFileSource(ensured.path));
  if (!reader) return undefined;
  held?.reader.close();
  nativeReaders.set(ensured.path, { stamp: ensured.stamp, reader });
  return { reader, path: ensured.path };
};
