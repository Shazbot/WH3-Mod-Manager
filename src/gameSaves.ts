import { SAVES_FILTERS, watchFiles, type WatchHandle } from "./utility/watchNative";
import { app } from "electron";
import * as path from "path";
import * as fs from "fs";
import { gameToAppDataFolderName, gameToSteamId } from "./supportedGames";
import appData from "./appData";
import { findSteamAppLocationForMain } from "./gamePathDiscovery";
import type { SteamAppLocation } from "./steamPaths";

let savesWatcher: WatchHandle | undefined;
/** Bumped on every setup; callbacks of a replaced watcher see a stale value and do nothing. */
let savesWatcherGeneration = 0;

let saves: GameSave[] = [];

/** Where Steam's library with the game is; the Linux saves path lives in that library's Proton prefix. */
export type SteamAppDiscovery = (
  appId: string,
  steamInstallPath: string | undefined,
  platform: NodeJS.Platform,
  homeDirectory: string,
) => Promise<SteamAppLocation | undefined>;

export const getSavesFolderPath = async (discover: SteamAppDiscovery = findSteamAppLocationForMain) => {
  let appDataPath = app.getPath("appData");

  if (process.platform === "linux") {
    const homeDir = app.getPath("home");
    const steamId = gameToSteamId[appData.currentGame];
    const steamAppsFolder =
      appData.gamesToSteamAppsFolderPaths[appData.currentGame] ||
      (await discover(steamId, undefined, process.platform, homeDir))?.steamAppsFolder;
    if (steamAppsFolder) appData.gamesToSteamAppsFolderPaths[appData.currentGame] = steamAppsFolder;

    const compatDataPrefix = steamAppsFolder ? path.join(steamAppsFolder, "compatdata", steamId, "pfx") : undefined;
    appDataPath =
      compatDataPrefix ?? path.join(homeDir, ".local", "share", "Steam", "steamapps", "compatdata", steamId, "pfx");
    appDataPath = path.join(appDataPath, "drive_c", "users", "steamuser", "AppData", "Roaming");
  }

  return path.join(appDataPath, "The Creative Assembly", gameToAppDataFolderName[appData.currentGame], "save_games");
};

export const getSaveFiles = async () => {
  saves = [];
  let files: fs.Dirent[] = [];
  const folderPath = await getSavesFolderPath();

  try {
    files = fs.readdirSync(folderPath, { withFileTypes: true });
  } catch (e) {
    console.error(e);

    return [];
  }

  for (const saveFile of files) {
    if (!saves.find((iterSave) => iterSave.name === saveFile.name)) {
      let lastChanged: number | undefined;
      try {
        lastChanged = await fs.statSync(path.join(folderPath, saveFile.name)).mtimeMs;
      } catch (e) {
        console.log(e);
      }
      saves.push({ name: saveFile.name, lastChanged: lastChanged ?? -1 });
    }
  }

  return saves;
};

const upsertSave = function (savePath: string) {
  const basename = path.win32.basename(savePath);
  let lastChanged: number | undefined;
  try {
    lastChanged = fs.statSync(savePath).mtimeMs;
  } catch (e) {
    console.log(e);
  }
  const existing = saves.find((iterSave) => iterSave.name === basename);
  if (existing) {
    if (lastChanged !== undefined) {
      existing.lastChanged = lastChanged;
    }
  } else {
    saves.push({ name: basename, lastChanged: lastChanged ?? -1 });
  }
};

const removeSave = function (savePath: string) {
  const basename = path.win32.basename(savePath);
  saves = saves.filter((iterSave) => iterSave.name !== basename);
};

/** Closes the saves watcher and makes a setup still in progress give up (app quitting). */
export const closeSavesWatcher = async () => {
  savesWatcherGeneration += 1;
  const watcher = savesWatcher;
  savesWatcher = undefined;
  await watcher?.close();
};

export const setupSavesWatcher = async (cb: (saves: GameSave[]) => void) => {
  const generation = ++savesWatcherGeneration;
  const previous = savesWatcher;
  savesWatcher = undefined;
  if (previous) {
    await previous.close();
  }
  const folderPath = await getSavesFolderPath();
  // A newer setup started while this one waited: it owns the watcher.
  if (generation !== savesWatcherGeneration) return;

  const current = () => generation === savesWatcherGeneration;
  savesWatcher = watchFiles(
    folderPath,
    { depth: 0, ignoreInitial: true, filters: SAVES_FILTERS },
    (path: string, stats?: fs.Stats) => !!stats && !stats.isDirectory() && !path.endsWith(".save"),
  )
    .on("error", (error: unknown) => console.log("saves watcher error:", error))
    .on("add", (path: string) => {
      if (!current()) return;
      upsertSave(path);
      console.log("Save added: " + path);
      cb(saves);
    })
    .on("change", (path: string) => {
      if (!current()) return;
      upsertSave(path);
      console.log("Save changed: " + path);
      cb(saves);
    })
    .on("unlink", (path: string) => {
      if (!current()) return;
      removeSave(path);
      console.log("Save removed: " + path);
      cb(saves);
    });
};
