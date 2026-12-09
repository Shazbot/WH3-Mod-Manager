// S17-2a: the real Visuals handlers of `registerIpcMainListeners` over a recording fake backend. Fails when a handler
// stops calling the backend, checks the arguments the renderer's call turns into and the thin results (the game-switch reset is in
// test/config/gameSwitchIpc.node.test.ts). The same handlers run end to end over the real addon in visualsSessionTsGolden.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { beforeEach, describe, expect, it, vi, type Mock } from "vitest";
import { loadFresh, type DriverState } from "../helpers/visualsSessionDriver";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
}));
const fake = vi.hoisted(() => ({
  command: undefined as unknown as Mock<(name: string, argsJson: string, requestId: string | null) => Promise<string>>,
  commandWithBuffers: undefined as unknown as Mock<
    (name: string, argsJson: string, buffers: Uint8Array[], requestId: string | null) => Promise<{ json: string; buffers: Uint8Array[] }>
  >,
  unavailable: undefined as Error | undefined,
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
    protocol: {
      handle: (_scheme: string, fn: (request: { url: string }) => Promise<Response> | Response) => {
        state.protocolHandler = fn;
      },
      registerSchemesAsPrivileged: () => undefined,
    },
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});
vi.unmock("../../src/packsDataLoader");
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
// Every other main-process feature keeps its real backend; only the Visuals session commands are recorded.
vi.mock("../../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/backend/main")>();
  return {
    ...actual,
    getMainBackend: () => {
      if (fake.unavailable) throw fake.unavailable;
      return { command: fake.command, commandWithBuffers: fake.commandWithBuffers, commandNames: () => [], cancel: () => undefined };
    },
  };
});

const driverState = state as DriverState;
const ROOT = path.join(os.tmpdir(), "s17-2", `handlers-${process.pid}`);
const addonError = new Error("The Visuals session needs the WHMM native addon, which is unavailable: off.");

const load = async () => {
  fs.mkdirSync(ROOT, { recursive: true });
  return loadFresh(driverState, {
    userData: ROOT,
    allVanillaPackNames: ["db.pack"],
    dataFolder: path.join(ROOT, "data"),
    skipSchema: true,
  });
};
const names = () => fake.command.mock.calls.map(([name]) => name);
const argsOf = (name: string) => JSON.parse(fake.command.mock.calls.find(([n]) => n === name)![1]);

beforeEach(() => {
  fake.command = vi.fn(async (_name: string, _argsJson: string, _requestId: string | null) => "{}");
  fake.commandWithBuffers = vi.fn(async (..._args: [string, string, Uint8Array[], string | null]) => ({
    json: '{"found":false}',
    buffers: [] as Uint8Array[],
  }));
  fake.unavailable = undefined;
});

describe("the Visuals handlers call the backend", { timeout: 60_000 }, () => {
  it("search forwards the renderer's arguments and answers the backend's text", async () => {
    const text = '{"success":true,"total":1,"results":[{"path":"a","ext":"dds"}]}';
    fake.command.mockImplementation(async (name: string) =>
      name === "visuals_search" ? text : '{"success":true,"diagnostics":[]}',
    );
    const loaded = await load();
    expect(await loaded.call("searchVisualsFiles", "s1", "karl", 5, 10)).toEqual(JSON.parse(text));
    expect(argsOf("visuals_search")).toEqual({ sessionId: "s1", query: "karl", offset: 5, limit: 10 });
    await loaded.call("searchVisualsFiles", "s2", "x");
    expect(fake.command.mock.calls.filter(([n]) => n === "visuals_search")[1][1]).toBe(
      JSON.stringify({ sessionId: "s2", query: "x", offset: 0, limit: 1000 }),
    );
  });

  it("read, catalog and extract call visuals_read_vmd, visuals_vmd_catalog and visuals_extract", async () => {
    fake.command.mockImplementation(async (name: string) =>
      name === "visuals_read_vmd"
        ? '{"success":true,"text":"t","resolved":{"packPath":"p","fileName":"f"}}'
        : name === "visuals_vmd_catalog"
          ? '{"success":true,"catalog":{"slots":[]}}'
          : '{"success":true,"writtenCount":2,"skipped":[]}',
    );
    const loaded = await load();
    expect(await loaded.call("readVariantMeshDefinition", "s1", "wm_all")).toEqual({
      success: true,
      text: "t",
      resolved: { packPath: "p", fileName: "f" },
    });
    expect(argsOf("visuals_read_vmd")).toEqual({ sessionId: "s1", fileName: "wm_all" });
    expect(await loaded.call("getVisualsVariantMeshCatalog", "s1", "wm_all")).toEqual({
      success: true,
      catalog: { slots: [] },
    });
    expect(argsOf("visuals_vmd_catalog")).toEqual({ sessionId: "s1", assetPath: "wm_all" });
    expect(await loaded.call("extractVisualsFilesToDirectory", "s1", "out", ["a.dds"])).toEqual({
      success: true,
      writtenCount: 2,
      skipped: [],
    });
    expect(argsOf("visuals_extract")).toEqual({
      sessionId: "s1",
      outputDirectory: "out",
      filePaths: ["a.dds"],
      preserveFolders: true,
      excludeCommonTextures: false,
      recursive: false,
    });
    expect(names()).toEqual(["visuals_read_vmd", "visuals_vmd_catalog", "visuals_extract"]);
  });

  it.skipIf(process.platform !== "win32")("openInAssetEditor resolves through visuals_resolve", async () => {
    fake.command.mockResolvedValue('{"success":false,"error":"Visuals session expired or missing","requestedPath":""}');
    const loaded = await load();
    expect(await loaded.call("openInAssetEditor", "s1", "wm_all", "new", "pp")).toEqual({
      success: false,
      error: "Visuals session expired or missing",
    });
    expect(argsOf("visuals_resolve")).toEqual({
      sessionId: "s1",
      fileName: "wm_all",
      variantMeshDefinitionFallback: true,
      preferredPackPath: "pp",
    });
  });

  it("the hover protocol asks visuals_dds_preview and answers 404 for a miss, 200 with the bytes for a hit", async () => {
    const loaded = await load();
    const url = "whmm://visuals-dds/s1/a.dds?pack=pp";
    expect((await loaded.fetchProtocol(url)).status).toBe(404);
    const [name, argsJson] = fake.commandWithBuffers.mock.calls[0];
    expect([name, JSON.parse(argsJson)]).toEqual([
      "visuals_dds_preview",
      { sessionId: "s1", path: "a.dds", preferredPackPath: "pp" },
    ]);
    fake.commandWithBuffers.mockResolvedValue({ json: '{"found":true}', buffers: [new Uint8Array([1, 2, 3])] });
    const hit = await loaded.fetchProtocol(url);
    expect(hit.status).toBe(200);
    expect(hit.headers.get("cache-control")).toBe("public, max-age=31536000");
    expect([...new Uint8Array(await hit.arrayBuffer())]).toEqual([1, 2, 3]);
  });

  it("answers the native-addon error when there is no backend", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    fake.unavailable = addonError;
    const loaded = await load();
    const failed = { success: false, error: addonError.message };
    expect(await loaded.call("searchVisualsFiles", "s1", "")).toEqual(failed);
    expect(await loaded.call("readVariantMeshDefinition", "s1", "a")).toEqual(failed);
    expect(await loaded.call("getVisualsVariantMeshCatalog", "s1", "a")).toEqual(failed);
    expect(await loaded.call("extractVisualsFilesToDirectory", "s1", "o", ["a"])).toMatchObject(failed);
    expect((await loaded.fetchProtocol("whmm://visuals-dds/s1/a.dds")).status).toBe(404);
  });
});
