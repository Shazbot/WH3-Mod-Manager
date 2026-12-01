import * as steamworksNative from "./../steamworks";
import type { Client as SteamworksClient } from "./../steamworks";
import { workshop } from "../steamworks/client.d";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

interface PlayerSteamIdStringInsteadOfBigInt {
  steamId64: string;
  steamId32: string;
  accountId: number;
}
interface WorkshopItemStatisticStringified {
  numSubscriptions: string;
  numFavorites: string;
  numFollowers: string;
  numUniqueSubscriptions: string;
  numUniqueFavorites: string;
  numUniqueFollowers: string;
  numUniqueWebsiteViews: string;
  reportScore: string;
  numSecondsPlayed: string;
  numPlaytimeSessions: string;
  numComments: string;
  numSecondsPlayedDuringTimePeriod: string;
  numPlaytimeSessionsDuringTimePeriod: string;
}

interface WorkshopItemStringInsteadOfBigInt {
  publishedFileId: string;
  creatorAppId?: number;
  consumerAppId?: number;
  title: string;
  description: string;
  owner: PlayerSteamIdStringInsteadOfBigInt;
  /** Time created in unix epoch seconds format */
  timeCreated: number;
  /** Time updated in unix epoch seconds format */
  timeUpdated: number;
  /** Time when the user added the published item to their list (not always applicable), provided in Unix epoch format (time since Jan 1st, 1970). */
  timeAddedToUserList: number;
  visibility: workshop.UgcItemVisibility;
  banned: boolean;
  acceptedForUse: boolean;
  tags: Array<string>;
  tagsTruncated: boolean;
  url: string;
  numUpvotes: number;
  numDownvotes: number;
  numChildren: number;
  previewUrl?: string;
  statistics: WorkshopItemStatisticStringified;
  children?: string[];
}

interface WorkshopInstallInfoDiagnostic {
  workshopId: string;
  remoteTimestamp: number;
  installedTimestamp?: number;
  state?: number;
  installFolder?: string;
  sizeOnDisk?: string;
  error?: string;
}

type WorkshopUpdateCheckStatus =
  | "requested"
  | "already-downloading"
  | "downloading"
  | "updated"
  | "request-failed"
  | "timed-out"
  | "resubscribing";

interface WorkshopUpdateCheckItem {
  workshopId: string;
  initialState: number;
  finalState: number;
  status: WorkshopUpdateCheckStatus;
  requestAccepted: boolean;
  retryAccepted?: boolean;
  installTimestampBefore?: number;
  installTimestampAfter?: number;
  downloadedBytes?: string;
  totalBytes?: string;
  error?: string;
}

interface WorkshopUpdateCheckMessage {
  type: "started" | "progress" | "finished";
  checkedCount: number;
  items: WorkshopUpdateCheckItem[];
}

const WORKSHOP_STATE_INSTALLED = 4;
const WORKSHOP_STATE_NEEDS_UPDATE = 8;
const WORKSHOP_STATE_DOWNLOADING = 16;
const WORKSHOP_STATE_DOWNLOAD_PENDING = 32;
const WORKSHOP_UPDATE_POLL_INTERVAL_MS = 1000;
const WORKSHOP_UPDATE_RETRY_AFTER_MS = 30_000;
const WORKSHOP_UPDATE_INACTIVITY_TIMEOUT_MS = 5 * 60_000;

const sublogPath = process.env.WHMM_SUBLOG_PATH || nodePath.join(os.tmpdir(), "wh3-mod-manager", "sublog.txt");

const appendSublog = (message: string) => {
  try {
    fs.mkdirSync(nodePath.dirname(sublogPath), { recursive: true });
    fs.appendFileSync(sublogPath, `${message}\n`);
  } catch (error) {
    // Steam diagnostics must never hide the original initialization failure, especially when the
    // application is installed below a read-only Linux directory.
    console.error("Unable to write Steam worker diagnostics:", error);
  }
};

const logSteamError = (operation: string, error: unknown, ids?: bigint[]) => {
  const itemIds = ids?.map((id) => id.toString()).join(",") ?? "";
  const suffix = itemIds ? ` ids=${itemIds}` : "";
  const errorMessage = error instanceof Error ? error.message : String(error);
  appendSublog(`ERROR ${operation}${suffix}: ${errorMessage}`);
};

const steamworks = {
  ...steamworksNative,
  init: (appId: number): Omit<SteamworksClient, "init" | "runCallbacks"> => {
    try {
      return steamworksNative.init(appId);
    } catch (error) {
      logSteamError("init", error);
      console.error("Steam is unavailable. Start Steam before using Workshop features.", error);
      process.exit(1);
    }
  },
};

const parseItemIds = (rawIds: string | undefined) =>
  (rawIds ?? "")
    .split(/[;,]/)
    .map((id) => id.trim())
    .filter((id) => id !== "" && /^\d+$/.test(id))
    .map((id) => BigInt(id));

if (process.argv[3] == "justRun") {
  console.log("justRun");
  steamworks.init(Number(process.argv[2]));
  setTimeout(() => {
    process.exit();
  }, 200);
}
if (process.argv[3] == "getSubscribedIds") {
  console.log("getSubscribedIds");
  const client = steamworks.init(Number(process.argv[2]));

  try {
    const items = client.workshop.getSubscribedItems();
    if (process.send) process.send(items.map((item) => item.toString()));
  } catch (e) {
    /* empty */
  }
  setTimeout(() => {
    process.exit();
  }, 300);
}
if (process.argv[3] == "download") {
  console.log("download");
  const ids = process.argv[4].split(";"); //"2856936614";
  const client = steamworks.init(Number(process.argv[2]));

  ids.forEach(async (id) => {
    try {
      const success = client.workshop.download(BigInt(id), false);
      if (process.send) process.send("for id: " + success);
      await new Promise((resolve) => setTimeout(resolve, 300));
    } catch (e) {
      /* empty */
    }
  });
  setTimeout(() => {
    process.exit();
  }, 300);
}
if (process.argv[3] == "unsubscribe") {
  console.log("unsubscribe");
  const ids = process.argv[4].split(";");
  const client = steamworks.init(Number(process.argv[2]));

  ids.forEach((id) => {
    try {
      client.workshop.unsubscribe(BigInt(id));
    } catch (e) {
      /* empty */
    }
  });
  setTimeout(() => {
    if (process.send) process.send("done");
    process.exit();
  }, 200);
}

const getAuthors = (
  client: Omit<SteamworksClient, "init" | "runCallbacks">,
  ids: bigint[],
  cb: (authorsMap: Map<string, string>) => void,
) => {
  if (!process.send) {
    process.exit();
  }

  const authorsMap = new Map<string, string>();
  const unknownAuthors = [] as bigint[];

  for (const authorId of ids) {
    // Method 1: Use the convenience function (requests info and returns current name)
    const authorName = client.friends.getUserName(authorId);

    // If the name is "[unknown]", wait a bit for the download and try again
    if (authorName === "[unknown]") {
      unknownAuthors.push(authorId);
    } else {
      authorsMap.set(authorId.toString(), authorName);
    }
  }

  setTimeout(() => {
    for (const authorId of unknownAuthors) {
      const authorName = client.friends.getFriendPersonaName(authorId);
      authorsMap.set(authorId.toString(), authorName);
    }

    cb(authorsMap);
  }, 1500);
};
if (process.argv[3] == "getAuthors") {
  console.log("getAuthors");
  const ids = process.argv[4].split(",").map((id) => BigInt(id));
  const client = steamworks.init(Number(process.argv[2]));

  getAuthors(client, ids, (authorsMap) => {
    if (process.send) process.send(authorsMap);
    setTimeout(() => {
      process.exit();
    }, 200);
  });
}

const getDependencies = (
  client: Omit<SteamworksClient, "init" | "runCallbacks">,
  ids: bigint[],
  cb: (dependenciesMap: Map<string, string[]>) => void,
) => {
  if (!process.send) {
    process.exit();
  }

  const dependenciesMap = new Map<string, string[]>();

  const promises = ids.map(
    (id) =>
      new Promise<void>((resolve) => {
        client.workshop
          .getItemDependencies(id)
          .then((dependencyIds) => {
            dependenciesMap.set(
              id.toString(),
              dependencyIds.map((depId) => depId.toString()),
            );
            resolve();
          })
          .catch((e) => {
            dependenciesMap.set(id.toString(), []);
            logSteamError("getItemDependencies", e, [id]);
            resolve();
          });
      }),
  );

  Promise.allSettled(promises).then(() => {
    cb(dependenciesMap);
  });
};
if (process.argv[3] == "getDependencies") {
  console.log("getDependencies");
  const ids = parseItemIds(process.argv[4]);
  const client = steamworks.init(Number(process.argv[2]));

  getDependencies(client, ids, (dependenciesMap) => {
    if (process.send) process.send(dependenciesMap);
    setTimeout(() => {
      process.exit();
    }, 200);
  });
}

const getItems = (
  client: Omit<SteamworksClient, "init" | "runCallbacks">,
  ids: bigint[],
  cb: (data: WorkshopItemStringInsteadOfBigInt[]) => void,
) => {
  if (!process.send) {
    process.exit();
  }

  if (ids.length === 0) {
    cb([]);
    return;
  }

  const stringifyItems = (data: Awaited<ReturnType<typeof client.workshop.getItems>>) =>
    data.items
      .filter((data) => data)
      .map(
        (data) =>
          data &&
          ({
            ...data,
            owner: { ...data.owner, steamId64: data?.owner.steamId64.toString() },
            publishedFileId: data.publishedFileId.toString(),
            statistics: {
              numSubscriptions: data.statistics.numSubscriptions ? data.statistics.numSubscriptions.toString() : "",
              numFavorites: data.statistics.numFavorites ? data.statistics.numFavorites.toString() : "",
              numFollowers: data.statistics.numFollowers ? data.statistics.numFollowers.toString() : "",
              numUniqueSubscriptions: data.statistics.numUniqueSubscriptions
                ? data.statistics.numUniqueSubscriptions.toString()
                : "",
              numUniqueFavorites: data.statistics.numUniqueFavorites
                ? data.statistics.numUniqueFavorites.toString()
                : "",
              numUniqueFollowers: data.statistics.numUniqueFollowers
                ? data.statistics.numUniqueFollowers.toString()
                : "",
              numUniqueWebsiteViews: data.statistics.numUniqueWebsiteViews
                ? data.statistics.numUniqueWebsiteViews.toString()
                : "",
              reportScore: data.statistics.reportScore ? data.statistics.reportScore.toString() : "",
              numSecondsPlayed: data.statistics.numSecondsPlayed ? data.statistics.numSecondsPlayed.toString() : "",
              numPlaytimeSessions: data.statistics.numPlaytimeSessions
                ? data.statistics.numPlaytimeSessions.toString()
                : "",
              numComments: data.statistics.numComments ? data.statistics.numComments.toString() : "",
              numSecondsPlayedDuringTimePeriod: data.statistics.numSecondsPlayedDuringTimePeriod
                ? data.statistics.numSecondsPlayedDuringTimePeriod.toString()
                : "",
              numPlaytimeSessionsDuringTimePeriod: data.statistics.numPlaytimeSessionsDuringTimePeriod
                ? data.statistics.numPlaytimeSessionsDuringTimePeriod.toString()
                : "",
            },
          } as WorkshopItemStringInsteadOfBigInt),
      ) as WorkshopItemStringInsteadOfBigInt[];

  client.workshop
    .getItems(ids)
    .then((data) => {
      cb(stringifyItems(data));
    })
    .catch(async (e) => {
      logSteamError("getItems.batch", e, ids);

      const fallbackItems = await Promise.all(
        ids.map(async (id) => {
          try {
            const data = await client.workshop.getItems([id]);
            return stringifyItems(data)[0];
          } catch (singleItemError) {
            logSteamError("getItems.single", singleItemError, [id]);
            return undefined;
          }
        }),
      );

      cb(fallbackItems.filter((item): item is WorkshopItemStringInsteadOfBigInt => item !== undefined));
    });
};

if (process.argv[3] == "getModsData") {
  console.log("getModsData");
  const ids = parseItemIds(process.argv[4]);
  const client = steamworks.init(Number(process.argv[2]));

  getItems(client, ids, (data) => {
    getDependencies(client, ids, (dependenciesMap) => {
      const dedupedAuthorIds = Array.from(new Set(data.map((data) => data.owner.steamId64))).map((id) => BigInt(id));

      getAuthors(client, dedupedAuthorIds, (authorsMap) => {
        const installInfoDiagnostics = data.map((item): WorkshopInstallInfoDiagnostic => {
          try {
            const workshopId = BigInt(item.publishedFileId);
            const installInfo = client.workshop.installInfo(workshopId);
            return {
              workshopId: item.publishedFileId,
              remoteTimestamp: item.timeUpdated,
              installedTimestamp: installInfo?.timestamp,
              state: client.workshop.state(workshopId),
              installFolder: installInfo?.folder,
              sizeOnDisk: installInfo?.sizeOnDisk.toString(),
            };
          } catch (error) {
            return {
              workshopId: item.publishedFileId,
              remoteTimestamp: item.timeUpdated,
              error: error instanceof Error ? error.message : String(error),
            };
          }
        });
        const modsData = {
          mods: data,
          dependencies: Object.fromEntries(dependenciesMap),
          authors: Object.fromEntries(authorsMap),
          installInfoDiagnostics,
        };
        if (process.send) process.send(modsData);
        setTimeout(() => {
          process.exit();
        }, 200);
      });
    });
  });
}

if (process.argv[3] == "checkState") {
  console.log("checkState");
  const ids = parseItemIds(process.argv[4]);
  const expectedInstallTimestamps = new Map(
    (process.argv[5] ?? "")
      .split(";")
      .map((entry) => entry.split(":"))
      .filter(
        (entry): entry is [string, string] => entry.length === 2 && /^\d+$/.test(entry[0]) && /^\d+$/.test(entry[1]),
      )
      .map(([workshopId, timestamp]) => [workshopId, Number(timestamp)]),
  );
  const forceDownload = process.argv[6] === "force";
  const client = steamworks.init(Number(process.argv[2]));

  const sendUpdateCheckMessage = (message: WorkshopUpdateCheckMessage) =>
    new Promise<void>((resolve) => {
      if (!process.send) {
        resolve();
        return;
      }
      process.send(message, (error: Error | null) => {
        if (error) appendSublog(`ERROR checkState.send: ${error.message}`);
        resolve();
      });
    });

  void (async () => {
    const updateItems: WorkshopUpdateCheckItem[] = [];
    const retriedWorkshopIds = new Set<string>();

    for (const workshopId of ids) {
      try {
        const initialState = client.workshop.state(workshopId);
        const installTimestampBefore = client.workshop.installInfo(workshopId)?.timestamp;
        const expectedInstallTimestamp = expectedInstallTimestamps.get(workshopId.toString());
        const isExpectedVersionInstalled =
          expectedInstallTimestamp != null &&
          installTimestampBefore != null &&
          installTimestampBefore >= expectedInstallTimestamp;
        if (!forceDownload && (initialState & WORKSHOP_STATE_NEEDS_UPDATE) === 0) continue;
        if (forceDownload && isExpectedVersionInstalled) {
          updateItems.push({
            workshopId: workshopId.toString(),
            initialState,
            finalState: initialState,
            status: "updated",
            requestAccepted: true,
            installTimestampBefore,
            installTimestampAfter: installTimestampBefore,
          });
          continue;
        }

        const isAlreadyDownloading =
          (initialState & (WORKSHOP_STATE_DOWNLOADING | WORKSHOP_STATE_DOWNLOAD_PENDING)) !== 0;
        const requestAccepted = isAlreadyDownloading || client.workshop.download(workshopId, true);
        updateItems.push({
          workshopId: workshopId.toString(),
          initialState,
          finalState: initialState,
          status: isAlreadyDownloading ? "already-downloading" : requestAccepted ? "requested" : "request-failed",
          requestAccepted,
          installTimestampBefore,
        });
      } catch (error) {
        updateItems.push({
          workshopId: workshopId.toString(),
          initialState: 0,
          finalState: 0,
          status: "request-failed",
          requestAccepted: false,
          error: error instanceof Error ? error.message : String(error),
        });
      }
    }

    await sendUpdateCheckMessage({ type: "started", checkedCount: ids.length, items: updateItems });
    const startedAt = Date.now();
    let lastActivityAt = startedAt;

    const isPendingUpdate = (item: WorkshopUpdateCheckItem) =>
      item.status === "requested" || item.status === "already-downloading" || item.status === "downloading";

    while (updateItems.some(isPendingUpdate)) {
      await new Promise((resolve) => setTimeout(resolve, WORKSHOP_UPDATE_POLL_INTERVAL_MS));
      const elapsed = Date.now() - startedAt;
      let didUpdateProgress = false;

      for (const item of updateItems) {
        if (!isPendingUpdate(item)) continue;

        try {
          const workshopId = BigInt(item.workshopId);
          const state = client.workshop.state(workshopId);
          const downloadInfo = client.workshop.downloadInfo(workshopId);
          const installTimestamp = client.workshop.installInfo(workshopId)?.timestamp;
          const expectedInstallTimestamp = expectedInstallTimestamps.get(item.workshopId);
          const hasMeaningfulDownloadInfo =
            downloadInfo != null && (downloadInfo.current > BigInt(0) || downloadInfo.total > BigInt(0));
          if (item.finalState !== state) {
            didUpdateProgress = true;
            lastActivityAt = Date.now();
          }
          item.finalState = state;
          if (downloadInfo) {
            const downloadedBytes = downloadInfo.current.toString();
            const totalBytes = downloadInfo.total.toString();
            if (
              hasMeaningfulDownloadInfo &&
              (item.downloadedBytes !== downloadedBytes || item.totalBytes !== totalBytes)
            ) {
              didUpdateProgress = true;
              lastActivityAt = Date.now();
            }
            if (hasMeaningfulDownloadInfo) {
              item.downloadedBytes = downloadedBytes;
              item.totalBytes = totalBytes;
            }
          }

          if (
            (state & WORKSHOP_STATE_NEEDS_UPDATE) === 0 &&
            (state & WORKSHOP_STATE_INSTALLED) !== 0 &&
            (expectedInstallTimestamp == null ||
              (installTimestamp != null && installTimestamp >= expectedInstallTimestamp))
          ) {
            item.status = "updated";
            item.installTimestampAfter = installTimestamp;
            didUpdateProgress = true;
            lastActivityAt = Date.now();
            continue;
          }

          const isDownloadActive = (state & (WORKSHOP_STATE_DOWNLOADING | WORKSHOP_STATE_DOWNLOAD_PENDING)) !== 0;
          if (isDownloadActive && item.status !== "downloading") {
            item.status = "downloading";
            didUpdateProgress = true;
            lastActivityAt = Date.now();
          } else if (!isDownloadActive && item.status === "downloading") {
            item.status = "requested";
            didUpdateProgress = true;
          }
          if (
            elapsed >= WORKSHOP_UPDATE_RETRY_AFTER_MS &&
            !hasMeaningfulDownloadInfo &&
            !retriedWorkshopIds.has(item.workshopId)
          ) {
            retriedWorkshopIds.add(item.workshopId);
            item.retryAccepted = client.workshop.download(workshopId, true);
            didUpdateProgress = true;
            if (item.retryAccepted) lastActivityAt = Date.now();
          }
        } catch (error) {
          item.status = "request-failed";
          item.error = error instanceof Error ? error.message : String(error);
          didUpdateProgress = true;
        }
      }

      if (Date.now() - lastActivityAt >= WORKSHOP_UPDATE_INACTIVITY_TIMEOUT_MS) {
        for (const item of updateItems) {
          if (isPendingUpdate(item)) {
            item.status = "timed-out";
            didUpdateProgress = true;
          }
        }
      }

      if (didUpdateProgress) {
        await sendUpdateCheckMessage({ type: "progress", checkedCount: ids.length, items: updateItems });
      }
    }

    await sendUpdateCheckMessage({ type: "finished", checkedCount: ids.length, items: updateItems });
    process.exit(0);
  })().catch(async (error) => {
    await sendUpdateCheckMessage({
      type: "finished",
      checkedCount: ids.length,
      items: [
        {
          workshopId: "unknown",
          initialState: 0,
          finalState: 0,
          status: "request-failed",
          requestAccepted: false,
          error: error instanceof Error ? error.message : String(error),
        },
      ],
    });
    process.exit(1);
  });
}
if (process.argv[3] == "getItems") {
  console.log("getItems");
  const ids = parseItemIds(process.argv[4]);
  const client = steamworks.init(Number(process.argv[2]));

  getItems(client, ids, (data) => {
    if (process.send) process.send(data);
    setTimeout(() => {
      process.exit();
    }, 200);
  });
}
if (process.argv[3] == "upload") {
  console.log("upload");
  const client = steamworks.init(Number(process.argv[2]));

  try {
    client.workshop.createItem(Number(process.argv[2])).then((data) => {
      if (process.send)
        process.send({
          type: "success",
          workshopId: data.itemId.toString(),
          needsToAcceptAgreement: data.needsToAcceptAgreement,
        } as ModUploadResponseSuccess);
      setTimeout(() => {
        process.exit();
      }, 300);
    });
  } catch (e) {
    if (process.send) process.send({ type: "error" } as ModUploadResponseError);
    setTimeout(() => {
      process.exit();
    }, 300);
    console.log(e);
  }
}
if (process.argv[3] == "update") {
  console.log("update");
  const id = process.argv[4]; //"2856936614";
  const path = process.argv[5]; //"2856936614";
  const previewPath = process.argv[6];
  const modTags = process.argv[7];
  const modTitle = process.argv.length > 8 && process.argv[8];
  const client = steamworks.init(Number(process.argv[2]));

  fs.appendFileSync("sublog.txt", modTags.toString());

  console.log(id);
  console.log(path);

  const updateData = { contentPath: path, previewPath, tags: modTags ? modTags.split(";") : ["mod"] } as {
    contentPath: string;
    previewPath: string;
    title?: string;
    tags: string[];
  };

  if (modTitle) {
    updateData.title = modTitle;
  }

  client.workshop.updateItemWithCallback(
    BigInt(id),
    updateData,
    Number(process.argv[2]),
    (data) => {
      if (process.send)
        process.send({
          type: "success",
          itemId: Number(data.itemId),
          needsToAcceptAgreement: data.needsToAcceptAgreement,
        } as ModUpdateResponseSuccess);
      client.workshop.download(BigInt(id), false);
      setTimeout(() => {
        process.exit();
      }, 300);
    },
    (err) => {
      if (process.send) process.send({ type: "error", err } as ModUpdateResponseError);
      setTimeout(() => {
        process.exit();
      }, 300);
    },
    (data) => {
      if (process.send) {
        if (data.status == 3)
          process.send({
            type: "progress",
            status: data.status,
            progress: Number(data.progress),
            total: Number(data.total),
          } as ModUpdateResponseProgress);
      }
    },
    100,
  );
}
if (process.argv[3] == "sub") {
  console.log("SUB");
  const ids = process.argv[4].split(";"); //"2856936614";
  const client = steamworks.init(Number(process.argv[2]));

  const promises = ids.map((id) => client.workshop.subscribe(BigInt(id)));

  Promise.allSettled(promises).then(() => {
    setTimeout(() => {
      if (process.send) process.send("done");
      process.exit();
    }, 200);
  });
}

type ModUpdateResponse = {
  type: string;
};

type ModUpdateResponseSuccess = ModUpdateResponse & {
  type: "success";
  needsToAcceptAgreement: boolean;
};
type ModUpdateResponseError = ModUpdateResponse & {
  type: "error";
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  err: any;
};
type ModUpdateResponseProgress = ModUpdateResponse & {
  type: "progress";
  progress: number;
  total: number;
};

type ModUploadResponseSuccess = ModUpdateResponse & {
  type: "success";
  workshopId: string;
  needsToAcceptAgreement: boolean;
};
type ModUploadResponseError = ModUpdateResponse & {
  type: "error";
};
