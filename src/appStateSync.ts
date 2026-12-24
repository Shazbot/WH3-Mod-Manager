// Electron main only. Brings the `appData` mirror up to date with Rust after a command that changed the state, and
// lets TypeScript ask Rust to discover a game's folders. Kept apart from `appStateBridge.ts` (which loads electron-log
// and the i18n config) so the scan code can use it.
import type { GameFolderPaths } from "./gameFolderPaths";
import { applyAppStateDeltaJson, getAppStateMirrorVersion } from "./appStateMirror";
import { createMainCommands } from "./backend/main";
import type { SupportedGames } from "./supportedGames";

/** Applies everything that changed in Rust after the mirror's version (a late event is then dropped as stale). */
export const syncAppStateMirror = async () => {
  applyAppStateDeltaJson(await createMainCommands().appChangesSince({ since: getAppStateMirrorVersion() }));
};

/** `getFolderPaths`: finds the game's folders in its Steam library (Rust sets and mirrors them) and returns them. */
export const discoverGameFolders = async (game: SupportedGames): Promise<GameFolderPaths> => {
  const paths = JSON.parse(await createMainCommands().appDiscoverGameFolders({ game })) as GameFolderPaths;
  await syncAppStateMirror();
  return paths;
};
