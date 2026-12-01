import { parse, getTime } from "date-fns";
import Registry from "winreg";
import * as VDF from "@node-steam/vdf";
import * as dumbfs from "fs";
import appData from "./appData";
import fetch from "electron-fetch";
import { zonedTimeToUtc } from "date-fns-tz";
import * as nodePath from "path";
import * as fsExtra from "fs-extra";
import { gameToGameFolder, gameToManifest, gameToSteamId, SupportedGames } from "./supportedGames";
import { decodeHTML } from "entities";
import { DATA_MOD_SOURCE_ID, WORKSHOP_MOD_SOURCE_ID } from "./modSources";
import { registerModThumbnailPath } from "./modThumbnailAssets";
import { parseWorkshopSubscriptionTimes } from "./workshopSubscriptions";
import { findSteamInstallPath } from "./steamPaths";
import { forkSteamWorker as fork } from "./steamWorker";
import { ensureLegacyWorkshopPack } from "./utility/legacyWorkshopPack";
import { findSteamAppLocationForMain, getLastUpdatedFromMain, getSteamInstallPathFromMain } from "./gamePathDiscovery";

const matchAuthorNameInSteamHtmlTag = /.*>(.+?)'s .*?<\/a>/;
const matchBreadcrumbsInSteamPageHtml = /<div class="breadcrumbs">(.*?)<\/div>/s;

const wh3mmWorkshopId = "2845454582";

export const WORKSHOP_METADATA_RETRY_DELAYS_MS = [5_000, 30_000] as const;

export const getWorkshopMetadataRetryDelay = (retryIndex: number) => WORKSHOP_METADATA_RETRY_DELAYS_MS[retryIndex];

export function fetchModData(
  ids: string[],
  cb: (modData: ModData) => void,
  log: (msg: string) => void,
  retryIndex = 0,
  workerRetryIndex = 0,
) {
  const workshopIds = ids.filter((id) => !isNaN(parseFloat(id)));
  if (workshopIds.length === 0) return;

  const joinedIds = workshopIds.join(",");
  let gotModsData = false;
  let hasHandledWorkerFailure = false;

  const scheduleBatchRetry = (reason: string) => {
    const retryDelay = getWorkshopMetadataRetryDelay(workerRetryIndex);
    const attemptNumber = workerRetryIndex + 1;
    const totalAttempts = WORKSHOP_METADATA_RETRY_DELAYS_MS.length + 1;

    if (retryDelay === undefined) {
      log(
        `Workshop metadata unavailable for ${workshopIds.length} mod(s) after ${attemptNumber} attempt(s) ` +
          `(${reason}); keeping local metadata.`,
      );
      return;
    }

    const nextAttemptNumber = attemptNumber + 1;
    log(
      `Workshop metadata unavailable for ${workshopIds.length} mod(s) (${reason}); ` +
        `retrying in ${retryDelay / 1000}s (attempt ${nextAttemptNumber}/${totalAttempts}).`,
    );
    const retryTimer = setTimeout(() => {
      fetchModData(workshopIds, cb, log, retryIndex, workerRetryIndex + 1);
    }, retryDelay);
    retryTimer.unref?.();
  };

  const handleWorkerFailure = (reason: string) => {
    if (hasHandledWorkerFailure || gotModsData) return;
    hasHandledWorkerFailure = true;
    scheduleBatchRetry(reason);
  };

  const emitWorkshopData = (
    workshopData: WorkshopItemStringInsteadOfBigInt[],
    modsData: ModsData,
    depModsData: WorkshopItemStringInsteadOfBigInt[] = [],
  ) => {
    const modIdToModName = new Map<string, string>();
    for (const modData of depModsData.concat(workshopData)) {
      modIdToModName.set(modData.publishedFileId, modData.title);
    }

    for (let i = 0; i < workshopData.length; i++) {
      const workshopItem = workshopData[i];

      if (workshopItem) {
        const reqModIdToName = [] as [string, string][];
        const depIds = modsData.dependencies[workshopItem.publishedFileId];
        if (depIds) {
          for (const depId of depIds.filter((id) => id != wh3mmWorkshopId)) {
            reqModIdToName.push([depId, modIdToModName.get(depId) ?? ""]);
          }
        }

        const modId = workshopItem.owner.steamId64.toString();
        const installDiagnostic = modsData.installInfoDiagnostics?.find(
          (diagnostic) => diagnostic.workshopId === workshopItem.publishedFileId,
        );

        const modData = {
          workshopId: workshopItem.publishedFileId,
          humanName: workshopItem.title,
          author: modsData.authors[modId] ?? "",
          reqModIdToName: reqModIdToName,
          reqModIds: modsData.dependencies[workshopItem.publishedFileId] ?? [],
          lastChanged: workshopItem.timeUpdated * 1000,
          subscriptionTime: workshopItem.timeAddedToUserList * 1000,
          isDeleted: false,
          tags: workshopItem.tags,
          workshopInstallTimestamp: installDiagnostic?.installedTimestamp,
          workshopState: installDiagnostic?.state,
        } as ModData;
        cb(modData);
      }
    }
  };

  const child = fork(
    nodePath.join(__dirname, "sub.js"),
    [gameToSteamId[appData.currentGame], "getModsData", joinedIds],
    {},
  );
  child.once("message", (modsData: ModsData) => {
    gotModsData = true;
    const workshopData = modsData.mods;

    const dedupedDependencyIds = Array.from(new Set(Object.values(modsData.dependencies).flat()));
    const unsubbedDepIds = dedupedDependencyIds.filter(
      (depId) => !modsData.mods.some((mod) => mod.publishedFileId == depId),
    );

    if (unsubbedDepIds.length === 0) {
      emitWorkshopData(workshopData, modsData);
      return;
    }

    const child = fork(
      nodePath.join(__dirname, "sub.js"),
      [gameToSteamId[appData.currentGame], "getItems", unsubbedDepIds.join(",")],
      {},
    );
    let gotDependencyData = false;
    child.once("message", (depModsData: WorkshopItemStringInsteadOfBigInt[]) => {
      gotDependencyData = true;
      emitWorkshopData(workshopData, modsData, depModsData);
    });
    child.once("error", (error) => {
      log(`Workshop dependency child process error for ids ${unsubbedDepIds.join(",")}: ${error.message}`);
    });
    child.once("exit", (code, signal) => {
      if (!gotDependencyData) {
        log(
          `Workshop dependency child exited before returning data for ids ${unsubbedDepIds.join(",")} (code=${code}, signal=${signal})`,
        );
        emitWorkshopData(workshopData, modsData);
      }
    });
  });
  child.once("error", (error) => {
    handleWorkerFailure(`process error: ${error.message}`);
  });
  child.once("exit", (code, signal) => {
    if (!gotModsData) handleWorkerFailure(`worker exited with code=${code}, signal=${signal}`);
  });

  for (let i = 0; i < ids.length; i++) {
    const workshopId = ids[i];
    continue;

    setTimeout(() => {
      fetch(`https://steamcommunity.com/sharedfiles/filedetails/?id=${workshopId}`)
        .then((res) => res.text())
        .then((body) => {
          let isDeleted = false;
          let humanName = "";
          try {
            const regexpSize = /<div class="workshopItemTitle">(.+)<\/div>/;
            const match = body.match(regexpSize);
            if (match && match[1] != null) {
              humanName = decodeHTML(match[1]);
            } else {
              log(`failed fetching humanName for ${workshopId}`);

              const regexpDeleted = /<h3>There was a problem accessing the item.\s+?Please try again.<\/h3>/;
              const match = body.match(regexpDeleted);
              if (match && match[0]) isDeleted = true;
            }
          } catch (err) {
            log(`failed fetching mod page for ${workshopId}`);
            if (err instanceof Error) log(err.message);
          }

          let author = "";
          try {
            const regexBreadcrumbsMatch = body.match(matchBreadcrumbsInSteamPageHtml);
            if (regexBreadcrumbsMatch && regexBreadcrumbsMatch[1]) {
              const breadcrumbs = regexBreadcrumbsMatch[1];
              const match = breadcrumbs && breadcrumbs.match(matchAuthorNameInSteamHtmlTag);
              if (match && match[1] != null) {
                author = decodeHTML(decodeHTML(match[1])); // the author is already encoded in the steam page here for some reason
              } else {
                log(`failed fetching author for ${workshopId}`);
              }
            } else {
              log(`failed fetching author for ${workshopId}`);
            }
          } catch (err) {
            log(`failed fetching mod page for ${workshopId}`);
            if (err instanceof Error) log(err.message);
          }

          const reqModIdToName: [string, string][] = [];
          try {
            const requiredItemsContainerInnerRegex = /id="RequiredItems"(.+?)<\/div>/s;
            const requiredItemsContainerInner = body.match(requiredItemsContainerInnerRegex);
            if (requiredItemsContainerInner && requiredItemsContainerInner[1]) {
              const requiredModsIdsRegex = /filedetails\/\?id=(\w+)/gs;
              if (requiredItemsContainerInner && requiredItemsContainerInner[1]) {
                const requiredModsIds = requiredItemsContainerInner[1].matchAll(requiredModsIdsRegex);
                const reqIds = [...requiredModsIds]
                  .filter((matchAllResult) => matchAllResult && matchAllResult[1])
                  .map((matchAllResult) => matchAllResult[1]);

                const requiredItemHumanNameIdsRegex = /class="requiredItem">[\n\r\t]+(.*?)[\n\r\t]+/gs;
                const requiredItemHumanNameIds = requiredItemsContainerInner[1].matchAll(requiredItemHumanNameIdsRegex);
                const reqHumanNames = [...requiredItemHumanNameIds]
                  .filter((matchAllResult) => matchAllResult && matchAllResult[1])
                  .map((matchAllResult) => matchAllResult[1]);

                if (reqIds && reqIds[0] && reqHumanNames && reqHumanNames[0]) {
                  reqModIdToName.push([reqIds[0], reqHumanNames[0]]);
                }
              }
            }
          } catch (err) {
            log(`failed fetching mod page for ${workshopId}`);
            if (err instanceof Error) log(err.message);
          }

          let lastChanged = undefined;
          try {
            const detailsStatRightInnerRegex = /class="detailsStatRight">(.+?)<\/div>/gs;
            const detailsStatRightInner = body.matchAll(detailsStatRightInnerRegex);
            const timeMatches = [...detailsStatRightInner]
              .filter((matchAllResult) => matchAllResult[1])
              .map((matchAllResult) => matchAllResult[1]);

            if (timeMatches.length > 0) {
              // log(humanName);
              // log(timeMatches);
              const steamDate = timeMatches[2] ?? timeMatches[1]; // if mod was never updated, just uploaded
              //steamDate = "2 Oct, 2021 @ 11:25am";

              if (steamDate) {
                const dateFragments = steamDate
                  .replace(",", "")
                  .replace("@", "")
                  .split(" ")
                  .filter((str) => str !== "");
                const hasYear = dateFragments.length > 3;

                const day = dateFragments[0];
                const date = dateFragments.join(" ");
                const hours = dateFragments[hasYear ? 3 : 2].split(":")[0];
                const hourFormat = hours.length > 1 ? "hh" : "h";
                const dayFormat = day.length > 1 ? "dd" : "d";

                // log(`DATE: ${date}`);
                const format = dayFormat + " MMM " + (hasYear ? "yyyy " : "") + hourFormat + ":mma";
                // log(`date: ` + date);
                // log(`FORMAT: ` + format);
                const result = zonedTimeToUtc(parse(date, format, new Date()), "America/Phoenix");
                // log(result);
                lastChanged = getTime(result);
              }
            }
          } catch (err) {
            if (err instanceof Error) log(err.message);
          }

          if (humanName || isDeleted) {
            const modData = {
              workshopId,
              humanName,
              author,
              reqModIdToName,
              lastChanged,
              isDeleted,
              subscriptionTime: 0,
            } as ModData;
            cb(modData);
          }
        })
        .catch(async () => {
          if (retryIndex < 3) {
            log(`Retrying fetching mod data for mod with id ${workshopId}, retry number ${retryIndex}`);
            await new Promise((resolve) => setTimeout(resolve, 1000));
            fetchModData([workshopId], cb, log, retryIndex + 1, workerRetryIndex);
          }
        });
    }, i * 50);
  }
}

async function getDataPath(log: (msg: string) => void): Promise<string> {
  if (!appData.gamesToGameFolderPaths[appData.currentGame].dataFolder) {
    await getFolderPaths(log);
  }
  return appData.gamesToGameFolderPaths[appData.currentGame].dataFolder as string;
}

export async function getDataMod(filePath: string, log: (msg: string) => void): Promise<Mod> {
  const dataPath = await getDataPath(log);
  if (!dataPath) throw new Error("Data folder not found");

  // console.log("file path is:", filePath);
  const fileName = nodePath.basename(filePath);

  let lastChangedLocal = undefined;
  let size = -1;
  let isSymbolicLink = false;
  try {
    const stats = await dumbfs.promises.lstat(filePath);
    lastChangedLocal = stats.mtimeMs;
    size = stats.size;
    isSymbolicLink = stats.isSymbolicLink();
  } catch (err) {
    log(`ERROR: ${err}`);
  }

  let doesThumbnailExist = false;
  let thumbnailPath = nodePath.join(dataPath, fileName.replace(/\.pack$/, ".png"));
  try {
    await dumbfs.promises.access(thumbnailPath, dumbfs.constants.R_OK);
    doesThumbnailExist = true;
  } catch {
    try {
      thumbnailPath = nodePath.join(dataPath, fileName.replace(/\.pack$/, ".jpg"));
      await dumbfs.promises.access(thumbnailPath, dumbfs.constants.R_OK);
      doesThumbnailExist = true;
    } catch {
      // Ignore missing JPG thumbnails; the PNG fallback is handled above.
    }
  }

  let mergedModsData = null;
  try {
    mergedModsData = await fsExtra.readJSON(filePath.replace(".pack", ".json"));
    // console.log(mergedModsData);
    // eslint-disable-next-line no-empty
  } catch {}

  if (doesThumbnailExist) registerModThumbnailPath(thumbnailPath);

  const linuxBit = process.platform === "linux" ? "Z:" : "";
  const mod: Mod = {
    humanName: "",
    name: fileName,
    path: filePath,
    modDirectory: linuxBit + nodePath.dirname(filePath),
    imgPath: doesThumbnailExist ? thumbnailPath : "",
    workshopId: fileName,
    isEnabled: false,
    isInData: true,
    isInModding: nodePath.basename(nodePath.dirname(filePath)) == "modding",
    loadOrder: undefined,
    lastChangedLocal,
    author: "",
    isDeleted: false,
    isMovie: false,
    size,
    mergedModsData,
    isSymbolicLink,
    tags: ["mod"],
    sourceId: DATA_MOD_SOURCE_ID,
    sourceKind: "data",
  };
  return mod;
}

const getDataMods = async (gameDir: string, log: (msg: string) => void, subFolder?: string): Promise<Mod[]> => {
  let dataPath = await getDataPath(log);
  if (!dataPath) throw new Error("Data folder not found");

  if (subFolder) {
    dataPath = nodePath.join(dataPath, subFolder);
    if (!fsExtra.existsSync(dataPath)) {
      return [];
    }
  }

  const vanillaPacks: string[] = [];
  try {
    const data = await dumbfs.promises.readFile(nodePath.join(gameDir, "data", "manifest.txt"), "utf8");
    const re = /([^\s]+)/;
    data.split("\n").map((line) => {
      const found = line.match(re);
      if (found) {
        vanillaPacks.push(found[1]);
      }
    });
    if (appData.currentGame == "attila") {
      vanillaPacks.push("charlemagne.pack");
    }
    if (appData.currentGame == "rome2") {
      vanillaPacks.push("gaul.pack", "blood_rome2.pack", "punic.pack");
    }
  } catch (e) {
    if (gameToManifest[appData.currentGame])
      vanillaPacks.splice(0, 0, ...(gameToManifest[appData.currentGame] as string[]));
  }

  appData.allVanillaPackNames = new Set(vanillaPacks.filter((pack) => pack.endsWith(".pack")));

  const files = await dumbfs.promises.readdir(dataPath, { withFileTypes: true });

  const dataModsPromises = files
    .filter(
      (file) =>
        !file.isDirectory() &&
        file.name.endsWith(".pack") &&
        !vanillaPacks.find((vanillaPack) => file.name === vanillaPack),
    )
    .map(async (file) => {
      return getDataMod(nodePath.join(dataPath, file.name), log);
    });

  const fulfilled = await Promise.allSettled(dataModsPromises);

  return (fulfilled.filter((r) => r.status === "fulfilled") as PromiseFulfilledResult<Mod>[]).map((r) => {
    const mod = r.value;
    return mod;
  });
};

const regKeyValuesAsPromise = (regKey: Registry.Registry): Promise<{ name: string; value: string }[]> => {
  return new Promise((resolve, reject) => {
    regKey.values(async function (err, items: { name: string; value: string }[]) {
      if (err) reject("ERROR: " + err);
      resolve(items);
    });
  });
};

const getSteamInstallPath = async (): Promise<string | undefined> => {
  if (process.platform === "win32") {
    const installPath = await getSteamInstallPathFromMain(async () => {
      for (const key of ["\\SOFTWARE\\Wow6432Node\\Valve\\Steam", "\\SOFTWARE\\Valve\\Steam"]) {
        try {
          const items = await regKeyValuesAsPromise(
            new Registry({
              hive: Registry.HKLM,
              key,
            }),
          );
          const installPathObj = items.find((x) => x.name === "InstallPath");
          if (installPathObj?.value) return installPathObj.value;
        } catch {
          // The other registry location may contain the Steam installation.
        }
      }
      return undefined;
    });
    if (installPath) return installPath;
    console.log("Unable to find InstallPath in Windows registry");
    return;
  }

  const steamPath = await findSteamInstallPath();
  if (steamPath) return steamPath;

  console.log("Unable to find Steam installation directory");
};

const getSteamUserIds = async (steamInstallPath: string): Promise<string[]> => {
  const userIds: string[] = [];

  // Prefer the account Steam marks as most recently used when more than one account is present locally.
  try {
    const loginUsersPath = nodePath.join(steamInstallPath, "config", "loginusers.vdf");
    const loginUsers = VDF.parse(await dumbfs.promises.readFile(loginUsersPath, "utf8")) as {
      users?: Record<string, unknown>;
    };
    const mostRecentUser = Object.entries(loginUsers.users ?? {}).find(([, user]) => {
      if (user === null || typeof user !== "object") return false;
      return String((user as Record<string, unknown>).MostRecent) === "1";
    })?.[0];
    if (mostRecentUser && /^\d+$/.test(mostRecentUser)) userIds.push(mostRecentUser);
  } catch {
    // loginusers.vdf is not required for reading the per-user subscription files.
  }

  try {
    const userdataPath = nodePath.join(steamInstallPath, "userdata");
    const entries = await dumbfs.promises.readdir(userdataPath, { withFileTypes: true });
    userIds.push(
      ...entries.filter((entry) => entry.isDirectory() && /^\d+$/.test(entry.name)).map((entry) => entry.name),
    );
  } catch {
    // Steam may not have created userdata yet, or it may be installed somewhere else.
  }

  return [...new Set(userIds)];
};

const getWorkshopSubscriptionTimes = async (
  game: SupportedGames,
  log: (msg: string) => void,
): Promise<Map<string, number>> => {
  const appLocation = process.platform === "win32" ? undefined : await findSteamAppLocationForMain(gameToSteamId[game]);
  const steamInstallPath = appLocation?.steamInstallPath ?? (await getSteamInstallPath());
  if (!steamInstallPath) return new Map();

  const subscriptionTimes = new Map<string, number>();
  for (const userId of await getSteamUserIds(steamInstallPath)) {
    const subscriptionsPath = nodePath.join(
      steamInstallPath,
      "userdata",
      userId,
      "ugc",
      `${gameToSteamId[game]}_subscriptions.vdf`,
    );

    try {
      const contents = await dumbfs.promises.readFile(subscriptionsPath, "utf8");
      // The most-recently-used account is first, so do not let another local account override it.
      for (const [workshopId, timestamp] of parseWorkshopSubscriptionTimes(contents)) {
        if (!subscriptionTimes.has(workshopId)) subscriptionTimes.set(workshopId, timestamp);
      }
    } catch (error) {
      if ((error as NodeJS.ErrnoException).code !== "ENOENT") {
        log(`Unable to read Steam Workshop subscriptions at ${subscriptionsPath}: ${error}`);
      }
    }
  }

  return subscriptionTimes;
};

// Find the steamapps folder, e.g. K:\SteamLibrary\steamapps\
const getSteamAppsFolder = async (newGame?: SupportedGames) => {
  const game = newGame || appData.currentGame;
  // Windows obtains its install root from the registry. Unix discovery must inspect every
  // conventional installation because native, Flatpak, and Snap Steam can coexist.
  const installPath = process.platform === "win32" ? await getSteamInstallPath() : undefined;
  if (process.platform === "win32" && !installPath) return;

  const steamAppsFolderPath = (await findSteamAppLocationForMain(gameToSteamId[game], installPath))?.steamAppsFolder;
  if (!steamAppsFolderPath) return;

  const appManifestPath = nodePath.join(steamAppsFolderPath, `appmanifest_${gameToSteamId[game]}.acf`);
  console.log(`Found ${appManifestPath}`);
  appData.gamesToSteamAppsFolderPaths[game] = steamAppsFolderPath;
  return steamAppsFolderPath;
};

export const getLastUpdated = async () => {
  try {
    const steamAppsFolderPath =
      appData.gamesToSteamAppsFolderPaths[appData.currentGame] || (await getSteamAppsFolder());
    if (!steamAppsFolderPath) return;

    const appmanifestFilePath = nodePath.join(
      steamAppsFolderPath,
      `appmanifest_${gameToSteamId[appData.currentGame]}.acf`,
    );

    const lastUpdated = await getLastUpdatedFromMain(
      appmanifestFilePath,
      async () => VDF.parse(await dumbfs.promises.readFile(appmanifestFilePath, "utf8")).AppState.LastUpdated,
    );
    console.log("lastUpdated:", lastUpdated);
    return lastUpdated;
  } catch (e) {
    /* empty */
  }
};

export const getFolderPaths = async (log: (msg: string) => void, newGame?: SupportedGames) => {
  const game = newGame || appData.currentGame;
  console.log(`getFolderPaths for ${game}`);
  const steamAppsFolderPath = appData.gamesToSteamAppsFolderPaths[game] || (await getSteamAppsFolder(newGame));

  appData.gamesToGameFolderPaths[game] = appData.gamesToGameFolderPaths[game] || {};
  if (!steamAppsFolderPath) return;

  const contentFolder = nodePath.join(steamAppsFolderPath, "workshop", "content", gameToSteamId[game]);
  appData.gamesToGameFolderPaths[game].contentFolder = contentFolder;

  const gamePath = nodePath.join(steamAppsFolderPath, "common", gameToGameFolder[game]);
  appData.gamesToGameFolderPaths[game].gamePath = gamePath;
  appData.gamesToGameFolderPaths[game].dataFolder = nodePath.join(gamePath, "data");

  log(`Content folder is at ${appData.gamesToGameFolderPaths[game].contentFolder}`);
  log(`Game path is at ${appData.gamesToGameFolderPaths[game].gamePath}`);
};

export async function getContentModInFolder(
  contentSubFolderName: string,
  log: (msg: string) => void,
  subscriptionTimes?: ReadonlyMap<string, number>,
): Promise<Mod> {
  if (!appData.gamesToGameFolderPaths[appData.currentGame].contentFolder) {
    await getFolderPaths(log);
  }
  if (!appData.gamesToGameFolderPaths[appData.currentGame].contentFolder) throw new Error("Content folder not found");
  const contentFolder = appData.gamesToGameFolderPaths[appData.currentGame].contentFolder as string;
  const contentSubfolder = nodePath.join(contentFolder, contentSubFolderName);

  let directoryBirthTime: number | undefined;
  try {
    const stats = await dumbfs.promises.stat(contentSubfolder);
    directoryBirthTime = stats.birthtimeMs;
  } catch (err) {
    log(`ERROR: ${err}`);
  }

  const steamSubscriptionTime =
    subscriptionTimes?.get(contentSubFolderName) ??
    (await getWorkshopSubscriptionTimes(appData.currentGame, log)).get(contentSubFolderName);

  let files = await dumbfs.promises.readdir(contentSubfolder, {
    withFileTypes: true,
  });

  if (!files.some((file) => file.name.endsWith(".pack"))) {
    // Legacy (Shogun 2) workshop items ship as <ugchandle>_legacy.bin; expose them as a normal pack.
    if (await ensureLegacyWorkshopPack(contentSubfolder, contentSubFolderName, log)) {
      files = await dumbfs.promises.readdir(contentSubfolder, { withFileTypes: true });
    }
  }

  const pack = files.find((file) => file.name.endsWith(".pack"));
  const img = files.find((file) => file.name.endsWith(".png")) ?? files.find((file) => file.name.endsWith(".jpg"));

  if (!pack) throw new Error(`Content folder ${contentSubFolderName} doesn't contain a pack!`);

  let lastChangedLocal = undefined;
  let size = -1;
  let isSymbolicLink = false;
  try {
    const stats = await dumbfs.promises.lstat(nodePath.join(contentSubfolder, pack.name));
    lastChangedLocal = stats.mtimeMs;
    size = stats.size;
    isSymbolicLink = stats.isSymbolicLink();
  } catch (err) {
    log(`ERROR: ${err}`);
  }

  // log(`Reading pack file ${contentFolder}\\${file.name}\\${pack.name}`);
  const packPath = nodePath.join(contentSubfolder, pack.name);
  const imgPath = (img && nodePath.join(contentSubfolder, img.name)) || "";
  registerModThumbnailPath(imgPath);
  const mod: Mod = {
    author: "",
    humanName: "",
    name: pack.name,
    path: packPath,
    modDirectory: nodePath.join(contentSubfolder),
    imgPath: imgPath,
    workshopId: contentSubFolderName,
    isEnabled: false,
    isInData: false,
    loadOrder: undefined,
    lastChangedLocal,
    isDeleted: false,
    isMovie: false,
    subbedTime: steamSubscriptionTime ?? directoryBirthTime ?? lastChangedLocal,
    size,
    isSymbolicLink,
    tags: ["mod"],
    sourceId: WORKSHOP_MOD_SOURCE_ID,
    sourceKind: "workshop",
  };
  return mod;
}

export async function getCustomMod(filePath: string, sourceId: string, log: (msg: string) => void): Promise<Mod> {
  const fileName = nodePath.basename(filePath);
  const modDirectory = nodePath.dirname(filePath);
  let lastChangedLocal: number | undefined;
  let size = -1;
  let isSymbolicLink = false;
  try {
    const stats = await dumbfs.promises.lstat(filePath);
    lastChangedLocal = stats.mtimeMs;
    size = stats.size;
    isSymbolicLink = stats.isSymbolicLink();
  } catch (error) {
    log(`ERROR: ${error}`);
  }

  const thumbnailBasePath = nodePath.join(modDirectory, fileName.replace(/\.pack$/i, ""));
  const thumbnailCandidates = [`${thumbnailBasePath}.png`, `${thumbnailBasePath}.jpg`];
  const thumbnailExists = await Promise.all(
    thumbnailCandidates.map((candidate) =>
      dumbfs.promises.access(candidate).then(
        () => true,
        () => false,
      ),
    ),
  );
  let imgPath = thumbnailCandidates.find((_, index) => thumbnailExists[index]) || "";
  if (!imgPath) {
    try {
      const siblingFiles = await dumbfs.promises.readdir(modDirectory);
      const fallbackImage = siblingFiles.find((name) => /\.(png|jpg)$/i.test(name));
      if (fallbackImage) imgPath = nodePath.join(modDirectory, fallbackImage);
    } catch {
      // A missing thumbnail is valid.
    }
  }
  registerModThumbnailPath(imgPath);

  let mergedModsData = null;
  try {
    mergedModsData = await fsExtra.readJSON(filePath.replace(/\.pack$/i, ".json"));
  } catch {
    // Companion merge metadata is optional.
  }

  return {
    humanName: "",
    name: fileName,
    path: filePath,
    modDirectory,
    imgPath,
    workshopId: fileName,
    isEnabled: false,
    isInData: false,
    isInModding: false,
    loadOrder: undefined,
    lastChangedLocal,
    author: "",
    isDeleted: false,
    isMovie: false,
    size,
    mergedModsData,
    isSymbolicLink,
    tags: ["mod"],
    sourceId,
    sourceKind: "custom",
  };
}

const getCustomModPaths = async (folderPath: string): Promise<string[]> => {
  if (!fsExtra.existsSync(folderPath)) return [];
  const rootEntries = await dumbfs.promises.readdir(folderPath, { withFileTypes: true });
  const packPaths = rootEntries
    .filter((entry) => entry.isFile() && entry.name.endsWith(".pack"))
    .map((entry) => nodePath.join(folderPath, entry.name));

  const childDirectories = rootEntries.filter((entry) => entry.isDirectory() && entry.name !== "whmm_backups");
  const childPackPaths = await Promise.all(
    childDirectories.map(async (entry) => {
      const childPath = nodePath.join(folderPath, entry.name);
      try {
        const childEntries = await dumbfs.promises.readdir(childPath, { withFileTypes: true });
        return childEntries
          .filter((childEntry) => childEntry.isFile() && childEntry.name.endsWith(".pack"))
          .map((childEntry) => nodePath.join(childPath, childEntry.name));
      } catch {
        return [];
      }
    }),
  );

  return [...packPaths, ...childPackPaths.flat()];
};

export const getCustomMods = async (folder: CustomModFolder, log: (msg: string) => void): Promise<Mod[]> => {
  const modPaths = await getCustomModPaths(folder.path);
  const settledMods = await Promise.allSettled(modPaths.map((modPath) => getCustomMod(modPath, folder.id, log)));
  return (settledMods.filter((result) => result.status === "fulfilled") as PromiseFulfilledResult<Mod>[]).map(
    (result) => result.value,
  );
};

export async function getMods(log: (msg: string) => void): Promise<Mod[]> {
  const mods: Mod[] = [];

  if (!appData.gamesToGameFolderPaths[appData.currentGame].contentFolder) {
    await getFolderPaths(log);
  }
  if (!appData.gamesToGameFolderPaths[appData.currentGame].contentFolder) throw new Error("Content folder not found");
  const contentFolder = appData.gamesToGameFolderPaths[appData.currentGame].contentFolder as string;

  if (!appData.gamesToGameFolderPaths[appData.currentGame].gamePath) throw new Error("Game folder not found");

  const workshopSubscriptionTimes = await getWorkshopSubscriptionTimes(appData.currentGame, log);

  const moddingDataMods = await getDataMods(
    appData.gamesToGameFolderPaths[appData.currentGame].gamePath as string,
    log,
    "modding",
  );
  moddingDataMods.forEach((mod) => {
    mod.isInModding = true;
  });
  mods.push(...moddingDataMods);

  const dataMods = await getDataMods(appData.gamesToGameFolderPaths[appData.currentGame].gamePath as string, log);
  mods.push(...dataMods);

  console.log(
    "DATA MODS THAT ARE SIMLINKS:",
    dataMods.filter((mod) => mod.isSymbolicLink),
  );

  const files = await dumbfs.promises.readdir(contentFolder, { withFileTypes: true });
  const newMods = files
    .filter((file) => file.isDirectory())
    .map(async (contentSubFolder) => {
      // log(`Reading folder ${contentFolder}\\${file.name}`);
      return getContentModInFolder(contentSubFolder.name, log, workshopSubscriptionTimes);
    });

  const settledMods = await Promise.allSettled(newMods);
  (settledMods.filter((r) => r.status === "fulfilled") as PromiseFulfilledResult<Mod>[]).map((r) => {
    const mod = r.value;
    // if a content folder is empty it'll be undefined
    if (mod != null) {
      mods.push(mod);
    }
  });

  for (const customFolder of appData.gamesToGameFolderPaths[appData.currentGame].customModFolders || []) {
    mods.push(...(await getCustomMods(customFolder, log)));
  }

  // if a mod in data is missing a thumbnail, use the content mod's thumbnail
  for (const mod of mods) {
    if (mod.isInData && mod.imgPath == "") {
      const contentMod = mods.find((iterMod) => iterMod.name == mod.name && !iterMod.isInData);
      if (contentMod && contentMod.imgPath != "") {
        mod.imgPath = contentMod.imgPath;
      }
    }
  }

  return mods;
}
