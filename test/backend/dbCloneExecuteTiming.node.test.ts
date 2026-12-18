// `executeDBDuplication` over a fake backend: the order of progress updates and every cancel race are driven by the
// test, not by timing.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  emit: undefined as ((name: string, payload: string) => void) | undefined,
  command: vi.fn<(name: string, args: string, id: string | null) => Promise<string>>(),
  hostEnabled: false,
  cancel: vi.fn<(id: string) => void>(),
  createBackend: undefined as (() => void) | undefined,
  locCache: vi.fn<() => Promise<{ path: string } | undefined>>(),
  index: vi.fn<() => Promise<string | null | undefined>>(),
  existing: new Set<string>(),
}));

vi.mock("../../src/backend/native", () => ({
  createNativeBackend: (onEvent: (name: string, payload: string) => void) => {
    h.createBackend?.();
    h.emit = onEvent;
    return {
      command: (name: string, args: string, id?: string | null) => h.command(name, args, id ?? null),
      cancel: (id: string) => h.cancel(id),
      commandNames: () =>
        h.hostEnabled ? ["app_db_clone_capture", "app_db_clone_execute", "app_db_clone_cancel"] : ["db_clone_execute"],
    };
  },
  logToConsole: () => undefined,
}));
vi.mock("../../src/packsDataLoader", () => ({ getVanillaLocCache: () => h.locCache() }));
vi.mock("../../src/vanillaPackIndex/main", () => ({
  captureMainVanillaPackIndexRequest: () => ({
    identity: {
      game: appData.currentGame,
      dataFolder: "C:\\game\\data",
      manifestSize: 1,
      manifestMtimeMs: 2,
      packCount: 3,
    },
  }),
  resolveMainVanillaPackIndex: async (request: { identity: object }) => {
    const path = await h.index();
    return { arg: path === undefined ? null : { identity: request.identity, path }, confirmation: undefined };
  },
}));
vi.mock("node:fs", async (importOriginal) => {
  const original = await importOriginal<typeof import("node:fs")>();
  return { ...original, existsSync: (p: string) => h.existing.has(p) || original.existsSync(p) };
});
vi.mock("fs", async (importOriginal) => {
  const original = await importOriginal<typeof import("fs")>();
  return { ...original, existsSync: (p: string) => h.existing.has(p) || original.existsSync(p) };
});
vi.mock("../../src/schema", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/schema")>();
  return { ...original, getSchemaFilePath: () => "C:\\schema.zst" };
});

import appData from "../../src/appData";
import { executeDBDuplication } from "../../src/DBClone";
import { writableAppData } from "../helpers/writableAppData";

const node = (name: string): IViewerTreeNodeWithData =>
  ({ name, children: [], tableName: "t_tables", columnName: "key", value: "a" }) as IViewerTreeNodeWithData;
const selected = node("t_tables key : a");
const options = (destination: "pack" | "memory" = "pack"): DBCloneSaveOptions => ({
  destination,
  isAppendSave: false,
  savePackedFileName: "",
  savePackFileName: "",
});

const progressEvent = (requestId: string | null, stage: string, message: string, extra: object = {}) =>
  JSON.stringify({ requestId, stage, message, ...extra });

const last = <T>(items: T[]): T | undefined => items[items.length - 1];

interface Run {
  result: Promise<DBCloneExecutionResult>;
  reports: DBDuplicationProgress[];
  cancel: () => void;
}
const run = (destination: "pack" | "memory" = "pack"): Run => {
  const reports: DBDuplicationProgress[] = [];
  let canceled = false;
  const result = executeDBDuplication(
    "C:\\mods\\a.pack",
    [selected.name],
    { [selected.name]: selected },
    { [selected.name]: "b" },
    {},
    { ...node(""), children: [selected] },
    options(destination),
    { isCanceled: () => canceled, report: (progress) => reports.push(progress) },
  );
  return { result, reports, cancel: () => (canceled = true) };
};
const requestIdOf = () => last(h.command.mock.calls)![2]!;
const argsOf = () => JSON.parse(last(h.command.mock.calls)![1]);
/** Resolves when `command` has been called `count` times. */
const commandCalled = (count = 1) =>
  vi.waitFor(() => expect(h.command.mock.calls.length).toBeGreaterThanOrEqual(count), { timeout: 5000, interval: 1 });

beforeEach(() => {
  h.command.mockReset();
  h.hostEnabled = false;
  h.cancel.mockReset();
  h.locCache.mockReset().mockResolvedValue({ path: "C:\\userdata\\loc.bin" });
  h.index.mockReset().mockResolvedValue(undefined);
  h.existing.clear();
  h.createBackend = undefined;
  writableAppData().currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: "C:\\game",
    dataFolder: "C:\\game\\data",
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  };
});
afterEach(() => {
  vi.useRealTimers();
});

describe("terminal progress order", () => {
  it("sends the events of the run, then exactly one terminal update last, and Preparing clone once", async () => {
    h.command.mockImplementation(async (_name, _args, id) => {
      h.emit!("db_clone_progress", progressEvent(id, "validating", "Preparing clone"));
      h.emit!("db_clone_progress", progressEvent("someone-else", "cloning", "not ours"));
      h.emit!("global_search_progress", progressEvent(id, "cloning", "wrong event"));
      h.emit!("db_clone_progress", progressEvent(id, "cloning", "Cloning t_tables", { current: 1, total: 1 }));
      h.emit!("db_clone_progress", progressEvent(id, "writing", "Writing pack file"));
      // An event emitted after the command has returned, but before its promise settled for the caller.
      queueMicrotask(() => h.emit!("db_clone_progress", progressEvent(id, "writing", "late but ordered")));
      return JSON.stringify({ status: "done", message: "Clone completed", outputPackPath: "C:\\game\\data\\x.pack" });
    });
    const { result, reports } = run();
    expect(await result).toEqual({ ok: true, outputPackPath: "C:\\game\\data\\x.pack" });
    expect(reports.map(({ stage, message }) => [stage, message])).toEqual([
      ["validating", "Preparing clone"],
      ["cloning", "Cloning t_tables"],
      ["writing", "Writing pack file"],
      ["writing", "late but ordered"],
      ["done", "Clone completed"],
    ]);
    expect(reports[1]).toEqual({ stage: "cloning", message: "Cloning t_tables", current: 1, total: 1 });
    expect(reports.filter(({ stage }) => ["done", "error", "canceled"].includes(stage))).toHaveLength(1);
    // Nothing is delivered once the run has ended.
    h.emit!("db_clone_progress", progressEvent(requestIdOf(), "cloning", "after the end"));
    expect(last(reports)).toEqual({ stage: "done", message: "Clone completed" });
    expect(reports.some(({ message }) => message === "after the end")).toBe(false);
  });

  it("filters by this run's request id, which is fresh per run", async () => {
    h.command.mockImplementation(async () => JSON.stringify({ status: "done", message: "Clone completed" }));
    await run().result;
    const first = requestIdOf();
    await run().result;
    expect(requestIdOf()).not.toBe(first);
    expect(first).toMatch(/^db-clone-/);
  });

  it("returns the generated files for the memory destination", async () => {
    h.command.mockResolvedValue(
      JSON.stringify({
        status: "done",
        message: "Generated rows are ready in the Buildings tab",
        generatedFiles: [{ name: "x", kind: "loc", version: 1, fileSize: 1, cells: [] }],
      }),
    );
    const { result, reports } = run("memory");
    const done = await result;
    expect(done.ok).toBe(true);
    expect(done.generatedPackedFiles).toHaveLength(1);
    expect(last(reports)).toEqual({ stage: "done", message: "Generated rows are ready in the Buildings tab" });
  });
});

describe("failures", () => {
  it("reports a failed clone with its terminal message as the error stage", async () => {
    h.command.mockResolvedValue(
      JSON.stringify({
        status: "error",
        message: "Key collision: t_tables.key already contains 'b'",
        error: "Key collision: t_tables.key already contains 'b'",
      }),
    );
    const { result, reports } = run();
    expect(await result).toEqual({ ok: false, error: "Key collision: t_tables.key already contains 'b'" });
    expect(reports).toEqual([{ stage: "error", message: "Key collision: t_tables.key already contains 'b'" }]);
  });

  it("sends no terminal update when the result has no message", async () => {
    h.command.mockResolvedValue(
      JSON.stringify({ status: "error", error: "Could not read selected pack: C:\\mods\\a.pack" }),
    );
    const { result, reports } = run();
    expect(await result).toEqual({ ok: false, error: "Could not read selected pack: C:\\mods\\a.pack" });
    expect(reports).toEqual([]);
  });

  it("maps a thrown command error to the error stage and describeDBCloneSaveError", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    h.command.mockRejectedValue(new Error(JSON.stringify({ code: "INTERNAL", message: "boom" })));
    const { result, reports } = run();
    expect(await result).toEqual({ ok: false, error: "DB duplication failed: boom" });
    expect(reports).toEqual([{ stage: "error", message: "boom" }]);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("keeps the missing-addon error", async () => {
    vi.resetModules();
    h.createBackend = () => {
      throw new Error("The Rust backend is unavailable");
    };
    const fresh = await import("../../src/DBClone");
    const freshAppData = (await import("../../src/appData")).default;
    (freshAppData as unknown as { currentGame: string }).currentGame = "wh3";
    freshAppData.gamesToGameFolderPaths.wh3 = appData.gamesToGameFolderPaths.wh3;
    const reports: DBDuplicationProgress[] = [];
    const result = await fresh.executeDBDuplication(
      "p",
      [selected.name],
      { [selected.name]: selected },
      {},
      {},
      node(""),
      options(),
      {
        report: (progress) => reports.push(progress),
      },
    );
    expect(result).toEqual({ ok: false, error: "DB duplication failed: The Rust backend is unavailable" });
    expect(reports).toEqual([{ stage: "error", message: "The Rust backend is unavailable" }]);
  });

  it("maps a full disk to the disk-space message", async () => {
    h.command.mockRejectedValue(new Error(JSON.stringify({ code: "PACK_DISK_FULL", message: "full" })));
    expect((await run().result).error).toMatch(/^Not enough free disk space/);
  });
});

describe("arguments", () => {
  it("passes the vanilla index file the store confirmed, and the loc cache path", async () => {
    h.command.mockResolvedValue(JSON.stringify({ status: "done", message: "x" }));
    await run().result;
    expect(argsOf()).toMatchObject({ vanillaPackIndex: null, vanillaLocCachePath: "C:\\userdata\\loc.bin" });

    h.index.mockResolvedValue("C:\\userdata\\index.bin");
    await run().result;
    expect(argsOf().vanillaPackIndex?.path).toBe("C:\\userdata\\index.bin");

    h.index.mockResolvedValue(null);
    await run().result;
    expect(argsOf().vanillaPackIndex).toMatchObject({ identity: { game: "wh3" }, path: null });

    h.index.mockResolvedValue(undefined);
    await run().result;
    expect(argsOf().vanillaPackIndex).toBeNull();

    h.locCache.mockResolvedValue(undefined);
    await run().result;
    expect(argsOf().vanillaLocCachePath).toBeNull();
  });

  it("reads the current game once, even when it changes while the caches are prepared", async () => {
    h.command.mockResolvedValue(JSON.stringify({ status: "done", message: "x" }));
    h.locCache.mockImplementation(async () => {
      writableAppData().currentGame = "wh2";
      return { path: "C:\\userdata\\loc.bin" };
    });
    await run().result;
    expect(argsOf().game).toBe("wh3");
    expect(argsOf().dataFolder).toBe("C:\\game\\data");
  });

  it("captures AppState before the host preparation await", async () => {
    h.hostEnabled = true;
    let releaseCapture!: () => void;
    let capturedGame = "";
    h.command.mockImplementation(async (name) => {
      if (name === "app_db_clone_capture") {
        capturedGame = appData.currentGame;
        const captureJson = JSON.stringify({ game: capturedGame });
        return new Promise<string>((resolve) => (releaseCapture = () => resolve(JSON.stringify(captureJson))));
      }
      if (name === "app_db_clone_execute") {
        return JSON.stringify(JSON.stringify({ status: "done", message: "x" }));
      }
      throw new Error(`unexpected command ${name}`);
    });
    const pending = run().result;
    expect(capturedGame).toBe("wh3");
    writableAppData().currentGame = "wh2";
    releaseCapture();
    expect(await pending).toEqual({ ok: true, outputPackPath: undefined });
    const executeCall = h.command.mock.calls.find(([name]) => name === "app_db_clone_execute");
    expect(executeCall).toBeDefined();
    const hostArgs = JSON.parse(executeCall![1]) as { argsJson: string; captureJson: string };
    expect(JSON.parse(hostArgs.captureJson)).toEqual({ game: "wh3" });
    expect(JSON.parse(hostArgs.argsJson)).toMatchObject({ game: "wh3", dataFolder: "C:\\game\\data" });
    expect(h.locCache).not.toHaveBeenCalled();
  });

  it("sends a null data folder and skips the loc cache when none is configured", async () => {
    h.command.mockResolvedValue(
      JSON.stringify({ status: "error", error: "No data folder configured for current game" }),
    );
    appData.gamesToGameFolderPaths.wh3 = { ...appData.gamesToGameFolderPaths.wh3, dataFolder: undefined };
    const { result } = run();
    expect(await result).toEqual({ ok: false, error: "No data folder configured for current game" });
    expect(argsOf().dataFolder).toBeNull();
    expect(h.locCache).not.toHaveBeenCalled();
  });
});

describe("cancel", () => {
  it("before the run starts returns the canceled result and never starts the command", async () => {
    const reports: DBDuplicationProgress[] = [];
    const result = await executeDBDuplication("p", [], {}, {}, {}, node(""), options(), {
      isCanceled: () => true,
      report: (progress) => reports.push(progress),
    });
    expect(result).toEqual({ ok: false, error: "Canceled" });
    expect(reports).toEqual([
      { stage: "validating", message: "Preparing clone" },
      { stage: "canceled", message: "Canceled" },
    ]);
    expect(h.command).not.toHaveBeenCalled();
  });

  it.each(["loc cache", "vanilla index"])("during preparation (%s) never starts the command", async (during) => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => (release = resolve));
    let waiting!: () => void;
    const reached = new Promise<void>((resolve) => (waiting = resolve));
    if (during === "loc cache") {
      h.locCache.mockImplementation(async () => {
        waiting();
        await gate;
        return { path: "C:\\userdata\\loc.bin" };
      });
    } else {
      h.index.mockImplementation(async () => {
        waiting();
        await gate;
        return undefined;
      });
    }
    const { result, reports, cancel } = run();
    await reached;
    cancel();
    release();
    expect(await result).toEqual({ ok: false, error: "Canceled" });
    expect(reports).toEqual([
      { stage: "validating", message: "Preparing clone" },
      { stage: "canceled", message: "Canceled" },
    ]);
    expect(h.command).not.toHaveBeenCalled();
    expect(h.cancel).not.toHaveBeenCalled();
  });

  it("repeats the cancel until a command that registers late sees it", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    let registered = false;
    let finish!: (json: string) => void;
    h.command.mockImplementation(
      () =>
        new Promise<string>((resolve) => {
          finish = resolve;
        }),
    );
    h.cancel.mockImplementation(() => {
      // Cancelling an id the backend does not know yet is a no-op, like the real backend.
      if (registered) finish(JSON.stringify({ status: "canceled", message: "Canceled", error: "Canceled" }));
    });
    const { result, reports, cancel } = run();
    await commandCalled();
    cancel();
    await vi.advanceTimersByTimeAsync(100);
    await vi.advanceTimersByTimeAsync(100);
    expect(h.cancel.mock.calls.length).toBeGreaterThanOrEqual(2);
    expect(h.cancel.mock.calls.every(([id]) => id === requestIdOf())).toBe(true);
    registered = true;
    await vi.advanceTimersByTimeAsync(100);
    expect(await result).toEqual({ ok: false, error: "Canceled" });
    expect(reports).toEqual([{ stage: "canceled", message: "Canceled" }]);
    const callsAtEnd = h.cancel.mock.calls.length;
    await vi.advanceTimersByTimeAsync(1000);
    expect(h.cancel.mock.calls.length).toBe(callsAtEnd);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("forwards a cancel made while the command runs, once registered, with the run's progress before it", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
    let finish!: (json: string) => void;
    h.command.mockImplementation(
      (_name, _args, id) =>
        new Promise<string>((resolve) => {
          finish = resolve;
          h.emit!("db_clone_progress", progressEvent(id, "validating", "Preparing clone"));
          h.emit!("db_clone_progress", progressEvent(id, "cloning", "Cloning t_tables", { current: 1, total: 2 }));
        }),
    );
    h.cancel.mockImplementation(() =>
      finish(JSON.stringify({ status: "canceled", message: "Canceled", error: "Canceled" })),
    );
    const { result, reports, cancel } = run();
    await commandCalled();
    expect(h.cancel).not.toHaveBeenCalled();
    cancel();
    await vi.advanceTimersByTimeAsync(100);
    expect(await result).toEqual({ ok: false, error: "Canceled" });
    expect(reports.map(({ stage, message }) => [stage, message])).toEqual([
      ["validating", "Preparing clone"],
      ["cloning", "Cloning t_tables"],
      ["canceled", "Canceled"],
    ]);
  });

  it("reports a cancel that arrives too late to stop the write as the TypeScript did", async () => {
    h.command.mockResolvedValue(
      JSON.stringify({
        status: "canceled",
        message: "Canceled after write started",
        error: "Canceled (too late to stop writing)",
      }),
    );
    const { result, reports } = run();
    expect(await result).toEqual({ ok: false, error: "Canceled (too late to stop writing)" });
    expect(reports).toEqual([{ stage: "canceled", message: "Canceled after write started" }]);
  });
});
