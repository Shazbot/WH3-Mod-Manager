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
  const { createBackendCommands } = await import("../../src/backend/client");
  const getMainBackend = () => {
    if (fake.unavailable) throw fake.unavailable;
    return { command: fake.command, commandWithBuffers: fake.commandWithBuffers, commandNames: () => [], cancel: () => undefined };
  };
  return {
    ...actual,
    getMainBackend,
    createMainCommands: () =>
      createBackendCommands(async (name, argsJson, requestId) => getMainBackend().command(name, argsJson, requestId ?? null)),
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
/** The member commands only: the app start-up also asks the backend for its own things. */
const names = () => fake.command.mock.calls.map(([name]) => name).filter((name) => !/^(app_test_boot|workshop_)/.test(name));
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
    fake.command.mockImplementation(async () => text);
    const loaded = await load();
    expect(await loaded.call("searchVisualsFiles", "s1", "karl", 5, 10)).toEqual(JSON.parse(text));
    expect(argsOf("app_search_visuals_files")).toEqual({ sessionId: "s1", query: "karl", offset: 5, limit: 10 });
    await loaded.call("searchVisualsFiles", "s2", "x");
    expect(fake.command.mock.calls.filter(([n]) => n === "app_search_visuals_files")[1][1]).toBe(
      JSON.stringify({ sessionId: "s2", query: "x", offset: 0, limit: 1000 }),
    );
    // The renderer's values go through as they came (`NaN` is null, a numeric string stays one): Rust reads them like the old
    // handler's JavaScript did.
    await loaded.call("searchVisualsFiles", "s3", "y", Number.NaN, "7");
    expect(fake.command.mock.calls.filter(([n]) => n === "app_search_visuals_files")[2][1]).toBe(
      JSON.stringify({ sessionId: "s3", query: "y", offset: null, limit: "7" }),
    );
  });

  it("read, catalog and extract call their app commands and answer what the preload expects", async () => {
    fake.command.mockImplementation(async (name: string) =>
      name === "app_read_variant_mesh_definition"
        ? '{"success":true,"text":"t","resolved":{"packPath":"p","fileName":"f"}}'
        : name === "app_get_visuals_variant_mesh_catalog"
          ? '{"success":true,"catalog":{"slots":[]}}'
          : '{"success":true,"writtenCount":2,"skipped":[]}',
    );
    const loaded = await load();
    expect(await loaded.call("readVariantMeshDefinition", "s1", "wm_all")).toEqual({
      success: true,
      text: "t",
      resolved: { packPath: "p", fileName: "f" },
    });
    expect(argsOf("app_read_variant_mesh_definition")).toEqual({ sessionId: "s1", fileName: "wm_all" });
    expect(await loaded.call("getVisualsVariantMeshCatalog", "s1", "wm_all")).toEqual({
      success: true,
      catalog: { slots: [] },
    });
    expect(argsOf("app_get_visuals_variant_mesh_catalog")).toEqual({ sessionId: "s1", assetPath: "wm_all" });
    expect(await loaded.call("extractVisualsFilesToDirectory", "s1", "out", ["a.dds"])).toEqual({
      success: true,
      writtenCount: 2,
      skipped: [],
    });
    expect(argsOf("app_extract_visuals_files_to_directory")).toEqual({
      sessionId: "s1",
      outputDirectory: "out",
      filePaths: ["a.dds"],
      preserveFolders: true,
      excludeCommonTextures: false,
      recursive: false,
    });
    expect(names()).toEqual([
      "app_read_variant_mesh_definition",
      "app_get_visuals_variant_mesh_catalog",
      "app_extract_visuals_files_to_directory",
    ]);
  });

  it("units data sends the mods sorted by name and load order, as the five fields Rust reads", async () => {
    fake.command.mockResolvedValue('{"success":true,"sessionId":"visuals_x","units":[]}');
    const loaded = await load();
    const mod = (name: string, loadOrder?: number) => ({
      name,
      path: `C:\\m\\${name}`,
      humanName: name.replace(".pack", ""),
      loadOrder,
      lastChangedLocal: 7,
      isEnabled: true,
      size: 1,
    });
    expect(await loaded.call("getVisualsUnitsData", [mod("b.pack"), mod("c.pack", 0), mod("a.pack")])).toEqual({
      success: true,
      sessionId: "visuals_x",
      units: [],
    });
    expect(argsOf("app_get_visuals_units_data").mods).toEqual([
      { path: "C:\\m\\c.pack", name: "c.pack", humanName: "c", loadOrder: 0, lastChangedLocal: 7 },
      { path: "C:\\m\\a.pack", name: "a.pack", humanName: "a", lastChangedLocal: 7 },
      { path: "C:\\m\\b.pack", name: "b.pack", humanName: "b", lastChangedLocal: 7 },
    ]);
  });

  it("the Unit Viewer members call their app commands; the small answers are parsed, the large ones forwarded as text", async () => {
    fake.command.mockImplementation(async (name: string) => {
      if (name === "app_get_unit_viewer_catalog") return '{"success":true,"sessionId":"s","groups":[]}';
      if (name === "app_get_unit_viewer_details") return '{"success":true,"unit":{"key":"u"},"icons":{}}';
      if (name === "app_prewarm_unit_viewer_assets") return '{"success":true,"resolved":["a"]}';
      return '{"success":true}';
    });
    const loaded = await load();
    const catalog = await loaded.raw("getUnitViewerCatalog", []);
    expect(typeof catalog, "the catalog travels as text").toBe("string");
    expect(await loaded.call("getUnitViewerDetails", "s", "u")).toEqual({ success: true, unit: { key: "u" }, icons: {} });
    expect(argsOf("app_get_unit_viewer_details")).toEqual({ sessionId: "s", unitKey: "u" });
    expect(await loaded.call("prewarmUnitViewerAssets", "s", ["a"])).toEqual({ success: true, resolved: ["a"] });
    expect(argsOf("app_prewarm_unit_viewer_assets")).toEqual({ sessionId: "s", assetPaths: ["a"] });
    await loaded.call("getUnitViewerAnimationBinClips", "s", "tbl");
    expect(argsOf("app_get_unit_viewer_animation_bin_clips")).toEqual({ sessionId: "s", tableName: "tbl", profile: "ground" });
    await loaded.call("getUnitViewerSkeletonAnim", "s", "x.anim");
    expect(argsOf("app_get_unit_viewer_skeleton_anim")).toEqual({ sessionId: "s", assetPath: "x.anim" });
    await loaded.call("getUnitViewerVariantMeshCatalog", "s", "p");
    expect(argsOf("app_get_unit_viewer_variant_mesh_catalog")).toEqual({ sessionId: "s", assetPath: "p" });
  });

  it("openInAssetEditor runs app_open_in_asset_editor and returns its result", async () => {
    fake.command.mockResolvedValue('{"success":false,"error":"Visuals session expired or missing"}');
    const loaded = await load();
    expect(await loaded.call("openInAssetEditor", "s1", "wm_all", "new", "pp")).toEqual({
      success: false,
      error: "Visuals session expired or missing",
    });
    expect(names()).toEqual(["app_open_in_asset_editor"]);
    expect(argsOf("app_open_in_asset_editor")).toEqual({
      sessionId: "s1",
      packInternalPath: "wm_all",
      mode: "new",
      preferredPackPath: "pp",
    });
  });

  it("the hover protocol is forwarded to Rust as app_asset_serve (the resolver itself is tested in Rust)", async () => {
    const loaded = await load();
    const url = "whmm://visuals-dds/s1/a.dds?pack=pp";
    fake.commandWithBuffers.mockResolvedValueOnce({ json: '{"status":404}', buffers: [] });
    expect((await loaded.fetchProtocol(url)).status).toBe(404);
    const [name, argsJson] = fake.commandWithBuffers.mock.calls[0];
    expect([name, JSON.parse(argsJson)]).toEqual(["app_asset_serve", { url }]);
    fake.commandWithBuffers.mockResolvedValue({
      json: '{"status":200,"mime":"image/png","cacheControl":"public, max-age=31536000"}',
      buffers: [new Uint8Array([1, 2, 3])],
    });
    const hit = await loaded.fetchProtocol(url);
    expect(hit.status).toBe(200);
    expect(hit.headers.get("content-type")).toBe("image/png");
    expect(hit.headers.get("cache-control")).toBe("public, max-age=31536000");
    expect([...new Uint8Array(await hit.arrayBuffer())]).toEqual([1, 2, 3]);
  });

  it("answers the native-addon error when there is no backend", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    const loaded = await load();
    fake.unavailable = addonError;
    const failed = { success: false, error: addonError.message };
    expect(await loaded.call("searchVisualsFiles", "s1", "")).toEqual(failed);
    expect(await loaded.call("readVariantMeshDefinition", "s1", "a")).toEqual(failed);
    expect(await loaded.call("getVisualsVariantMeshCatalog", "s1", "a")).toEqual(failed);
    expect(await loaded.call("getVisualsUnitsData", [])).toEqual(failed);
    expect(await loaded.call("getVisualsUnitParts", [])).toEqual(failed);
    expect(await loaded.call("getUnitViewerCatalog", [])).toEqual(failed);
    expect(await loaded.call("getUnitViewerDetails", "s1", "u")).toEqual(failed);
    expect(await loaded.call("prewarmUnitViewerAssets", "s1", [])).toEqual(failed);
    expect(await loaded.call("getUnitViewerAnimationBinClips", "s1", "t")).toEqual(failed);
    expect(await loaded.call("getUnitViewerSkeletonAnim", "s1", "a")).toEqual(failed);
    expect(await loaded.call("getUnitViewerVariantMeshCatalog", "s1", "a")).toEqual(failed);
    expect(await loaded.call("extractVisualsFilesToDirectory", "s1", "o", ["a"])).toMatchObject({
      ...failed,
      writtenCount: 0,
      skipped: [],
    });
    await expect(loaded.call("openInAssetEditor", "s1", "a", "new")).rejects.toThrow(addonError.message);
    expect((await loaded.fetchProtocol("whmm://visuals-dds/s1/a.dds")).status).toBe(404);
  });
});
