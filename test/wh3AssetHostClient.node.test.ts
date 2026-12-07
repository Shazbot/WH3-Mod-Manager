import { Duplex, PassThrough } from "node:stream";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Wh3AssetHostClient, wh3AssetHostPipePath } from "../src/wh3AssetHostClient";
import { Wh3AssetHostFrameDecoder, encodeWh3AssetHostFrame } from "../src/wh3AssetHostProtocol";
import {
  clientScenarios,
  type ClientScenarioDriver,
  type HostRequest,
  type ScenarioClientOptions,
  type ScenarioHost,
  type SessionFailure,
} from "./wh3AssetHostClientScenarios";

// Captured before any fake timers are installed, so `settle()` keeps working on a fake clock.
const realSetImmediate = globalThis.setImmediate;

const createMockChild = () => {
  const stderr = new PassThrough();
  const listeners = new Map<string, ((...args: unknown[]) => void)[]>();
  const child = {
    stderr,
    exitCode: null as number | null,
    kill: vi.fn(() => true),
    once(event: string, listener: (...args: unknown[]) => void) {
      const list = listeners.get(event) ?? [];
      list.push(listener);
      listeners.set(event, list);
      return child;
    },
    emit(event: string, ...args: unknown[]) {
      for (const listener of listeners.get(event) ?? []) listener(...args);
    },
  };
  return child;
};

class MemoryDuplex extends Duplex {
  peer: MemoryDuplex | null = null;

  _read() {}

  _write(chunk: Buffer, _encoding: BufferEncoding, callback: (error?: Error | null) => void) {
    this.peer?.push(Buffer.from(chunk));
    callback();
  }

  _final(callback: (error?: Error | null) => void) {
    this.peer?.push(null);
    callback();
  }

  _destroy(error: Error | null, callback: (error?: Error | null) => void) {
    this.peer?.push(null);
    callback(error);
  }
}

const createDuplexPair = () => {
  const client = new MemoryDuplex();
  const server = new MemoryDuplex();
  client.peer = server;
  server.peer = client;
  return { client, server };
};

const installServerResponder = (server: Duplex, handle: (request: any) => any) => {
  const decoder = new Wh3AssetHostFrameDecoder();
  server.on("data", (chunk) => {
    for (const request of decoder.push(chunk)) {
      const response = handle(request as any);
      if (response !== undefined) server.write(encodeWh3AssetHostFrame(response));
    }
  });
};

const createNodeDriver = (): ClientScenarioDriver => {
  const clients: Wh3AssetHostClient[] = [];
  let fakeTimersInstalled = false;

  return {
    name: "node client",

    createClient(options: ScenarioClientOptions = {}) {
      if (options.fakeTimers && !fakeTimersInstalled) {
        vi.useFakeTimers();
        fakeTimersInstalled = true;
      }

      const child = createMockChild();
      const { client: clientSide, server } = createDuplexPair();
      const spawnProcess = vi.fn((_executablePath: string, _args: readonly string[]) => child as never);
      const connectPipe = vi.fn(async (_pipePath: string) => {
        if (options.pipe === "unavailable") throw new Error("ENOENT");
        return clientSide;
      });
      const client = new Wh3AssetHostClient({
        executablePath: options.executablePath ?? "host.exe",
        pipeName: options.pipeName,
        parentProcessId: options.parentProcessId,
        requestTimeoutMs: options.requestTimeoutMs,
        onDecisionRequest: options.onDecisionRequest,
        connectTimeoutMs: 100,
        connectRetryDelayMs: 1,
        spawnProcess,
        connectPipe,
      });
      clients.push(client);

      const frames: any[] = [];
      const waiters: Array<{ matches: (frame: any) => boolean; resolve: (frame: any) => void }> = [];
      const decoder = new Wh3AssetHostFrameDecoder();
      server.on("data", (chunk) => {
        for (const frame of decoder.push(chunk)) {
          const waiterIndex = waiters.findIndex((waiter) => waiter.matches(frame));
          if (waiterIndex >= 0) waiters.splice(waiterIndex, 1)[0].resolve(frame);
          else frames.push(frame);
        }
      });
      const takeFrame = (matches: (frame: any) => boolean) =>
        new Promise<any>((resolve) => {
          const index = frames.findIndex(matches);
          if (index >= 0) resolve(frames.splice(index, 1)[0]);
          else waiters.push({ matches, resolve });
        });
      const toHostRequest = (frame: any): HostRequest => {
        const { protocolVersion, requestId, command, ...fields } = frame;
        expect(protocolVersion).toBe(1);
        return { command, requestId, fields };
      };
      const settle = async () => {
        await new Promise<void>((resolve) => realSetImmediate(resolve));
        await new Promise<void>((resolve) => realSetImmediate(resolve));
      };

      const host: ScenarioHost = {
        startArguments() {
          const call = spawnProcess.mock.calls[0];
          if (!call) return null;
          const [executablePath, args] = call;
          expect(args.slice(0, 2)).toEqual(["serve", "--pipe"]);
          expect(args[3]).toBe("--parent-pid");
          return { executablePath, pipeName: args[2], parentProcessId: Number(args[4]) };
        },
        async nextRequest() {
          return toHostRequest(await takeFrame((frame) => frame.command !== "decisionResponse"));
        },
        reply(response) {
          server.write(encodeWh3AssetHostFrame(response));
        },
        async decide(decisionRequest) {
          const response = takeFrame((frame) => frame.command === "decisionResponse");
          server.write(encodeWh3AssetHostFrame(decisionRequest));
          return toHostRequest(await response);
        },
        async failSession(failure: SessionFailure) {
          if (failure.kind === "Disconnected") {
            clientSide.emit("close");
          } else if (failure.kind === "ProcessExited") {
            if (failure.stderr) {
              child.stderr.write(failure.stderr);
              await settle();
            }
            child.emit("exit", failure.code, null);
          } else {
            clientSide.emit("data", Buffer.alloc(4));
          }
          await settle();
        },
        async advanceTime(milliseconds) {
          await vi.advanceTimersByTimeAsync(milliseconds);
        },
        killRequested: () => child.kill.mock.calls.length > 0,
        settle,
      };
      return { client, host };
    },

    cleanup() {
      for (const client of clients.splice(0)) client.dispose();
      if (fakeTimersInstalled) vi.useRealTimers();
      fakeTimersInstalled = false;
    },
  };
};

const nodeDriver = createNodeDriver();

describe("WH3AssetHostClient scenarios (node client)", () => {
  afterEach(() => nodeDriver.cleanup());

  for (const scenario of clientScenarios) {
    it(scenario.name, () => scenario.run(nodeDriver));
  }
});

describe("WH3AssetHostClient (node client only)", () => {
  it("builds the expected Windows named-pipe path", () => {
    expect(wh3AssetHostPipePath("wh3mm-test")).toBe("\\\\.\\pipe\\wh3mm-test");
  });

  it("spawns serve mode, retries the pipe, and performs hello", async () => {
    const child = createMockChild();
    const { client, server } = createDuplexPair();
    const spawnProcess = vi.fn(() => child as never);
    const connectPipe = vi.fn().mockRejectedValueOnce(new Error("ENOENT")).mockResolvedValueOnce(client);
    installServerResponder(server, (request) => ({
      protocolVersion: 1,
      requestId: request.requestId,
      success: true,
      command: request.command,
      result: {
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
      },
      error: null,
    }));

    const assetHost = new Wh3AssetHostClient({
      executablePath: "C:\\test\\WH3AssetHost.exe",
      pipeName: "wh3mm-test",
      parentProcessId: 4321,
      connectTimeoutMs: 100,
      connectRetryDelayMs: 1,
      spawnProcess,
      connectPipe,
    });

    await assetHost.start();
    expect(spawnProcess).toHaveBeenCalledWith("C:\\test\\WH3AssetHost.exe", [
      "serve",
      "--pipe",
      "wh3mm-test",
      "--parent-pid",
      "4321",
    ]);
    expect(connectPipe).toHaveBeenCalledWith("\\\\.\\pipe\\wh3mm-test");
    expect(await assetHost.hello()).toMatchObject({ hostVersion: "test-host", protocolVersion: 1 });
    assetHost.dispose();
    expect(child.kill).toHaveBeenCalled();
  });

  it("keeps the child's stderr in capturedStderr when the host exits during start", async () => {
    const child = createMockChild();
    const connectPipe = vi.fn(async () => {
      throw new Error("ENOENT");
    });
    const assetHost = new Wh3AssetHostClient({
      executablePath: "host.exe",
      connectTimeoutMs: 100,
      connectRetryDelayMs: 1,
      spawnProcess: () => child as never,
      connectPipe,
    });

    const startup = assetHost.start();
    child.stderr.write("fatal startup error");
    child.emit("exit", 3, null);
    await expect(startup).rejects.toMatchObject({ code: "ProcessExited" });
    expect(assetHost.capturedStderr).toContain("fatal startup error");
  });

  it("does not record the host's expected exit after shutdown as stderr", async () => {
    const child = createMockChild();
    const { client, server } = createDuplexPair();
    installServerResponder(server, (request) => ({
      protocolVersion: 1,
      requestId: request.requestId,
      success: true,
      command: request.command,
      result: { shuttingDown: true },
      error: null,
    }));

    const assetHost = new Wh3AssetHostClient({
      executablePath: "host.exe",
      spawnProcess: () => child as never,
      connectPipe: async () => client,
    });
    await assetHost.start();
    await assetHost.shutdown();
    child.emit("exit", 0, null);

    expect(assetHost.isConnected).toBe(false);
    expect(assetHost.capturedStderr).toBe("");
  });
});
