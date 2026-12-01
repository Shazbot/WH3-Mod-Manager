import * as fs from "fs";
import * as nodePath from "path";
import appData from "../appData";

/**
 * Every vanilla pack of the current game that is present on disk, in load order.
 *
 * `allVanillaPackNames` is built from manifest.txt in the order the file lists them, and the game
 * loads them in that order with a later pack overriding an earlier one - the same rule that orders
 * mods. Preserving that order lets callers hand this list to `buildPackPriority` ahead of the mod
 * paths, which ranks every vanilla pack below every mod while still resolving vanilla against
 * vanilla the way the game would.
 *
 * A Warhammer III install has ~260 of these, so the existence check is memoized per game and data
 * folder rather than repeated for every node that asks.
 */
let cachedKey = "";
let cachedPaths: string[] = [];

/**
 * The paths of `packNames` in `dataFolder` that exist, in the order given. Pure apart from the file checks, so a caller
 * that fixed its inputs earlier gets the answer for those inputs whatever the current game became since.
 */
export const computeVanillaPackPaths = (dataFolder: string, packNames: Iterable<string>): string[] =>
  [...packNames].map((packName) => nodePath.join(dataFolder, packName)).filter((packPath) => fs.existsSync(packPath));

/** The same list for explicit inputs, memoized like `getVanillaPackPathsInLoadOrder` (same key, same results). */
export const getVanillaPackPathsFor = (
  game: string,
  dataFolder: string | undefined,
  packNames: ReadonlySet<string> | readonly string[],
): string[] => {
  if (!dataFolder) return [];

  const count = Array.isArray(packNames) ? new Set(packNames).size : (packNames as ReadonlySet<string>).size;
  const key = `${game}|${dataFolder}|${count}`;
  if (key === cachedKey) return cachedPaths;

  cachedPaths = computeVanillaPackPaths(dataFolder, packNames);
  cachedKey = key;
  return cachedPaths;
};

export const getVanillaPackPathsInLoadOrder = (): string[] =>
  getVanillaPackPathsFor(
    appData.currentGame,
    appData.gamesToGameFolderPaths[appData.currentGame]?.dataFolder,
    appData.allVanillaPackNames,
  );
