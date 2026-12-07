import { EventEmitter } from "node:events";

import { describe, expect, it, vi } from "vitest";

import { toBackendCommandError } from "../src/backend/client";
import type { AssetHostExit, AssetHostRunArgs } from "../src/backend/bindings";
import {
  HostRunCollector,
  runHost,
  type HostChildProcess,
  type HostRunOutcome,
  type RunHostOptions,
} from "../src/workshopModOptimizer/hostRunner";
import {
  assetHostNative,
  runHostNative,
  type AssetHostNativeCommands,
} from "../src/workshopModOptimizer/hostRunnerNative";

type Scenario = { stdout: string; stderr?: string; code: number | null };

const json = (value: unknown) => JSON.stringify(value);
const progress = {
  type: "progress",
  stage: "Loading source pack",
  item: null,
  current: 1,
  total: 2,
};
const result = {
  type: "result",
  status: "ok",
  outputPath: "C:\\out.pack",
  summary: {},
};
const probe = { type: "probe", supported: true };
const check = { type: "check", status: "ok", findings: [], summary: {} };

/** The host the Node runner reads: the scenario's bytes on stdout/stderr, then `exit`. */
const nodeChild = (scenario: Scenario): HostChildProcess => {
  const child = new EventEmitter() as EventEmitter & HostChildProcess;
  child.pid = 4242;
  const stdout = new EventEmitter();
  const stderr = new EventEmitter();
  (child as { stdout: unknown }).stdout = stdout;
  (child as { stderr: unknown }).stderr = stderr;
  child.kill = () => true;
  setImmediate(() => {
    stdout.emit("data", Buffer.from(scenario.stdout));
    if (scenario.stderr) stderr.emit("data", Buffer.from(scenario.stderr));
    child.emit("exit", scenario.code, null);
  });
  return child;
};

/** What the Rust command reports for the same bytes: `{` lines as events, the last other line as the version text. */
const splitLines = (stdout: string) => {
  const lines = stdout.split("\n").map((line) => line.replace(/\r$/, ""));
  if (lines.at(-1) === "") lines.pop();
  return {
    events: lines.filter((line) => line.trim().startsWith("{")),
    versionText:
      lines
        .filter((line) => line.trim() && !line.trim().startsWith("{"))
        .map((line) => line.trim())
        .at(-1) ?? "",
  };
};

type Fake = {
  commands: AssetHostNativeCommands;
  runs: Array<{ args: AssetHostRunArgs; requestId?: string }>;
  cancelled: string[];
  listeners: Set<(name: string, payload: string) => void>;
};

const fakeNative = (
  script: (
    emit: (name: string, payload: object) => void,
    requestId: string,
    args: AssetHostRunArgs,
  ) => Promise<AssetHostExit>,
): Fake => {
  const listeners = new Set<(name: string, payload: string) => void>();
  const fake: Fake = {
    runs: [],
    cancelled: [],
    listeners,
    commands: undefined as never,
  };
  fake.commands = {
    subscribe: (listener) => {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
    cancel: (requestId) => fake.cancelled.push(requestId),
    assetHostRun: (args, requestId) => {
      fake.runs.push({ args, requestId });
      const emit = (name: string, payload: object) =>
        [...listeners].forEach((listener) => listener(name, json({ requestId, ...payload })));
      return script(emit, requestId ?? "", args);
    },
  };
  return fake;
};

/** A fake whose events carry the scenario's lines under the right request id. */
const scenarioFake = (scenario: Scenario, pid = 4242) =>
  fakeNative(async (emit, requestId) => {
    const { events, versionText } = splitLines(scenario.stdout);
    const foreign = (name: string, payload: object) =>
      [...fake.listeners].forEach((listener) => listener(name, json({ requestId: "someone-else", ...payload })));
    foreign("asset_host_line", { lineJson: json(result) });
    foreign("asset_host_started", { pid: 1 });
    emit("asset_host_started", { pid });
    for (const lineJson of events) emit("asset_host_line", { lineJson });
    return {
      code: scenario.code,
      signal: null,
      versionText,
      stderrTail: scenario.stderr ?? "",
    };
  });
let fake: Fake;

const scenarios: Array<[string, Scenario, HostRunOutcome["kind"]]> = [
  ["result", { stdout: `${json(progress)}\n${json(result)}\n`, code: 0 }, "result"],
  ["check", { stdout: `${json(progress)}\r\n${json(check)}\r\n`, code: 0 }, "check"],
  ["probe", { stdout: `${json(probe)}\n`, code: 0 }, "probe"],
  ["version", { stdout: "WH3AssetHost 1.2.3\n", code: 0 }, "version"],
  ["version without a final newline", { stdout: "WH3AssetHost 1.2.3", code: 0 }, "version"],
  ["ok", { stdout: "", code: 0 }, "ok"],
  ["failed with an error line", { stdout: `${json({ type: "error", message: "bad pack" })}\n`, code: 1 }, "failed"],
  ["failed with stderr", { stdout: "", stderr: "a\nb\nc\nd\n", code: 2 }, "failed"],
  ["failed with nothing", { stdout: "", code: 7 }, "failed"],
  ["canceled by exit code 3", { stdout: "", code: 3 }, "canceled"],
  ["canceled by a cancelled result", { stdout: `${json({ ...result, status: "cancelled" })}\n`, code: 0 }, "canceled"],
];

const nativeRun = (options: RunHostOptions, commands: AssetHostNativeCommands) =>
  runHostNative(options, new HostRunCollector(options.onProgress), commands);

describe("runHostNative", () => {
  for (const [name, scenario, kind] of scenarios) {
    it(`matches the Node runner: ${name}`, async () => {
      const options = {
        executablePath: "C:\\host\\WH3AssetHost.exe",
        args: ["optimize"],
      };
      const nodeProgress: unknown[] = [];
      const nodeOutcome = await runHost({
        ...options,
        spawnProcess: () => nodeChild(scenario),
        onProgress: (line) => nodeProgress.push(line),
      });
      expect(nodeOutcome.kind).toBe(kind);

      fake = scenarioFake(scenario);
      const nativeProgress: unknown[] = [];
      const started = vi.fn();
      const nativeOutcome = await nativeRun(
        {
          ...options,
          onProgress: (line) => nativeProgress.push(line),
          onStarted: started,
        },
        fake.commands,
      );
      expect(nativeOutcome).toEqual(nodeOutcome);
      expect(nativeProgress).toEqual(nodeProgress);
      expect(started).toHaveBeenCalledExactlyOnceWith(4242);
      expect(fake.listeners.size).toBe(0);
    });
  }

  it("sends the request the command needs", async () => {
    fake = scenarioFake({ stdout: "", code: 0 });
    await nativeRun(
      {
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["check", "--request", "x"],
        lowPriority: true,
      },
      fake.commands,
    );
    const { args, requestId } = fake.runs[0];
    expect(String.fromCharCode(...args.executableUnits)).toBe("C:\\h\\WH3AssetHost.exe");
    expect(args.args).toEqual(["check", "--request", "x"]);
    expect(args.lowPriority).toBe(true);
    expect(requestId).toMatch(/^asset-host-\d+$/);
  });

  it("swallows an onProgress exception and an onStarted exception", async () => {
    fake = scenarioFake({
      stdout: `${json(progress)}\n${json(result)}\n`,
      code: 0,
    });
    const outcome = await nativeRun(
      {
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["optimize"],
        onProgress: () => {
          throw new Error("ui");
        },
        onStarted: () => {
          throw new Error("ui");
        },
      },
      fake.commands,
    );
    expect(outcome.kind).toBe("result");
  });

  it("cancels the request on abort and resolves canceled", async () => {
    const controller = new AbortController();
    fake = fakeNative(
      (emit) =>
        new Promise((_, reject) => {
          emit("asset_host_started", { pid: 9 });
          fake.commands.cancel = (requestId) => {
            fake.cancelled.push(requestId);
            reject(new Error(json({ code: "CANCELLED", message: "cancelled" })));
          };
        }),
    );
    const running = nativeRun(
      {
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["optimize"],
        signal: controller.signal,
      },
      fake.commands,
    );
    await new Promise((resolve) => setImmediate(resolve));
    controller.abort();
    expect(await running).toEqual({ kind: "canceled" });
    expect(fake.cancelled).toEqual([fake.runs[0].requestId]);
    expect(fake.listeners.size).toBe(0);
  });

  it("does not start a run whose signal is already aborted", async () => {
    fake = scenarioFake({ stdout: "", code: 0 });
    const outcome = await nativeRun(
      {
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["optimize"],
        signal: AbortSignal.abort(),
      },
      fake.commands,
    );
    expect(outcome).toEqual({ kind: "canceled" });
    expect(fake.runs).toHaveLength(0);
  });

  it("maps a signal-less abort after completion to canceled like the Node runner", async () => {
    const controller = new AbortController();
    fake = scenarioFake({ stdout: `${json(result)}\n`, code: 0 });
    fake.commands.assetHostRun = async () => {
      controller.abort();
      return { code: 0, signal: null, versionText: "", stderrTail: "" };
    };
    const outcome = await nativeRun(
      {
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["optimize"],
        signal: controller.signal,
      },
      fake.commands,
    );
    expect(outcome).toEqual({ kind: "canceled" });
  });

  it("reports SPAWN_FAILED as a failed outcome with Node's message", async () => {
    fake = fakeNative(async () => {
      throw new Error(
        json({
          code: "SPAWN_FAILED",
          message: "spawn C:\\h\\WH3AssetHost.exe ENOENT",
        }),
      );
    });
    const outcome = await nativeRun({ executablePath: "C:\\h\\WH3AssetHost.exe", args: ["--version"] }, fake.commands);
    expect(outcome).toEqual({
      kind: "failed",
      exitCode: null,
      message: "spawn C:\\h\\WH3AssetHost.exe ENOENT",
    });
    expect(fake.listeners.size).toBe(0);
  });

  it("rethrows any other backend error", async () => {
    fake = fakeNative(async () => {
      throw new Error(
        json({
          code: "INVALID_ARGS",
          message: "WH3AssetHost verb must be one of x",
        }),
      );
    });
    const failure = await nativeRun(
      { executablePath: "C:\\h\\WH3AssetHost.exe", args: ["serve"] },
      fake.commands,
    ).catch((error: unknown) => error);
    expect(toBackendCommandError(failure).code).toBe("INVALID_ARGS");
    expect(fake.listeners.size).toBe(0);
  });

  it("is selected by runHost unless a spawn override or WHMM_ASSET_HOST_RUNNER=node says otherwise", async () => {
    const spy = vi.spyOn(assetHostNative, "commands");
    try {
      const scenario: Scenario = { stdout: "", code: 0 };
      const viaOverride = await runHost({
        executablePath: "C:\\h\\WH3AssetHost.exe",
        args: ["--version"],
        spawnProcess: () => nodeChild(scenario),
      });
      expect(viaOverride).toEqual({ kind: "ok" });
      expect(spy).not.toHaveBeenCalled();
      const previous = process.env.WHMM_ASSET_HOST_RUNNER;
      process.env.WHMM_ASSET_HOST_RUNNER = "node";
      try {
        const missing = await runHost({
          executablePath: "C:\\nowhere\\WH3AssetHost.exe",
          args: ["--version"],
        });
        expect(missing.kind).toBe("failed");
        expect(spy).not.toHaveBeenCalled();
      } finally {
        if (previous === undefined) delete process.env.WHMM_ASSET_HOST_RUNNER;
        else process.env.WHMM_ASSET_HOST_RUNNER = previous;
      }
    } finally {
      spy.mockRestore();
    }
  });
});
