import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";
import type { Client as SteamworksClient } from "../steamworks";
import type { workshop } from "../steamworks/client.d";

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

export const logSteamError = (operation: string, error: unknown, ids?: bigint[]) => {
  const itemIds = ids?.map((id) => id.toString()).join(",") ?? "";
  const suffix = itemIds ? ` ids=${itemIds}` : "";
  const errorMessage = error instanceof Error ? error.message : String(error);
  appendSublog(`ERROR ${operation}${suffix}: ${errorMessage}`);
};

const parseItemIds = (rawIds: string | undefined) =>
  (rawIds ?? "")
    .split(/[;,]/)
    .map((id) => id.trim())
    .filter((id) => id !== "" && /^\d+$/.test(id))
    .map((id) => BigInt(id));

export type SteamWorkerClient = Omit<SteamworksClient, "init" | "runCallbacks">;
export type SteamWorkerClientProvider = () => SteamWorkerClient;
export type SteamWorkerSend = (message: unknown, callback?: (error: Error | null) => void) => void;
export type SteamWorkerExit = (code?: number) => void;
export interface SteamWorkerTimers {
  setTimeout: typeof setTimeout;
  now: () => number;
}

const systemTimers: SteamWorkerTimers = { setTimeout, now: Date.now };

export function runSteamWorkerMode(
  clientOrProvider: SteamWorkerClient | SteamWorkerClientProvider,
  argv: string[],
  send: SteamWorkerSend | undefined,
  exit: SteamWorkerExit,
  timers: SteamWorkerTimers = systemTimers,
) {
  const getClient = typeof clientOrProvider === "function" ? clientOrProvider : () => clientOrProvider;
  if (argv[3] == "justRun") {
    console.log("justRun");
    getClient();
    timers.setTimeout(() => {
      exit();
    }, 200);
  }
  if (argv[3] == "getSubscribedIds") {
    console.log("getSubscribedIds");
    const client = getClient();

    try {
      const items = client.workshop.getSubscribedItems();
      if (send) send(items.map((item) => item.toString()));
    } catch (e) {
      /* empty */
    }
    timers.setTimeout(() => {
      exit();
    }, 300);
  }
  if (argv[3] == "download") {
    console.log("download");
    const ids = argv[4].split(";"); //"2856936614";
    const client = getClient();

    ids.forEach(async (id) => {
      try {
        const success = client.workshop.download(BigInt(id), false);
        if (send) send("for id: " + success);
        await new Promise((resolve) => timers.setTimeout(resolve, 300));
      } catch (e) {
        /* empty */
      }
    });
    timers.setTimeout(() => {
      exit();
    }, 300);
  }
  if (argv[3] == "unsubscribe") {
    console.log("unsubscribe");
    const ids = argv[4].split(";");
    const client = getClient();

    ids.forEach((id) => {
      try {
        client.workshop.unsubscribe(BigInt(id));
      } catch (e) {
        /* empty */
      }
    });
    timers.setTimeout(() => {
      if (send) send("done");
      exit();
    }, 200);
  }

  const getAuthors = (
    client: Omit<SteamworksClient, "init" | "runCallbacks">,
    ids: bigint[],
    cb: (authorsMap: Map<string, string>) => void,
  ) => {
    if (!send) {
      exit();
      return;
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

    timers.setTimeout(() => {
      for (const authorId of unknownAuthors) {
        const authorName = client.friends.getFriendPersonaName(authorId);
        authorsMap.set(authorId.toString(), authorName);
      }

      cb(authorsMap);
    }, 1500);
  };
  const getDependencies = (
    client: Omit<SteamworksClient, "init" | "runCallbacks">,
    ids: bigint[],
    cb: (dependenciesMap: Map<string, string[]>) => void,
  ) => {
    if (!send) {
      exit();
      return;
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
  const getItems = (
    client: Omit<SteamworksClient, "init" | "runCallbacks">,
    ids: bigint[],
    cb: (data: WorkshopItemStringInsteadOfBigInt[]) => void,
  ) => {
    if (!send) {
      exit();
      return;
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

  if (argv[3] == "getModsData") {
    console.log("getModsData");
    const ids = parseItemIds(argv[4]);
    const client = getClient();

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
          if (send) send(modsData);
          timers.setTimeout(() => {
            exit();
          }, 200);
        });
      });
    });
  }

  if (argv[3] == "checkState") {
    console.log("checkState");
    const ids = parseItemIds(argv[4]);
    const expectedInstallTimestamps = new Map(
      (argv[5] ?? "")
        .split(";")
        .map((entry) => entry.split(":"))
        .filter(
          (entry): entry is [string, string] => entry.length === 2 && /^\d+$/.test(entry[0]) && /^\d+$/.test(entry[1]),
        )
        .map(([workshopId, timestamp]) => [workshopId, Number(timestamp)]),
    );
    const forceDownload = argv[6] === "force";
    const client = getClient();

    const sendUpdateCheckMessage = (message: WorkshopUpdateCheckMessage) =>
      new Promise<void>((resolve) => {
        if (!send) {
          resolve();
          return;
        }
        send(message, (error: Error | null) => {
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
      const startedAt = timers.now();
      let lastActivityAt = startedAt;

      const isPendingUpdate = (item: WorkshopUpdateCheckItem) =>
        item.status === "requested" || item.status === "already-downloading" || item.status === "downloading";

      while (updateItems.some(isPendingUpdate)) {
        await new Promise((resolve) => timers.setTimeout(resolve, WORKSHOP_UPDATE_POLL_INTERVAL_MS));
        const elapsed = timers.now() - startedAt;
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
              lastActivityAt = timers.now();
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
                lastActivityAt = timers.now();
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
              lastActivityAt = timers.now();
              continue;
            }

            const isDownloadActive = (state & (WORKSHOP_STATE_DOWNLOADING | WORKSHOP_STATE_DOWNLOAD_PENDING)) !== 0;
            if (isDownloadActive && item.status !== "downloading") {
              item.status = "downloading";
              didUpdateProgress = true;
              lastActivityAt = timers.now();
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
              if (item.retryAccepted) lastActivityAt = timers.now();
            }
          } catch (error) {
            item.status = "request-failed";
            item.error = error instanceof Error ? error.message : String(error);
            didUpdateProgress = true;
          }
        }

        if (timers.now() - lastActivityAt >= WORKSHOP_UPDATE_INACTIVITY_TIMEOUT_MS) {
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
      exit(0);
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
      exit(1);
    });
  }
  if (argv[3] == "getItems") {
    console.log("getItems");
    const ids = parseItemIds(argv[4]);
    const client = getClient();

    getItems(client, ids, (data) => {
      if (send) send(data);
      timers.setTimeout(() => {
        exit();
      }, 200);
    });
  }
  if (argv[3] == "upload") {
    console.log("upload");
    const client = getClient();

    try {
      client.workshop.createItem(Number(argv[2])).then((data) => {
        if (send)
          send({
            type: "success",
            workshopId: data.itemId.toString(),
            needsToAcceptAgreement: data.needsToAcceptAgreement,
          } as ModUploadResponseSuccess);
        timers.setTimeout(() => {
          exit();
        }, 300);
      });
    } catch (e) {
      if (send) send({ type: "error" } as ModUploadResponseError);
      timers.setTimeout(() => {
        exit();
      }, 300);
      console.log(e);
    }
  }
  if (argv[3] == "update") {
    console.log("update");
    const id = argv[4]; //"2856936614";
    const path = argv[5]; //"2856936614";
    const previewPath = argv[6];
    const modTags = argv[7];
    const modTitle = argv.length > 8 && argv[8];
    const client = getClient();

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
      Number(argv[2]),
      (data) => {
        if (send)
          send({
            type: "success",
            itemId: Number(data.itemId),
            needsToAcceptAgreement: data.needsToAcceptAgreement,
          } as ModUpdateResponseSuccess);
        client.workshop.download(BigInt(id), false);
        timers.setTimeout(() => {
          exit();
        }, 300);
      },
      (err) => {
        if (send) send({ type: "error", err } as ModUpdateResponseError);
        timers.setTimeout(() => {
          exit();
        }, 300);
      },
      (data) => {
        if (send) {
          if (data.status == 3)
            send({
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
  if (argv[3] == "sub") {
    console.log("SUB");
    const ids = argv[4].split(";"); //"2856936614";
    const client = getClient();

    const promises = ids.map((id) => client.workshop.subscribe(BigInt(id)));

    Promise.allSettled(promises).then(() => {
      timers.setTimeout(() => {
        if (send) send("done");
        exit();
      }, 200);
    });
  }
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
