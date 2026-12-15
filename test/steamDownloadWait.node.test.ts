import { EventEmitter } from "node:events";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const forks: { args: string[]; child: EventEmitter & { kill: ReturnType<typeof vi.fn> } }[] = [];
vi.mock("../src/steamWorker", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/steamWorker")>()),
  forkSteamWorker: vi.fn((_module: string, args: string[]) => {
    const child = Object.assign(new EventEmitter(), { kill: vi.fn(() => true) });
    forks.push({ args, child });
    return child;
  }),
}));

import appData from "../src/appData";
import {
  createMainCommands,
  getMainBackend,
  subscribeBackendEvents,
  type BackendEventListener,
} from "../src/backend/main";
import { getNativeBinding } from "../src/native/loader";
import {
  closeDownloadWaitsForQuit,
  DOWNLOAD_WAIT_INTERVAL_MS,
  pendingDownloadWaits,
  steamDownloadWaitNative,
  waitForModDownloads,
  type SteamDownloadWaitNativeCommands,
} from "../src/steamDownloadWait";
import { writableAppData } from "./helpers/writableAppData";

let content: string;

const setGame = (game: "wh3" | "wh2", folder: string) => {
  writableAppData().currentGame = game;
  appData.gamesToGameFolderPaths[game] = { ...appData.gamesToGameFolderPaths[game], contentFolder: folder } as never;
};

const addPack = (folder: string, id: string) => {
  fs.mkdirSync(path.join(folder, id), { recursive: true });
  fs.writeFileSync(path.join(folder, id, "x.pack"), "");
};

beforeEach(() => {
  content = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-download-wait-"));
  forks.length = 0;
  appData.waitForModIds = [];
  setGame("wh3", content);
});

afterEach(async () => {
  vi.useRealTimers();
  await closeDownloadWaitsForQuit();
  fs.rmSync(content, { recursive: true, force: true });
});

describe("download wait on the TypeScript timer", () => {
  beforeEach(() => {
    vi.spyOn(steamDownloadWaitNative, "commands").mockReturnValue(undefined);
    vi.useFakeTimers();
  });

  it("asks again for missing ids, one worker at a time, drops ready ids and stops when none are left", async () => {
    waitForModDownloads(["10", "20", "10"]);
    expect(appData.waitForModIds).toEqual(["10", "20"]);
    expect(forks).toEqual([]);

    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
    expect(forks.map((fork) => fork.args)).toEqual([["1142710", "download", "10;20"]]);

    addPack(content, "10");
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
    expect(appData.waitForModIds).toEqual(["20"]);
    expect(forks).toHaveLength(1);

    forks[0]!.child.emit("exit", 0, null);
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
    expect(forks.map((fork) => fork.args[2])).toEqual(["10;20", "20"]);
    forks[1]!.child.emit("exit", 0, null);

    addPack(content, "20");
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
    expect(appData.waitForModIds).toEqual([]);
    expect(pendingDownloadWaits()).toEqual({});
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS * 3);
    expect(forks).toHaveLength(2);
  });

  it("keeps each game's folder and app id after a switch", () => {
    const other = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-download-wait-wh2-"));
    try {
      waitForModDownloads(["1"]);
      setGame("wh2", other);
      waitForModDownloads(["2"]);
      expect(pendingDownloadWaits()).toEqual({ wh3: ["1"], wh2: ["2"] });
      vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
      expect(forks.map((fork) => fork.args).sort()).toEqual([
        ["1142710", "download", "1"],
        ["594570", "download", "2"],
      ]);
      addPack(content, "1");
      vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
      expect(pendingDownloadWaits()).toEqual({ wh2: ["2"] });
    } finally {
      fs.rmSync(other, { recursive: true, force: true });
    }
  });

  it("does nothing without a content folder and kills a running worker on quit", async () => {
    setGame("wh3", "");
    waitForModDownloads(["5"]);
    expect(pendingDownloadWaits()).toEqual({});
    setGame("wh3", content);
    waitForModDownloads(["5"]);
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS);
    expect(forks).toHaveLength(1);
    await closeDownloadWaitsForQuit();
    expect(forks[0]!.child.kill).toHaveBeenCalled();
    vi.advanceTimersByTime(DOWNLOAD_WAIT_INTERVAL_MS * 2);
    expect(forks).toHaveLength(1);
  });
});

describe("download wait through the Rust command (fake backend)", () => {
  it("starts one command per game, adds ids, follows its updates and cancels once empty", async () => {
    const listeners = new Set<BackendEventListener>();
    const starts: { args: unknown; requestId?: string }[] = [];
    const adds: unknown[] = [];
    const cancelled: string[] = [];
    let endStart: (() => void) | undefined;
    const commands: SteamDownloadWaitNativeCommands = {
      executable: "C:/app/whmm-steam.exe",
      steamDownloadWaitStart: (args, requestId) => {
        starts.push({ args, requestId });
        return new Promise((_, reject) => {
          endStart = () => reject(Object.assign(new Error("Cancelled"), { code: "CANCELLED" }));
        });
      },
      steamDownloadWaitAdd: async (args) => {
        adds.push(args);
        return { pendingIds: args.ids };
      },
      subscribe: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      cancel: (requestId) => {
        cancelled.push(requestId);
        endStart?.();
      },
    };
    vi.spyOn(steamDownloadWaitNative, "commands").mockReturnValue(commands);
    const emit = (payload: object) => {
      for (const listener of [...listeners]) listener("steam_download_wait_update", JSON.stringify(payload));
    };

    waitForModDownloads(["10", "20"]);
    waitForModDownloads(["30"]);
    expect(starts).toHaveLength(1);
    const requestId = starts[0]!.requestId!;
    expect(starts[0]!.args).toEqual({
      executableUnits: Array.from("C:/app/whmm-steam.exe", (ch) => ch.charCodeAt(0)),
      appId: "1142710",
      contentFolderUnits: Array.from(content, (ch) => ch.charCodeAt(0)),
      intervalMs: DOWNLOAD_WAIT_INTERVAL_MS,
    });
    expect(adds).toEqual([
      { waitRequestId: requestId, ids: ["10", "20"] },
      { waitRequestId: requestId, ids: ["30"] },
    ]);

    emit({ requestId: "other", readyIds: ["10", "20", "30"], pendingIds: [] });
    expect(appData.waitForModIds).toEqual(["10", "20", "30"]);
    emit({ requestId, readyIds: ["10", "20"], pendingIds: ["30"] });
    expect(appData.waitForModIds).toEqual(["30"]);
    expect(cancelled).toEqual([]);
    emit({ requestId, readyIds: ["30"], pendingIds: [] });
    await vi.waitFor(() => expect(cancelled).toEqual([requestId]));
    expect(listeners.size).toBe(0);
    expect(pendingDownloadWaits()).toEqual({});

    waitForModDownloads(["40"]);
    expect(starts).toHaveLength(2);
    expect(starts[1]!.requestId).not.toBe(requestId);
  });
});

/** The real command: Node, named as the sidecar, stands in for it (a download child just fails to load a script). */
describe.skipIf(!getNativeBinding())("download wait through the Rust command (addon)", () => {
  it("reports a pack that appears and stops once nothing is left", async () => {
    const directory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-download-wait-sidecar-"));
    const sidecar = path.join(directory, process.platform === "win32" ? "whmm-steam.exe" : "whmm-steam");
    if (process.platform === "win32") fs.linkSync(process.execPath, sidecar);
    else fs.symlinkSync(process.execPath, sidecar);
    try {
      const updates: string[] = [];
      vi.spyOn(steamDownloadWaitNative, "commands").mockImplementation(() => {
        const commands = createMainCommands();
        return {
          executable: sidecar,
          steamDownloadWaitStart: commands.steamDownloadWaitStart,
          steamDownloadWaitAdd: commands.steamDownloadWaitAdd,
          subscribe: (listener) =>
            subscribeBackendEvents((name, payload) => {
              if (name === "steam_download_wait_update") updates.push(payload);
              listener(name, payload);
            }),
          cancel: (requestId) => getMainBackend().cancel(requestId),
        };
      });
      addPack(content, "7");
      waitForModDownloads(["7"]);
      await vi.waitFor(() => expect(updates).toHaveLength(1), { timeout: DOWNLOAD_WAIT_INTERVAL_MS * 3 });
      expect(JSON.parse(updates[0]!)).toMatchObject({ readyIds: ["7"], pendingIds: [] });
      await vi.waitFor(() => expect(pendingDownloadWaits()).toEqual({}));
      expect(appData.waitForModIds).toEqual([]);
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  }, 20_000);
});
