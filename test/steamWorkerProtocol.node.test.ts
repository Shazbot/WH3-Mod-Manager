import { createHash } from "node:crypto";
import { mkdtempSync, readFileSync, rmSync, writeFileSync, mkdirSync } from "node:fs";
import os from "node:os";
import path from "node:path";

import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import type { SteamWorkerClient, SteamWorkerTimers } from "../src/steamWorkerMode";

const FIXTURE_DIR = path.join(__dirname, "fixtures", "steamWorker");
const PROTOCOL_PATH = path.join(FIXTURE_DIR, "protocol.json");
const MANIFEST_PATH = path.join(FIXTURE_DIR, "manifest.json");
const sha256 = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const originalSublogPath = process.env.WHMM_SUBLOG_PATH;
const syntheticLogDirectory = mkdtempSync(path.join(os.tmpdir(), "whmm-steam-worker-test-"));

type RecordedMessage = { at: number; message: unknown };
type RecordedExit = { at: number; code: number };
type RecordedCall = { at: number; name: string; args: unknown[] };
type ProtocolTrace = { sent: RecordedMessage[]; exits: RecordedExit[]; calls: RecordedCall[] };

class FakeTimers implements SteamWorkerTimers {
  private currentTime = 0;
  private nextId = 0;
  private pending: Array<{ id: number; at: number; callback: () => void }> = [];

  setTimeout: typeof setTimeout = ((callback: (...args: unknown[]) => void, delay = 0) => {
    const timer = { id: ++this.nextId, at: this.currentTime + Number(delay), callback: () => callback() };
    this.pending.push(timer);
    return timer as unknown as ReturnType<typeof setTimeout>;
  }) as typeof setTimeout;

  now = () => this.currentTime;

  async runAll() {
    let safety = 0;
    while (this.pending.length > 0) {
      if (++safety > 10_000) throw new Error("Fake timer runaway");
      this.pending.sort((a, b) => a.at - b.at || a.id - b.id);
      const timer = this.pending.shift();
      if (!timer) continue;
      this.currentTime = timer.at;
      timer.callback();
      await flushMicrotasks();
    }
  }
}

const flushMicrotasks = async () => {
  for (let i = 0; i < 10; i++) await Promise.resolve();
};

const normalise = (value: unknown) =>
  JSON.parse(JSON.stringify(value, (_key, item) => (typeof item === "bigint" ? item.toString() : item)));

const makeItem = (id: bigint) => ({
  publishedFileId: id,
  creatorAppId: 1,
  consumerAppId: 1,
  title: `Synthetic item ${id}`,
  description: "Synthetic description",
  owner: { steamId64: 9007199254740993n, steamId32: "123", accountId: 123 },
  timeCreated: 10,
  timeUpdated: 20,
  timeAddedToUserList: 30,
  visibility: 0,
  banned: false,
  acceptedForUse: true,
  tags: ["synthetic"],
  tagsTruncated: false,
  url: "https://example.invalid/item",
  numUpvotes: 1,
  numDownvotes: 0,
  numChildren: 0,
  statistics: {
    numSubscriptions: 123456789012345n,
    numFavorites: 2n,
    numFollowers: 3n,
    numUniqueSubscriptions: 4n,
    numUniqueFavorites: 5n,
    numUniqueFollowers: 6n,
    numUniqueWebsiteViews: 7n,
    reportScore: 8n,
    numSecondsPlayed: 9n,
    numPlaytimeSessions: 10n,
    numComments: 11n,
    numSecondsPlayedDuringTimePeriod: 12n,
    numPlaytimeSessionsDuringTimePeriod: 13n,
  },
});

let runSteamWorkerMode: typeof import("../src/steamWorkerMode").runSteamWorkerMode;

beforeAll(async () => {
  process.env.WHMM_SUBLOG_PATH = path.join(syntheticLogDirectory, "sublog.txt");
  ({ runSteamWorkerMode } = await import("../src/sub"));
});

beforeEach(() => {
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

afterAll(() => {
  vi.restoreAllMocks();
  if (originalSublogPath === undefined) delete process.env.WHMM_SUBLOG_PATH;
  else process.env.WHMM_SUBLOG_PATH = originalSublogPath;
  rmSync(syntheticLogDirectory, { recursive: true, force: true });
});

const makeFakeClient = (caseId: string, timers: FakeTimers, calls: RecordedCall[]) => {
  let stateCalls = 0;
  let downloadCalls = 0;
  const record = (name: string, ...args: unknown[]) => {
    if (["state", "installInfo", "downloadInfo"].includes(name)) return;
    calls.push({ at: timers.now(), name, args: normalise(args) });
  };
  const getState = (id: bigint) => {
    stateCalls += 1;
    record("state", id);
    if (caseId === "checkState-request-error") throw new Error("state unavailable");
    if (caseId === "checkState-progress-success") return stateCalls === 1 ? 8 : stateCalls === 2 ? 24 : 4;
    if (caseId === "checkState-retry") return stateCalls === 1 || timers.now() < 31_000 ? 8 : 4;
    if (caseId === "checkState-timeout") return 8;
    if (caseId === "checkState-force") return id === 101n || stateCalls === 1 ? 4 : 4;
    return 4;
  };

  const workshopClient = {
    getSubscribedItems: () => {
      record("getSubscribedItems");
      return [123n, 456n];
    },
    download: (id: bigint, highPriority: boolean) => {
      downloadCalls += 1;
      record("download", id, highPriority);
      if (caseId === "checkState-timeout" && downloadCalls > 1) return false;
      return true;
    },
    unsubscribe: (id: bigint) => record("unsubscribe", id),
    getItemDependencies: async (id: bigint) => {
      record("getItemDependencies", id);
      if (caseId === "getModsData-dependency-error") throw new Error("dependencies unavailable");
      return [301n, 302n];
    },
    getItems: async (ids: bigint[]) => {
      record("getItems", ids);
      if (caseId === "getItems-bulk-recovery" && ids.length > 1) throw new Error("batch failed");
      if (caseId === "getItems-bulk-recovery" && ids[0] === 202n) throw new Error("single failed");
      return { items: ids.map((id) => makeItem(id)) };
    },
    installInfo: (id: bigint) => {
      record("installInfo", id);
      return {
        timestamp: caseId === "checkState-retry" && timers.now() < 31_000 ? 1 : 30,
        folder: `synthetic/${id}`,
        sizeOnDisk: 9876543210n,
      };
    },
    state: getState,
    downloadInfo: (id: bigint) => {
      record("downloadInfo", id);
      if (caseId === "checkState-progress-success") {
        return stateCalls === 2 ? { current: 12n, total: 100n } : { current: 100n, total: 100n };
      }
      return undefined;
    },
    createItem: (appId: number) => {
      record("createItem", appId);
      if (caseId === "upload-sync-error") throw new Error("create item failed synchronously");
      return Promise.resolve({ itemId: 777n, needsToAcceptAgreement: true });
    },
    updateItemWithCallback: (
      id: bigint,
      data: unknown,
      appId: number,
      success: (value: { itemId: bigint; needsToAcceptAgreement: boolean }) => void,
      error: (error: Error) => void,
      progress: (value: { status: number; progress: bigint; total: bigint }) => void,
      interval: number,
    ) => {
      record("updateItemWithCallback", id, data, appId, interval);
      progress({ status: 3, progress: 5n, total: 10n });
      if (caseId === "update-progress-error") error(new Error("update rejected"));
      else success({ itemId: id, needsToAcceptAgreement: false });
    },
    subscribe: (id: bigint) => {
      record("subscribe", id);
      return Promise.resolve();
    },
  };
  const client = {
    workshop: workshopClient,
    friends: {
      getUserName: (id: bigint) => {
        record("getUserName", id);
        return "[unknown]";
      },
      getFriendPersonaName: (id: bigint) => {
        record("getFriendPersonaName", id);
        return "Synthetic author";
      },
    },
  };
  return client as unknown as SteamWorkerClient;
};

const runCase = async (caseId: string, argv: string[]) => {
  const timers = new FakeTimers();
  const sent: RecordedMessage[] = [];
  const exits: RecordedExit[] = [];
  const calls: RecordedCall[] = [];
  const client = makeFakeClient(caseId, timers, calls);
  const send = (message: unknown, callback?: (error: Error | null) => void) => {
    if (caseId === "checkState-rejection" && (message as { type?: string }).type === "started") {
      throw new Error("IPC send rejected");
    }
    sent.push({ at: timers.now(), message: normalise(message) });
    callback?.(null);
  };

  runSteamWorkerMode(client, argv, send, (code) => exits.push({ at: timers.now(), code: code ?? 0 }), timers);
  await flushMicrotasks();
  await timers.runAll();
  await flushMicrotasks();
  return { sent, exits, calls } satisfies ProtocolTrace;
};

const scenarios: Record<string, string[]> = {
  justRun: ["node", "sub.js", "1", "justRun"],
  getSubscribedIds: ["node", "sub.js", "1", "getSubscribedIds"],
  download: ["node", "sub.js", "1", "download", "11;22"],
  unsubscribe: ["node", "sub.js", "1", "unsubscribe", "11;22"],
  getModsData: ["node", "sub.js", "1", "getModsData", "101"],
  "getModsData-dependency-error": ["node", "sub.js", "1", "getModsData", "101"],
  "checkState-progress-success": ["node", "sub.js", "1", "checkState", "101"],
  "checkState-request-error": ["node", "sub.js", "1", "checkState", "101"],
  "checkState-rejection": ["node", "sub.js", "1", "checkState", "101"],
  "checkState-retry": ["node", "sub.js", "1", "checkState", "101"],
  "checkState-timeout": ["node", "sub.js", "1", "checkState", "101"],
  "checkState-force": ["node", "sub.js", "1", "checkState", "101;202", "101:30", "force"],
  "getItems-bulk-recovery": ["node", "sub.js", "1", "getItems", "101,202"],
  "upload-success": ["node", "sub.js", "1", "upload"],
  "upload-sync-error": ["node", "sub.js", "1", "upload"],
  "update-progress-success": ["node", "sub.js", "1", "update", "101", "content", "preview", "tagA;tagB", "Title"],
  "update-progress-error": ["node", "sub.js", "1", "update", "101", "content", "preview", "tagA"],
  sub: ["node", "sub.js", "1", "sub", "11;22"],
};

const collectProtocol = async () => {
  const protocol: Record<string, ProtocolTrace> = {};
  for (const [caseId, argv] of Object.entries(scenarios)) protocol[caseId] = await runCase(caseId, argv);
  return protocol;
};

describe("Steam worker protocol goldens", () => {
  it("defers initialization until each mode has parsed its arguments and skips unknown modes", async () => {
    const timers = new FakeTimers();
    const calls: RecordedCall[] = [];
    const client = makeFakeClient("checkState-progress-success", timers, calls);
    const argvReads: number[] = [];
    const argv = new Proxy(["node", "sub.js", "1", "checkState", "101", "101:20", "force"], {
      get(target, key, receiver) {
        if (typeof key === "string" && /^\d+$/.test(key)) argvReads.push(Number(key));
        return Reflect.get(target, key, receiver);
      },
    });
    const provider = vi.fn(() => {
      expect(argvReads).toEqual(expect.arrayContaining([3, 4, 5, 6]));
      return client;
    });
    const exit = vi.fn();

    runSteamWorkerMode(
      provider,
      argv,
      vi.fn((_message, callback) => callback?.(null)),
      exit,
      timers,
    );
    await flushMicrotasks();
    await timers.runAll();
    expect(provider).toHaveBeenCalledOnce();
    expect(exit).toHaveBeenCalledWith(0);

    const unknownProvider = vi.fn(() => client);
    runSteamWorkerMode(unknownProvider, ["node", "sub.js", "1", "unknown"], vi.fn(), vi.fn(), timers);
    expect(unknownProvider).not.toHaveBeenCalled();

    for (const mode of ["download", "unsubscribe", "sub"]) {
      const missingIdsProvider = vi.fn(() => client);
      expect(() =>
        runSteamWorkerMode(missingIdsProvider, ["node", "sub.js", "1", mode], vi.fn(), vi.fn(), timers),
      ).toThrow();
      expect(missingIdsProvider).not.toHaveBeenCalled();
    }
  });

  it("matches the checked-in messages, ordering, exit timing, and Steam calls", async () => {
    const actual = await collectProtocol();
    const bytes = Buffer.from(`${JSON.stringify(actual, null, 2)}\n`);

    if (process.env.WHMM_WRITE_STEAM_WORKER_GOLDENS === "1") {
      mkdirSync(FIXTURE_DIR, { recursive: true });
      writeFileSync(PROTOCOL_PATH, bytes);
      writeFileSync(
        MANIFEST_PATH,
        `${JSON.stringify({ files: [{ file: "protocol.json", sha256: sha256(bytes), size: bytes.length }] }, null, 2)}\n`,
      );
    }

    const manifest = JSON.parse(readFileSync(MANIFEST_PATH, "utf8")) as {
      files: Array<{ file: string; sha256: string; size: number }>;
    };
    expect(manifest.files).toHaveLength(1);
    expect(manifest.files[0]?.file).toBe("protocol.json");
    expect(manifest.files[0]?.sha256).toBe(sha256(readFileSync(PROTOCOL_PATH)));
    expect(manifest.files[0]?.size).toBe(readFileSync(PROTOCOL_PATH).length);
    expect(actual).toEqual(JSON.parse(readFileSync(PROTOCOL_PATH, "utf8")));
  });
});
