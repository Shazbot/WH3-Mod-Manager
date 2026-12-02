import { spawn } from "node:child_process";
import { EventEmitter } from "node:events";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import {
  findExecutableOnPath,
  launchGame,
  NO_LINUX_LAUNCHER_MESSAGE,
  resolveGameLaunch,
  resolveGameLaunchPlan,
  type LinuxLauncher,
  checkGameNotRunning,
  GAME_ALREADY_RUNNING_MESSAGE,
  writeSteamAppIdFile,
} from "../src/utility/gameLaunch";

const isWindows = process.platform === "win32";
const temporaryDirectories: string[] = [];

const makeDirectory = () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-game-launch-"));
  temporaryDirectories.push(directory);
  return directory;
};

const searchPathOf = (...directories: string[]) => directories.join(path.delimiter);

afterEach(() => {
  for (const directory of temporaryDirectories.splice(0)) {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

const GAME_EXE = "/games/Total War WARHAMMER III/Warhammer3.exe";
const STEAM_ID = "1142710";

/** Stands in for PATH lookups: only the named commands are considered installed. */
const withInstalled = (...installed: string[]) => {
  return (command: string) => (installed.includes(command) ? `/usr/bin/${command}` : undefined);
};

const resolveOnLinux = (installed: string[], saveName?: string, available = installed) =>
  resolveGameLaunch({
    gameExecutablePath: GAME_EXE,
    steamId: STEAM_ID,
    modListFileName: "used_mods.txt",
    saveName,
    platform: "linux",
    findExecutable: withInstalled(...installed),
    isLauncherAvailable: (launcher: LinuxLauncher) => available.includes(launcher),
  });

describe("resolveGameLaunch", () => {
  it("runs the game directly when not on Linux", () => {
    const launch = resolveGameLaunch({
      gameExecutablePath: GAME_EXE,
      steamId: STEAM_ID,
      modListFileName: "used_mods.txt",
      platform: "win32",
      findExecutable: withInstalled(),
    });

    expect(launch).toEqual({ kind: "launch", command: GAME_EXE, args: ["used_mods.txt;"] });
  });

  it("prefers the native Steam CLI", () => {
    expect(resolveOnLinux(["steam", "flatpak", "snap", "protontricks-launch"])).toEqual({
      kind: "launch",
      command: "/usr/bin/steam",
      args: ["-applaunch", STEAM_ID, "used_mods.txt;"],
    });
  });

  it("falls back to Flatpak Steam when no native Steam is on PATH", () => {
    expect(resolveOnLinux(["flatpak", "snap", "protontricks-launch"])).toEqual({
      kind: "launch",
      command: "/usr/bin/flatpak",
      args: ["run", "com.valvesoftware.Steam", "-applaunch", STEAM_ID, "used_mods.txt;"],
    });
  });

  it("falls back to Snap Steam when neither native nor Flatpak Steam is present", () => {
    expect(resolveOnLinux(["snap", "protontricks-launch"])).toEqual({
      kind: "launch",
      command: "/usr/bin/snap",
      args: ["run", "steam", "-applaunch", STEAM_ID, "used_mods.txt;"],
    });
  });

  it("skips Flatpak when the package manager exists but Steam is not installed in it", () => {
    expect(resolveOnLinux(["flatpak", "snap", "protontricks-launch"], undefined, ["snap"])).toEqual({
      kind: "launch",
      command: "/usr/bin/snap",
      args: ["run", "steam", "-applaunch", STEAM_ID, "used_mods.txt;"],
    });
  });

  it("falls back to protontricks last, passing the game executable", () => {
    expect(resolveOnLinux(["protontricks-launch"])).toEqual({
      kind: "launch",
      command: "/usr/bin/protontricks-launch",
      args: ["--cwd-app", "--appid", STEAM_ID, GAME_EXE, "used_mods.txt;"],
    });
  });

  it("reports an error when no launcher is installed", () => {
    expect(resolveOnLinux([])).toEqual({ kind: "error", message: NO_LINUX_LAUNCHER_MESSAGE });
  });

  it("keeps the save arguments and their semicolon as separate argv values", () => {
    const launch = resolveOnLinux(["steam"], "My Campaign");

    // The bare ";" is an argument to the game. A shell would read it as a command separator and
    // discard everything after it, which is why these are never flattened into a command string.
    expect(launch).toEqual({
      kind: "launch",
      command: "/usr/bin/steam",
      args: ["-applaunch", STEAM_ID, "game_startup_mode", "campaign_load", "My Campaign", ";", "used_mods.txt;"],
    });
  });

  it("uses the fallback mod list file name it is given", () => {
    const launch = resolveOnLinux(["steam"]);
    const withFallback = resolveGameLaunch({
      gameExecutablePath: GAME_EXE,
      steamId: STEAM_ID,
      modListFileName: "my_mods.txt",
      platform: "linux",
      findExecutable: withInstalled("steam"),
    });

    expect(launch.kind === "launch" && launch.args.at(-1)).toBe("used_mods.txt;");
    expect(withFallback.kind === "launch" && withFallback.args.at(-1)).toBe("my_mods.txt;");
  });
});

describe("launchGame", () => {
  it("reports an early non-zero exit and never tries the next candidate", async () => {
    const directory = makeDirectory();
    const markerPath = path.join(directory, "fallback-ran");
    const candidates = [
      {
        launcher: "steam" as const,
        command: process.execPath,
        args: ["-e", "process.exit(7)"],
      },
      {
        launcher: "snap" as const,
        command: process.execPath,
        args: ["-e", `require("fs").writeFileSync(${JSON.stringify(markerPath)}, "yes")`],
      },
    ];

    // Allow the real Node subprocess to start on Windows and on busy test runners.
    const result = await launchGame(candidates, directory, { earlyExitMs: 2000 });

    expect(result.started).toBe(false);
    expect(result.started || result.message).toBe("Unable to launch the game. steam: exited with code 7");
    expect(fs.existsSync(markerPath)).toBe(false);
  });

  it("does not spawn the second candidate after an early non-zero exit (injected spawn)", async () => {
    const spawnProcess = vi.fn(() => {
      const child = new EventEmitter() as EventEmitter & { unref: () => void };
      child.unref = () => {};
      setImmediate(() => {
        child.emit("spawn");
        child.emit("exit", 1, null);
      });
      return child;
    });
    const candidates = [
      { launcher: "steam" as const, command: "steam", args: [] },
      { launcher: "snap" as const, command: "snap", args: [] },
    ];

    const result = await launchGame(candidates, ".", { earlyExitMs: 2000, spawnProcess: spawnProcess as never });

    expect(result.started).toBe(false);
    expect(spawnProcess).toHaveBeenCalledTimes(1);
  });

  it("tries the next candidate when a command cannot be started (ENOENT)", async () => {
    const spawnProcess = vi.fn((command: string) => {
      const child = new EventEmitter() as EventEmitter & { unref: () => void };
      child.unref = () => {};
      setImmediate(() => {
        if (command === "steam") {
          child.emit("error", Object.assign(new Error("spawn steam ENOENT"), { code: "ENOENT" }));
        } else {
          child.emit("spawn");
          child.emit("exit", 0, null);
        }
      });
      return child;
    });
    const candidates = [
      { launcher: "steam" as const, command: "steam", args: [] },
      { launcher: "snap" as const, command: "snap", args: [] },
    ];

    const result = await launchGame(candidates, ".", { earlyExitMs: 2000, spawnProcess: spawnProcess as never });

    expect(result).toMatchObject({ started: true, launch: { launcher: "snap" } });
    expect(spawnProcess).toHaveBeenCalledTimes(2);
  });

  it("tries the next candidate when spawn throws", async () => {
    const spawnProcess = vi.fn((command: string) => {
      if (command === "steam") throw new Error("EACCES");
      const child = new EventEmitter() as EventEmitter & { unref: () => void };
      child.unref = () => {};
      setImmediate(() => {
        child.emit("spawn");
        child.emit("exit", 0, null);
      });
      return child;
    });
    const candidates = [
      { launcher: "steam" as const, command: "steam", args: [] },
      { launcher: "snap" as const, command: "snap", args: [] },
    ];

    const result = await launchGame(candidates, ".", { spawnProcess: spawnProcess as never });

    expect(result).toMatchObject({ started: true, launch: { launcher: "snap" } });
  });

  it("reports every launcher that could not be started", async () => {
    const candidates = [
      { launcher: "steam" as const, command: path.join(makeDirectory(), "missing-a"), args: [] },
      { launcher: "protontricks-launch" as const, command: path.join(makeDirectory(), "missing-b"), args: [] },
    ];

    const result = await launchGame(candidates, makeDirectory(), { earlyExitMs: 2000 });

    expect(result.started).toBe(false);
    expect(result.started || result.message).toContain("steam: spawn");
    expect(result.started || result.message).toContain("protontricks-launch: spawn");
  });
});

describe("findExecutableOnPath", () => {
  it("ignores a directory that shares the executable's name", () => {
    const decoy = makeDirectory();
    const real = makeDirectory();
    fs.mkdirSync(path.join(decoy, "steam"));
    fs.writeFileSync(path.join(real, "steam"), "#!/bin/sh\n");
    fs.chmodSync(path.join(real, "steam"), 0o755);

    expect(findExecutableOnPath("steam", searchPathOf(decoy, real))).toBe(path.join(real, "steam"));
  });

  it("returns undefined when only a same-named directory exists", () => {
    const decoy = makeDirectory();
    fs.mkdirSync(path.join(decoy, "steam"));

    expect(findExecutableOnPath("steam", searchPathOf(decoy))).toBeUndefined();
  });

  it.skipIf(isWindows)("resolves a symlinked launcher", () => {
    const real = makeDirectory();
    const linked = makeDirectory();
    fs.writeFileSync(path.join(real, "steam"), "#!/bin/sh\n");
    fs.chmodSync(path.join(real, "steam"), 0o755);
    fs.symlinkSync(path.join(real, "steam"), path.join(linked, "steam"));

    expect(findExecutableOnPath("steam", searchPathOf(linked))).toBe(path.join(linked, "steam"));
  });

  it("skips empty PATH entries without throwing", () => {
    expect(findExecutableOnPath("steam", searchPathOf("", "", makeDirectory()))).toBeUndefined();
  });
});

// Tier 2: drive the resolver's output through a real spawn and read back what the launcher actually
// received. Steam is not involved; a recorder process stands in for it.
describe("launch arguments as the launcher receives them", () => {
  const recordArgv = async (command: string, args: string[], cwd: string) => {
    const directory = makeDirectory();
    const argvLog = path.join(directory, "argv.json");
    const recorder = path.join(directory, "recorder.cjs");
    fs.writeFileSync(
      recorder,
      `require("fs").writeFileSync(${JSON.stringify(argvLog)}, JSON.stringify({ argv: process.argv.slice(2), cwd: process.cwd() }));`,
    );

    // The recorder replaces the launcher; everything after it is what the launcher would have seen.
    const child = spawn(command, [recorder, ...args], { cwd, detached: true, stdio: "ignore" });
    await new Promise((resolve) => child.once("exit", resolve));
    return JSON.parse(fs.readFileSync(argvLog, "utf8")) as { argv: string[]; cwd: string };
  };

  it("delivers every argument intact, semicolons included", async () => {
    const gamePath = makeDirectory();
    const launch = resolveOnLinux(["steam"], "My Campaign");
    expect(launch.kind).toBe("launch");
    if (launch.kind !== "launch") return;

    const received = await recordArgv(process.execPath, launch.args, gamePath);

    expect(received.argv).toEqual([
      "-applaunch",
      STEAM_ID,
      "game_startup_mode",
      "campaign_load",
      "My Campaign",
      ";",
      "used_mods.txt;",
    ]);
    expect(fs.realpathSync(received.cwd)).toBe(fs.realpathSync(gamePath));
  });

  it("preserves a save name containing spaces and quotes as one argument", async () => {
    const awkwardSave = `Karl's "Grand" Campaign; rm -rf`;
    const launch = resolveOnLinux(["steam"], awkwardSave);
    expect(launch.kind).toBe("launch");
    if (launch.kind !== "launch") return;

    const received = await recordArgv(process.execPath, launch.args, makeDirectory());

    expect(received.argv).toContain(awkwardSave);
    expect(received.argv.at(-1)).toBe("used_mods.txt;");
  });
});

describe("writeSteamAppIdFile", () => {
  it("writes the id and stays quiet", async () => {
    const write = vi.fn();
    const notify = vi.fn();
    expect(await writeSteamAppIdFile("/game/steam_appid.txt", "34330", write, notify)).toBe(true);
    expect(write).toHaveBeenCalledWith("/game/steam_appid.txt", "34330");
    expect(notify).not.toHaveBeenCalled();
  });

  it("warns with the file and the error when the write fails, without throwing", async () => {
    const notify = vi.fn();
    const failing = () => {
      throw new Error("EACCES: permission denied");
    };
    vi.spyOn(console, "error").mockImplementation(() => {});
    expect(await writeSteamAppIdFile("/game/steam_appid.txt", "34330", failing, notify)).toBe(false);
    expect(notify).toHaveBeenCalledTimes(1);
    expect(notify.mock.calls[0][0]).toContain("steam_appid.txt");
    expect(notify.mock.calls[0][0]).toContain("/game/steam_appid.txt");
    expect(notify.mock.calls[0][0]).toContain("EACCES: permission denied");
    vi.restoreAllMocks();
  });

  it("is what the startGame handler uses, with a warning toast", () => {
    const handler = fs.readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
    const call = handler.indexOf("writeSteamAppIdFile(steamAppIdPath");
    expect(call).toBeGreaterThan(0);
    const block = handler.slice(call, call + 400);
    expect(block).toContain('"addToast"');
    expect(block).toContain('type: "warning"');
    expect(handler).not.toContain("fs.writeFileSync(steamAppIdPath");
  });
});

describe("checkGameNotRunning", () => {
  const find = (ids: number[]) => vi.fn(async () => ids);

  it("refuses on the poll flag without asking the process list", async () => {
    const findProcessIds = find([]);
    expect(await checkGameNotRunning({ isPolledRunning: () => true, findProcessIds })).toBe(
      GAME_ALREADY_RUNNING_MESSAGE,
    );
    expect(findProcessIds).not.toHaveBeenCalled();
  });

  it("refuses when the process list sees the game before the poll does", async () => {
    expect(await checkGameNotRunning({ isPolledRunning: () => false, findProcessIds: find([-1]) })).toBe(
      GAME_ALREADY_RUNNING_MESSAGE,
    );
  });

  it("allows a launch when nothing is running", async () => {
    expect(await checkGameNotRunning({ isPolledRunning: () => false, findProcessIds: find([]) })).toBeUndefined();
  });

  it("falls back to the poll flag when the process list fails", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    const failing = async () => {
      throw new Error("tasklist failed");
    };
    expect(await checkGameNotRunning({ isPolledRunning: () => false, findProcessIds: failing })).toBeUndefined();
    vi.restoreAllMocks();
  });

  it("passes only after the stop sequence of a headless restart has finished (fakes)", async () => {
    // Mirrors appControl/server.ts stopGame: kill, wait for the process to go, wait for the poll flag, then relaunch.
    let polled = true;
    let alive = true;
    const guard = () =>
      checkGameNotRunning({ isPolledRunning: () => polled, findProcessIds: async () => (alive ? [-1] : []) });
    expect(await guard()).toBe(GAME_ALREADY_RUNNING_MESSAGE); // restart validation, game still running
    alive = false; // taskkill done, the poll has not noticed yet
    expect(await guard()).toBe(GAME_ALREADY_RUNNING_MESSAGE);
    polled = false; // the poll noticed: stopGame's waits are over
    expect(await guard()).toBeUndefined(); // the relaunch's startGame is let through
  });

  it("restart stops the game by waiting for the same two signals the guard reads", () => {
    const server = fs.readFileSync(path.join(process.cwd(), "src", "appControl", "server.ts"), "utf8");
    const stop = server.slice(server.indexOf("const stopGame"), server.indexOf("const handleRequest"));
    expect(stop).toContain("findGameProcessIds(processName)).length === 0");
    expect(stop).toContain("waitUntil(() => !appData.isWH3Running");
    expect(server).toContain("validateOnly: true");
  });

  it("runs first in the startGame handler, before staging or any write, and reports through launchOutcome", () => {
    const handler = fs.readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
    const start = handler.indexOf('"startGame",');
    const begin = handler.indexOf("beginGameLaunch()", start);
    const guard = handler.indexOf("checkGameNotRunning({", start);
    const staging = handler.indexOf("activeWorkshopStagingRun = workshopStagingRun", start);
    expect(begin).toBeGreaterThan(start);
    expect(guard).toBeGreaterThan(begin);
    expect(guard).toBeLessThan(handler.indexOf("activeWorkshopStagingRun", begin));
    expect(guard).toBeLessThan(staging);
    const block = handler.slice(guard, guard + 900);
    expect(block).toContain("reportLaunchOutcome({ started: false, message: alreadyRunningMessage })");
    expect(block).toContain('"addToast"');
    expect(block).toContain("return;");
  });
});
