// What the renderer and the backend both know about a game's folders.
import type { SupportedGames } from "./supportedGames";

export type GameFolderPaths = {
  gamePath: string | undefined;
  contentFolder: string | undefined;
  dataFolder: string | undefined;
  customModFolders?: CustomModFolder[];
  modSourceOrder?: string[];
  /** A missing store means Steam. */
  store?: "steam" | "epic";
};

/** The backend asking for the folders of `game`, with the ones it has saved for it. */
export type GameFolderPathsRequest = { game: SupportedGames; folderPaths: GameFolderPaths };

/** The implicit mod source of an Epic game, `<game>\mods` (`epic::MODS_SOURCE_ID` in the backend). */
export const EPIC_MODS_SOURCE_ID = "epicMods";

export const isEpicGame = (folderPaths: Pick<GameFolderPaths, "store">): boolean => folderPaths.store === "epic";

/**
 * The shared readiness rule (`epic::folders_are_configured` in the backend): the game and data folders are known, and
 * so is the content folder, which an Epic game does not have.
 */
export const areGameFoldersConfigured = (folderPaths: GameFolderPaths): boolean =>
  !!folderPaths.gamePath && !!folderPaths.dataFolder && (isEpicGame(folderPaths) || !!folderPaths.contentFolder);

export const getEpicModsFolder = (folderPaths: Pick<GameFolderPaths, "store" | "gamePath">): string | undefined =>
  isEpicGame(folderPaths) && folderPaths.gamePath
    ? `${folderPaths.gamePath.replace(/[\\/]+$/, "")}\\mods`
    : undefined;
