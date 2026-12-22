import { afterEach, describe, expect, it, vi } from "vitest";
import * as fs from "node:fs";
import * as nodePath from "node:path";

const mocks = vi.hoisted(() => {
  const commandResults: Record<string, unknown> = {};
  const commands: Record<string, ReturnType<typeof vi.fn>> = {};
  for (const name of [
    "assetHostManagerStart", "assetHostManagerStop", "assetHostManagerAppExit", "assetHostDecisionRespond",
    "assetHostExportModel", "assetHostExportAnimations", "assetHostExportBatch",
    "assetHostAnimationCatalog", "assetHostPreviewRelease", "assetHostPreviewTimingReport", "assetHostPainterSavePathRespond",
  ]) commands[name] = vi.fn(async (args) => commandResults[name] ?? { success: true, received: args });
  const handlers = new Map<string, (...args: any[]) => unknown>();
  const listeners = new Set<(name: string, payload: string) => void>();
  let eventListener: ((name: string, payload: string) => void) | undefined;
  const sent: Array<{ channel: string; value: unknown }> = [];
  let ordinal = 0;
  const backend = { commandWithBuffers: vi.fn(), appAssetHostOrdinal: () => ++ordinal };
  const bufferCalls: Array<{ name: string; args: any; buffers: Uint8Array[] }> = [];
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
    getBackendError: undefined as string | undefined,
    bufferCalls,
    get openDialogResult() { return openDialogResult; }, set openDialogResult(value) { openDialogResult = value; },
    get saveDialogResult() { return saveDialogResult; }, set saveDialogResult(value) { saveDialogResult = value; },
    get eventListener() { return eventListener; }, set eventListener(value) { eventListener = value; },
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
vi.mock("../src/backend/main", () => ({
  createMainCommands: () => mocks.commands,
  getMainBackend: () => {
    if (mocks.getBackendError) throw new Error(mocks.getBackendError);
    return mocks.backend;
  },
  subscribeBackendEvents: (listener: (name: string, payload: string) => void) => {
    mocks.listeners.add(listener);
    mocks.eventListener = listener;
    return () => mocks.listeners.delete(listener);
  },
}));
vi.mock("../src/backend/bindings", () => ({
  createBufferCommands: (transport: (name: string, args: string, buffers: Uint8Array[]) => Promise<{ json: string; buffers: Uint8Array[] }>) => ({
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
vi.mock("../src/mainWindows", () => ({ windows: { get mainWindow() { return mocks.mainWindow; } } }));
vi.mock("../src/openDialog", () => ({ showOpenDialog: vi.fn(async () => mocks.openDialogResult) }));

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
  mocks.mainWindow = {
    isDestroyed: vi.fn(() => false),
    webContents: { isDestroyed: vi.fn(() => false), send: vi.fn((channel: string, value: unknown) => mocks.sent.push({ channel, value })) },
  };
});

describe("native WH3AssetHost IPC adapter", () => {
  it("forwards the renderer's values with call-order numbers and keeps PID cleanup synchronous", async () => {
    const processOnce = vi.spyOn(process, "once").mockImplementation(((event: string, listener: (...args: any[]) => void) => {
      if (event === "exit") mocks.exitListeners.push(listener);
      return process;
    }) as typeof process.once);
    const kill = vi.spyOn(process, "kill").mockImplementation((() => true) as typeof process.kill);
    try {
      registerNativeWh3AssetHostIpc();
      await mocks.handlers.get("startWh3AssetHost")!({}, undefined);
      const first = mocks.commands.assetHostManagerStart.mock.lastCall![0].ordinal;
      expect(mocks.commands.assetHostManagerStart).toHaveBeenLastCalledWith({ ordinal: first });

      const mods = [{ name: "mod", path: "C:\\mods\\one.pack", loadOrder: 3 }];
      const exported = await mocks.handlers.get("exportVisualsModel")!({}, "  variant.mesh  ", mods, ["anim.anim"], [], "yes");
      expect(exported).toMatchObject({ success: true });
      expect(mocks.commands.assetHostExportModel).toHaveBeenLastCalledWith({
        ordinal: first + 1, assetPath: "  variant.mesh  ", mods, animationPaths: ["anim.anim"], variantSelections: [], ddsTextures: false,
      });
      await mocks.handlers.get("exportVisualsModelAnimations")!({}, "anim.mesh", [], ["walk.anim"], undefined);
      expect(mocks.commands.assetHostExportAnimations).toHaveBeenLastCalledWith({
        ordinal: first + 2, assetPath: "anim.mesh", mods: [], animationSelections: ["walk.anim"], variantSelections: { $undefined: true },
      });
      await mocks.handlers.get("exportVisualsModelBatch")!({}, "batch.mesh", [], [], [{ variantSelections: [] }], true);
      expect(mocks.commands.assetHostExportBatch).toHaveBeenLastCalledWith({
        ordinal: first + 3, assetPath: "batch.mesh", mods: [], animationPaths: [], items: [{ variantSelections: [] }], ddsTextures: true,
      });
      await mocks.handlers.get("getVisualsModelAnimationCatalog")!({}, "catalog.mesh", []);
      expect(mocks.commands.assetHostAnimationCatalog).toHaveBeenLastCalledWith({ ordinal: first + 4, assetPath: "catalog.mesh", mods: [] });
      mocks.commandResults.assetHostPreviewTimingReport = { success: true, logLine: "native timing line" };
      const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
      await expect(mocks.handlers.get("reportVisualsModelPreviewTiming")!({}, { previewId: "preview-1" })).resolves.toEqual({ success: true });
      expect(mocks.commands.assetHostPreviewTimingReport).toHaveBeenLastCalledWith({ ordinal: first + 5, report: { previewId: "preview-1" } });
      expect(log).toHaveBeenCalledWith("native timing line");
      log.mockRestore();
      await mocks.handlers.get("releaseVisualsModelPreview")!({}, "preview-1");
      expect(mocks.commands.assetHostPreviewRelease).toHaveBeenLastCalledWith({ ordinal: first + 6, previewId: "preview-1" });
      await mocks.handlers.get("stopWh3AssetHost")!({});
      expect(mocks.commands.assetHostManagerStop).toHaveBeenLastCalledWith({ ordinal: first + 7 });

      mocks.appListeners.get("before-quit")?.();
      expect(mocks.commands.assetHostManagerAppExit).toHaveBeenLastCalledWith({ ordinal: first + 8 });
      mocks.eventListener?.("asset_host_pid", JSON.stringify({ pid: 4321 }));
      mocks.exitListeners.at(-1)?.();
      expect(kill).toHaveBeenCalledWith(4321);
    } finally {
      processOnce.mockRestore();
      kill.mockRestore();
    }
  });

  it("leaves the window notices to Rust and surfaces native export errors without fallback", async () => {
    registerNativeWh3AssetHostIpc();
    mocks.eventListener!("asset_host_decision_request", JSON.stringify({ requestId: "decision-1", decision: {} }));
    mocks.eventListener!("asset_host_reset", "{}");
    expect(mocks.sent).toEqual([]);

    const nativeError = new Error("native manager failed");
    mocks.commandResults.assetHostExportModel = Promise.reject(nativeError);
    await expect(mocks.handlers.get("exportVisualsModel")!({}, "asset.mesh", [], [], [])).rejects.toBe(nativeError);
  });

  it("preserves exact painter byte views and passes the renderer values through", async () => {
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
      assetPath,
      mods: [{ name: "mod", path: "/mods/a.pack" }],
      variantSelections: [
        { slotPath: "ä", choiceIndex: 2 }, { slotPath: "B", choiceIndex: 1 }, { slotPath: "a", choiceIndex: 0 },
        { slotPath: "B", choiceIndex: 3 }, { slotPath: "", choiceIndex: 0 },
      ],
      textures: [{ rgba: { $buffer: 0 } }],
      projectState: { layers: [{ pixels: { $buffer: 1 } }] },
      targetPackPath: "/tmp/out.pack",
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

  it("answers a dismissed open dialog as canceled, without opening a project", async () => {
    registerNativeWh3AssetHostIpc();
    mocks.openDialogResult = { canceled: true, filePaths: [] };
    await expect(mocks.handlers.get("openUnitPainterProject")!({}, "")).resolves.toEqual({ success: false, canceled: true });
    expect(mocks.bufferCalls).toEqual([]);
  });

  it("answers every channel with the addon error when the backend is unavailable", async () => {
    const message = "The Rust backend needs the WHMM native addon, which is unavailable";
    const unavailable = () => {
      throw new Error(message);
    };
    const { appAssetHostOrdinal } = mocks.backend;
    mocks.backend.appAssetHostOrdinal = unavailable;
    mocks.getBackendError = message;
    try {
      registerNativeWh3AssetHostIpc();
      await expect(mocks.handlers.get("startWh3AssetHost")!({})).resolves.toEqual({ success: false, error: message });
      await expect(mocks.handlers.get("stopWh3AssetHost")!({})).resolves.toEqual({ success: false, error: message });
      await expect(mocks.handlers.get("respondWh3AssetHostDecision")!({}, "d1", "cancelExport")).rejects.toThrow(message);
      for (const channel of ["exportVisualsModel", "exportVisualsModelAnimations", "exportVisualsModelBatch", "getVisualsModelAnimationCatalog", "reportVisualsModelPreviewTiming", "releaseVisualsModelPreview"]) {
        await expect(async () => mocks.handlers.get(channel)!({}, "asset.mesh", [], [])).rejects.toThrow(message);
      }
      await expect(mocks.handlers.get("exportUnitPainterTextures")!({}, "asset.mesh", [], [], [], {}, undefined)).resolves.toEqual({ success: false, error: message });
      expect(() => mocks.appListeners.get("before-quit")!()).not.toThrow();
    } finally {
      mocks.backend.appAssetHostOrdinal = appAssetHostOrdinal;
      mocks.getBackendError = undefined;
    }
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
  });
});
