// Types only: what the renderer and the main process both know about a game's folders.

export type GameFolderPaths = {
  gamePath: string | undefined;
  contentFolder: string | undefined;
  dataFolder: string | undefined;
  customModFolders?: CustomModFolder[];
  modSourceOrder?: string[];
};
