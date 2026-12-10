// S19-0: contract of `openInAssetEditor` (the real handler of `registerIpcMainListeners`) against a fake AssetEditor
// pipe, driven by test/fixtures/assetEditorOpenCases.json. The same table is the oracle for the Rust port (S19-1) and
// the adapter tests (S19-2). Windows only (the pipe is a Windows named pipe); off Windows only the mode and platform
// cases run. Never touches the real `TheAssetEditor.Ipc` pipe: the test-only override sets a unique name.
import { EventEmitter } from "node:events";
import * as fs from "node:fs";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { loadFresh, type DriverState, type Loaded } from "./helpers/visualsSessionDriver";
import fixture from "./fixtures/assetEditorOpenCases.json";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
}));
const fake = vi.hoisted(() => ({
  command: undefined as unknown as Mock<(name: string, argsJson: string, requestId: string | null) => Promise<string>>,
  running: undefined as unknown as Mock<(imageName: string) => Promise<boolean | undefined>>,
  /** Set by the busy case: replaces `net.connect`. */
  netConnect: undefined as undefined | (() => unknown),
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : `${state.userData}/${name}`),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: { handle: () => undefined, registerSchemesAsPrivileged: () => undefined },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});
vi.unmock("../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});
vi.mock("../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/main")>();
  return {
    ...actual,
    getMainBackend: () => ({
      command: fake.command,
      commandWithBuffers: async () => ({ json: "{}", buffers: [] }),
      commandNames: () => [],
      cancel: () => undefined,
    }),
  };
});
vi.mock("../src/utility/gameProcess", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/utility/gameProcess")>();
  return { ...actual, isWindowsProcessRunning: (imageName: string) => fake.running(imageName) };
});
// Only the busy case replaces `connect`; everything else is the real `node:net`.
vi.mock("node:net", async (importOriginal) => {
  const actual = await importOriginal<typeof import("node:net")>();
  const connect = (...args: unknown[]) =>
    fake.netConnect ? fake.netConnect() : (actual.connect as (...a: unknown[]) => unknown)(...args);
  return { ...actual, connect, default: { ...actual, connect } };
});

interface Write {
  data: string;
  delayMs: number;
}
interface Server {
  kind: "none" | "busy" | "silent" | "reply";
  writes?: Write[];
  close?: boolean;
}
interface Case {
  id: string;
  mode: string;
  platform: string;
  resolve: unknown;
  server: Server;
  processRunning: boolean | null;
  expected: { success: boolean; error?: string } & Record<string, unknown>;
  expectedMatch: "exact" | "prefix";
  everywhere: boolean;
  timeouts?: { connectMs: number; responseMs: number };
  pipeSuffix?: string;
  requestLine: string | null;
}
const cases = fixture.cases as unknown as Case[];
const isWindows = process.platform === "win32";
const ROOT = path.join(os.tmpdir(), "s19-0", `ae-${process.pid}`);
const realPlatform = process.platform;

const startServer = async (pipePath: string, server: Server) => {
  const received = { requestLine: null as string | null };
  const sockets = new Set<net.Socket>();
  const instance = net.createServer((socket) => {
    sockets.add(socket);
    socket.setEncoding("utf8");
    socket.on("error", () => undefined);
    socket.on("close", () => sockets.delete(socket));
    let buffer = "";
    socket.on("data", (chunk: string) => {
      if (received.requestLine !== null) return;
      buffer += chunk;
      const newline = buffer.indexOf("\n");
      if (newline === -1) return;
      received.requestLine = buffer.slice(0, newline + 1);
      void (async () => {
        for (const write of server.writes ?? []) {
          if (write.delayMs) await new Promise((resolve) => setTimeout(resolve, write.delayMs));
          if (!socket.destroyed) socket.write(write.data);
        }
        if (server.kind === "reply" && server.close !== false) socket.end();
      })();
    });
  });
  await new Promise<void>((resolve, reject) => {
    instance.once("error", reject);
    instance.listen(pipePath, resolve);
  });
  return {
    received,
    stop: async () => {
      for (const socket of sockets) socket.destroy();
      await new Promise<void>((resolve) => instance.close(() => resolve()));
    },
  };
};

const withPipe = (value: unknown, pipePath: string): unknown =>
  typeof value === "string"
    ? value.replaceAll("{pipe}", pipePath)
    : Array.isArray(value)
      ? value.map((item) => withPipe(item, pipePath))
      : value && typeof value === "object"
        ? Object.fromEntries(Object.entries(value).map(([key, item]) => [key, withPipe(item, pipePath)]))
        : value;

let loaded: Loaded;
let overrides: { pipePath?: string; connectionTimeoutMs?: number; responseTimeoutMs?: number };
let counter = 0;

beforeAll(async () => {
  fs.mkdirSync(ROOT, { recursive: true });
  fake.command = vi.fn(async () => "{}");
  fake.running = vi.fn(async () => undefined);
  loaded = await loadFresh(state as DriverState, {
    userData: ROOT,
    allVanillaPackNames: ["db.pack"],
    dataFolder: path.join(ROOT, "data"),
    skipSchema: true,
  });
  // Same module instance as the handler (no module reset since `loadFresh`).
  overrides = (await import("../src/ipcMainListeners")).assetEditorIpcTestOverrides;
}, 60_000);

afterAll(() => {
  Object.defineProperty(process, "platform", { value: realPlatform });
  fs.rmSync(ROOT, { recursive: true, force: true });
});

beforeEach(() => {
  fake.netConnect = undefined;
  Object.defineProperty(process, "platform", { value: realPlatform });
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

describe("openInAssetEditor contract", () => {
  it("has the fixture's case ids unique and every pipe case Windows only", () => {
    expect(new Set(cases.map((c) => c.id)).size).toBe(cases.length);
    expect(cases.filter((c) => c.everywhere).map((c) => c.id)).toEqual(["mode_invalid", "platform_not_windows"]);
  });

  it.each(cases)("$id", { timeout: 20_000 }, async (testCase) => {
    if (!testCase.everywhere && !isWindows) return; // the pipe is a Windows named pipe
    const pipePath = `\\\\.\\pipe\\whmm-s19-${process.pid}-${Math.random().toString(36).slice(2)}-${counter++}`;
    const clientPipePath = testCase.pipeSuffix ? `${pipePath}${testCase.pipeSuffix}` : pipePath;
    expect(clientPipePath.startsWith("\\\\.\\pipe\\whmm-s19-")).toBe(true);
    overrides.pipePath = clientPipePath;
    overrides.connectionTimeoutMs = testCase.timeouts?.connectMs ?? 2000;
    overrides.responseTimeoutMs = testCase.timeouts?.responseMs ?? 1500;
    fake.command = vi.fn(async (name: string) => {
      if (testCase.resolve === "throw") throw new Error("resolve boom");
      return JSON.stringify(testCase.resolve);
    });
    fake.running = vi.fn(async () => (testCase.processRunning === null ? undefined : testCase.processRunning));
    Object.defineProperty(process, "platform", { value: testCase.platform });

    let server: Awaited<ReturnType<typeof startServer>> | undefined;
    let connectCalls = 0;
    if (testCase.server.kind === "busy") {
      fake.netConnect = () => {
        connectCalls++;
        return Object.assign(new EventEmitter(), {
          setEncoding: () => undefined,
          write: () => true,
          end: () => undefined,
          destroy: () => undefined,
        });
      };
    } else if (testCase.server.kind !== "none") {
      server = await startServer(pipePath, testCase.server);
    }
    try {
      const { sessionId, packInternalPath, preferredPackPath } = fixture.session;
      const result = await loaded.call(
        "openInAssetEditor",
        sessionId,
        packInternalPath,
        testCase.mode,
        preferredPackPath,
      );
      const expected = withPipe(testCase.expected, clientPipePath) as Case["expected"];
      if (testCase.expectedMatch === "prefix") {
        expect(result.error.startsWith(expected.error as string)).toBe(true);
        expect(result.error.length).toBeGreaterThan((expected.error as string).length);
        expect({ ...result, error: expected.error }).toEqual(expected);
      } else {
        expect(result).toEqual(expected);
      }
      if (server) expect(server.received.requestLine).toBe(testCase.requestLine);
      if (testCase.server.kind === "busy") expect(connectCalls).toBe(1);
      if (testCase.requestLine === null && testCase.server.kind === "none") {
        // ENOENT cases ask for the process exactly once; every other case never asks.
        const enoent = testCase.id.startsWith("no_server");
        expect(fake.running).toHaveBeenCalledTimes(enoent ? 1 : 0);
        if (enoent) expect(fake.running).toHaveBeenCalledWith("AssetEditor.exe");
      } else {
        expect(fake.running).not.toHaveBeenCalled();
      }
    } finally {
      await server?.stop();
      fake.netConnect = undefined;
    }
  });
});
