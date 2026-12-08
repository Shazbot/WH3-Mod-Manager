import { afterEach, describe, expect, it, vi } from "vitest";
import * as fs from "node:fs";
import * as nodePath from "node:path";

const mocks = vi.hoisted(() => {
  const commandResults: Record<string, unknown> = {};
  const commands: Record<string, ReturnType<typeof vi.fn>> = {};
  for (const name of [
    "assetHostManagerStart", "assetHostManagerStop", "assetHostManagerAppExit", "assetHostDecisionRespond",
    "assetHostVanillaCacheRespond", "assetHostExportModel", "assetHostExportAnimations", "assetHostExportBatch",
    "assetHostAnimationCatalog", "assetHostPreviewRelease", "assetHostPreviewTimingReport", "assetHostPainterSavePathRespond",
  ]) commands[name] = vi.fn(async (args) => commandResults[name] ?? { success: true, received: args });
  const handlers = new Map<string, (...args: any[]) => unknown>();
  const listeners = new Set<(name: string, payload: string) => void>();
  let eventListener: ((name: string, payload: string) => void) | undefined;
  let previewReader: ((previewId: string, segments: string[]) => Promise<Response | undefined>) | undefined;
  const sent: Array<{ channel: string; value: unknown }> = [];
  const backend = { commandWithBuffers: vi.fn(async () => ({ json: JSON.stringify({ status: 200, mimeType: "model/gltf-binary", cacheControl: "public, max-age=60" }), buffers: [new Uint8Array([0, 1, 2, 255])] })) };
  const bufferCalls: Array<{ name: string; args: any; buffers: Uint8Array[] }> = [];
  const immediateCallbacks: Array<() => void> = [];
  const getDataMod = vi.fn(async (path: string) => ({ name: "painted", path, isEnabled: false }));
  let openDialogResult: { canceled: boolean; filePaths: string[] } = { canceled: true, filePaths: [] };
  let saveDialogResult: { canceled: boolean; filePath?: string } = { canceled: true };
  const mainWindow = {
    isDestroyed: vi.fn(() => false),
    webContents: { isDestroyed: vi.fn(() => false), send: vi.fn((channel: string, value: unknown) => sent.push({ channel, value })) },
  };
  const appListeners = new Map<string, (...args: any[]) => void>();
  const exitListeners: Array<(...args: any[]) => void> = [];
  return {
    commandResults, commands, handlers, listeners, sent, mainWindow, appListeners, exitListeners, backend,
    bufferCalls, immediateCallbacks, getDataMod,
    get openDialogResult() { return openDialogResult; }, set openDialogResult(value) { openDialogResult = value; },
    get saveDialogResult() { return saveDialogResult; }, set saveDialogResult(value) { saveDialogResult = value; },
    get eventListener() { return eventListener; }, set eventListener(value) { eventListener = value; },
    get previewReader() { return previewReader; }, set previewReader(value) { previewReader = value; },
  };
});

vi.mock("electron", () => ({
  app: {
    getPath: () => "C:\\Users\\test\\AppData",
    once: (event: string, listener: (...args: any[]) => void) => mocks.appListeners.set(event, listener),
  },
  ipcMain: {
    removeHandler: (channel: string) => mocks.handlers.delete(channel),
    handle: (channel: string, listener: (...args: any[]) => unknown) => mocks.handlers.set(channel, listener),
  },
  dialog: {
    showOpenDialog: vi.fn(async () => mocks.openDialogResult),
    showSaveDialog: vi.fn(async () => mocks.saveDialogResult),
  },
}));
vi.mock("../src/appData", () => ({ default: {
  currentGame: "wh3",
  allVanillaPackNames: ["Vanilla.pack"],
  gamesToGameFolderPaths: { wh3: { dataFolder: "/game/data" } },
} }));
vi.mock("../src/backend/main", () => ({
  createMainCommands: () => mocks.commands,
  getMainBackend: () => mocks.backend,
  subscribeBackendEvents: (listener: (name: string, payload: string) => void) => {
    mocks.listeners.add(listener);
    mocks.eventListener = listener;
    return () => mocks.listeners.delete(listener);
  },
}));
vi.mock("../src/backend/bindings", () => ({
  createBufferCommands: (transport: (name: string, args: string, buffers: Uint8Array[]) => Promise<{ json: string; buffers: Uint8Array[] }>) => ({
    assetHostPreviewRead: async (args: unknown) => {
      const result = await transport("asset_host_preview_read", JSON.stringify(args), []);
      return { result: JSON.parse(result.json), buffers: result.buffers };
    },
    assetHostPainterExport: async (args: unknown, buffers: Uint8Array[]) => {
      mocks.bufferCalls.push({ name: "asset_host_painter_export", args, buffers });
      return mocks.commandResults.assetHostPainterExport as any ?? { result: { success: true }, buffers: [] };
    },
    assetHostPainterOpen: async (args: unknown, buffers: Uint8Array[]) => {
      mocks.bufferCalls.push({ name: "asset_host_painter_open", args, buffers });
      return mocks.commandResults.assetHostPainterOpen as any ?? { result: { success: true }, buffers: [] };
    },
  }),
}));
vi.mock("../src/assetProtocol", () => ({ setNativeModelPreviewReader: (reader: typeof mocks.previewReader) => { mocks.previewReader = reader; } }));
vi.mock("../src/mainWindows", () => ({ windows: { get mainWindow() { return mocks.mainWindow; } } }));
vi.mock("../src/wh3AssetHostVanillaCache", () => ({ ensureWh3AssetHostVanillaCache: vi.fn(async () => ({ totalPacks: 1 })) }));
vi.mock("../src/vanillaPackFilesCache", () => ({ getVanillaPackFilesCachePath: () => "C:\\cache\\vanilla.packfiles" }));
vi.mock("../src/wh3AssetHostPacks", () => ({ getWh3AssetHostPackPathsForMods: (mods: Array<{ path: string }>) => ["C:\\game\\data\\data.pack", ...mods.map((mod) => mod.path)] }));
vi.mock("../src/wh3AssetHostSetup", () => ({
  normalizeVisualsModelAssetPath: (assetPath: string) => ({ success: true, assetPath: assetPath.trim() }),
  resolveWh3AssetHostExecutablePath: () => "C:\\host\\WH3AssetHost.exe",
  sanitizeEnabledMods: (value: unknown) => Array.isArray(value) ? value.filter((item: any) => item && typeof item.path === "string" && typeof item.name === "string") : [],
}));
vi.mock("../src/modFunctions", () => ({ getDataMod: mocks.getDataMod }));
vi.mock("../src/openDialog", () => ({ showOpenDialog: vi.fn(async () => mocks.openDialogResult) }));
vi.mock("../src/schema", () => ({ getSchemaFilePath: () => "/schema/wh3" }));
vi.mock("../src/supportedGames", () => ({ gameToVanillaPacksData: { wh3: [{ name: "Core.pack" }] } }));

import { registerNativeWh3AssetHostIpc } from "../src/wh3AssetHostIpcNative";

afterEach(() => {
  mocks.handlers.clear();
  mocks.listeners.clear();
  mocks.sent.length = 0;
  mocks.commands.assetHostManagerStart.mockClear();
  mocks.commands.assetHostDecisionRespond.mockClear();
  mocks.commands.assetHostExportModel.mockClear();
  mocks.commandResults.assetHostExportModel = undefined;
  mocks.commandResults.assetHostPainterExport = undefined;
  mocks.commandResults.assetHostPainterOpen = undefined;
  mocks.bufferCalls.length = 0;
  mocks.immediateCallbacks.length = 0;
  mocks.getDataMod.mockClear();
  vi.unstubAllGlobals();
  mocks.mainWindow = {
    isDestroyed: vi.fn(() => false),
    webContents: { isDestroyed: vi.fn(() => false), send: vi.fn((channel: string, value: unknown) => mocks.sent.push({ channel, value })) },
  };
});

describe("native WH3AssetHost IPC adapter", () => {
  it("sends snapshots, relays events, reads preview bytes, and keeps PID cleanup synchronous", async () => {
    const processOnce = vi.spyOn(process, "once").mockImplementation(((event: string, listener: (...args: any[]) => void) => {
      if (event === "exit") mocks.exitListeners.push(listener);
      return process;
    }) as typeof process.once);
    const kill = vi.spyOn(process, "kill").mockImplementation((() => true) as typeof process.kill);
    try {
      registerNativeWh3AssetHostIpc();
      const start = mocks.handlers.get("startWh3AssetHost")!;
      await start({}, undefined);
      expect(mocks.commands.assetHostManagerStart).toHaveBeenLastCalledWith({
        ordinal: 1,
        executable: { pathUnits: Array.from("C:\\host\\WH3AssetHost.exe", (character) => character.charCodeAt(0)) },
        parentPid: process.pid,
        outputRoot: "C:\\Users\\test\\AppData\\model-previews",
      });

      const exportModel = mocks.handlers.get("exportVisualsModel")!;
      const exported = await exportModel({}, "  variant.mesh  ", [{ name: "mod", path: "C:\\mods\\one.pack", loadOrder: 3 }], ["anim.anim"], [], true);
      expect(exported).toMatchObject({ success: true });
      expect(mocks.commands.assetHostExportModel).toHaveBeenLastCalledWith({
        ordinal: 2,
        assetPath: "variant.mesh",
        animationPaths: ["anim.anim"],
        variantSelections: [],
        ddsTextures: true,
        snapshot: {
          game: "wh3",
          packPaths: ["C:\\game\\data\\data.pack", "C:\\mods\\one.pack"],
          vanillaPackFilesCachePath: "C:\\cache\\vanilla.packfiles",
          outputRoot: "C:\\Users\\test\\AppData\\model-previews",
        },
      });

      await mocks.handlers.get("exportVisualsModelAnimations")!({}, " anim.mesh ", [], ["walk.anim"], []);
      expect(mocks.commands.assetHostExportAnimations).toHaveBeenLastCalledWith({
        ordinal: 3, assetPath: "anim.mesh", animationSelections: ["walk.anim"], variantSelections: [],
        snapshot: expect.objectContaining({ game: "wh3", packPaths: ["C:\\game\\data\\data.pack"] }),
      });
      await mocks.handlers.get("exportVisualsModelBatch")!({}, " batch.mesh ", [], [], [{ variantSelections: [] }], false);
      expect(mocks.commands.assetHostExportBatch).toHaveBeenLastCalledWith({
        ordinal: 4, assetPath: "batch.mesh", animationPaths: [], items: [{ variantSelections: [] }], ddsTextures: false,
        snapshot: expect.objectContaining({ game: "wh3" }),
      });
      await mocks.handlers.get("getVisualsModelAnimationCatalog")!({}, " catalog.mesh ", []);
      expect(mocks.commands.assetHostAnimationCatalog).toHaveBeenLastCalledWith({
        ordinal: 5, assetPath: "catalog.mesh", snapshot: expect.objectContaining({ game: "wh3" }),
      });
      mocks.commandResults.assetHostPreviewTimingReport = { success: true, logLine: "native timing line" };
      const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
      await expect(mocks.handlers.get("reportVisualsModelPreviewTiming")!({}, { previewId: "preview-1" })).resolves.toEqual({ success: true });
      expect(mocks.commands.assetHostPreviewTimingReport).toHaveBeenLastCalledWith({ ordinal: 6, report: { previewId: "preview-1" } });
      expect(log).toHaveBeenCalledWith("native timing line");
      log.mockRestore();
      await mocks.handlers.get("releaseVisualsModelPreview")!({}, "preview-1");
      expect(mocks.commands.assetHostPreviewRelease).toHaveBeenLastCalledWith({ ordinal: 7, previewId: "preview-1" });
      await mocks.handlers.get("stopWh3AssetHost")!({});
      expect(mocks.commands.assetHostManagerStop).toHaveBeenLastCalledWith({ ordinal: 8 });

      mocks.eventListener?.("asset_host_decision_request", JSON.stringify({
        requestId: "decision-1",
        decision: { protocolVersion: 1, requestId: "decision-1", command: "decisionRequest", decisionType: "missingSkeleton", skeletonName: "skeleton" },
      }));
      mocks.eventListener?.("asset_host_decision_cancelled", JSON.stringify({ requestId: "decision-1" }));
      mocks.eventListener?.("asset_host_vanilla_cache_request", JSON.stringify({ requestId: "cache-1" }));
      await vi.waitFor(() => expect(mocks.commands.assetHostVanillaCacheRespond).toHaveBeenCalledWith({ requestId: "cache-1" }));
      expect(mocks.sent).toEqual([
        { channel: "wh3AssetHostDecisionRequest", value: { protocolVersion: 1, requestId: "decision-1", command: "decisionRequest", decisionType: "missingSkeleton", skeletonName: "skeleton" } },
        { channel: "wh3AssetHostDecisionCancelled", value: { requestId: "decision-1" } },
      ]);

      const response = await mocks.previewReader!("preview-1", ["model.glb"]);
      expect(response?.status).toBe(200);
      expect(response?.headers.get("content-type")).toBe("model/gltf-binary");
      expect([...new Uint8Array(await response!.arrayBuffer())]).toEqual([0, 1, 2, 255]);

      mocks.eventListener?.("asset_host_pid", JSON.stringify({ pid: 4321 }));
      mocks.exitListeners.at(-1)?.();
      expect(kill).toHaveBeenCalledWith(4321);
    } finally {
      processOnce.mockRestore();
      kill.mockRestore();
    }
  });

  it("cancels a decision when the window is unavailable and surfaces native export errors without fallback", async () => {
    registerNativeWh3AssetHostIpc();
    const eventListener = mocks.eventListener!;
    mocks.mainWindow = null as any;
    eventListener("asset_host_decision_request", JSON.stringify({ requestId: "missing-window", decision: {} }));
    expect(mocks.commands.assetHostDecisionRespond).toHaveBeenCalledWith({ requestId: "missing-window", action: "cancelExport" });

    const nativeError = new Error("native manager failed");
    mocks.commandResults.assetHostExportModel = Promise.reject(nativeError);
    await expect(mocks.handlers.get("exportVisualsModel")!({}, "asset.mesh", [], [], [])).rejects.toBe(nativeError);
  });

  it("preserves exact painter byte views and supplies the TS locale order to the manifest", async () => {
    registerNativeWh3AssetHostIpc();
    const backing = new Uint8Array([0, 1, 2, 3, 4, 5, 6]);
    const view = backing.subarray(2, 6);
    const projectBacking = new Uint8Array([10, 11, 12, 13, 14]);
    const projectView = new Uint8Array(projectBacking.buffer, 1, 3);
    const assetPath = "  invalid raw asset path  ";
    await mocks.handlers.get("exportUnitPainterTextures")!({}, assetPath, [{ name: "mod", path: "/mods/a.pack" }], [
      { slotPath: "ä", choiceIndex: 2 }, { slotPath: "B", choiceIndex: 1 }, { slotPath: "a", choiceIndex: 0 },
      { slotPath: "B", choiceIndex: 3 }, { slotPath: "", choiceIndex: 0 },
    ], [{ rgba: view }], { layers: [{ pixels: projectView }] }, "/tmp/out.pack");

    const call = mocks.bufferCalls.at(-1)!;
    expect(call.name).toBe("asset_host_painter_export");
    expect(call.args).toMatchObject({
      assetPath: assetPath,
      variantSelections: [{ slotPath: "ä", choiceIndex: 2 }, { slotPath: "B", choiceIndex: 3 }, { slotPath: "a", choiceIndex: 0 }],
      variantSelectionOrder: ["a", "ä", "B"].sort((a, b) => a.localeCompare(b)),
      textures: [{ rgba: { $buffer: 0 } }],
      projectState: { layers: [{ pixels: { $buffer: 1 } }] },
      targetPackPath: "/tmp/out.pack",
      schemaPath: "/schema/wh3",
      vanillaPackNames: ["core.pack", "vanilla.pack"],
      dataFolder: "/game/data",
      snapshot: expect.objectContaining({ game: "wh3", packPaths: ["C:\\game\\data\\data.pack", "/mods/a.pack"] }),
    });
    expect(call.buffers).toHaveLength(2);
    expect(call.buffers[0].buffer).toBe(backing.buffer);
    expect(call.buffers[0].byteOffset).toBe(view.byteOffset);
    expect([...call.buffers[0]]).toEqual([2, 3, 4, 5]);
    expect(call.buffers[1].buffer).toBe(projectBacking.buffer);
    expect(call.buffers[1].byteOffset).toBe(projectView.byteOffset);
    expect([...call.buffers[1]]).toEqual([11, 12, 13]);
  });

  it("decodes reopened painter attachment values and preserves explicit undefined fields", async () => {
    registerNativeWh3AssetHostIpc();
    const bytes = new Uint8Array([44, 45, 46]);
    mocks.commandResults.assetHostPainterOpen = {
      result: { success: true, packPath: "/tmp/project.pack", project: { bytes: { $buffer: 0 }, layers: [{ kind: { $undefined: true } }] } },
      buffers: [bytes],
    };
    const result = await mocks.handlers.get("openUnitPainterProject")!({}, "/tmp/project.pack") as any;
    expect(result.project.bytes).toBeInstanceOf(Uint8Array);
    expect([...result.project.bytes]).toEqual([44, 45, 46]);
    expect(Object.hasOwn(result.project.layers[0], "kind")).toBe(true);
    expect(result.project.layers[0].kind).toBeUndefined();
    expect(Object.hasOwn(result.project.layers[0], "decal")).toBe(true);
    expect(result.project.layers[0].decal).toBeUndefined();
    expect(Object.hasOwn(result.project, "usedColorHistory")).toBe(true);
    expect(result.project.usedColorHistory).toBeUndefined();
  });

  it("defers managed painted-mod registration and skips project-only exports", async () => {
    vi.stubGlobal("setImmediate", (callback: () => void) => {
      mocks.immediateCallbacks.push(callback);
      return 0;
    });
    registerNativeWh3AssetHostIpc();
    mocks.commandResults.assetHostPainterExport = { result: { success: true, packPath: "/game/data/modding/painted.pack", variantMeshPath: "variantmeshes/painted.variantmeshdefinition" }, buffers: [] };
    await mocks.handlers.get("exportUnitPainterTextures")!({}, "asset.mesh", [], [], [], {}, "/game/data/modding/painted.pack");
    expect(mocks.getDataMod).not.toHaveBeenCalled();
    expect(mocks.immediateCallbacks).toHaveLength(1);
    mocks.immediateCallbacks[0]();
    await vi.waitFor(() => expect(mocks.getDataMod).toHaveBeenCalledWith("/game/data/modding/painted.pack", expect.any(Function)));
    await vi.waitFor(() => expect(mocks.sent).toContainEqual({ channel: "addMod", value: { name: "painted", path: "/game/data/modding/painted.pack", isEnabled: true } }));

    mocks.commandResults.assetHostPainterExport = { result: { success: true, packPath: "/game/data/project.pack", files: ["whmm_unit_painter/project.json"] }, buffers: [] };
    await mocks.handlers.get("exportUnitPainterTextures")!({}, "asset.mesh", [], [], [], {}, "/game/data/project.pack");
    expect(mocks.immediateCallbacks).toHaveLength(1);
  });

  it("reports save-dialog failures separately from user cancellation", async () => {
    registerNativeWh3AssetHostIpc();
    const showSaveDialog = await import("electron").then((electron) => electron.dialog.showSaveDialog);
    vi.mocked(showSaveDialog).mockRejectedValueOnce(new Error("dialog unavailable"));
    mocks.eventListener?.("asset_host_painter_save_path_request", JSON.stringify({ requestId: "save-1", defaultPath: "/game/data/mod.pack" }));
    await vi.waitFor(() => expect(mocks.commands.assetHostPainterSavePathRespond).toHaveBeenCalledWith({ requestId: "save-1", error: "dialog unavailable" }));
    mocks.commandResults.assetHostPainterExport = Promise.reject(new Error(JSON.stringify({ code: "DialogError", message: "dialog unavailable" })));
    await expect(mocks.handlers.get("exportUnitPainterTextures")!({}, "asset.mesh", [], [], [], {}, undefined)).rejects.toMatchObject({
      code: "DialogError",
      message: "dialog unavailable",
    });
  });

  it("routes every shared-fixture IPC operation through its registered native transport", async () => {
    const table = JSON.parse(fs.readFileSync(nodePath.resolve(process.cwd(), "test/fixtures/wh3AssetHostIpcScenarios.json"), "utf8"));
    const calls = new Map<string, any>();
    for (const row of table.rows) {
      for (const step of row.steps) {
        if (step.call && !calls.has(step.call)) calls.set(step.call, step);
      }
    }
    const decisionStep = table.rows.flatMap((row: any) => row.steps)
      .find((step: any) => step.call === "respondWh3AssetHostDecision"
        && typeof step.args?.[0] === "string" && step.args[0]
        && (step.args[1] === "continueWithoutSkeleton" || step.args[1] === "cancelExport"));
    expect(decisionStep).toBeDefined();
    calls.set("respondWh3AssetHostDecision", decisionStep);

    const decode = (value: any): any => {
      if (Array.isArray(value)) return value.map(decode);
      if (!value || typeof value !== "object") {
        return typeof value === "string" ? value.replaceAll("<tmp>", "/tmp/native-fixture") : value;
      }
      if (Object.keys(value).length === 2 && Number.isInteger(value.seed) && Number.isInteger(value.size)) {
        return Uint8Array.from({ length: value.size }, (_, index) => (index * 31 + value.seed) & 255);
      }
      if (value.$undefined === true) return undefined;
      if (typeof value.$number === "string") return value.$number === "-0" ? -0 : Number(value.$number);
      if (value.$repeat) return Array.from({ length: value.$repeat.count }, () => decode(value.$repeat.value));
      return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, decode(item)]));
    };
    const invokeFixture = async (name: string) => {
      const step = calls.get(name);
      expect(step, `shared fixture includes ${name}`).toBeDefined();
      return mocks.handlers.get(name)!({}, ...decode(step.args ?? []));
    };

    registerNativeWh3AssetHostIpc();
    await expect(invokeFixture("startWh3AssetHost")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("exportVisualsModel")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("exportVisualsModelAnimations")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("exportVisualsModelBatch")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("getVisualsModelAnimationCatalog")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("exportUnitPainterTextures")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("openUnitPainterProject")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("reportVisualsModelPreviewTiming")).resolves.toEqual({ success: true });
    await expect(invokeFixture("releaseVisualsModelPreview")).resolves.toEqual({ success: true });
    await expect(invokeFixture("respondWh3AssetHostDecision")).resolves.toMatchObject({ success: true });
    await expect(invokeFixture("stopWh3AssetHost")).resolves.toEqual({ success: true });

    for (const method of [
      "assetHostManagerStart", "assetHostExportModel", "assetHostExportAnimations", "assetHostExportBatch",
      "assetHostAnimationCatalog", "assetHostPreviewTimingReport", "assetHostPreviewRelease", "assetHostDecisionRespond",
      "assetHostManagerStop",
    ]) expect(mocks.commands[method]).toHaveBeenCalled();
    expect(mocks.bufferCalls.map((call) => call.name)).toEqual(["asset_host_painter_export", "asset_host_painter_open"]);
    expect(mocks.bufferCalls[0].args.variantSelectionOrder).toEqual([]);
  });
});
