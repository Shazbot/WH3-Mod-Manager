import { spawn } from "node:child_process";
import path from "node:path";

import { describe, expect, it, vi } from "vitest";

import {
  adaptSteamSidecarChild,
  createSteamWorkerFailureReporter,
  isUnexpectedSteamWorkerExit,
  resolveSteamWorkerPaths,
  shouldUseSteamSidecar,
  terminateSteamWorker,
} from "../src/steamWorker";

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
    expect(exitResult.code === null || (process.platform === "win32" && exitResult.code < 0)).toBe(true);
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
    expect(resolveSteamWorkerPaths("C:/app/.webpack/main")).toEqual({
      executable: path.resolve("C:/app/.webpack/steamworks/dist/win64/whmm-steam.exe"),
      dll: path.resolve("C:/app/.webpack/steamworks/dist/win64/steam_api64.dll"),
    });
    expect(resolveSteamWorkerPaths("C:/app/resources/app/.webpack/main")).toEqual({
      executable: path.resolve("C:/app/resources/app/.webpack/steamworks/dist/win64/whmm-steam.exe"),
      dll: path.resolve("C:/app/resources/app/.webpack/steamworks/dist/win64/steam_api64.dll"),
    });
  });

  it("uses the sidecar only on Windows x64 when both files exist and Node was not forced", () => {
    expect(shouldUseSteamSidecar({}, "win32", "x64", true, true)).toBe(true);
    expect(shouldUseSteamSidecar({ WHMM_STEAM_WORKER: "node" }, "win32", "x64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "x64", false, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "x64", true, false)).toBe(false);
    expect(shouldUseSteamSidecar({}, "linux", "x64", true, true)).toBe(false);
    expect(shouldUseSteamSidecar({}, "win32", "arm64", true, true)).toBe(false);
  });
});
