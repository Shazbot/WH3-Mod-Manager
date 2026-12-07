// Main process only. Waits for Workshop downloads the app asked Steam for (force download, subscribe) and asks
// again every 3.5 s until each item's `<content>/<id>` folder has a pack (S13).
//
// One wait per game, started by the first `waitForModDownloads` and stopped once nothing is left: its content
// folder and Steam app id stay those of the game that asked, also after a game switch. With the addon and the
// sidecar the loop runs in Rust (`steam_download_wait_start`/`_add`, `steam_download_wait_update` events); otherwise
// a timer here does the same with `globSync` and `forkSteamWorker`. Neither asks Steam with an empty list, and
// neither starts a download while the previous one of the same wait is still running.
import { globSync } from "glob";
import * as nodePath from "path";

import appData from "./appData";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "./backend/main";
import type { Commands } from "./backend/client";
import { getNativeBinding } from "./native/loader";
import { findSteamSidecar, forkSteamWorker, terminateSteamWorker, type SteamWorkerChild } from "./steamWorker";
import { gameToSteamId } from "./supportedGames";

export const DOWNLOAD_WAIT_INTERVAL_MS = 3500;

export type SteamDownloadWaitNativeCommands = Pick<Commands, "steamDownloadWaitStart" | "steamDownloadWaitAdd"> & {
  executable: string;
  subscribe: typeof subscribeBackendEvents;
  cancel: (requestId: string) => void;
};

/** Tests replace `commands` to force the TypeScript timer or prove that Rust ran. */
export const steamDownloadWaitNative: { commands: () => SteamDownloadWaitNativeCommands | undefined } = {
  commands: () => {
    if (!getNativeBinding()) return undefined;
    const sidecar = findSteamSidecar();
    if (!sidecar) return undefined;
    const commands = createMainCommands();
    return {
      executable: sidecar.executable,
      steamDownloadWaitStart: commands.steamDownloadWaitStart,
      steamDownloadWaitAdd: commands.steamDownloadWaitAdd,
      subscribe: subscribeBackendEvents,
      cancel: (requestId) => getMainBackend().cancel(requestId),
    };
  },
};

/** Cancels until the command has ended: a cancel that arrives before the request is registered is ignored. */
const cancelUntilEnded = async (cancel: () => void, task: Promise<void>) => {
  let ended = false;
  const done = task.then(() => {
    ended = true;
  });
  for (let attempt = 0; attempt < 80 && !ended; attempt += 1) {
    cancel();
    await Promise.race([done, new Promise((resolve) => setTimeout(resolve, 25))]);
  }
};

type Wait = {
  game: string;
  contentFolder: string;
  /** The IDs still waited for, as this side knows them. */
  ids: string[];
  add: (ids: string[]) => void;
  stop: () => Promise<void>;
};

const waits = new Map<string, Wait>();
let waitSequence = 0;

const toUnits = (text: string) => Array.from({ length: text.length }, (_, index) => text.charCodeAt(index));

const appendNew = (target: string[], ids: string[]) => {
  for (const id of ids) if (!target.includes(id)) target.push(id);
};

const forgetReady = (wait: Wait, readyIds: string[]) => {
  wait.ids = wait.ids.filter((id) => !readyIds.includes(id));
  appData.waitForModIds = appData.waitForModIds.filter((id) => !readyIds.includes(id));
  if (wait.ids.length === 0 && waits.get(wait.game) === wait) {
    waits.delete(wait.game);
    void wait.stop();
  }
};

const startNativeWait = (
  commands: SteamDownloadWaitNativeCommands,
  game: string,
  contentFolder: string,
  appId: string,
): Wait => {
  const requestId = `steam-download-wait-${(waitSequence += 1)}`;
  let stopped = false;
  const wait: Wait = {
    game,
    contentFolder,
    ids: [],
    add: (ids) => {
      appendNew(wait.ids, ids);
      commands.steamDownloadWaitAdd({ waitRequestId: requestId, ids }).catch((error: unknown) => {
        console.error("Steam download wait: adding ids failed", ids, error);
      });
    },
    stop: async () => {
      if (stopped) return;
      stopped = true;
      unsubscribe();
      await cancelUntilEnded(() => commands.cancel(requestId), task);
    },
  };
  const unsubscribe = commands.subscribe((name, payloadJson) => {
    if (name !== "steam_download_wait_update") return;
    const payload = JSON.parse(payloadJson) as { requestId: string; readyIds: string[]; pendingIds: string[] };
    if (payload.requestId !== requestId || stopped) return;
    forgetReady(wait, payload.readyIds);
  });
  const task = commands
    .steamDownloadWaitStart(
      {
        executableUnits: toUnits(commands.executable),
        appId,
        contentFolderUnits: toUnits(contentFolder),
        intervalMs: DOWNLOAD_WAIT_INTERVAL_MS,
      },
      requestId,
    )
    .then(
      () => undefined,
      (error: unknown) => {
        if ((error as { code?: string })?.code === "CANCELLED") return;
        console.error("Steam download wait stopped", error);
        if (waits.get(game) === wait) waits.delete(game);
        stopped = true;
        unsubscribe();
      },
    );
  return wait;
};

/** The TypeScript loop: `globSync("*.pack")` per id, one `download` worker at a time for the missing ones. */
const startTimerWait = (game: string, contentFolder: string, appId: string): Wait => {
  let inFlight: SteamWorkerChild | undefined;
  const wait: Wait = {
    game,
    contentFolder,
    ids: [],
    add: (ids) => appendNew(wait.ids, ids),
    stop: async () => {
      clearInterval(timer);
      if (inFlight) terminateSteamWorker(inFlight);
      inFlight = undefined;
    },
  };
  const tick = () => {
    if (wait.ids.length === 0) return;
    const ready: string[] = [];
    const missing: string[] = [];
    for (const id of wait.ids) {
      if (globSync("*.pack", { cwd: nodePath.join(contentFolder, id) }).length === 0) missing.push(id);
      else ready.push(id);
    }
    if (ready.length > 0) forgetReady(wait, ready);
    if (missing.length === 0 || inFlight) return;
    const child = forkSteamWorker(nodePath.join(__dirname, "sub.js"), [appId, "download", missing.join(";")], {});
    inFlight = child;
    child.once("exit", () => {
      if (inFlight === child) inFlight = undefined;
    });
  };
  const timer = setInterval(tick, DOWNLOAD_WAIT_INTERVAL_MS);
  return wait;
};

/**
 * Waits for `ids` of the current game: they are asked for again until their pack is there. The caller has already
 * asked Steam once (download or subscribe).
 */
export const waitForModDownloads = (ids: string[]) => {
  const game = appData.currentGame;
  const contentFolder = appData.gamesToGameFolderPaths[game]?.contentFolder;
  const appId = gameToSteamId[game];
  appendNew(appData.waitForModIds, ids);
  if (!contentFolder || !appId || ids.length === 0) return;

  let wait = waits.get(game);
  if (wait && wait.contentFolder !== contentFolder) {
    waits.delete(game);
    void wait.stop();
    const carried = wait.ids;
    wait = undefined;
    ids = [...carried, ...ids.filter((id) => !carried.includes(id))];
  }
  if (!wait) {
    const native = steamDownloadWaitNative.commands();
    wait = native ? startNativeWait(native, game, contentFolder, appId) : startTimerWait(game, contentFolder, appId);
    waits.set(game, wait);
  }
  wait.add(ids);
};

/** Stops every wait (and its running download worker); the quit handler awaits this for about a second. */
export const closeDownloadWaitsForQuit = async () => {
  const all = [...waits.values()];
  waits.clear();
  await Promise.all(all.map((wait) => wait.stop()));
};

/** The IDs each game still waits for; for tests. */
export const pendingDownloadWaits = () => Object.fromEntries([...waits].map(([game, wait]) => [game, [...wait.ids]]));
