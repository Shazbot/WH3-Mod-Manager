import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterEach, describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { findLatestScriptLog, isGameLogFileName, listGameLogs } from "../src/utility/gameLogFilesNative";

const temporaryDirectories: string[] = [];

afterEach(async () => {
  await Promise.all(
    temporaryDirectories.splice(0).map((directory) => fs.promises.rm(directory, { recursive: true, force: true })),
  );
});

const makeGameFolder = async () => {
  const gamePath = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-paths-"));
  temporaryDirectories.push(gamePath);
  return gamePath;
};

// The listing, ordering, timestamp and environment rules replay in `game_log_list_tests.rs`; these cover the adapter.
describe.skipIf(!getNativeBinding())("game log files through the Rust commands", () => {
  it("finds the most recently modified script log in the game folder", async () => {
    const gamePath = await makeGameFolder();
    const olderLog = nodePath.join(gamePath, "script_log_older.txt");
    const latestLog = nodePath.join(gamePath, "script_log_latest.txt");
    await fs.promises.writeFile(olderLog, "older");
    await fs.promises.writeFile(latestLog, "latest");
    await fs.promises.writeFile(nodePath.join(gamePath, "not_a_script_log.txt"), "ignored");
    await fs.promises.mkdir(nodePath.join(gamePath, "script_log_directory"));
    await fs.promises.utimes(olderLog, new Date(1_000), new Date(1_000));
    await fs.promises.utimes(latestLog, new Date(2_000), new Date(2_000));

    expect(await findLatestScriptLog(gamePath)).toBe(latestLog);
  });

  it("returns undefined when there are no script logs", async () => {
    expect(await findLatestScriptLog(await makeGameFolder())).toBeUndefined();
  });

  it("lists the game's logs in the renderer's shape", async () => {
    const gamePath = await makeGameFolder();
    const scriptLog = nodePath.join(gamePath, "script_log_171126_2208.txt");
    await fs.promises.writeFile(
      scriptLog,
      "[out] <0.6s>     lib_header.lua :: script libraries reloaded in campaign configuration\n",
    );
    await fs.promises.writeFile(nodePath.join(gamePath, "lua_mod_log.txt"), "x");
    await fs.promises.writeFile(nodePath.join(gamePath, "other.txt"), "ignored");

    const logs = await listGameLogs(gamePath);
    // Order (parsed date or mtime, newest first) replays in `game_log_list_tests.rs`.
    expect(logs.map((log) => log.name).sort()).toEqual(["lua_mod_log.txt", "script_log_171126_2208.txt"]);
    const script = logs.find((log) => log.isScriptLog)!;
    const lua = logs.find((log) => !log.isScriptLog)!;
    expect(script).toEqual({
      name: "script_log_171126_2208.txt",
      path: scriptLog,
      size: (await fs.promises.stat(scriptLog)).size,
      mtimeMs: expect.any(Number),
      parsedDate: new Date(2026, 10, 17, 22, 8).getTime(),
      isScriptLog: true,
      environment: "campaign",
    });
    // Absent optional fields are absent keys, as the renderer always saw them.
    expect(lua).not.toHaveProperty("parsedDate");
    expect(lua).not.toHaveProperty("environment");
  });

  it("rejects listing a missing folder", async () => {
    await expect(listGameLogs(nodePath.join(await makeGameFolder(), "missing"))).rejects.toThrow(/ENOENT/);
  });

  it("recognises only the game's own log names", async () => {
    expect(await isGameLogFileName("script_log_010126_1200.txt")).toBe(true);
    expect(await isGameLogFileName("lua_mod_log.txt")).toBe(true);
    expect(await isGameLogFileName("script_log_010126_1200.log")).toBe(false);
    expect(await isGameLogFileName("notes.txt")).toBe(false);
  });
});
