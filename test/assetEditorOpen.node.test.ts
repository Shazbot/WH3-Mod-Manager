// S19-2, T3c: `openInAssetEditor` is a one-line adapter over the Rust `app_open_in_asset_editor` command (the pipe client, the
// resolve and the ENOENT hint moved to Rust in S19-1; its fixture tests live there; the app method wraps `asset_editor_open`).
// Here the real handler of `registerIpcMainListeners` runs against a mocked backend command: it must call it with the
// handler's arguments and return the Rust result unchanged, for every case of test/fixtures/assetEditorOpenCases.json.
// Two real-addon smoke calls stop before the pipe (a bad mode, an unknown session). No call that could reach the real
// `TheAssetEditor.Ipc` pipe is ever made.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { loadFresh, type DriverState, type Loaded } from "./helpers/visualsSessionDriver";
import { getNativeBinding } from "../src/native/loader";
import fixture from "./fixtures/assetEditorOpenCases.json";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
}));
const fake = vi.hoisted(() => ({
  command: undefined as unknown as Mock<(name: string, argsJson: string, requestId: string | null) => Promise<string>>,
  /** The smoke tests use the real addon backend. */
  real: false,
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
    BrowserWindow: Object.assign(stub() as object, {
      getAllWindows: () => [],
      getFocusedWindow: () => null,
    }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: {
      handle: () => undefined,
      registerSchemesAsPrivileged: () => undefined,
    },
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
  const { createBackendCommands } = await import("../src/backend/client");
  const getMainBackend = () =>
    fake.real
      ? actual.getMainBackend()
      : {
          command: fake.command,
          commandWithBuffers: async () => ({ json: "{}", buffers: [] }),
          commandNames: () => [],
          cancel: () => undefined,
        };
  return {
    ...actual,
    getMainBackend,
    createMainCommands: () =>
      createBackendCommands(async (name, argsJson, requestId) =>
        getMainBackend().command(name, argsJson, requestId ?? null),
      ),
  };
});

interface Case {
  id: string;
  expected: Record<string, unknown>;
}
const cases = fixture.cases as unknown as Case[];
const ROOT = path.join(os.tmpdir(), "s19-2", `ae-${process.pid}`);
const native = getNativeBinding() !== undefined;
const { sessionId, packInternalPath, preferredPackPath } = fixture.session;

let loaded: Loaded;

beforeAll(async () => {
  fs.mkdirSync(ROOT, { recursive: true });
  fake.command = vi.fn(async () => "{}");
  loaded = await loadFresh(state as DriverState, {
    userData: ROOT,
    allVanillaPackNames: ["db.pack"],
    dataFolder: path.join(ROOT, "data"),
    skipSchema: true,
  });
}, 60_000);

afterAll(() => fs.rmSync(ROOT, { recursive: true, force: true }));

beforeEach(() => {
  fake.real = false;
  fake.command = vi.fn(async () => "{}");
});

describe("openInAssetEditor adapter", () => {
  it("has unique fixture case ids", () => {
    expect(new Set(cases.map((c) => c.id)).size).toBe(cases.length);
  });

  it.each(cases)("$id: forwards the arguments and returns the Rust result unchanged", async (testCase) => {
    fake.command = vi.fn(async () => JSON.stringify(testCase.expected));
    const result = await loaded.call("openInAssetEditor", sessionId, packInternalPath, "existing", preferredPackPath);
    expect(fake.command).toHaveBeenCalledTimes(1);
    const [name, argsJson, requestId] = fake.command.mock.calls[0];
    expect(name).toBe("app_open_in_asset_editor");
    expect(JSON.parse(argsJson)).toEqual({
      sessionId,
      packInternalPath,
      mode: "existing",
      preferredPackPath,
    });
    expect(requestId).toBeNull();
    expect(result).toEqual(testCase.expected);
  });

  it("passes an unknown mode through untouched (Rust refuses it) and omits an absent preferred pack", async () => {
    fake.command = vi.fn(async () => '{"success":false,"error":"Invalid AssetEditor open mode: bogus"}');
    const result = await loaded.call("openInAssetEditor", "s9", "wm_all", "bogus");
    expect(result).toEqual({
      success: false,
      error: "Invalid AssetEditor open mode: bogus",
    });
    expect(JSON.parse(fake.command.mock.calls[0][1])).toEqual({
      sessionId: "s9",
      packInternalPath: "wm_all",
      mode: "bogus",
    });
  });
});

// The real addon, stopping before the pipe: Rust checks the mode first, then the platform, then resolves the session.
describe.skipIf(!native)("openInAssetEditor through the real addon (stops before the pipe)", () => {
  it("refuses a bad mode", async () => {
    fake.real = true;
    expect(await loaded.call("openInAssetEditor", "whmm-s19-none", "wm_all", "bogus", undefined)).toEqual({
      success: false,
      error: "Invalid AssetEditor open mode: bogus",
    });
  });

  it.skipIf(process.platform !== "win32")("fails to resolve an unknown session", async () => {
    fake.real = true;
    expect(await loaded.call("openInAssetEditor", "whmm-s19-none", "wm_all", "new", undefined)).toEqual({
      success: false,
      error: "Visuals session expired or missing",
    });
  });
});

describe.skipIf(native)("openInAssetEditor without the addon", () => {
  it("rejects with the native addon error", async () => {
    fake.real = true;
    await expect(loaded.call("openInAssetEditor", "s1", "wm_all", "new", undefined)).rejects.toThrow(/native/i);
  });
});
