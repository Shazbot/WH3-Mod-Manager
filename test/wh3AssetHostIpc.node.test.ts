import * as fs from "node:fs";
import * as os from "node:os";
import * as nodePath from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Behavior = (args: unknown[], client: any) => unknown;

const control = vi.hoisted(() => {
  const state = {
    handlers: new Map<string, (...args: any[]) => any>(),
    appListeners: new Map<string, () => void>(),
    exitListeners: [] as Array<() => void>,
    userData: "",
    appPath: "",
    dataFolder: "",
    sent: [] as Array<{ channel: string; args: unknown[] }>,
    /** Ordered log of fake-client disposals and renderer sends, for ordering assertions. */
    events: [] as string[],
    mainWindow: null as null | {
      isDestroyed: () => boolean;
      webContents: { send: (channel: string, ...args: unknown[]) => void };
    },
    clients: [] as any[],
    behaviors: {} as Record<string, Behavior>,
    capabilities: new Set<string>(),
    packPaths: ["C:\\packs\\a.pack"],
    registerModelPreviewFile: vi.fn(),
    revokeModelPreviewFile: vi.fn(),
    getModelPreviewServeTiming: vi.fn(),
    ensureVanillaCache: vi.fn(async () => undefined),
    showOpenDialog: vi.fn(),
    showSaveDialog: vi.fn(),
    readPack: vi.fn(),
    writePack: vi.fn(async () => undefined),
    buildUnitPainterPackFiles: vi.fn(async () => [] as unknown[]),
    buildUnitPainterProjectPackFiles: vi.fn(async () => [{ name: "project.json" }]),
    withFakeClient: undefined as unknown as (actual: Record<string, unknown>) => Record<string, unknown>,
  };

  type FakeCall = {
    method: string;
    args: unknown[];
    resolve: (value?: unknown) => void;
    reject: (error: unknown) => void;
  };

  /** Stands in for Wh3AssetHostClient. Without a behavior, each call returns a promise the test settles. */
  class FakeClient {
    readonly calls: FakeCall[] = [];
    connected = false;
    disposed = false;
    disposeCount = 0;

    constructor(readonly options: any) {
      state.clients.push(this);
    }

    get isConnected() {
      return this.connected && !this.disposed;
    }

    private invoke(method: string, args: unknown[]): Promise<any> {
      const call = { method, args } as FakeCall;
      this.calls.push(call);
      const behavior = state.behaviors[method];
      if (behavior) return Promise.resolve().then(() => behavior(args, this));
      return new Promise((resolve, reject) => {
        call.resolve = resolve;
        call.reject = reject;
      });
    }

    callsOf(method: string) {
      return this.calls.filter((call) => call.method === method);
    }

    async start() {
      await this.invoke("start", []);
      this.connected = true;
    }

    hello() {
      return this.invoke("hello", []);
    }

    hasCapability(capability: string) {
      return state.capabilities.has(capability);
    }

    initialize(request: unknown) {
      return this.invoke("initialize", [request]);
    }

    exportModel(request: unknown) {
      return this.invoke("exportModel", [request]);
    }

    exportAnimations(request: unknown) {
      return this.invoke("exportAnimations", [request]);
    }

    exportModels(request: unknown) {
      return this.invoke("exportModels", [request]);
    }

    getAnimationCatalog(assetPath: string) {
      return this.invoke("getAnimationCatalog", [assetPath]);
    }

    exportPaintedVariant(request: unknown) {
      return this.invoke("exportPaintedVariant", [request]);
    }

    shutdown() {
      return this.invoke("shutdown", []);
    }

    dispose() {
      this.disposed = true;
      this.disposeCount += 1;
      state.events.push("dispose");
    }
  }

  /**
   * The one seam between the IPC module and the client implementation. S15-2 moves the IPC module to a
   * client factory; switching this fake over is then a one-line change here, for example
   * `{ ...actual, createWh3AssetHostClient: (options) => new FakeClient(options) }`.
   */
  state.withFakeClient = (actual) => ({ ...actual, Wh3AssetHostClient: FakeClient });

  return state;
});

vi.mock("electron", () => ({
  ipcMain: {
    handle: (name: string, handler: (...args: any[]) => any) => control.handlers.set(name, handler),
    removeHandler: (name: string) => control.handlers.delete(name),
  },
  app: {
    once: (event: string, listener: () => void) => control.appListeners.set(event, listener),
    getPath: () => control.userData,
    getAppPath: () => control.appPath,
    isPackaged: false,
  },
  dialog: { showSaveDialog: (...args: unknown[]) => (control.showSaveDialog as any)(...args) },
}));
vi.mock("../src/wh3AssetHostClient", async (importOriginal) =>
  control.withFakeClient(await importOriginal<Record<string, unknown>>()),
);
vi.mock("../src/appData", () => ({
  default: {
    currentGame: "wh3",
    allVanillaPackNames: [] as string[],
    get gamesToGameFolderPaths() {
      return { wh3: { dataFolder: control.dataFolder } };
    },
  },
}));
vi.mock("../src/modFunctions", () => ({ getDataMod: vi.fn() }));
vi.mock("../src/supportedGames", () => ({ gameToVanillaPacksData: { wh3: [{ name: "data.pack" }] } }));
vi.mock("../src/assetProtocol", () => ({
  getModelPreviewServeTiming: (...args: unknown[]) => control.getModelPreviewServeTiming(...args),
  modelPreviewAssetUrl: (previewId: string, fileName?: string) => `preview://${previewId}/${fileName ?? "model.glb"}`,
  registerModelPreviewFile: (...args: unknown[]) => control.registerModelPreviewFile(...args),
  revokeModelPreviewFile: (...args: unknown[]) => control.revokeModelPreviewFile(...args),
}));
vi.mock("../src/mainWindows", () => ({
  windows: {
    get mainWindow() {
      return control.mainWindow;
    },
  },
}));
vi.mock("../src/openDialog", () => ({
  showOpenDialog: (...args: unknown[]) => (control.showOpenDialog as any)(...args),
}));
vi.mock("../src/wh3AssetHostPacks", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getWh3AssetHostPackPathsForMods: () => control.packPaths,
}));
vi.mock("../src/vanillaPackFilesCache", () => ({ getVanillaPackFilesCachePath: () => "C:\\cache\\vanilla.bin" }));
vi.mock("../src/wh3AssetHostVanillaCache", () => ({
  ensureWh3AssetHostVanillaCache: (...args: unknown[]) => (control.ensureVanillaCache as any)(...args),
}));
vi.mock("../src/packFileSerializer", () => ({
  readPack: (...args: unknown[]) => control.readPack(...args),
  writePack: (...args: unknown[]) => (control.writePack as any)(...args),
}));
vi.mock("../src/schema", () => ({ getSchemaForGame: vi.fn() }));
vi.mock("../src/utility/dbRowCells", () => ({ buildRowFromValues: vi.fn() }));
vi.mock("../src/visuals/unitPainterPack", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  buildUnitPainterPackFiles: (...args: unknown[]) => (control.buildUnitPainterPackFiles as any)(...args),
  buildUnitPainterProjectPackFiles: (...args: unknown[]) => (control.buildUnitPainterProjectPackFiles as any)(...args),
}));

const DDS_CAPABILITY = "exportModel.ddsTextures";
const ASSET = "variantmeshes\\unit.variantmeshdefinition";
const NOT_WINDOWS = "The WH3 model preview host currently requires Windows.";
const TAB_INACTIVE = "WH3AssetHost is no longer needed because its viewer tab is inactive.";

let tempRoot = "";
let originalPlatform: PropertyDescriptor | undefined;
let originalResourcesPath: PropertyDescriptor | undefined;
let processOnceSpy: { mockRestore: () => void } | undefined;

const setPlatform = (platform: string) =>
  Object.defineProperty(process, "platform", { value: platform, configurable: true });

const outputRoot = () => nodePath.join(control.userData, "model-previews");

const helloResult = () => ({ hostVersion: "fake", protocolVersion: 1, capabilities: [], maxFrameBytes: 1 });

/** Writes a file at `<outputRoot>/<outputPath>` (a backslash path, as the host would) and returns its path. */
const writeHostOutput = (outputPath: string) => {
  const target = nodePath.join(outputRoot(), ...outputPath.split("\\"));
  fs.mkdirSync(nodePath.dirname(target), { recursive: true });
  fs.writeFileSync(target, "glb");
  return target;
};

const exportOk = (primaryFile: string) => ({
  success: true,
  primaryFile,
  auxiliaryFiles: [],
  warnings: [],
  errors: [],
});

const useWorkingExports = () => {
  control.behaviors.exportModel = ([request]: any) => exportOk(writeHostOutput(request.outputPath));
  control.behaviors.exportAnimations = ([request]: any) => exportOk(writeHostOutput(request.outputPath));
  control.behaviors.exportModels = ([request]: any) => ({
    exports: request.items.map((item: any) => exportOk(writeHostOutput(item.outputPath))),
  });
};

const load = async () => {
  vi.resetModules();
  await import("../src/wh3AssetHostIpc");
};

const invoke = (name: string, ...args: unknown[]): Promise<any> => {
  const handler = control.handlers.get(name);
  if (!handler) throw new Error(`No IPC handler registered for '${name}'.`);
  return Promise.resolve(handler({}, ...args));
};

const startHost = () => invoke("startWh3AssetHost");
const client = (index = 0) => control.clients[index];
const resetsSent = () => control.sent.filter((entry) => entry.channel === "wh3AssetHostReset").length;
const nextTicks = () => new Promise<void>((resolve) => setTimeout(resolve, 20));

const decisionRequest = (requestId: string) => ({
  protocolVersion: 1,
  requestId,
  command: "decisionRequest" as const,
  decisionType: "missingSkeleton" as const,
  skeletonName: "missing_skeleton",
});

const exportModel = (extra: { animations?: unknown; dds?: boolean } = {}) =>
  invoke("exportVisualsModel", ASSET, [], extra.animations ?? [], [], extra.dds);

const painterArgs = (overrides: Partial<Record<"textures" | "projectState" | "targetPackPath", unknown>> = {}) => [
  ASSET,
  [],
  [],
  overrides.textures ?? [
    {
      fileName: "body.rgba",
      sourceVirtualPath: "variantmeshes\\unit\\body_base_colour.dds",
      width: 1,
      height: 1,
      rgbaBytes: new Uint8Array(4),
    },
  ],
  overrides.projectState ?? {
    activeLayerId: "layer1",
    layers: [{ id: "layer1", name: "Layer", visible: true, opacity: 1, textures: [] }],
  },
  overrides.targetPackPath ?? nodePath.join(tempRoot, "painted.pack"),
];

beforeEach(() => {
  tempRoot = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-wh3-asset-host-ipc-"));
  control.userData = nodePath.join(tempRoot, "userData");
  control.appPath = nodePath.join(tempRoot, "app");
  control.dataFolder = nodePath.join(tempRoot, "data");
  fs.mkdirSync(control.userData, { recursive: true });
  const hostPath = nodePath.join(tempRoot, "WH3AssetHost.exe");
  fs.writeFileSync(hostPath, "");

  control.handlers.clear();
  control.appListeners.clear();
  control.exitListeners.length = 0;
  control.sent.length = 0;
  control.events.length = 0;
  control.clients.length = 0;
  control.behaviors = { start: () => undefined, hello: () => helloResult(), initialize: () => ({}) };
  control.capabilities = new Set([DDS_CAPABILITY]);
  control.packPaths = ["C:\\packs\\a.pack"];
  control.mainWindow = {
    isDestroyed: () => false,
    webContents: {
      send: (channel: string, ...args: unknown[]) => {
        control.sent.push({ channel, args });
        control.events.push(`send:${channel}`);
      },
    },
  };
  for (const mock of [
    control.registerModelPreviewFile,
    control.revokeModelPreviewFile,
    control.getModelPreviewServeTiming,
    control.ensureVanillaCache,
    control.showOpenDialog,
    control.showSaveDialog,
    control.readPack,
    control.writePack,
    control.buildUnitPainterPackFiles,
    control.buildUnitPainterProjectPackFiles,
  ]) {
    mock.mockClear();
  }

  vi.stubEnv("WH3_ASSET_HOST_PATH", hostPath);
  originalPlatform = Object.getOwnPropertyDescriptor(process, "platform");
  originalResourcesPath = Object.getOwnPropertyDescriptor(process, "resourcesPath");
  setPlatform("win32");
  Object.defineProperty(process, "resourcesPath", { value: tempRoot, configurable: true });
  // The module registers a process "exit" hook at import. Capture it instead of leaking a real one.
  const realOnce = process.once.bind(process);
  processOnceSpy = vi.spyOn(process, "once").mockImplementation(((
    event: string,
    listener: (...args: any[]) => void,
  ) => {
    if (event === "exit") {
      control.exitListeners.push(listener);
      return process;
    }
    return realOnce(event as never, listener as never);
  }) as never);
});

afterEach(() => {
  processOnceSpy?.mockRestore();
  processOnceSpy = undefined;
  vi.unstubAllEnvs();
  if (originalPlatform) Object.defineProperty(process, "platform", originalPlatform);
  if (originalResourcesPath) Object.defineProperty(process, "resourcesPath", originalResourcesPath);
  else delete (process as { resourcesPath?: string }).resourcesPath;
  fs.rmSync(tempRoot, { recursive: true, force: true });
});

describe("respondWh3AssetHostDecision", () => {
  it("validates its input, settles a relayed decision once, and refuses a second answer", async () => {
    await load();
    const respond = (...args: unknown[]) => invoke("respondWh3AssetHostDecision", ...args);
    expect(await respond("", "cancelExport")).toEqual({ success: false, error: "A decision request id is required." });
    expect(await respond(42, "cancelExport")).toEqual({ success: false, error: "A decision request id is required." });
    expect(await respond("d1", "maybe")).toEqual({ success: false, error: "Unsupported asset-host decision." });
    expect(await respond("d1", "cancelExport")).toEqual({
      success: false,
      error: "The asset-host decision is no longer pending.",
    });

    expect(await startHost()).toEqual({ success: true });
    const decision = client().options.onDecisionRequest(decisionRequest("d1"));
    expect(control.sent).toContainEqual({ channel: "wh3AssetHostDecisionRequest", args: [decisionRequest("d1")] });

    expect(await respond("d1", "continueWithoutSkeleton")).toEqual({ success: true });
    await expect(decision).resolves.toBe("continueWithoutSkeleton");
    expect(await respond("d1", "cancelExport")).toEqual({
      success: false,
      error: "The asset-host decision is no longer pending.",
    });
  });

  it("answers cancelExport at once when there is no main window", async () => {
    await load();
    await startHost();
    control.mainWindow = null;
    await expect(client().options.onDecisionRequest(decisionRequest("d2"))).resolves.toBe("cancelExport");
  });

  it("answers cancelExport after 110 seconds without a manager answer", async () => {
    await load();
    await startHost();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let answer: string | undefined;
    const decision = client()
      .options.onDecisionRequest(decisionRequest("d3"))
      .then((action: string) => (answer = action));

    await vi.advanceTimersByTimeAsync(109_999);
    expect(answer).toBeUndefined();
    await vi.advanceTimersByTimeAsync(1);
    await decision;
    expect(answer).toBe("cancelExport");
    expect(await invoke("respondWh3AssetHostDecision", "d3", "continueWithoutSkeleton")).toEqual({
      success: false,
      error: "The asset-host decision is no longer pending.",
    });
  });
});

describe("startWh3AssetHost and stopWh3AssetHost", () => {
  it("starts one client for the resolved host executable, then reuses it while connected", async () => {
    await load();
    expect(await startHost()).toEqual({ success: true });
    expect(control.clients).toHaveLength(1);
    expect(client().options.executablePath).toBe(nodePath.join(tempRoot, "WH3AssetHost.exe"));
    expect(typeof client().options.onDecisionRequest).toBe("function");
    expect(client().calls.map((call: any) => call.method)).toEqual(["start", "hello"]);
    expect(control.ensureVanillaCache).toHaveBeenCalledTimes(1);

    expect(await startHost()).toEqual({ success: true });
    expect(control.clients).toHaveLength(1);
  });

  it("constructs a single client for two concurrent starts", async () => {
    let release!: () => void;
    control.behaviors.start = () => new Promise<void>((resolve) => (release = resolve));
    await load();
    const first = startHost();
    const second = startHost();
    await vi.waitFor(() => expect(client()?.callsOf("start")).toHaveLength(1));
    await nextTicks();
    expect(control.clients).toHaveLength(1);

    release();
    expect(await first).toEqual({ success: true });
    expect(await second).toEqual({ success: true });
    expect(control.clients).toHaveLength(1);
    expect(client().callsOf("start")).toHaveLength(1);
    expect(client().callsOf("hello")).toHaveLength(1);
  });

  it("returns success:false and sends wh3AssetHostReset when the start fails, then starts afresh", async () => {
    control.behaviors.start = () => {
      throw new Error("spawn failed");
    };
    await load();
    expect(await startHost()).toEqual({ success: false, error: "spawn failed" });
    expect(client().disposed).toBe(true);
    expect(resetsSent()).toBe(1);

    control.behaviors.start = () => undefined;
    expect(await startHost()).toEqual({ success: true });
    expect(control.clients).toHaveLength(2);
    expect(client(1).isConnected).toBe(true);
  });

  it("reports a missing host executable as success:false", async () => {
    vi.stubEnv("WH3_ASSET_HOST_PATH", nodePath.join(tempRoot, "missing", "WH3AssetHost.exe"));
    await load();
    const result = await startHost();
    expect(result.success).toBe(false);
    expect(result.error).toContain("WH3AssetHost.exe was not found.");
    expect(control.clients).toHaveLength(0);
  });

  it("stop disposes the client, sends a reset, cancels a pending decision and starts a new generation", async () => {
    await load();
    await startHost();
    const decision = client().options.onDecisionRequest(decisionRequest("d4"));
    control.events.length = 0;

    expect(await invoke("stopWh3AssetHost")).toEqual({ success: true });
    expect(client().disposed).toBe(true);
    expect(control.events).toEqual(["dispose", "send:wh3AssetHostReset"]);
    await expect(decision).resolves.toBe("cancelExport");

    // A later start is a new generation with a new client.
    expect(await startHost()).toEqual({ success: true });
    expect(control.clients).toHaveLength(2);
  });

  it("stop during an in-flight start disposes that client and the start reports the inactive tab", async () => {
    let release!: () => void;
    control.behaviors.start = () => new Promise<void>((resolve) => (release = resolve));
    await load();
    const starting = startHost();
    await vi.waitFor(() => expect(client()?.callsOf("start")).toHaveLength(1));

    expect(await invoke("stopWh3AssetHost")).toEqual({ success: true });
    expect(client().disposed).toBe(true);
    expect(resetsSent()).toBeGreaterThanOrEqual(1);

    release();
    expect(await starting).toEqual({ success: false, error: TAB_INACTIVE });
    expect(control.clients).toHaveLength(1);
  });
});

describe("export handlers", () => {
  it("exportVisualsModel initializes the host and exports a model preview", async () => {
    useWorkingExports();
    await load();
    await startHost();

    const result = await exportModel({ animations: ["animations\\a.anim"], dds: true });
    expect(result).toMatchObject({ success: true, warnings: [] });
    expect(result.url).toBe(`preview://${result.previewId}/model.glb`);
    expect(client().callsOf("initialize")[0].args[0]).toEqual({
      packPaths: ["C:\\packs\\a.pack"],
      outputRoot: outputRoot(),
      vanillaPackFilesCachePath: "C:\\cache\\vanilla.bin",
    });
    expect(client().callsOf("exportModel")[0].args[0]).toMatchObject({
      assetPath: ASSET,
      outputPath: `${result.previewId}\\model.glb`,
      animationPaths: ["animations\\a.anim"],
      animationSelections: [{ path: "animations\\a.anim" }],
      variantSelections: [],
      ddsTextures: true,
    });
    expect(control.registerModelPreviewFile).toHaveBeenCalledWith(
      result.previewId,
      nodePath.join(outputRoot(), result.previewId, "model.glb"),
    );
  });

  it("exportVisualsModel only asks for DDS when the host has the capability", async () => {
    useWorkingExports();
    control.capabilities = new Set();
    await load();
    await startHost();
    await exportModel({ dds: true });
    expect(client().callsOf("exportModel")[0].args[0].ddsTextures).toBe(false);
  });

  it("exportVisualsModel rejects an empty asset path without touching the host", async () => {
    await load();
    expect(await invoke("exportVisualsModel", "  ", [], [], [])).toEqual({
      success: false,
      error: "No model asset path was provided.",
    });
    expect(control.clients).toHaveLength(0);
  });

  it("runs queued exports one at a time and initializes the same pack state once", async () => {
    await load();
    await startHost();

    const first = exportModel();
    await vi.waitFor(() => expect(client().callsOf("exportModel")).toHaveLength(1));
    const second = exportModel();
    await nextTicks();
    expect(client().callsOf("exportModel")).toHaveLength(1);
    expect(client().callsOf("initialize")).toHaveLength(1);

    const finish = (index: number) => {
      const call = client().callsOf("exportModel")[index];
      call.resolve(exportOk(writeHostOutput(call.args[0].outputPath)));
    };
    finish(0);
    expect(await first).toMatchObject({ success: true });
    await vi.waitFor(() => expect(client().callsOf("exportModel")).toHaveLength(2));
    finish(1);
    expect(await second).toMatchObject({ success: true });
    expect(client().callsOf("initialize")).toHaveLength(1);
  });

  it("a failed operation disposes the client, sends a reset and the next operation builds a new client", async () => {
    control.behaviors.exportModel = () => {
      throw new Error("host died");
    };
    await load();
    await startHost();

    control.events.length = 0;
    expect(await exportModel()).toEqual({ success: false, error: "host died" });
    expect(client().disposed).toBe(true);
    expect(control.events).toEqual(["dispose", "send:wh3AssetHostReset"]);

    useWorkingExports();
    expect(await exportModel()).toMatchObject({ success: true });
    expect(control.clients).toHaveLength(2);
    expect(client(1).callsOf("initialize")).toHaveLength(1);
  });

  it("a host-reported export failure is returned without disposing the client", async () => {
    control.behaviors.exportModel = () => ({
      success: false,
      primaryFile: null,
      auxiliaryFiles: [],
      warnings: [{ code: "W", message: "careful" }],
      errors: [
        { code: "E", message: "no mesh" },
        { code: "E", message: "" },
      ],
    });
    await load();
    await startHost();

    const result = await exportModel();
    expect(result).toMatchObject({ success: false, error: "no mesh", warnings: ["careful"] });
    expect(client().disposed).toBe(false);
    expect(resetsSent()).toBe(0);
  });

  it("exportVisualsModelAnimations refuses an empty selection and exports the clips otherwise", async () => {
    useWorkingExports();
    await load();
    expect(await invoke("exportVisualsModelAnimations", ASSET, [], [], [])).toEqual({
      success: false,
      error: "No animations were requested.",
    });
    expect(control.clients).toHaveLength(0);

    await startHost();
    const result = await invoke("exportVisualsModelAnimations", ASSET, [], ["animations\\a.anim"], []);
    expect(result).toMatchObject({ success: true });
    expect(result.url).toBe(`preview://${result.previewId}/animations.glb`);
    expect(client().callsOf("exportAnimations")[0].args[0]).toMatchObject({
      assetPath: ASSET,
      outputPath: `${result.previewId}\\animations.glb`,
      animationSelections: [{ path: "animations\\a.anim" }],
      variantSelections: [],
    });
  });

  it("exportVisualsModelBatch caps the items at 100 and registers one preview per item", async () => {
    useWorkingExports();
    await load();
    await startHost();

    const items = Array.from({ length: 101 }, () => ({ variantSelections: [] }));
    const result = await invoke("exportVisualsModelBatch", ASSET, [], [], items);
    expect(result).toMatchObject({ success: true });
    expect(result.items).toHaveLength(100);
    expect(client().callsOf("exportModels")[0].args[0].items).toHaveLength(100);
    expect(control.registerModelPreviewFile).toHaveBeenCalledTimes(100);
    expect(await invoke("exportVisualsModelBatch", ASSET, [], [], [])).toEqual({
      success: false,
      error: "At least one comparison model is required.",
    });
  });

  it("exportVisualsModelBatch removes its output when an item fails", async () => {
    control.behaviors.exportModels = ([request]: any) => ({
      exports: request.items.map((item: any, index: number) =>
        index === 1
          ? { success: false, primaryFile: null, auxiliaryFiles: [], warnings: [], errors: [{ message: "bad item" }] }
          : exportOk(writeHostOutput(item.outputPath)),
      ),
    });
    await load();
    await startHost();

    const result = await invoke("exportVisualsModelBatch", ASSET, [], [], [{}, {}, {}]);
    expect(result).toMatchObject({ success: false, error: "bad item" });
    expect(control.registerModelPreviewFile).not.toHaveBeenCalled();
    expect(fs.readdirSync(outputRoot())).toEqual([]);
  });

  it("getVisualsModelAnimationCatalog passes the trimmed asset path to the host", async () => {
    const catalog = { success: true, assetPath: ASSET, hasSkeletonFile: true, animations: [], diagnostics: [] };
    control.behaviors.getAnimationCatalog = () => catalog;
    await load();
    await startHost();

    expect(await invoke("getVisualsModelAnimationCatalog", `  ${ASSET} `, [])).toEqual(catalog);
    expect(client().callsOf("getAnimationCatalog")[0].args).toEqual([ASSET]);
  });
});

describe("non-Windows platforms", () => {
  it("every export and catalog handler answers 'requires Windows' without constructing a client", async () => {
    await load();
    setPlatform("linux");
    const results = [
      await invoke("exportVisualsModel", ASSET, [], [], []),
      await invoke("exportVisualsModelAnimations", ASSET, [], ["animations\\a.anim"], []),
      await invoke("exportVisualsModelBatch", ASSET, [], [], [{}]),
      await invoke("getVisualsModelAnimationCatalog", ASSET, []),
      await invoke("exportUnitPainterTextures", ...painterArgs()),
    ];
    for (const result of results) expect(result).toEqual({ success: false, error: NOT_WINDOWS });
    expect(control.clients).toHaveLength(0);
  });
});

describe("preview bookkeeping handlers", () => {
  it("reportVisualsModelPreviewTiming sanitizes the report and logs one line", async () => {
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    control.getModelPreviewServeTiming.mockReturnValue(undefined);
    await load();

    expect(await invoke("reportVisualsModelPreviewTiming", null)).toEqual({ success: false });
    expect(await invoke("reportVisualsModelPreviewTiming", "text")).toEqual({ success: false });
    expect(log).not.toHaveBeenCalled();

    const result = await invoke("reportVisualsModelPreviewTiming", {
      previewId: "p1",
      assetPath: "a.vmd",
      totalMs: 12.34,
      exportRoundTripMs: "bad",
      main: { totalMs: Number.NaN, glbBytes: 10.4 },
    });
    expect(result).toEqual({ success: true });
    expect(control.getModelPreviewServeTiming).toHaveBeenCalledWith("p1");
    expect(log).toHaveBeenCalledTimes(1);
    const line = String(log.mock.calls[0][0]);
    expect(line).toContain('asset="a.vmd"');
    expect(line).toContain("total=12.3ms");
    expect(line).toContain("exportRoundTrip=0.0ms");
    expect(line).toContain("main=0.0ms(");
    expect(line).toContain("glbBytes=10");
  });

  it("releaseVisualsModelPreview revokes the preview and removes its directory", async () => {
    useWorkingExports();
    await load();
    await startHost();
    const result = await exportModel();
    const directory = nodePath.join(outputRoot(), result.previewId);
    expect(fs.existsSync(directory)).toBe(true);

    expect(await invoke("releaseVisualsModelPreview", "")).toEqual({ success: true });
    expect(control.revokeModelPreviewFile).not.toHaveBeenCalled();

    expect(await invoke("releaseVisualsModelPreview", result.previewId)).toEqual({ success: true });
    expect(control.revokeModelPreviewFile).toHaveBeenCalledWith(result.previewId);
    expect(fs.existsSync(directory)).toBe(false);
  });
});

describe("unit painter handlers", () => {
  it("openUnitPainterProject returns canceled when the dialog is dismissed, without a host", async () => {
    control.showOpenDialog.mockResolvedValue({ canceled: true, filePaths: [] });
    await load();
    expect(await invoke("openUnitPainterProject", undefined)).toEqual({ success: false, canceled: true });
    expect(control.clients).toHaveLength(0);
  });

  it("openUnitPainterProject refuses a pack without a unit-painter manifest, without a host", async () => {
    control.readPack.mockResolvedValue({ packedFiles: [] });
    await load();
    const packPath = nodePath.join(tempRoot, "plain.pack");
    expect(await invoke("openUnitPainterProject", packPath)).toEqual({
      success: false,
      error: "This pack is not an editable WHMM unit-painter project.",
    });
    expect(control.readPack).toHaveBeenCalledWith(packPath, { skipParsingTables: true });
    expect(control.clients).toHaveLength(0);
  });

  it("exportUnitPainterTextures stages the texture, exports through the host and writes the pack", async () => {
    let stagedBytes = -1;
    control.behaviors.exportPaintedVariant = ([request]: any) => {
      stagedBytes = fs.statSync(nodePath.join(outputRoot(), request.textures[0].rgbaPath)).size;
      return { success: true, variantMeshVirtualPath: ASSET, files: [], warnings: [], errors: [] };
    };
    await load();
    await startHost();

    const packPath = nodePath.join(tempRoot, "painted.pack");
    const result = await invoke("exportUnitPainterTextures", ...painterArgs());
    expect(result).toEqual({
      success: true,
      packPath,
      files: ["project.json"],
      variantMeshPath: ASSET,
      warnings: [],
    });
    const request = client().callsOf("exportPaintedVariant")[0].args[0];
    expect(request).toMatchObject({
      assetPath: ASSET,
      variantName: expect.any(String),
      variantSelections: [],
      textures: [{ sourceVirtualPath: "variantmeshes\\unit\\body_base_colour.dds", width: 1, height: 1 }],
    });
    expect(stagedBytes).toBe(4);
    expect(control.writePack).toHaveBeenCalledWith([{ name: "project.json" }], packPath);
    // The staging directory is removed again.
    expect(fs.readdirSync(outputRoot()).filter((name) => name.startsWith("unit-painter-"))).toEqual([]);
  });

  it("exportUnitPainterTextures disposes the host when the painted export throws", async () => {
    control.behaviors.exportPaintedVariant = () => {
      throw new Error("painter host died");
    };
    await load();
    await startHost();

    control.events.length = 0;
    expect(await invoke("exportUnitPainterTextures", ...painterArgs())).toEqual({
      success: false,
      error: "painter host died",
    });
    expect(client().disposed).toBe(true);
    expect(control.events).toEqual(["dispose", "send:wh3AssetHostReset"]);
    expect(control.writePack).not.toHaveBeenCalled();
  });

  it("exportUnitPainterTextures validates its payload before reaching the host", async () => {
    await load();
    expect(await invoke("exportUnitPainterTextures", ...painterArgs({ projectState: {} }))).toEqual({
      success: false,
      error: "The unit painter layer project payload is invalid.",
    });
    expect(await invoke("exportUnitPainterTextures", ...painterArgs({ textures: "nope" }))).toEqual({
      success: false,
      error: "The painted texture export payload is invalid.",
    });
    expect(control.clients).toHaveLength(0);
  });
});

describe("app exit", () => {
  it("disposes the host synchronously on before-quit and does nothing the second time", async () => {
    useWorkingExports();
    await load();
    await startHost();
    const preview = await exportModel();

    const beforeQuit = control.appListeners.get("before-quit");
    expect(beforeQuit).toBeTypeOf("function");
    expect(control.exitListeners).toHaveLength(1);

    control.events.length = 0;
    beforeQuit!();
    // No await: everything below must already have happened before the handler returned.
    expect(client().disposed).toBe(true);
    expect(client().disposeCount).toBe(1);
    expect(control.events).toEqual(["dispose", "send:wh3AssetHostReset"]);
    expect(control.revokeModelPreviewFile).toHaveBeenCalledWith(preview.previewId);

    const revokes = control.revokeModelPreviewFile.mock.calls.length;
    beforeQuit!();
    control.exitListeners[0]();
    expect(client().disposeCount).toBe(1);
    expect(control.events).toEqual(["dispose", "send:wh3AssetHostReset"]);
    expect(control.revokeModelPreviewFile.mock.calls.length).toBe(revokes);
    expect(control.clients).toHaveLength(1);
  });

  it("refuses to start a host once the app is quitting", async () => {
    await load();
    control.appListeners.get("before-quit")!();
    expect(await startHost()).toEqual({ success: false, error: "WH3AssetHost is shutting down." });
    expect(control.clients).toHaveLength(0);
  });
});
