import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

import { describe, expect, it, vi } from "vitest";

import {
  adaptSteamSidecarChild,
  createNativeSteamWorkerChild,
  createSteamWorkerFailureReporter,
  isUnexpectedSteamWorkerExit,
  resolveSteamWorkerPaths,
  shouldUseSteamSidecar,
  steamWorkerNative,
  terminateSteamWorker,
  type SteamWorkerChild,
  type SteamWorkerNativeCommands,
} from "../src/steamWorker";
import type { BackendEventListener } from "../src/backend/main";
import { getNativeBinding } from "../src/native/loader";

const steamFixtureChild = path.join(__dirname, "fixtures", "steamWorker", "child.js");

describe("isUnexpectedSteamWorkerExit", () => {
  it("treats a clean exit as expected", () => {
    expect(isUnexpectedSteamWorkerExit(0, null, false)).toBe(false);
  });

  it("reports nonzero exit codes", () => {
    expect(isUnexpectedSteamWorkerExit(1, null, false)).toBe(true);
  });

  it("reports signal exits even though their exit code is null", () => {
    expect(isUnexpectedSteamWorkerExit(null, "SIGSEGV", false)).toBe(true);
    expect(isUnexpectedSteamWorkerExit(null, "SIGABRT", false)).toBe(true);
  });

  it("does not report an explicitly terminated worker", () => {
    expect(isUnexpectedSteamWorkerExit(null, "SIGTERM", true)).toBe(false);
  });
});

describe("createSteamWorkerFailureReporter", () => {
  it("keeps the first failure and summarizes duplicate reports", () => {
    const logger = { error: vi.fn(), warn: vi.fn() };
    const reporter = createSteamWorkerFailureReporter(logger, 60_000);

    reporter.report("worker-exit", "Steam worker exited unexpectedly", { code: 1 });
    reporter.report("worker-exit", "Steam worker exited unexpectedly", { code: 1 });
    reporter.report("worker-exit", "Steam worker exited unexpectedly", { code: 1 });

    expect(logger.error).toHaveBeenCalledOnce();
    expect(logger.warn).not.toHaveBeenCalled();

    reporter.flush("worker-exit");

    expect(logger.warn).toHaveBeenCalledWith(
      "Steam worker exited unexpectedly Repeated failure; suppressed 2 duplicate report(s).",
      { key: "worker-exit", details: { code: 1 } },
    );
    reporter.dispose();
  });

  it("keeps different failure keys independent", () => {
    const logger = { error: vi.fn(), warn: vi.fn() };
    const reporter = createSteamWorkerFailureReporter(logger, 60_000);

    reporter.report("worker-exit:1", "first");
    reporter.report("worker-exit:2", "second");

    expect(logger.error).toHaveBeenCalledTimes(2);
    reporter.dispose();
  });
});

describe("Steam sidecar child adapter", () => {
  it("reassembles complete and final partial JSONL messages before emitting exit", async () => {
    const logger = { error: vi.fn(), warn: vi.fn() };
    const reporter = createSteamWorkerFailureReporter(logger);
    const child = adaptSteamSidecarChild(
      spawn(process.execPath, [steamFixtureChild, "nonzero"], { stdio: ["ignore", "pipe", "ignore"] }),
      steamFixtureChild,
      reporter,
    );
    const events: unknown[] = [];

    const exit = await new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) => {
      child.on("message", (message) => events.push(["message", message]));
      child.once("exit", (code, signal) => {
        events.push(["exit", code, signal]);
        resolve({ code, signal });
      });
      child.once("error", (error) => events.push(["error", error.message]));
    });

    expect(exit).toEqual({ code: 7, signal: null });
    expect(events).toEqual([
      ["message", ["split", "line"]],
      ["message", { type: "finished" }],
      ["message", "final-without-newline"],
      ["exit", 7, null],
    ]);
    expect(logger.error).toHaveBeenCalledOnce();
    expect(String(logger.error.mock.calls[0]?.[0])).toContain("invalid message");
    reporter.dispose();
  });

  it("forwards spawn errors and their close result without retrying another executable", async () => {
    const missingExecutable = path.join(__dirname, "fixtures", "steamWorker", "missing-child.exe");
    const child = adaptSteamSidecarChild(
      spawn(missingExecutable, [], { stdio: ["ignore", "pipe", "ignore"] }),
      missingExecutable,
    );
    const error = new Promise<string>((resolve) =>
      child.once("error", (value) => resolve(value.code ?? value.message)),
    );
    const exit = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) =>
      child.once("exit", (code, signal) => resolve({ code, signal })),
    );

    expect(await error).toBe("ENOENT");
    const exitResult = await exit;
    expect(exitResult.signal).toBeNull();
    // Node reports a failed spawn as no code or as the negative errno, on Linux as on Windows.
    expect(exitResult.code === null || exitResult.code < 0).toBe(true);
  });

  it("keeps kill behavior available on the child-like adapter", async () => {
    const child = adaptSteamSidecarChild(
      spawn(process.execPath, [steamFixtureChild, "hold"], { stdio: ["ignore", "pipe", "ignore"] }),
      steamFixtureChild,
    );
    const ready = new Promise<void>((resolve) => child.once("message", () => resolve()));
    const exit = new Promise<{ code: number | null; signal: NodeJS.Signals | null }>((resolve) =>
      child.once("exit", (code, signal) => resolve({ code, signal })),
    );

    await ready;
    expect(terminateSteamWorker(child)).toBe(true);
    expect(await exit).toMatchObject({ signal: "SIGTERM" });
  });
});

describe("Steam sidecar resolution", () => {
  it("places the executable beside the vendored DLL for both development and package layouts", () => {
    expect(resolveSteamWorkerPaths("C:/app/.webpack/main", "win32", "x64")).toEqual({
      executable: path.resolve("C:/app/.webpack/steamworks/dist/win64/whmm-steam.exe"),
      dll: path.resolve("C:/app/.webpack/steamworks/dist/win64/steam_api64.dll"),
    });
    expect(resolveSteamWorkerPaths("C:/app/resources/app/.webpack/main", "win32", "x64")).toEqual({
      executable: path.resolve("C:/app/resources/app/.webpack/steamworks/dist/win64/whmm-steam.exe"),
      dll: path.resolve("C:/app/resources/app/.webpack/steamworks/dist/win64/steam_api64.dll"),
    });
  });

  it("places the Linux sidecar beside the vendored shared library", () => {
    expect(resolveSteamWorkerPaths("/opt/app/.webpack/main", "linux", "x64")).toEqual({
      executable: path.resolve("/opt/app/.webpack/steamworks/dist/linux64/whmm-steam"),
      dll: path.resolve("/opt/app/.webpack/steamworks/dist/linux64/libsteam_api.so"),
    });
  });

  it("uses the sidecar on Windows and Linux x64 when both files exist and Node was not forced", () => {
    expect(shouldUseSteamSidecar({}, "win32", "x64", true, true)).toBe(true);
    expect(shouldUseSteamSidecar({}, "linux", "x64", true, true)).toBe(true);
    expect(shouldUseSteamSidecar({ WHMM_STEAM_WORKER: "node" }, "win32", "x64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({ WHMM_STEAM_WORKER: "node" }, "linux", "x64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "x64", false, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "x64", true, false)).toBe(false);
    expect(shouldUseSteamSidecar({}, "darwin", "arm64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "arm64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "linux", "arm64", true, true)).toBe(false);
  });
});

type Recorded = [string, ...unknown[]];

const record = (child: SteamWorkerChild) => {
  const events: Recorded[] = [];
  const exit = new Promise<Recorded[]>((resolve) => {
    child.on("message", (message) => events.push(["message", message]));
    child.on("error", (error: Error & { code?: string }) => events.push(["error", error.code ?? error.message]));
    child.once("exit", (code, signal) => {
      events.push(["exit", code, signal]);
      resolve(events);
    });
  });
  return { events, exit };
};

/** A scripted `steam_worker_run`: emits the given events, then settles with `outcome`. */
const fakeCommands = (
  script: (emit: (name: string, payload: object) => void) => Promise<{ code: number | null; signal: string | null }>,
) => {
  const listeners = new Set<BackendEventListener>();
  const cancelled: string[] = [];
  const runs: { args: string[]; requestId: string | undefined; executable: string }[] = [];
  const commands: SteamWorkerNativeCommands = {
    steamWorkerRun: async (args, requestId) => {
      runs.push({ args: args.args, requestId, executable: String.fromCharCode(...args.executableUnits) });
      // Backend events always arrive on a later tick than the call.
      await Promise.resolve();
      const emit = (name: string, payload: object) => {
        for (const listener of [...listeners]) listener(name, JSON.stringify({ requestId, ...payload }));
        for (const listener of [...listeners])
          listener(name, JSON.stringify({ ...payload, requestId: "someone-else" }));
      };
      return script(emit) as ReturnType<SteamWorkerNativeCommands["steamWorkerRun"]>;
    },
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    cancel: (requestId) => cancelled.push(requestId),
  };
  return { commands, cancelled, runs, listeners };
};

describe("Steam sidecar through the backend command", () => {
  it("emits its own messages in order, then the exit, and unsubscribes", async () => {
    const logger = { error: vi.fn(), warn: vi.fn() };
    const reporter = createSteamWorkerFailureReporter(logger);
    const fake = fakeCommands(async (emit) => {
      emit("steam_worker_message", { msgJson: '{"b":1,"a":"12345678901234567890"}' });
      emit("steam_worker_protocol_error", { line: "not-json", error: "bad" });
      emit("steam_worker_message", { msgJson: "null" });
      return { code: 7, signal: null };
    });
    const { exit } = record(
      createNativeSteamWorkerChild("C:/x/whmm-steam.exe", ["1", "getSubscribedIds"], fake.commands, reporter),
    );
    expect(await exit).toEqual([
      ["message", { b: 1, a: "12345678901234567890" }],
      ["message", null],
      ["exit", 7, null],
    ]);
    expect(fake.runs).toEqual([
      {
        args: ["1", "getSubscribedIds"],
        requestId: expect.stringMatching(/^steam-worker-\d+$/),
        executable: "C:/x/whmm-steam.exe",
      },
    ]);
    expect(fake.listeners.size).toBe(0);
    expect(logger.error).toHaveBeenCalledOnce();
    expect(String(logger.error.mock.calls[0]?.[0])).toContain("invalid message");
    reporter.dispose();
  });

  it("reports a spawn failure as error with the errno code, then exit", async () => {
    const fake = fakeCommands(async () => {
      throw new Error(JSON.stringify({ code: "SPAWN_FAILED", message: "spawn C:/x/whmm-steam.exe ENOENT" }));
    });
    const { exit } = record(createNativeSteamWorkerChild("C:/x/whmm-steam.exe", [], fake.commands));
    expect(await exit).toEqual([
      ["error", "ENOENT"],
      ["exit", null, null],
    ]);
  });

  it("kill cancels the request and the exit carries the requested signal", async () => {
    let release: (() => void) | undefined;
    const fake = fakeCommands(
      () =>
        new Promise((_, reject) => {
          release = () => reject(new Error(JSON.stringify({ code: "CANCELLED", message: "Cancelled" })));
        }),
    );
    const child = createNativeSteamWorkerChild("C:/x/whmm-steam.exe", [], fake.commands);
    const { exit } = record(child);
    expect(terminateSteamWorker(child)).toBe(true);
    expect(fake.cancelled).toEqual([fake.runs[0]?.requestId]);
    await vi.waitFor(() => expect(release).toBeDefined());
    release?.();
    expect(await exit).toEqual([["exit", null, "SIGTERM"]]);
    expect(child.kill()).toBe(false);
  });
});

/** The real sidecar protocol over the real addon: Node itself, named as the sidecar, runs the fixture child. */
describe.skipIf(!getNativeBinding())("Steam sidecar run by Rust (addon)", () => {
  const sidecarName = process.platform === "win32" ? "whmm-steam.exe" : "whmm-steam";
  let directory: string;
  let sidecar: string;

  const prepare = () => {
    directory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-steam-sidecar-"));
    sidecar = path.join(directory, sidecarName);
    if (process.platform === "win32") {
      try {
        fs.linkSync(process.execPath, sidecar);
      } catch {
        fs.copyFileSync(process.execPath, sidecar);
      }
    } else {
      fs.symlinkSync(process.execPath, sidecar);
    }
  };

  it("streams the same messages and exit as the Node adapter, and kill stops it", async () => {
    prepare();
    try {
      const commands = steamWorkerNative.commands()!;
      const reporter = createSteamWorkerFailureReporter({ error: vi.fn(), warn: vi.fn() });
      const { exit } = record(
        createNativeSteamWorkerChild(sidecar, [steamFixtureChild, "nonzero"], commands, reporter),
      );
      expect(await exit).toEqual([
        ["message", ["split", "line"]],
        ["message", { type: "finished" }],
        ["message", "final-without-newline"],
        ["exit", 7, null],
      ]);
      reporter.dispose();

      const held = createNativeSteamWorkerChild(sidecar, [steamFixtureChild, "hold"], commands);
      const ready = new Promise<void>((resolve) => held.once("message", () => resolve()));
      const heldExit = new Promise<unknown[]>((resolve) => held.once("exit", (...values) => resolve(values)));
      await ready;
      const started = Date.now();
      expect(terminateSteamWorker(held)).toBe(true);
      expect(await heldExit).toEqual([null, "SIGTERM"]);
      expect(Date.now() - started).toBeLessThan(10_000);

      const missing = path.join(directory, "missing", sidecarName);
      const { exit: missingExit } = record(createNativeSteamWorkerChild(missing, [], commands));
      expect(await missingExit).toEqual([
        ["error", "ENOENT"],
        ["exit", null, null],
      ]);
    } finally {
      fs.rmSync(directory, { recursive: true, force: true });
    }
  }, 30_000);
});
