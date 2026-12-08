import { afterEach, describe, expect, it, vi } from "vitest";

import type {
  AssetHostServeDecideArgs,
  AssetHostServeExit,
  AssetHostServeRequestArgs,
  AssetHostServeStartArgs,
} from "../src/backend/bindings";
import { Wh3AssetHostClient, createWh3AssetHostClient } from "../src/wh3AssetHostClient";
import { Wh3AssetHostClientError } from "../src/wh3AssetHostClientCore";
import {
  Wh3AssetHostNativeClient,
  wh3AssetHostClientNative,
  type Wh3AssetHostClientNativeCommands,
} from "../src/wh3AssetHostClientNative";
import { Wh3AssetHostProtocolError } from "../src/wh3AssetHostProtocol";
import {
  clientScenarios,
  type ClientScenarioDriver,
  type HostRequest,
  type ScenarioClientOptions,
  type ScenarioHost,
  type SessionFailure,
} from "./wh3AssetHostClientScenarios";

vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: { removeHandler: () => undefined, handle: () => undefined },
}));

const loader = vi.hoisted(() => ({ addon: false }));
vi.mock("../src/native/loader", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/native/loader")>();
  return { ...actual, getNativeBinding: () => (loader.addon ? ({} as never) : undefined) };
});

// Captured before any fake timers are installed, so `settle()` keeps working on a fake clock.
const realSetImmediate = globalThis.setImmediate;

type Frame = { command: string; requestId: string; fields: Record<string, unknown> };
type CommandFailure = { code: string; message: string };

/** What the addon rejects with: the JSON of the command error as the message. */
const addonError = ({ code, message }: CommandFailure) => new Error(JSON.stringify({ code, message }));

const unitsToText = (units: number[]) => String.fromCharCode(...units);
const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/**
 * A fake of the five `asset_host_serve_*` bindings that behaves like the Rust session: it numbers the requests,
 * correlates raw responses by `requestId`, times requests out, validates what the host sends and ends the session
 * with a code and message. It speaks raw JSON like the real commands do.
 */
class FakeServeBackend {
  readonly startCalls: Array<{ args: AssetHostServeStartArgs; requestId: string | undefined }> = [];
  readonly requestCalls: AssetHostServeRequestArgs[] = [];
  readonly decideCalls: AssetHostServeDecideArgs[] = [];
  /** The order in which dispose reached the backend: "kill:<pid>" and "cancel:<id>". */
  readonly effects: string[] = [];
  readonly pid = 4242;
  /** False models a host that never exits after its shutdown reply. */
  endOnShutdown = true;

  private readonly listeners = new Set<(name: string, payloadJson: string) => void>();
  private sessionId: string | null = null;
  private connected = false;
  private ended = false;
  private nextId = 1;
  private startSettle: { resolve: (exit: AssetHostServeExit) => void; reject: (error: Error) => void } | null = null;
  private readonly pending = new Map<
    string,
    {
      command: string;
      resolve: (value: { responseJson: string }) => void;
      reject: (error: Error) => void;
      timer: NodeJS.Timeout;
    }
  >();
  private readonly frames: Frame[] = [];
  private readonly waiters: Array<{ matches: (frame: Frame) => boolean; resolve: (frame: Frame) => void }> = [];

  constructor(private readonly pipe: "available" | "unavailable") {}

  readonly commands: Wh3AssetHostClientNativeCommands = {
    assetHostServeStart: (args, requestId) => {
      this.startCalls.push({ args, requestId });
      this.sessionId = requestId ?? null;
      return new Promise<AssetHostServeExit>((resolve, reject) => {
        this.startSettle = { resolve, reject };
        if (this.pipe === "available") {
          void Promise.resolve().then(() => {
            if (this.ended) return;
            this.connected = true;
            this.emit("asset_host_serve_connected", { requestId, pid: this.pid, pipeName: args.pipeName });
          });
        }
      });
    },
    assetHostServeRequest: (args) => {
      this.requestCalls.push(args);
      if (args.sessionId !== this.sessionId || !this.connected || this.ended) {
        return Promise.reject(addonError({ code: "NotConnected", message: "WH3AssetHost is not connected." }));
      }
      const fields = JSON.parse(args.fieldsJson) as Record<string, unknown>;
      const requestId = String(this.nextId++);
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => {
          this.pending.delete(requestId);
          reject(
            addonError({
              code: "RequestTimeout",
              message: `WH3AssetHost '${args.command}' request '${requestId}' timed out after ${args.timeoutMs} ms.`,
            }),
          );
        }, args.timeoutMs);
        this.pending.set(requestId, { command: args.command, resolve, reject, timer });
        this.offer({ command: args.command, requestId, fields });
      });
    },
    assetHostServeDecide: (args) => {
      this.decideCalls.push(args);
      this.offer({
        command: "decisionResponse",
        requestId: args.decisionRequestId,
        fields: { success: true, action: args.action },
      });
      return Promise.resolve({});
    },
    subscribe: (listener) => {
      this.listeners.add(listener);
      return () => {
        this.listeners.delete(listener);
      };
    },
    cancel: (requestId) => {
      this.effects.push(`cancel:${requestId}`);
      if (requestId !== this.sessionId) return;
      this.end(
        { code: "CANCELLED", message: "cancelled" },
        { code: "Disposed", message: "WH3AssetHost client was disposed." },
      );
    },
    killProcess: (pid) => {
      this.effects.push(`kill:${pid}`);
    },
  };

  private emit(name: string, payload: unknown) {
    for (const listener of [...this.listeners]) listener(name, JSON.stringify(payload));
  }

  private offer(frame: Frame) {
    const index = this.waiters.findIndex((waiter) => waiter.matches(frame));
    if (index >= 0) this.waiters.splice(index, 1)[0].resolve(frame);
    else this.frames.push(frame);
  }

  takeFrame(matches: (frame: Frame) => boolean) {
    return new Promise<Frame>((resolve) => {
      const index = this.frames.findIndex(matches);
      if (index >= 0) resolve(this.frames.splice(index, 1)[0]);
      else this.waiters.push({ matches, resolve });
    });
  }

  /** Ends the session: every pending request fails with `pendingError`, the start command with `startError`. */
  end(
    startError: CommandFailure | null,
    pendingError: CommandFailure = startError ?? { code: "Disposed", message: "" },
  ) {
    if (this.ended) return;
    this.ended = true;
    this.connected = false;
    for (const [id, pending] of this.pending) {
      this.pending.delete(id);
      clearTimeout(pending.timer);
      pending.reject(addonError(pendingError));
    }
    if (startError) this.startSettle?.reject(addonError(startError));
    else this.startSettle?.resolve({ exitCode: 0, signal: null });
  }

  /** Fails one request with a command error and leaves the session up. */
  failRequest(requestId: string, failure: CommandFailure) {
    const pending = this.pending.get(requestId);
    if (!pending) return;
    this.pending.delete(requestId);
    clearTimeout(pending.timer);
    pending.reject(addonError(failure));
  }

  /** The host sent `message`: what `handle_payload` of the Rust session does with it. */
  receive(message: unknown) {
    if (this.ended) return;
    if (!isObject(message)) {
      this.end({ code: "MalformedResponse", message: "WH3AssetHost response was not an object." });
      return;
    }
    if (message.command === "decisionRequest") {
      const valid =
        message.protocolVersion === 1 &&
        typeof message.requestId === "string" &&
        message.requestId !== "" &&
        message.decisionType === "missingSkeleton" &&
        typeof message.skeletonName === "string";
      if (!valid) {
        this.end({ code: "MalformedDecisionRequest", message: "WH3AssetHost decision request was malformed." });
        return;
      }
      this.emit("asset_host_serve_decision", { requestId: this.sessionId, decisionJson: JSON.stringify(message) });
      return;
    }
    const { protocolVersion, requestId, success } = message;
    if (typeof protocolVersion !== "number" || typeof requestId !== "string" || typeof success !== "boolean") {
      this.end({ code: "MalformedResponse", message: "WH3AssetHost response was missing envelope fields." });
      return;
    }
    const pending = this.pending.get(requestId);
    if (!pending) return;
    this.pending.delete(requestId);
    clearTimeout(pending.timer);
    if (protocolVersion !== 1) {
      pending.reject(
        addonError({
          code: "ProtocolVersionMismatch",
          message: `WH3AssetHost response used protocol version ${protocolVersion}; expected 1.`,
        }),
      );
      return;
    }
    pending.resolve({ responseJson: JSON.stringify(message) });
    if (pending.command === "shutdown" && this.endOnShutdown) {
      // Rust: the other pending requests fail with `Shutdown`, the writer closes and the host exits by itself.
      this.end(null, { code: "Shutdown", message: "WH3AssetHost client shut down." });
    }
  }
}

const createNativeDriver = (): ClientScenarioDriver => {
  const clients: Wh3AssetHostNativeClient[] = [];
  let fakeTimersInstalled = false;

  return {
    name: "native adapter",

    createClient(options: ScenarioClientOptions = {}) {
      if (options.fakeTimers && !fakeTimersInstalled) {
        vi.useFakeTimers();
        fakeTimersInstalled = true;
      }
      const backend = new FakeServeBackend(options.pipe ?? "available");
      vi.spyOn(wh3AssetHostClientNative, "commands").mockReturnValue(backend.commands);
      const client = new Wh3AssetHostNativeClient({
        executablePath: options.executablePath ?? "host.exe",
        pipeName: options.pipeName,
        parentProcessId: options.parentProcessId,
        requestTimeoutMs: options.requestTimeoutMs,
        onDecisionRequest: options.onDecisionRequest,
      });
      clients.push(client);

      const settle = async () => {
        await new Promise<void>((resolve) => realSetImmediate(resolve));
        await new Promise<void>((resolve) => realSetImmediate(resolve));
      };
      const toHostRequest = (frame: Frame): HostRequest => ({
        command: frame.command,
        requestId: frame.requestId,
        fields: frame.fields,
      });

      const host: ScenarioHost = {
        startArguments() {
          const call = backend.startCalls[0];
          if (!call) return null;
          return {
            executablePath: unitsToText(call.args.executableUnits),
            pipeName: call.args.pipeName,
            parentProcessId: call.args.parentPid,
          };
        },
        async nextRequest() {
          return toHostRequest(await backend.takeFrame((frame) => frame.command !== "decisionResponse"));
        },
        reply(response) {
          backend.receive(response);
        },
        async decide(decisionRequest) {
          const response = backend.takeFrame((frame) => frame.command === "decisionResponse");
          backend.receive(decisionRequest);
          return toHostRequest(await response);
        },
        async failSession(failure: SessionFailure) {
          if (failure.kind === "Disconnected") {
            backend.end({ code: "Disconnected", message: "WH3AssetHost pipe closed." });
          } else if (failure.kind === "ProcessExited") {
            const stderr = (failure.stderr ?? "").trim();
            backend.end({
              code: "ProcessExited",
              message: `WH3AssetHost exited unexpectedly (code ${failure.code}, signal none).${stderr ? `\n${stderr}` : ""}`,
            });
          } else {
            backend.end({ code: "EmptyFrame", message: "A frame payload must contain at least one byte." });
          }
          await settle();
        },
        async advanceTime(milliseconds) {
          await vi.advanceTimersByTimeAsync(milliseconds);
        },
        killRequested: () => backend.effects.some((effect) => effect.startsWith("kill:")),
        settle,
      };
      return { client, host };
    },

    cleanup() {
      for (const client of clients.splice(0)) client.dispose();
      if (fakeTimersInstalled) vi.useRealTimers();
      fakeTimersInstalled = false;
      vi.restoreAllMocks();
    },
  };
};

const nativeDriver = createNativeDriver();

describe("WH3AssetHostClient scenarios (native adapter)", () => {
  afterEach(() => nativeDriver.cleanup());

  for (const scenario of clientScenarios) {
    it(scenario.name, () => scenario.run(nativeDriver));
  }
});

const HELLO = {
  hostVersion: "test-host",
  protocolVersion: 1,
  capabilities: [
    "hello",
    "initialize",
    "getAnimationCatalog",
    "exportModel",
    "exportModelBatch",
    "exportAnimations",
    "exportPaintedVariant",
    "paintedVariantRgba",
    "paintedVariantSourceOverride",
    "missingSkeletonDecision",
    "shutdown",
  ],
  maxFrameBytes: 8 * 1024 * 1024,
};

describe("WH3AssetHostNativeClient (adapter only)", () => {
  afterEach(() => vi.restoreAllMocks());

  const connect = async (pipe: "available" | "unavailable" = "available") => {
    const backend = new FakeServeBackend(pipe);
    vi.spyOn(wh3AssetHostClientNative, "commands").mockReturnValue(backend.commands);
    const client = new Wh3AssetHostNativeClient({ executablePath: "C:\\h\\WH3AssetHost.exe" });
    await client.start();
    return { backend, client };
  };

  it("reaches the backend: start, hello and a painted variant request carry today's defaults", async () => {
    const { backend, client } = await connect();
    expect(backend.startCalls).toHaveLength(1);
    const [{ args, requestId }] = backend.startCalls;
    expect(requestId).toMatch(/^asset-host-serve-\d+$/);
    expect(unitsToText(args.executableUnits)).toBe("C:\\h\\WH3AssetHost.exe");
    expect(args.pipeName).toMatch(/^wh3mm-asset-host-\d+-[0-9a-f-]{36}$/);
    expect(args).toMatchObject({ parentPid: process.pid, connectTimeoutMs: 5000, connectRetryDelayMs: 50 });

    const hello = client.hello();
    const helloFrame = await backend.takeFrame((frame) => frame.command === "hello");
    backend.receive({
      protocolVersion: 1,
      requestId: helloFrame.requestId,
      success: true,
      command: "hello",
      result: HELLO,
    });
    await hello;
    expect(backend.requestCalls[0]).toEqual({
      sessionId: requestId,
      command: "hello",
      fieldsJson: "{}",
      timeoutMs: 120_000,
    });

    void client
      .exportPaintedVariant({ assetPath: "a", outputDirectory: "o", variantName: "v", textures: [] })
      .catch(() => undefined);
    expect(backend.requestCalls[1]).toMatchObject({ command: "exportPaintedVariant", timeoutMs: 600_000 });
    client.dispose();
  });

  it("dispose goes not-connected, kills the pid, then cancels the session, once", async () => {
    const { backend, client } = await connect();
    const sessionId = backend.startCalls[0].requestId;
    client.dispose();
    expect(client.isConnected).toBe(false);
    expect(backend.effects).toEqual([`kill:${backend.pid}`, `cancel:${sessionId}`]);
    client.dispose();
    expect(backend.effects).toHaveLength(2);
  });

  it("shutdown returns after 5 s and kills and cancels when the host never exits after its reply", async () => {
    vi.useFakeTimers();
    try {
      const { backend, client } = await connect();
      backend.endOnShutdown = false;
      const sessionId = backend.startCalls[0].requestId;
      const done = vi.fn();
      const shutdown = client.shutdown().then(done);
      const frame = await backend.takeFrame((f) => f.command === "shutdown");
      backend.receive({
        protocolVersion: 1,
        requestId: frame.requestId,
        success: true,
        command: "shutdown",
        result: {},
      });
      await vi.advanceTimersByTimeAsync(4900);
      expect(done).not.toHaveBeenCalled();
      expect(backend.effects).toEqual([]);
      await vi.advanceTimersByTimeAsync(200);
      await shutdown;
      expect(backend.effects).toEqual([`kill:${backend.pid}`, `cancel:${sessionId}`]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("rejects a start that was disposed before it connected with Disposed", async () => {
    const backend = new FakeServeBackend("unavailable");
    vi.spyOn(wh3AssetHostClientNative, "commands").mockReturnValue(backend.commands);
    const client = new Wh3AssetHostNativeClient({ executablePath: "host.exe" });
    const start = client.start();
    client.dispose();
    await expect(start).rejects.toMatchObject({ name: "Wh3AssetHostClientError", code: "Disposed" });
    expect(backend.effects).toEqual([`cancel:${backend.startCalls[0].requestId}`]);
  });

  it("rebuilds the client error classes from the command error, message unchanged", async () => {
    const { backend, client } = await connect();
    const outcomes = [
      ["ProcessError", "WH3AssetHost failed to start or run.", Wh3AssetHostClientError],
      ["ConnectionFailed", "Unable to connect to WH3AssetHost pipe '\\\\.\\pipe\\x'. boom", Wh3AssetHostClientError],
      ["INVALID_ARGS", "fieldsJson is not valid JSON: x", Wh3AssetHostClientError],
      ["EmptyFrame", "A frame payload must contain at least one byte.", Wh3AssetHostProtocolError],
      ["FrameTooLarge", "too large", Wh3AssetHostProtocolError],
      ["TruncatedFrame", "cut", Wh3AssetHostProtocolError],
      ["InvalidUtf8", "bad utf8", Wh3AssetHostProtocolError],
      ["MalformedJson", "bad json", Wh3AssetHostProtocolError],
    ] as const;
    for (const [code, message, errorClass] of outcomes) {
      const call = client.getAnimationCatalog("a").catch((error: unknown) => error);
      const frame = await backend.takeFrame((candidate) => candidate.command === "getAnimationCatalog");
      expect(frame.fields).toEqual({ assetPath: "a" });
      backend.failRequest(frame.requestId, { code, message });
      const error = await call;
      expect(error).toBeInstanceOf(errorClass);
      expect(error).toMatchObject({ code, message });
    }
    client.dispose();
  });

  it("reports a CANCELLED it did not ask for as itself, then NotConnected", async () => {
    const { backend, client } = await connect();
    const call = client.hello().catch((error: unknown) => error);
    await backend.takeFrame((frame) => frame.command === "hello");
    backend.end({ code: "CANCELLED", message: "cancelled" });
    expect(await call).toMatchObject({ code: "CANCELLED" });
    await new Promise<void>((resolve) => realSetImmediate(resolve));
    expect(client.isConnected).toBe(false);
    await expect(client.hello()).rejects.toMatchObject({ code: "NotConnected" });
  });
});

describe("createWh3AssetHostClient", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    loader.addon = false;
    delete process.env.WHMM_ASSET_HOST_RUNNER;
  });

  const options = { executablePath: "host.exe", connectTimeoutMs: 20, connectRetryDelayMs: 1 };

  /** True when `start()` reached the backend. */
  const startsNative = async (client: ReturnType<typeof createWh3AssetHostClient>) => {
    const backend = new FakeServeBackend("available");
    const spy = vi.spyOn(wh3AssetHostClientNative, "commands").mockReturnValue(backend.commands);
    await client.start();
    const reached = backend.startCalls.length === 1 && spy.mock.calls.length > 0;
    client.dispose();
    return reached;
  };

  it("is native with the addon loaded", async () => {
    loader.addon = true;
    const client = createWh3AssetHostClient(options);
    expect(client).not.toBeInstanceOf(Wh3AssetHostClient);
    expect(client.isConnected).toBe(false);
    await expect(client.hello()).rejects.toMatchObject({ code: "NotConnected" });
    expect(await startsNative(client)).toBe(true);
  });

  it("is the Node client with WHMM_ASSET_HOST_RUNNER=node", () => {
    loader.addon = true;
    process.env.WHMM_ASSET_HOST_RUNNER = "node";
    expect(createWh3AssetHostClient(options)).toBeInstanceOf(Wh3AssetHostClient);
  });

  it("is the Node client with the addon off", () => {
    loader.addon = false;
    expect(createWh3AssetHostClient(options)).toBeInstanceOf(Wh3AssetHostClient);
  });

  it("is the Node client when a Node-only override is injected", () => {
    loader.addon = true;
    expect(createWh3AssetHostClient({ ...options, spawnProcess: () => ({}) as never })).toBeInstanceOf(
      Wh3AssetHostClient,
    );
    expect(createWh3AssetHostClient({ ...options, connectPipe: async () => ({}) as never })).toBeInstanceOf(
      Wh3AssetHostClient,
    );
  });

  it("rejects bad options the way the Node client does", () => {
    loader.addon = true;
    expect(() => createWh3AssetHostClient({ ...options, executablePath: "" })).toThrow(
      "WH3AssetHost executablePath is required.",
    );
    expect(() => createWh3AssetHostClient({ ...options, parentProcessId: 0 })).toThrow(
      "WH3AssetHost parentProcessId must be a positive integer.",
    );
  });

  it("does not start when disposed before start, and never falls back to Node on a native error", async () => {
    loader.addon = true;
    const client = createWh3AssetHostClient(options);
    client.dispose();
    await expect(client.start()).rejects.toMatchObject({ code: "Disposed" });

    const failing = createWh3AssetHostClient(options);
    const backend = new FakeServeBackend("unavailable");
    vi.spyOn(wh3AssetHostClientNative, "commands").mockReturnValue(backend.commands);
    const start = failing.start().catch((error: unknown) => error);
    await vi.waitFor(() => expect(backend.startCalls).toHaveLength(1));
    backend.end({ code: "ProcessError", message: "WH3AssetHost failed to start or run." });
    expect(await start).toMatchObject({ code: "ProcessError", message: "WH3AssetHost failed to start or run." });
    expect(backend.startCalls).toHaveLength(1);
  });
});
