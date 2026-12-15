import { createRequire } from "node:module";
import { beforeEach, describe, expect, it, vi } from "vitest";

const gameProcess = vi.hoisted(() => ({
  findGameProcessIds: vi.fn(async () => [1234]),
  setGameProcessPriority: vi.fn(async () => ({ changed: true }) as { changed: boolean; error?: string }),
}));
const notify = vi.hoisted(() => vi.fn());
const optimizer = vi.hoisted(() => vi.fn());
vi.mock("electron", () => ({ app: { getVersion: () => "0", getPath: () => "" } }));
vi.mock("../src/utility/gameProcess", () => gameProcess);
vi.mock("../src/appControl/stateChange", () => ({
  notifyAppControlStateChanged: notify,
  addAppStateChangeListener: vi.fn(),
}));
vi.mock("../src/workshopModOptimizer/backgroundRuntime", () => ({ optimizerGameRunningChanged: optimizer }));
vi.mock("../src/backend/main", () => ({
  createMainCommands: vi.fn(),
  getMainBackend: vi.fn(),
  subscribeBackendEvents: vi.fn(),
}));
vi.mock("../src/configs/i18next.config", () => ({ default: { changeLanguage: vi.fn() } }));
vi.mock("../src/mainLoadOrderRules", () => ({ refreshMainLoadOrderRules: vi.fn() }));
vi.mock("electron-log/main", () => ({ default: { transports: { file: {} } } }));

import appData from "../src/appData";
import { createLogTextFormatter, onGameRunningChanged } from "../src/appStateBridge";

const require = createRequire(import.meta.url);

describe("log text for the Rust writer", () => {
  const nodeLog = require("electron-log/node") as {
    transports: { file: { transforms: unknown[]; format: string } };
  };
  const file = nodeLog.transports.file;
  const real = (data: unknown[], level: string): string => {
    const transforms = file.transforms as ((a: {
      data: unknown[];
      message: unknown;
      logger: unknown;
      transport: unknown;
    }) => unknown)[];
    const message = { data, level, date: new Date(2026, 11, 5, 9, 3, 7, 42), variables: {} };
    let value: unknown = data;
    for (const step of transforms)
      value = step({ data: value as unknown[], message, logger: nodeLog, transport: file });
    return String(value);
  };

  it("equals what electron-log's own file transport writes after the header", () => {
    const formatText = createLogTextFormatter(file.transforms, file);
    const cases: [unknown[], string][] = [
      [["plain text"], "info"],
      [["two", "strings"], "info"],
      [["with", { a: 1, b: [2, 3] }, 7], "warn"],
      [[{ only: "object" }], "error"],
      [["error:", new Error("boom").message], "error"],
      [["percent %s stays", "literal"], "info"],
      [[], "info"],
    ];
    for (const [data, level] of cases) {
      const message = { data, level, date: new Date(2026, 11, 5, 9, 3, 7, 42) };
      const full = real(data, level);
      const text = formatText(message);
      const header = full.slice(0, full.length - text.length);
      expect(full.endsWith(text), `${JSON.stringify(data)} -> ${full}`).toBe(true);
      expect(header, `header of ${JSON.stringify(data)}`).toMatch(
        /^\[2026-12-05 09:03:07\.042\] \[(info|warn|error)\] {1,2}$|^\[2026-12-05 09:03:07\.042\] \[(info|warn|error)\]$/,
      );
    }
  });

  it("falls back to joining the arguments when the transform list is unexpected", () => {
    expect(createLogTextFormatter(undefined, {})({ data: ["a", 1, { x: 1 }], level: "info" })).toBe(
      "a 1 [object Object]",
    );
  });
});

describe("game started and stopped (what the poll's change triggers in TypeScript)", () => {
  const hooks = { onGameStopped: vi.fn(), getMainWindow: () => ({ webContents: { send: vi.fn() } }) };
  beforeEach(() => {
    vi.clearAllMocks();
    gameProcess.setGameProcessPriority.mockResolvedValue({ changed: true });
    (appData as { isChangingGameProcessPriority: boolean }).isChangingGameProcessPriority = false;
  });

  it("tells app control and the optimizer, and cleans up staging when the game stops", async () => {
    await onGameRunningChanged(false, true, hooks);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(optimizer).toHaveBeenCalledWith(false);
    expect(hooks.onGameStopped).toHaveBeenCalledTimes(1);
    await onGameRunningChanged(true, false, hooks);
    expect(optimizer).toHaveBeenLastCalledWith(true);
    expect(hooks.onGameStopped).toHaveBeenCalledTimes(1);
    expect(gameProcess.setGameProcessPriority).not.toHaveBeenCalled();
  });

  it("raises the priority on start only when the option is on, and reports a refusal once", async () => {
    (appData as { isChangingGameProcessPriority: boolean }).isChangingGameProcessPriority = true;
    const send = vi.fn();
    const withWindow = { ...hooks, getMainWindow: () => ({ webContents: { send } }) };
    gameProcess.setGameProcessPriority.mockResolvedValue({ changed: false, error: "access denied" });
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    vi.spyOn(console, "log").mockImplementation(() => undefined);
    await onGameRunningChanged(true, false, withWindow);
    await onGameRunningChanged(false, true, withWindow);
    await onGameRunningChanged(true, false, withWindow);
    expect(gameProcess.setGameProcessPriority).toHaveBeenCalledTimes(2);
    expect(send.mock.calls.filter(([channel]) => channel === "addToast")).toHaveLength(1);
  });
});
