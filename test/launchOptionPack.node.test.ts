import { spawn, type ChildProcess } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import {
  OPTION_PACK_MAX_ATTEMPTS,
  isFileLockError,
  writeLaunchOptionPack,
  type OptionPackDeps,
} from "../src/launchOptionPack";
import { getNativeBinding } from "../src/native/loader";
import { optionPackNative, writeStartGamePack } from "../src/packFileSerializer";
import { tryOpenFile } from "../src/utility/fileHelpers";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const codeError = (code: string) => Object.assign(new Error(`${code}: synthetic`), { code });

const directories: string[] = [];
const children: ChildProcess[] = [];
const originalGame = appData.currentGame;
afterEach(async () => {
  writableAppData().currentGame = originalGame;
  for (const child of children.splice(0)) {
    if (child.exitCode !== null || child.signalCode !== null) continue;
    const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
    child.kill();
    await exited;
  }
  for (const directory of directories.splice(0)) await rm(directory, { recursive: true, force: true });
});
const makeDirectory = async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-option-pack-"));
  directories.push(directory);
  return directory;
};

/** A child process holds `target` open with FileShare.None until afterEach kills it. Windows only. */
const holdOpenWithoutSharing = async (target: string) => {
  const child = spawn(
    "powershell.exe",
    [
      "-NoProfile",
      "-Command",
      `$ErrorActionPreference='Stop'; $f=[IO.File]::Open($env:WHMM_TEST_LOCK_PATH,'Open','ReadWrite','None'); Write-Output LOCKED; Start-Sleep -Seconds 60`,
    ],
    { stdio: ["ignore", "pipe", "ignore"], env: { ...process.env, WHMM_TEST_LOCK_PATH: target } },
  );
  children.push(child);
  await new Promise<void>((resolve, reject) => {
    child.stdout!.on("data", (chunk: Buffer) => chunk.toString().includes("LOCKED") && resolve());
    child.on("error", reject);
    child.on("exit", () => reject(new Error("lock holder exited early")));
  });
};

type Harness = ReturnType<typeof makeHarness>;
const makeHarness = (overrides: Partial<OptionPackDeps> = {}) => {
  const events: string[] = [];
  const deps: OptionPackDeps = {
    checkLock: async () => {
      events.push("check");
    },
    write: async () => {
      events.push("write");
      return true;
    },
    terminateGame: () => {
      events.push("terminate");
    },
    notifyRetry: () => {
      events.push("toast");
    },
    reportError: () => {
      events.push("error");
    },
    delay: async () => {
      events.push("delay");
    },
    ...overrides,
  };
  const count = (name: string) => events.filter((event) => event === name).length;
  return { deps, events, count };
};
const run = (harness: Harness) => writeLaunchOptionPack(harness.deps);

describe("launch option pack decisions", () => {
  it("writes on the first attempt without a toast or terminate", async () => {
    const harness = makeHarness();
    expect(await run(harness)).toBe("written");
    expect(harness.events).toEqual(["check", "write"]);
  });

  it("treats a missing old pack as normal: no retry, no toast, no terminate", async () => {
    const directory = await makeDirectory();
    const missing = path.join(directory, "!!!!out.pack");
    const harness = makeHarness({
      checkLock: () => tryOpenFile(missing),
      write: async () => {
        harness.events.push("write");
        return true;
      },
    });
    expect(await run(harness)).toBe("written");
    expect(harness.events).toEqual(["write"]);
  });

  it("reports nothing to write and does not claim a pack", async () => {
    const harness = makeHarness({ write: async () => false });
    expect(await run(harness)).toBe("nothing-to-write");
    expect(harness.count("terminate")).toBe(0);
    expect(harness.count("error")).toBe(0);
  });

  it("leaves an old pack byte for byte alone when the real writer has nothing to add", async () => {
    const directory = await makeDirectory();
    const packPath = path.join(directory, "!!!!out.pack");
    const oldBytes = Buffer.from("PFH5 old pack from an earlier launch");
    await writeFile(packPath, oldBytes);
    writableAppData().currentGame = "wh3";
    // "Remove unused mixer factions" alone, with no trimmed startpos coming back.
    const options = { isRemoveUnusedMixerFactionsEnabled: true } as unknown as StartGameOptions;
    const outcome = await writeLaunchOptionPack({
      checkLock: () => tryOpenFile(packPath),
      write: () => writeStartGamePack([], packPath, [], options, undefined, undefined),
      terminateGame: () => {
        throw new Error("must not terminate");
      },
      notifyRetry: () => {
        throw new Error("must not toast");
      },
      reportError: (message) => {
        throw new Error(message);
      },
      delay: async () => {},
    });
    expect(outcome).toBe("nothing-to-write");
    expect(sha(await readFile(packPath))).toBe(sha(oldBytes));
  });

  it("retries a lock, toasts once on the first retry, and terminates only after the last", async () => {
    const harness = makeHarness({
      checkLock: async () => {
        harness.events.push("check");
        throw codeError("EBUSY");
      },
    });
    expect(await run(harness)).toBe("lock-timeout");
    expect(harness.count("check")).toBe(OPTION_PACK_MAX_ATTEMPTS);
    expect(harness.count("write")).toBe(0);
    expect(harness.count("toast")).toBe(1);
    expect(harness.count("terminate")).toBe(1);
    expect(harness.events.indexOf("toast")).toBeLessThan(harness.events.indexOf("terminate"));
    expect(harness.events[harness.events.length - 1]).toBe("terminate");
    expect(harness.count("error")).toBe(0);
  });

  it.each(["EBUSY", "EPERM", "EACCES"])("treats %s from the check as a lock", async (code) => {
    expect(isFileLockError(codeError(code))).toBe(true);
    let tries = 0;
    const harness = makeHarness({
      checkLock: async () => {
        harness.events.push("check");
        if (++tries < 3) throw codeError(code);
      },
    });
    expect(await run(harness)).toBe("written");
    expect(harness.count("check")).toBe(3);
  });

  it("succeeds when the lock clears on retry 3, without terminating", async () => {
    let tries = 0;
    const harness = makeHarness({
      checkLock: async () => {
        harness.events.push("check");
        if (++tries < 3) throw codeError("EBUSY");
      },
    });
    expect(await run(harness)).toBe("written");
    expect(harness.count("check")).toBe(3);
    expect(harness.count("write")).toBe(1);
    expect(harness.count("toast")).toBe(1);
    expect(harness.count("terminate")).toBe(0);
  });

  it("retries a lock error thrown by the writer itself", async () => {
    let tries = 0;
    const harness = makeHarness({
      write: async () => {
        harness.events.push("write");
        if (++tries < 2) throw codeError("EBUSY");
        return true;
      },
    });
    expect(await run(harness)).toBe("written");
    expect(harness.count("write")).toBe(2);
    expect(harness.count("terminate")).toBe(0);
  });

  it("does not retry or terminate on a non-lock writer error, and reports it", async () => {
    const reported: string[] = [];
    const harness = makeHarness({
      write: async () => {
        harness.events.push("write");
        throw new Error("bad table");
      },
      reportError: (message) => {
        harness.events.push("error");
        reported.push(message);
      },
    });
    expect(await run(harness)).toBe("error");
    expect(harness.count("write")).toBe(1);
    expect(harness.count("delay")).toBe(0);
    expect(harness.count("toast")).toBe(0);
    expect(harness.count("terminate")).toBe(0);
    expect(harness.count("error")).toBe(1);
    expect(reported[0]).toContain("bad table");
  });

  it("does not retry or terminate on a non-lock check error, and reports it", async () => {
    const harness = makeHarness({
      checkLock: async () => {
        harness.events.push("check");
        throw codeError("EIO");
      },
    });
    expect(await run(harness)).toBe("error");
    expect(harness.count("check")).toBe(1);
    expect(harness.count("write")).toBe(0);
    expect(harness.count("terminate")).toBe(0);
    expect(harness.count("error")).toBe(1);
  });

  it("only treats a real held-open file as a lock (Windows, held by a child process without sharing)", async () => {
    if (process.platform !== "win32") return;
    const directory = await makeDirectory();
    const packPath = path.join(directory, "!!!!out.pack");
    await writeFile(packPath, "held");
    await holdOpenWithoutSharing(packPath);
    const error = await tryOpenFile(packPath).then(
      () => undefined,
      (caught: unknown) => caught,
    );
    expect(error).toBeDefined();
    console.log("held-open file error code:", (error as { code?: string }).code);
    expect(isFileLockError(error)).toBe(true);
    const harness = makeHarness({ checkLock: () => tryOpenFile(packPath) });
    expect(await run(harness)).toBe("lock-timeout");
    expect(harness.count("terminate")).toBe(1);
    expect(harness.count("write")).toBe(0);
  });
});

describe("writing the real option pack over a held file", () => {
  const scriptLogging = { isScriptLoggingEnabled: true } as unknown as StartGameOptions;

  it("rejects with the Node lock code the retry loop reads (Windows, held by a child without sharing)", async () => {
    if (process.platform !== "win32") return;
    const directory = await makeDirectory();
    const packPath = path.join(directory, "!!!!out.pack");
    await writeFile(packPath, "held");
    await holdOpenWithoutSharing(packPath);
    writableAppData().currentGame = "wh3";
    let nativeCalls = 0;
    const realCommands = optionPackNative.commands;
    optionPackNative.commands = () => {
      const commands = realCommands();
      if (commands) nativeCalls += 1;
      return commands;
    };
    try {
      const error = await writeStartGamePack([], packPath, [], scriptLogging, undefined, undefined).then(
        () => undefined,
        (caught: unknown) => caught,
      );
      expect(error).toBeDefined();
      console.log("held-open write error code:", (error as { code?: string }).code, "native calls:", nativeCalls);
      expect((error as { code?: string }).code).toBe("EBUSY");
      expect(isFileLockError(error)).toBe(true);
      // the addon is on unless WHMM_NATIVE=off, and then the write really went through it
      expect(nativeCalls).toBe(getNativeBinding() ? 1 : 0);

      // and the retry loop treats it as a lock: every attempt retried, one toast, one terminate, no report
      const harness = makeHarness({
        checkLock: async () => {},
        write: () => writeStartGamePack([], packPath, [], scriptLogging, undefined, undefined),
      });
      expect(await run(harness)).toBe("lock-timeout");
      expect(harness.count("delay")).toBe(OPTION_PACK_MAX_ATTEMPTS);
      expect(harness.count("toast")).toBe(1);
      expect(harness.count("terminate")).toBe(1);
      expect(harness.count("error")).toBe(0);
    } finally {
      optionPackNative.commands = realCommands;
    }
  });

  it("rejects a missing folder with ENOENT, which is not a lock", async () => {
    const directory = await makeDirectory();
    writableAppData().currentGame = "wh3";
    const error = await writeStartGamePack(
      [],
      path.join(directory, "missing", "!!!!out.pack"),
      [],
      scriptLogging,
      undefined,
      undefined,
    ).then(
      () => undefined,
      (caught: unknown) => caught,
    );
    expect((error as { code?: string }).code).toBe("ENOENT");
    expect(isFileLockError(error)).toBe(false);
  });
});

describe("startGame handler wiring", () => {
  it("calls the extracted function, keeps no retry loop of its own, and adds the pack only when written", async () => {
    const source = await readFile(path.join(__dirname, "..", "src", "ipcMainListeners.ts"), "utf8");
    const start = source.indexOf('log("writing start game pack")');
    const end = source.indexOf("const enabledModsWithOverwrites = sortedMods.filter(", start);
    expect(start).toBeGreaterThan(0);
    expect(end).toBeGreaterThan(start);
    const block = source.slice(start, end);
    expect(block).toContain("writeLaunchOptionPack(");
    expect(block).not.toMatch(/\bfor \(/);
    expect(block).not.toContain("setTimeout");
    expect(block).not.toContain("terminateCurrentGame()");
    expect(block).not.toContain("failedWriting");
    expect(block).toMatch(/optionPackOutcome === "written"[\s\S]*startGameTempPackPath = tempPackPath/);
    expect(block).toMatch(/optionPackOutcome === "written"[\s\S]*extraModListLines\.push\([\s\S]*name: tempPackName/);
  });
});
