import { existsSync } from "node:fs";
import path from "node:path";

import appData from "../../../src/appData";
import { readPackIndex } from "../../../src/packCore";
import { buildVanillaPackIndex, type VanillaPackIndex } from "../../../src/vanillaPackIndex/format";

/**
 * Test-only stand-in for `vanillaPackIndex/store.getVanillaPackIndex` (installed with `vi.mock` in
 * `flowParity.node.test.ts` only). The real function needs the game's `manifest.txt` and Electron's `app.getPath`, which
 * the global test setup does not provide, so it returns undefined and the flow code takes its no-index paths.
 *
 * This one answers the way the real index would for the vanilla stand-in packs of a fixture: the packs named in
 * `appData.allVanillaPackNames` (in that order, lowest priority first) that exist in the data folder, each with the file
 * names read from its own index. Rust must treat the same set of packs as the vanilla pack index.
 */
export const getVanillaPackIndexFromFixture = async (): Promise<VanillaPackIndex | undefined> => {
  const dataFolder = appData.gamesToGameFolderPaths.wh3?.dataFolder;
  if (!dataFolder || appData.currentGame !== "wh3") return undefined;
  const packs = [...appData.allVanillaPackNames]
    .filter((name) => existsSync(path.join(dataFolder, name)))
    .map((name) => ({
      packName: name,
      fileNames: readPackIndex(path.join(dataFolder, name), { game: "wh3" }).entries.map((entry) => entry.name),
    }));
  if (packs.length === 0) return undefined;
  return buildVanillaPackIndex(
    { game: "wh3", dataFolder, manifestSize: 1, manifestMtimeMs: 1, packCount: packs.length },
    packs,
  );
};
