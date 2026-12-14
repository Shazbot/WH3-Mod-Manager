import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as nodePath from "node:path";
import { afterEach, expect, it, vi } from "vitest";

import { scanGameLogErrorCount } from "../src/gameLogErrorCounts";
import { GameLogTail } from "../src/gameLogTail";
import { getNativeBinding } from "../src/native/loader";
import { gameLogsNative } from "../src/utility/gameLogsNative";
import type { GameLogInfo } from "../src/utility/gameLogTypes";

let directory: string | undefined;

afterEach(async () => {
  if (directory) await fs.rm(directory, { recursive: true, force: true });
  directory = undefined;
  vi.restoreAllMocks();
});

it.skipIf(!getNativeBinding())(
  "routes Game Log tail through N-API and error counting through the Rust command",
  async () => {
    const native = gameLogsNative.commands();
    expect(native).toBeDefined();
    const tailCommand = vi.spyOn(native!, "gameLogReadTail");
    const countCommand = vi.spyOn(native!, "gameLogCountErrors");
    // The timer path: the Rust tail command has its own test in gameLogTail.node.test.ts.
    vi.spyOn(gameLogsNative, "commands").mockReturnValue({ ...native!, gameLogTailStart: undefined });

    directory = await fs.mkdtemp(nodePath.join(os.tmpdir(), "whmm-game-log-native-"));
    const path = nodePath.join(directory, "script_log_010126_1200.txt");
    await fs.writeFile(path, "SCRIPT ERROR: failure\nstack traceback:\n\tfile.lua:1: failure\n");
    const tail = new GameLogTail(path, { intervalMs: 60_000, onAppend: () => undefined });
    try {
      expect(await tail.open()).toEqual(["SCRIPT ERROR: failure", "stack traceback:", "\tfile.lua:1: failure"]);
    } finally {
      tail.close();
    }

    const missingTail = new GameLogTail(`${path}.missing`, { intervalMs: 60_000, onAppend: () => undefined });
    try {
      await expect(missingTail.open()).rejects.toMatchObject({ code: "ENOENT" });
    } finally {
      missingTail.close();
    }

    const stats = await fs.stat(path);
    const log: GameLogInfo = {
      name: nodePath.basename(path),
      path,
      size: stats.size,
      mtimeMs: stats.mtimeMs,
      isScriptLog: true,
    };
    const entry = await scanGameLogErrorCount(log, undefined);

    expect(entry.errors).toBe(1);
    expect(tailCommand).toHaveBeenCalledTimes(2);
    expect(countCommand).toHaveBeenCalledOnce();
  },
);
