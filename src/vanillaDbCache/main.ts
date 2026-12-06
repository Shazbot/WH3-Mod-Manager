/**
 * Main-process entry for the vanilla DB cache file. With the addon Rust owns it (identity, build, publish, rebuild
 * policy) and confirms the path; without it the TS store builds and holds a reader, as before.
 */
import * as fs from "fs";
import appData from "../appData";
import { getNativeBinding } from "../native/loader";
import type { SupportedGames } from "../supportedGames";
import { ensureNativeVanillaDbCache } from "../vanillaCacheNative";
import { getVanillaDbCacheFilePath, getVanillaDbCacheReader } from "./store";

/** The confirmed vanilla DB cache path of the game (the current one), or undefined: read the packs instead. */
export const getMainVanillaDbCachePath = async (
  game: SupportedGames = appData.currentGame,
): Promise<string | undefined> => {
  if (getNativeBinding()) return (await ensureNativeVanillaDbCache(game)).path;
  const reader = await getVanillaDbCacheReader();
  const filePath = getVanillaDbCacheFilePath(game);
  return reader && fs.existsSync(filePath) ? filePath : undefined;
};
