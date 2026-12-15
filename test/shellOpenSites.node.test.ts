// S19-0/S19-2: contract of the 12 sites that open a file, folder or URL (A-L in s19/audit.md §3). Written against
// Electron's `shell` (S19-0); since S19-2 the sites go through `src/backend/shellOpen.ts`, and only
// `test/helpers/shellOpenMock.ts` names the opener (the mocked `shell_open` backend command), so the adapters run.
//   A openFolderInExplorer (showItemInFolder)   B openDirectoryInExplorer (openPath)   C openDiagnosticPath
//   D openInSteam (IPC)                          E openPack                              F openWorkshopOptimizerReport
//   G openVisualAssetCheckReport                 H showVisualAssetCheckReportInFolder    I window-open handler (index.ts)
//   J openSavedFileForManualRun (nodeExecutor)   K flowsNative.openSavedFile             L Dump to TSV (two sites)
// Not covered: D's internal call after a Workshop update (uploadMod/updateMod -> forked Steam child -> `success`
// message), which needs the whole upload pipeline (listed mod, upload folder, thumbnail, hard links, a fake child).
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { loadFresh, type DriverState, type Loaded } from "./helpers/visualsSessionDriver";
import { openers, resetOpeners } from "./helpers/shellOpenMock";
import { asWritable } from "./helpers/writableAppData";
import { createTauriApi } from "../src/platform/tauriApi";

const state = vi.hoisted(() => ({
  userData: "",
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  listeners: new Map<string, (...args: unknown[]) => unknown>(),
  protocolHandler: undefined as undefined | ((request: { url: string }) => Promise<Response> | Response),
  sent: [] as Array<[string, ...unknown[]]>,
  windowOpenHandler: undefined as undefined | ((details: { url: string }) => { action: string }),
  clipboardWrite: undefined as unknown as (text: string) => Promise<void>,
  visualCheck: { reportPath: "" },
  nativeAvailable: false,
  /** Answer of the Rust `app_diagnostic_path` command (its own texts are tested in diagnostics_tests.rs). */
  diagnosticPath: (async () => ({})) as (args: { target: string }) => Promise<{ path?: string; error?: string }>,
}));

vi.mock("electron", async () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  // Anything not named answers a resolved promise, so `loadURL(...).catch(...)` and friends work.
  const lenient = (explicit: Record<string, unknown>) =>
    new Proxy(explicit, {
      get: (target, property) =>
        property in target ? target[property as string] : property === "then" ? undefined : () => Promise.resolve(),
    });
  const webContents = lenient({
    setWindowOpenHandler: (handler: (details: { url: string }) => { action: string }) => {
      state.windowOpenHandler = handler;
    },
    send: (...args: [string, ...unknown[]]) => state.sent.push(args),
    id: 1,
    getURL: () => "",
    isLoading: () => false,
    isCrashed: () => false,
  });
  const BrowserWindow = Object.assign(
    function () {
      return lenient({ webContents, isDestroyed: () => false, isMinimized: () => false });
    },
    { getAllWindows: () => [], getFocusedWindow: () => null, fromWebContents: () => null },
  );
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : `${state.userData}/${name}`),
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      requestSingleInstanceLock: () => true,
      commandLine: { appendSwitch: () => undefined },
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: (channel: string) => state.handlers.delete(channel),
      handle: (channel: string, fn: (...args: unknown[]) => unknown) => state.handlers.set(channel, fn),
      removeAllListeners: (channel: string) => state.listeners.delete(channel),
      removeListener: () => undefined,
      on: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
      once: (channel: string, fn: (...args: unknown[]) => unknown) => state.listeners.set(channel, fn),
    },
    BrowserWindow,
    clipboard: { writeText: (text: string) => state.clipboardWrite(text) },
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: { setApplicationMenu: () => undefined },
    autoUpdater: stub(),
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
// The global test setup mocks the adapter; these tests run the real one over the mocked backend command.
vi.unmock("../src/backend/shellOpen");
vi.mock("../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/main")>();
  const { shellOpenBackendMock } = await import("./helpers/shellOpenMock");
  return {
    ...actual,
    getMainBackend: () => shellOpenBackendMock(),
    // Only the diagnostic path lookup is answered by the test; every other command is the real one.
    createMainCommands: () =>
      new Proxy({} as Record<string, unknown>, {
        get: (_target, property: string) =>
          property === "appDiagnosticPath"
            ? (args: { target: string }) => state.diagnosticPath(args)
            : (actual.createMainCommands() as unknown as Record<string, unknown>)[property],
      }) as unknown as ReturnType<typeof actual.createMainCommands>,
  };
});
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: { getFile: () => ({ path: "C:\\logs\\main.log" }) }, console: {} },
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
vi.mock("electron-window-state", () => ({
  default: () => ({ x: 0, y: 0, width: 1, height: 1, manage: () => undefined }),
}));
vi.mock("electron-squirrel-startup", () => ({ default: false }));
vi.mock("../src/appControl/server", () => ({ startAppControlServer: () => undefined }));
vi.mock("../src/native/zstd", () => ({ decompress: vi.fn(async (input: Uint8Array) => input) }));
// G and H: a finished check without running the AssetHost.
vi.mock("../src/workshopModOptimizer/nativeOptimizer", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/workshopModOptimizer/nativeOptimizer")>();
  return {
    ...actual,
    runNativeVisualAssetCheck: async () => ({
      status: "done",
      report: { reportPath: state.visualCheck.reportPath, modPath: "C:\\mods\\a.pack", modName: "a.pack" },
    }),
  };
});
vi.mock("../src/wh3AssetHostSetup", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/wh3AssetHostSetup")>();
  return { ...actual, resolveWh3AssetHostExecutablePath: () => "C:\\host\\WH3AssetHost.exe" };
});
vi.mock("../src/native/loader", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/native/loader")>();
  return { ...actual, getNativeBinding: () => (state.nativeAvailable ? {} : undefined) };
});
vi.mock("../src/vanillaPackFilesCache", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/vanillaPackFilesCache")>();
  return { ...actual, getVanillaPackFilesCachePath: () => "C:\\cache\\vanilla.bin" };
});

const ROOT = path.join(os.tmpdir(), "s19-0", `shell-${process.pid}`);
const GAME = path.join(ROOT, "game");
const failure = new Error("shell exploded");
const sentOn = (channel: string) => state.sent.filter(([name]) => name === channel).map(([, ...args]) => args);
const listener = (channel: string) => state.listeners.get(channel)!;
const event = { sender: {}, reply: () => undefined };
let loaded: Loaded;

beforeAll(async () => {
  fs.mkdirSync(GAME, { recursive: true });
  fs.writeFileSync(path.join(GAME, "script_log_2024.txt"), "x");
  loaded = await loadFresh(state as DriverState, {
    userData: ROOT,
    allVanillaPackNames: ["db.pack"],
    dataFolder: path.join(GAME, "data"),
    skipSchema: true,
    webContentsSend: (channel, ...args) => state.sent.push([channel, ...args]),
  });
}, 60_000);
afterAll(() => fs.rmSync(ROOT, { recursive: true, force: true }));

let warn: ReturnType<typeof vi.spyOn>;
let error: ReturnType<typeof vi.spyOn>;
let log: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  resetOpeners();
  state.sent.length = 0;
  state.clipboardWrite = async () => undefined;
  log = vi.spyOn(console, "log").mockImplementation(() => undefined);
  warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
  error = vi.spyOn(console, "error").mockImplementation(() => undefined);
});

describe("A openFolderInExplorer", () => {
  it("reveals the renderer's path and sends nothing back", () => {
    listener("openFolderInExplorer")(event, "C:\\mods\\a.pack");
    expect(openers.showItemInFolder).toHaveBeenCalledExactlyOnceWith("C:\\mods\\a.pack");
    expect(state.sent).toEqual([]);
  });

  it("a throwing reveal does not throw from the listener; the adapter logs it", async () => {
    openers.showItemInFolder.mockImplementation(() => {
      throw failure;
    });
    expect(() => listener("openFolderInExplorer")(event, "C:\\mods\\a.pack")).not.toThrow();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(error).toHaveBeenCalledWith("Failed to show item in folder:", "C:\\mods\\a.pack", failure);
    expect(state.sent).toEqual([]);
  });
});

describe("B openDirectoryInExplorer and E openPack", () => {
  it.each(["openDirectoryInExplorer", "openPack"])(
    "%s opens the path without waiting and drops the result",
    async (channel) => {
      openers.openPath.mockResolvedValue("");
      listener(channel)(event, "C:\\mods\\a.pack");
      expect(openers.openPath).toHaveBeenCalledExactlyOnceWith("C:\\mods\\a.pack");
      openers.openPath.mockResolvedValue("Failed to open path");
      listener(channel)(event, "C:\\mods\\b.pack");
      await Promise.resolve();
      expect(openers.openPath).toHaveBeenLastCalledWith("C:\\mods\\b.pack");
      // The error string is dropped: no log, toast or message. (A rejection would be an unhandled rejection; the
      // adapter's openPathNative never rejects, so it is not exercised here.)
      expect(state.sent).toEqual([]);
      expect(warn).not.toHaveBeenCalled();
      expect(error).not.toHaveBeenCalled();
    },
  );
});

describe("C openDiagnosticPath", () => {
  const call = (target: string, copy = false) => loaded.call("openDiagnosticPath", target, copy);
  const answersPath = (path: string) => {
    state.diagnosticPath = vi.fn(async () => ({ path }));
    return state.diagnosticPath as ReturnType<typeof vi.fn>;
  };

  // The lookup itself (log file, folder, latest script log, the error texts) is the Rust `app_diagnostic_path` command,
  // covered by `diagnostics_tests.rs`; the handler copies or opens what it answers.
  it.each([
    ["appLogFile", "C:\\logs\\main.log"],
    ["appLogsFolder", "C:\\logs"],
    ["latestGameScriptLog", "C:\\game\\script_log_2024.txt"],
  ])("opens the %s path and answers success", async (target, expectedPath) => {
    const lookup = answersPath(expectedPath);
    expect(await call(target)).toEqual({ success: true, path: expectedPath });
    expect(lookup).toHaveBeenCalledExactlyOnceWith({ target });
    expect(openers.openPath).toHaveBeenCalledExactlyOnceWith(expectedPath);
  });

  it("answers the opener's error string unchanged", async () => {
    answersPath("C:\\logs\\main.log");
    openers.openPath.mockResolvedValue("Failed to open path");
    expect(await call("appLogFile")).toEqual({
      success: false,
      path: "C:\\logs\\main.log",
      error: "Failed to open path",
    });
  });

  it("answers a rejection's message as an open error (openPathNative never rejects)", async () => {
    answersPath("C:\\logs\\main.log");
    openers.openPath.mockRejectedValue(failure);
    expect(await call("appLogFile")).toEqual({ success: false, path: "C:\\logs\\main.log", error: "shell exploded" });
  });

  it("copies the path with the clipboard and does not open it", async () => {
    answersPath("C:\\logs\\main.log");
    const written: string[] = [];
    state.clipboardWrite = async (text) => void written.push(text);
    expect(await call("appLogFile", true)).toEqual({ success: true, path: "C:\\logs\\main.log" });
    expect(written).toEqual(["C:\\logs\\main.log"]);
    expect(openers.openPath).not.toHaveBeenCalled();
  });

  it("answers the lookup's error and a failing command without opening", async () => {
    state.diagnosticPath = async () => ({ error: "The game folder is not configured." });
    expect(await call("latestGameScriptLog")).toEqual({ success: false, error: "The game folder is not configured." });
    state.diagnosticPath = async () => {
      throw failure;
    };
    expect(await call("appLogFile")).toEqual({ success: false, error: "shell exploded" });
    expect(openers.openPath).not.toHaveBeenCalled();
  });
});

describe("exportModsToClipboard and exportModNamesToClipboard", () => {
  it("copy the same text the Tauri shim copies", async () => {
    const mod = (overrides: Record<string, unknown>) =>
      ({ name: "a.pack", humanName: "", isEnabled: true, workshopId: "", ...overrides }) as unknown as Mod;
    const mods = [
      mod({ name: "z.pack", humanName: "Zeta", workshopId: "300", loadOrder: 2 }),
      mod({ name: "Local Mod.pack", humanName: "Local", loadOrder: 1 }),
      mod({ name: "off.pack", humanName: "Off", isEnabled: false }),
      mod({ name: "noname.pack", humanName: "" }),
      mod({ name: "b.pack", humanName: "Alpha", workshopId: "100" }),
    ];
    const electronTexts: string[] = [];
    state.clipboardWrite = async (text) => void electronTexts.push(text);
    await listener("exportModsToClipboard")(event, mods, mods);
    await listener("exportModNamesToClipboard")(event, mods);
    const tauriTexts: string[] = [];
    const api = createTauriApi({
      subscribeBackendEvents: () => () => {},
      commands: { appCopyText: async (text: string) => void tauriTexts.push(text) } as never,
    }) as unknown as Record<string, (...args: unknown[]) => unknown>;
    api.exportModsToClipboard(mods, mods);
    api.exportModNamesToClipboard(mods);
    expect(electronTexts).toHaveLength(2);
    expect(electronTexts[1]).toBe("Alpha\nLocal\nZeta");
    expect(tauriTexts).toEqual(electronTexts);
  });
});

describe("D openInSteam", () => {
  const url = "https://steamcommunity.com/sharedfiles/filedetails/?id=1";
  const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

  it("opens steam://openurl/<url> and logs nothing on success", async () => {
    listener("openInSteam")(event, url);
    await settle();
    expect(openers.openExternal).toHaveBeenCalledExactlyOnceWith(`steam://openurl/${url}`);
    expect(state.sent).toEqual([]);
    expect(error).not.toHaveBeenCalled();
  });

  it("on failure logs the error and tells the renderer with the inner url only", async () => {
    openers.openExternal.mockRejectedValue(failure);
    listener("openInSteam")(event, url);
    await settle();
    expect(error).toHaveBeenCalledWith(
      "Failed to open Steam URL:",
      expect.objectContaining({ message: "shell exploded" }),
    );
    expect(sentOn("handleLog")).toEqual([[`Failed to open Steam URL: ${url}`]]);
  });
});

describe("F openWorkshopOptimizerReport", () => {
  const modName = "report-mod.pack";
  const reportFile = async () => {
    const { getWorkshopOptimizerCache } = await import("../src/workshopModOptimizer/runtime");
    return getWorkshopOptimizerCache(loaded.appData.gamesToGameFolderPaths.wh3.gamePath).reportPathFor(modName);
  };

  it("opens an existing report and answers success", async () => {
    const file = await reportFile();
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, "report");
    expect(await loaded.call("openWorkshopOptimizerReport", modName)).toEqual({ success: true });
    expect(openers.openPath).toHaveBeenCalledExactlyOnceWith(file);
    expect(sentOn("addToast")).toEqual([]);
  });

  it("answers and toasts the opener's error string", async () => {
    openers.openPath.mockResolvedValue("Failed to open path");
    expect(await loaded.call("openWorkshopOptimizerReport", modName)).toEqual({
      success: false,
      error: "Failed to open path",
    });
    expect(sentOn("addToast")).toEqual([
      [expect.objectContaining({ type: "info", messages: ["Failed to open path"] })],
    ]);
  });

  it("does not open a missing report and toasts the missing text", async () => {
    const result = await loaded.call("openWorkshopOptimizerReport", "missing.pack");
    expect(result.success).toBe(false);
    expect(openers.openPath).not.toHaveBeenCalled();
    expect(sentOn("addToast")).toEqual([[expect.objectContaining({ type: "info", messages: [result.error] })]]);
  });
});

describe("G openVisualAssetCheckReport and H showVisualAssetCheckReportInFolder", () => {
  const finishCheck = async () => {
    state.nativeAvailable = true;
    state.visualCheck.reportPath = path.join(ROOT, "check-report.txt");
    fs.writeFileSync(state.visualCheck.reportPath, "r");
    await loaded.call("startVisualAssetCheck", { name: "a.pack", path: "C:\\mods\\a.pack" });
    for (let tries = 0; tries < 50; tries++) {
      if ((await loaded.call("getVisualAssetCheckState")).state === "done") return;
      await new Promise((resolve) => setTimeout(resolve, 10));
    }
    throw new Error("the visual check never finished");
  };

  it("answers the missing-report error before any check finished", async () => {
    const missing = { success: false, error: "The report file no longer exists." };
    expect(await loaded.call("openVisualAssetCheckReport")).toEqual(missing);
    expect(await loaded.call("showVisualAssetCheckReportInFolder")).toEqual(missing);
    expect(openers.openPath).not.toHaveBeenCalled();
    expect(openers.showItemInFolder).not.toHaveBeenCalled();
  });

  it("returns addon-off HOST_MISSING immediately and publishes failed state", async () => {
    state.nativeAvailable = false;
    try {
      expect(await loaded.call("startVisualAssetCheck", { name: "a.pack", path: "C:\\mods\\a.pack" })).toEqual({
        success: false,
        code: "HOST_MISSING",
      });
      expect(await loaded.call("getVisualAssetCheckState")).toMatchObject({ state: "failed", code: "HOST_MISSING" });
    } finally {
      state.nativeAvailable = true;
    }
  });

  it("G opens the report; H reveals it; an open error string is answered", async () => {
    await finishCheck();
    expect(await loaded.call("openVisualAssetCheckReport")).toEqual({ success: true });
    expect(openers.openPath).toHaveBeenLastCalledWith(state.visualCheck.reportPath);
    openers.openPath.mockResolvedValue("Failed to open path");
    expect(await loaded.call("openVisualAssetCheckReport")).toEqual({ success: false, error: "Failed to open path" });
    expect(await loaded.call("showVisualAssetCheckReportInFolder")).toEqual({ success: true });
    expect(openers.showItemInFolder).toHaveBeenCalledExactlyOnceWith(state.visualCheck.reportPath);
  });

  it("G answers the open error as a failure when the opener rejects (openPathNative never rejects)", async () => {
    openers.openPath.mockRejectedValue(failure);
    expect(await loaded.call("openVisualAssetCheckReport")).toEqual({ success: false, error: "shell exploded" });
  });

  it("H answers success when the reveal throws (showItemInFolderNative never rejects)", async () => {
    openers.showItemInFolder.mockImplementation(() => {
      throw failure;
    });
    expect(await loaded.call("showVisualAssetCheckReportInFolder")).toEqual({ success: true });
  });
});

describe("J openSavedFileForManualRun (Save changes node)", () => {
  const save = async (outputDirectory: string) => {
    const [{ default: appData }, { executeNodeAction }] = await Promise.all([
      import("../src/appData"),
      import("../src/nodeExecutor"),
    ]);
    asWritable(appData).currentGame = "wh3";
    appData.gamesToGameFolderPaths.wh3.gamePath = outputDirectory;
    const result = await executeNodeAction({
      nodeId: "save_changes_1",
      nodeType: "savechanges",
      textValue: "",
      config: { packName: "manual-output", packedFileName: "output.txt", openInWindows: true },
      inputData: { type: "Text", text: "saved text" },
    });
    return { result, expectedPath: path.join(outputDirectory, "whmm_flows", "manual-output.pack") };
  };
  const dir = () => fs.mkdtempSync(path.join(ROOT, "j-"));

  it("opens the new pack and logs nothing when the open succeeds", async () => {
    const { result, expectedPath } = await save(dir());
    expect(result.success).toBe(true);
    expect(openers.openPath).toHaveBeenCalledExactlyOnceWith(expectedPath);
    expect(warn).not.toHaveBeenCalled();
  });

  it("warns with the opener's error string and still succeeds", async () => {
    openers.openPath.mockResolvedValue("Failed to open path");
    const { result, expectedPath } = await save(dir());
    expect(result.success).toBe(true);
    expect(warn).toHaveBeenCalledWith(`Failed to open saved file ${expectedPath}: Failed to open path`);
  });

  it("warns with the rejection's message as an error string and still succeeds", async () => {
    openers.openPath.mockRejectedValue(failure);
    const { result, expectedPath } = await save(dir());
    expect(result.success).toBe(true);
    expect(warn).toHaveBeenCalledWith(`Failed to open saved file ${expectedPath}: shell exploded`);
  });
});

describe("K flowsNative.openSavedFile", () => {
  const open = async (inWindows: boolean) => {
    const { flowsNative } = await import("../src/utility/flowsNative");
    await flowsNative.openSavedFile({ path: "C:\\game\\whmm_flows\\a.pack", inViewer: false, inWindows });
  };

  it("opens the file in the shell only when asked", async () => {
    await open(false);
    expect(openers.openPath).not.toHaveBeenCalled();
    await open(true);
    expect(openers.openPath).toHaveBeenCalledExactlyOnceWith("C:\\game\\whmm_flows\\a.pack");
    expect(warn).not.toHaveBeenCalled();
  });

  it("warns on an error string and on a rejection (as its message), and never throws", async () => {
    openers.openPath.mockResolvedValue("Failed to open path");
    await open(true);
    expect(warn).toHaveBeenCalledWith("Failed to open saved file C:\\game\\whmm_flows\\a.pack: Failed to open path");
    openers.openPath.mockRejectedValue(failure);
    await open(true);
    expect(warn).toHaveBeenCalledWith("Failed to open saved file C:\\game\\whmm_flows\\a.pack: shell exploded");
  });
});

describe("L Dump to TSV opens the file", () => {
  const field = (name: string, value: string) => ({
    name,
    type: "StringU8",
    fields: [{ type: "String", val: value }],
    resolvedKeyValue: value,
    isKey: name === "key",
  });
  const dbField = (name: string) => ({
    name,
    field_type: "StringU8",
    is_key: name === "key",
    default_value: "",
    is_filename: false,
    is_reference: [],
    description: "",
    ca_order: 0,
    is_bitwise: 0,
    enum_values: {},
  });
  const table = {
    name: "db\\x_tables\\data__",
    schemaFields: [field("key", "a"), field("other", "b")],
    tableSchema: { version: 1, fields: [dbField("key"), dbField("other")] },
  };
  const inputs = {
    TableSelection: {
      type: "TableSelection",
      tables: [{ table, fileName: "db\\x_tables\\data__" }],
      sourceFiles: [],
      tableCount: 1,
    },
    ChangedColumnSelection: {
      type: "ChangedColumnSelection",
      adjustedInputData: {
        type: "ColumnSelection",
        columns: [
          {
            tableName: "db\\x_tables",
            fileName: "f",
            sourcePack: {},
            sourceTable: table,
            selectedColumns: [],
            data: [],
          },
        ],
        sourceTables: [],
        selectedColumnCount: 0,
      },
      originalData: {},
      appliedFormula: "x",
    },
  };
  const dump = async (kind: keyof typeof inputs) => {
    const [{ default: appData }, { executeNodeAction }] = await Promise.all([
      import("../src/appData"),
      import("../src/nodeExecutor"),
    ]);
    const outputDirectory = fs.mkdtempSync(path.join(ROOT, "l-"));
    asWritable(appData).currentGame = "wh3";
    appData.gamesToGameFolderPaths.wh3.gamePath = outputDirectory;
    const result = await executeNodeAction({
      nodeId: "dump_1",
      nodeType: "dumptotsv",
      textValue: "",
      config: { filename: "dump.tsv", openInWindows: true },
      inputData: inputs[kind] as never,
    });
    return { result, outputPath: path.join(outputDirectory, "dump.tsv") };
  };

  it.each(["TableSelection", "ChangedColumnSelection"] as const)(
    "%s: opens the TSV and logs the shell output",
    async (kind) => {
      const { result, outputPath } = await dump(kind);
      expect(result.success).toBe(true);
      expect(openers.openPath).toHaveBeenCalledExactlyOnceWith(outputPath);
      expect(log).toHaveBeenCalledWith("shell output:", "");
      openers.openPath.mockResolvedValue("Failed to open path");
      const failed = await dump(kind);
      expect(failed.result.success).toBe(true);
      expect(log).toHaveBeenCalledWith("shell output:", "Failed to open path");
    },
  );

  it.each(["TableSelection", "ChangedColumnSelection"] as const)(
    "%s still succeeds when openPath rejects (openPathNative never rejects)",
    async (kind) => {
      openers.openPath.mockRejectedValue(failure);
      const { result, outputPath } = await dump(kind);
      expect(fs.existsSync(outputPath)).toBe(true);
      expect(result).toMatchObject({ success: true });
      expect(log).toHaveBeenCalledWith("shell output:", "shell exploded");
    },
  );
});

// Last: importing src/index.ts replaces console.log/warn/error with electron-log forwarders.
describe("I window-open handler (src/index.ts)", () => {
  it("opens the url in the shell and denies the window; a rejection is caught and logged", async () => {
    const saved = { log: console.log, warn: console.warn, error: console.error };
    try {
      // Webpack-plugin constants `createWindow` reads.
      vi.stubGlobal("MAIN_WINDOW_PRELOAD_WEBPACK_ENTRY", "preload.js");
      vi.stubGlobal("MAIN_WINDOW_WEBPACK_ENTRY", "main_window");
      vi.resetModules();
      await import("../src/index");
      // `createWindow` registers the handler inside `i18n.on("loaded")`.
      (await import("../src/configs/i18next.config")).default.emit("loaded");
      for (let tries = 0; tries < 100 && !state.windowOpenHandler; tries++) await new Promise((r) => setTimeout(r, 10));
      const handler = state.windowOpenHandler;
      expect(handler).toBeTypeOf("function");
      expect(handler!({ url: "https://github.com/x" })).toEqual({ action: "deny" });
      expect(openers.openExternal).toHaveBeenCalledExactlyOnceWith("https://github.com/x");

      // A rejected open is caught and logged; the window is still denied. (index.ts replaced console.error above.)
      const errorSpy = vi.spyOn(console, "error").mockImplementation(() => undefined);
      openers.openExternal.mockRejectedValue(failure);
      expect(handler!({ url: "file:///x" })).toEqual({ action: "deny" });
      expect(openers.openExternal).toHaveBeenLastCalledWith("file:///x");
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(errorSpy).toHaveBeenCalledWith(
        "Failed to open external URL:",
        "file:///x",
        expect.objectContaining({ message: "shell exploded" }),
      );
    } finally {
      Object.assign(console, saved);
    }
  }, 60_000);
});
