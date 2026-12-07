import * as nodePath from "node:path";
import { afterEach, expect, it, vi } from "vitest";

const control = vi.hoisted(() => ({
  gamePath: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  tails: [] as {
    filePath: string;
    callbacks: { onAppend: (lines: string[]) => void; onReset?: (lines: string[]) => void };
    pending: Promise<string[]>;
    resolve: (lines: string[]) => void;
    reject: (error: Error) => void;
    closed: boolean;
  }[],
  windowClosed: undefined as (() => void) | undefined,
}));

vi.mock("electron", () => ({
  ipcMain: {
    handle: (name: string, handler: (...args: unknown[]) => unknown) => control.handlers.set(name, handler),
    removeHandler: (name: string) => control.handlers.delete(name),
  },
}));
vi.mock("../src/utility/watchNative", () => ({ GAME_LOG_FILTERS: {}, watchFiles: vi.fn() }));
vi.mock("../src/appData", () => ({
  default: {
    currentGame: "wh3",
    get gamesToGameFolderPaths() {
      return { wh3: { gamePath: control.gamePath } };
    },
  },
}));
vi.mock("../src/gameLogErrorCounts", () => ({
  getCachedGameLogErrorCounts: vi.fn(),
  scanGameLogErrorCounts: vi.fn(),
}));
vi.mock("../src/utility/logPaths", () => ({
  isGameLogFileName: (name: string) => name.startsWith("script_log_") && name.endsWith(".txt"),
  listGameLogs: vi.fn(),
}));
vi.mock("../src/gameLogTail", () => ({
  GameLogTail: class {
    private readonly state: (typeof control.tails)[number];

    constructor(
      filePath: string,
      callbacks: { onAppend: (lines: string[]) => void; onReset?: (lines: string[]) => void },
    ) {
      let resolve!: (lines: string[]) => void;
      let reject!: (error: Error) => void;
      const pending = new Promise<string[]>((resolvePromise, rejectPromise) => {
        resolve = resolvePromise;
        reject = rejectPromise;
      });
      this.state = { filePath, callbacks, pending, resolve, reject, closed: false };
      control.tails.push(this.state);
    }

    open() {
      return this.state.pending;
    }

    close() {
      this.state.closed = true;
    }
  },
}));

afterEach(async () => {
  control.windowClosed?.();
  control.handlers.clear();
  control.tails.length = 0;
  control.gamePath = "";
  control.windowClosed = undefined;
  vi.resetModules();
});

const setup = async () => {
  control.gamePath = nodePath.resolve("game-log-ipc-test");
  const { registerGameLogIpc } = await import("../src/gameLogIpc");
  const mainWindow = {
    isDestroyed: () => false,
    webContents: { send: vi.fn() },
    once: (_event: string, listener: () => void) => {
      control.windowClosed = listener;
    },
  };
  registerGameLogIpc(mainWindow as never);
  const sender = { isDestroyed: () => false, send: vi.fn() };
  const invoke = <T>(name: string, ...args: unknown[]) => {
    const handler = control.handlers.get(name);
    if (!handler) throw new Error(`Missing IPC handler: ${name}`);
    return handler({ sender }, ...args) as Promise<T>;
  };
  const logPath = nodePath.join(control.gamePath, "script_log_010126_1200.txt");
  return { invoke, logPath, sender };
};

const cancelled = { success: false, error: "Game log open was cancelled." };

it("keeps the newest open when overlapping opens finish in reverse order", async () => {
  const { invoke, logPath } = await setup();
  const firstSender = { isDestroyed: () => false, send: vi.fn() };
  const secondSender = { isDestroyed: () => false, send: vi.fn() };
  const open = (sender: typeof firstSender, path: string) => {
    const handler = control.handlers.get("gameLogOpen")!;
    return handler({ sender }, path) as Promise<unknown>;
  };

  const firstOpen = open(firstSender, logPath);
  const secondOpen = open(secondSender, logPath);
  expect(control.tails).toHaveLength(2);
  expect(control.tails[0].closed).toBe(true);

  control.tails[1].resolve(["newest"]);
  expect(await secondOpen).toEqual({ success: true, lines: ["newest"] });
  control.tails[0].resolve(["stale"]);
  expect(await firstOpen).toEqual(cancelled);

  control.tails[0].callbacks.onAppend(["stale event"]);
  control.tails[1].callbacks.onAppend(["current event"]);
  expect(firstSender.send).not.toHaveBeenCalled();
  expect(secondSender.send).toHaveBeenCalledWith("gameLogAppend", {
    path: logPath,
    lines: ["current event"],
    isReset: false,
  });

  await invoke("gameLogClose");
});

it("does not resurrect an older open when the newer open fails", async () => {
  const { invoke, logPath } = await setup();
  const firstOpen = invoke("gameLogOpen", logPath);
  const secondOpen = invoke("gameLogOpen", logPath);
  expect(control.tails[0].closed).toBe(true);

  control.tails[1].reject(new Error("newer read failed"));
  expect(await secondOpen).toEqual({ success: false, error: "newer read failed" });
  control.tails[0].resolve(["stale"]);
  expect(await firstOpen).toEqual(cancelled);
  control.tails[0].callbacks.onAppend(["stale event"]);
  expect(control.tails[0].closed).toBe(true);

  await invoke("gameLogClose");
});

it("cancels a pending open when gameLogClose runs", async () => {
  const { invoke, logPath } = await setup();
  const opening = invoke("gameLogOpen", logPath);
  const closeResult = await invoke("gameLogClose");
  expect(closeResult).toEqual({ success: true });
  expect(control.tails[0].closed).toBe(true);

  control.tails[0].resolve(["stale"]);
  expect(await opening).toEqual(cancelled);
});

it("cancels a pending open when its window closes", async () => {
  const { invoke, logPath } = await setup();
  const opening = invoke("gameLogOpen", logPath);
  control.windowClosed?.();
  expect(control.tails[0].closed).toBe(true);

  control.tails[0].resolve(["stale"]);
  expect(await opening).toEqual(cancelled);
  await invoke("gameLogClose");
});

it("closes the open tail and the list watcher when the app quits", async () => {
  const { invoke, logPath } = await setup();
  const opening = invoke("gameLogOpen", logPath);
  const { stopGameLogWatchers } = await import("../src/gameLogIpc");
  await stopGameLogWatchers();
  expect(control.tails[0].closed).toBe(true);

  control.tails[0].resolve(["stale"]);
  expect(await opening).toEqual(cancelled);
});

it("leaves the active tail in place when a path is invalid", async () => {
  const { invoke, logPath } = await setup();
  const opening = invoke("gameLogOpen", logPath);
  const invalid = await invoke("gameLogOpen", nodePath.join(control.gamePath, "not-a-log.txt"));
  expect(invalid).toEqual({ success: false, error: "Not a game log file." });
  expect(control.tails[0].closed).toBe(false);

  control.tails[0].resolve(["still current"]);
  expect(await opening).toEqual({ success: true, lines: ["still current"] });
  await invoke("gameLogClose");
});
