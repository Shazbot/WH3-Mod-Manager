import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({
  app: { getPath: vi.fn(() => "C:/userData") },
}));
vi.mock("../src/backend/shellOpen", () => ({
  openExternalNative: vi.fn(async () => undefined),
  openPathNative: vi.fn(async () => ""),
  showItemInFolderNative: vi.fn(),
}));

import appData from "../src/appData";
import { BackendCommandError } from "../src/backend/client";
import { getNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { DBNameToDBVersions, getSchemaFilePath } from "../src/schema";
import { RUST_FLOW_NODE_TYPES } from "./helpers/flowParity/coveredNodeTypes";
import {
  VANILLA_CACHE_NODE_TYPES,
  buildManualGraphArgs,
  graphNeedsVanillaCaches,
  executeManualGraphNatively,
  flowsNative,
  invalidateLaunchCache,
  toManualGraphResult,
  type FlowsCommands,
  type ManualGraphRequest,
} from "../src/utility/flowsNative";
import { writableAppData } from "./helpers/writableAppData";

import { asWritable } from "./helpers/writableAppData";
const env = process.env;
const isAddonOn = () => getNativeBinding() !== undefined;

const graph = (...types: string[]): ManualGraphRequest => ({
  nodes: types.map((type, index) => ({ id: `n${index}`, type, data: { label: type, type } }) as never),
  connections: [],
});

const fakeCommands = (flowsExecuteGraph: FlowsCommands["flowsExecuteGraph"]): FlowsCommands => ({
  flowsExecuteGraph,
  flowsInspectOnnxPack: async () => ({ success: true }),
  flowsInvalidateLaunchCache: async () => true,
  flowsCoveredNodeTypes: async () => ({ nodeTypes: [...RUST_FLOW_NODE_TYPES] }),
});

const slimRun = (overrides: Record<string, unknown> = {}) => ({
  success: true,
  totalExecuted: 2,
  successCount: 2,
  failureCount: 0,
  skippedNodeIds: ["off"],
  executionOrder: ["b", "a"],
  nodes: { a: { success: true, taint: {} }, b: { success: true, warnings: ["w"], taint: {} } },
  ...overrides,
});

afterEach(() => {
  vi.restoreAllMocks();
  delete env.WHMM_NATIVE;
  resetNativeBindingForTests();
});

describe("covered node types", () => {
  it("lists exactly the node types the Rust engine runs", async () => {
    const commands = flowsNative.commands();
    if (!commands) return; // addon unavailable: nothing to compare with
    expect((await commands.flowsCoveredNodeTypes({})).nodeTypes).toEqual([...RUST_FLOW_NODE_TYPES]);
  });
});

describe("executeManualGraphNatively", () => {
  it("sends a graph with an unknown node type to Rust, where it fails, with the addon on", async () => {
    const failure = new BackendCommandError(
      "UNSUPPORTED_NODE_TYPES",
      "The Rust flow engine does not run these node types: aaa_type, zzz_type",
    );
    const run = vi.fn(async () => {
      throw failure;
    });
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(run as never));
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    await expect(executeManualGraphNatively(graph("zzz_type", "aaa_type", "zzz_type"))).rejects.toBe(failure);
    expect(run).toHaveBeenCalledTimes(1);
    expect(log).not.toHaveBeenCalled();
  });

  it("fails when Rust is unavailable instead of using a TypeScript fallback", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(flowsNative.commands()).toBeUndefined();
    await expect(executeManualGraphNatively(graph())).rejects.toThrow("The Rust flow engine is unavailable");
    await expect(executeManualGraphNatively(graph("zzz_type"))).rejects.toThrow(
      "The Rust flow engine is unavailable",
    );
  });

  it("returns the slim result in execution order and hands the native command a request id", async () => {
    const run = vi.fn(async () => ({ engine: "rust", runs: [slimRun()] }));
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(run as never));
    const result = await executeManualGraphNatively(graph());
    expect(result).toEqual({
      success: true,
      executionResults: [
        ["b", { success: true, error: undefined, warnings: ["w"] }],
        ["a", { success: true, error: undefined, warnings: undefined }],
      ],
      totalExecuted: 2,
      successCount: 2,
      failureCount: 0,
      skippedNodeIds: ["off"],
    });
    expect(run).toHaveBeenCalledTimes(1);
    const calls = run.mock.calls as unknown as Array<[unknown, string]>;
    expect(calls[0][1]).toMatch(/^[0-9a-f-]{36}$/);
  });

  it("opens the files a manual save asked for, in the main process, and keeps them out of the result", async () => {
    const open = vi.spyOn(flowsNative, "openSavedFile").mockResolvedValue(undefined);
    const opens = [
      { path: "C:\\game\\whmm_flows\\a.pack", inViewer: true, inWindows: false },
      { path: "C:\\game\\whmm_flows\\b.pack", inViewer: false, inWindows: true },
    ];
    const run = vi.fn(async () => ({ engine: "rust", runs: [slimRun({ opens })] }));
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(run as never));
    const result = await executeManualGraphNatively(graph());
    expect(open.mock.calls.map((call) => call[0])).toEqual(opens);
    expect(result).not.toHaveProperty("opens");
  });

  it("rethrows a native failure and never falls back", async () => {
    const failure = new BackendCommandError("INTERNAL", "boom");
    vi.spyOn(flowsNative, "commands").mockReturnValue(
      fakeCommands(async () => {
        throw failure;
      }),
    );
    await expect(executeManualGraphNatively(graph())).rejects.toBe(failure);
  });

  it("maps the graph-level error of an empty run", () => {
    const result = toManualGraphResult(
      slimRun({
        success: false,
        error: "No starting nodes found in the graph",
        totalExecuted: 0,
        successCount: 0,
        executionOrder: [],
        nodes: {},
        skippedNodeIds: [],
      }) as never,
    );
    expect(result).toMatchObject({
      success: false,
      executionResults: [],
      error: "No starting nodes found in the graph",
    });
  });

  it.skipIf(!isAddonOn())("runs an empty graph on the real Rust engine", async () => {
    const result = await executeManualGraphNatively(graph());
    expect(result).toMatchObject({
      success: false,
      executionResults: [],
      totalExecuted: 0,
      error: "No starting nodes found in the graph",
    });
  });

  it.skipIf(!isAddonOn())(
    "refuses an unknown node type on the real engine, sorted, with the readable text",
    async () => {
      await expect(executeManualGraphNatively(graph("zzz_type", "aaa_type", "zzz_type"))).rejects.toMatchObject({
        code: "UNSUPPORTED_NODE_TYPES",
        message: "The Rust flow engine does not run these node types: aaa_type, zzz_type",
      });
    },
  );
});

describe("the vanilla caches", () => {
  const slim = (extra: Record<string, unknown> = {}) => ({ engine: "rust", runs: [slimRun()], ...extra });

  it("names the node types that need the vanilla caches explicitly, all of them covered", () => {
    expect([...VANILLA_CACHE_NODE_TYPES].sort()).toEqual([
      "deduplicate",
      "deepclone",
      "edittextfile",
      "editxmlfile",
      "onnx",
      "referencelookup",
      "reversereferencelookup",
      "tableselection",
      "tableselectiondropdown",
    ]);
    for (const type of VANILLA_CACHE_NODE_TYPES) expect(RUST_FLOW_NODE_TYPES.has(type), type).toBe(true);
    expect(graphNeedsVanillaCaches(graph("packedfiles", "tableselection"))).toBe(true);
    expect(graphNeedsVanillaCaches(graph("packedfiles", "columnselection", "groupbycolumns"))).toBe(false);
    expect(graphNeedsVanillaCaches(graph())).toBe(false);
  });

  it("ensures the caches only for a graph that reads tables, and hands Rust their paths", async () => {
    const run = vi.fn(async () => slim());
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(run as never));
    const ensure = vi.spyOn(flowsNative, "ensureVanillaCaches").mockResolvedValue({
      dbCachePath: "C:\\u\\db.bin",
      vanillaPackIndex: {
        identity: { game: "wh3", dataFolder: "C:\\game\\data", manifestSize: 10, manifestMtimeMs: 1.5, packCount: 2 },
        path: "C:\\u\\idx.bin",
      },
    });
    await executeManualGraphNatively(graph());
    expect(ensure).not.toHaveBeenCalled();
    expect((run.mock.calls[0] as unknown as [Record<string, unknown>])[0].vanillaDbCachePath).toBeUndefined();
    await executeManualGraphNatively(graph(...[...VANILLA_CACHE_NODE_TYPES].slice(0, 1)));
    expect(ensure).toHaveBeenCalledTimes(1);
    const args = (run.mock.calls[1] as unknown as [Record<string, unknown>])[0];
    expect(args.vanillaDbCachePath).toBe("C:\\u\\db.bin");
    expect(args.vanillaPackIndex).toEqual({
      identity: { game: "wh3", dataFolder: "C:\\game\\data", manifestSize: 10, manifestMtimeMs: 1.5, packCount: 2 },
      path: "C:\\u\\idx.bin",
    });
    ensure.mockResolvedValueOnce({
      vanillaPackIndex: {
        identity: { game: "wh3", dataFolder: "C:\\game\\data", manifestSize: 10, manifestMtimeMs: 1.5, packCount: 2 },
        path: null,
      },
    });
    await executeManualGraphNatively(graph(...[...VANILLA_CACHE_NODE_TYPES].slice(0, 1)));
    expect((run.mock.calls[2] as unknown as [Record<string, unknown>])[0].vanillaPackIndex).toEqual({
      identity: { game: "wh3", dataFolder: "C:\\game\\data", manifestSize: 10, manifestMtimeMs: 1.5, packCount: 2 },
      path: null,
    });
  });

  it("runs TS's discard when Rust reports a corrupt cache, and not otherwise", async () => {
    const discard = vi.spyOn(flowsNative, "discardCorruptCache").mockResolvedValue(undefined);
    vi.spyOn(flowsNative, "ensureVanillaCaches").mockResolvedValue({});
    const withReport = vi.fn(async () =>
      slim({
        vanillaDbCacheCorrupt: true,
        vanillaDbCacheCorruptReason: "vanilla DB cache block failed its checksum: x",
      }),
    );
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(withReport as never));
    await executeManualGraphNatively(graph(...[...VANILLA_CACHE_NODE_TYPES].slice(0, 1)));
    expect(discard).toHaveBeenCalledWith("vanilla DB cache block failed its checksum: x");
    discard.mockClear();
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands((async () => slim()) as never));
    await executeManualGraphNatively(graph(...[...VANILLA_CACHE_NODE_TYPES].slice(0, 1)));
    expect(discard).not.toHaveBeenCalled();
  });
});

describe("buildManualGraphArgs", () => {
  const saved = {
    currentGame: appData.currentGame,
    paths: appData.gamesToGameFolderPaths.wh3,
    enabledMods: appData.enabledMods,
    allMods: appData.allMods,
    vanilla: appData.allVanillaPackNames,
    prefix: appData.moddersPrefix,
    table: DBNameToDBVersions.wh3.flows_native_test_tables,
  };
  beforeEach(() => {
    writableAppData().currentGame = "wh3";
    appData.gamesToGameFolderPaths.wh3 = { gamePath: "G", dataFolder: "G\\data", contentFolder: "C" };
    asWritable(appData).enabledMods = [{ name: "a.pack", path: "C\\a.pack", extra: 1 }] as never;
    asWritable(appData).allMods = [
      { name: "a.pack", path: "C\\a.pack" },
      { name: "b.pack", path: "C\\b.pack" },
    ] as never;
    asWritable(appData).allVanillaPackNames = new Set(["data.pack"]);
    writableAppData().moddersPrefix = "pfx";
    DBNameToDBVersions.wh3.flows_native_test_tables = [];
  });
  afterEach(() => {
    writableAppData().currentGame = saved.currentGame;
    appData.gamesToGameFolderPaths.wh3 = saved.paths;
    asWritable(appData).enabledMods = saved.enabledMods;
    asWritable(appData).allMods = saved.allMods;
    asWritable(appData).allVanillaPackNames = saved.vanilla;
    writableAppData().moddersPrefix = saved.prefix;
    if (saved.table) DBNameToDBVersions.wh3.flows_native_test_tables = saved.table;
    else delete DBNameToDBVersions.wh3.flows_native_test_tables;
  });

  it("hands over the appData and schema inputs for one fresh manual run", () => {
    const request = {
      ...graph("x"),
      flowExecution: { flowFileName: "f", flowSourcePackPath: "C\\a.pack", flowSourcePackName: "a.pack" },
    };
    const args = buildManualGraphArgs(request);
    expect(args).toMatchObject({
      context: "manual",
      schemaPath: getSchemaFilePath("wh3"),
      userDataPath: expect.any(String),
      includeDefaultTableVersions: false,
      includeDeepCloneReferences: false,
      gamePath: "G",
      dataFolder: "G\\data",
      modsFolder: "C",
      appData: {
        currentGame: "wh3",
        enabledMods: [{ name: "a.pack", path: "C\\a.pack" }],
        allMods: [
          { name: "a.pack", path: "C\\a.pack" },
          { name: "b.pack", path: "C\\b.pack" },
        ],
        allVanillaPackNames: ["data.pack"],
        moddersPrefix: "pfx",
      },
    });
    expect(args.deterministic).toBeUndefined();
    expect(args).not.toHaveProperty("schemas");
    expect(args).not.toHaveProperty("defaultTableVersions");
    expect(args).not.toHaveProperty("deepCloneReferences");
    expect(args.runs).toEqual([
      {
        nodes: request.nodes,
        connections: [],
        resetCounters: true,
        freshContext: true,
        flowFileName: "f",
        flowSourcePackPath: "C\\a.pack",
        flowSourcePackName: "a.pack",
      },
    ]);
  });
});

describe("the executeNodeGraph handler", () => {
  const source = readFileSync(path.resolve(__dirname, "../src/ipcMainListeners.ts"), "utf8");
  const handlerOf = (channel: string) => {
    const start = source.indexOf(`"${channel}",\n`);
    expect(start).toBeGreaterThan(0);
    const end = source.indexOf("\n  );\n", start);
    return source.slice(start, end);
  };

  it("always calls the shared Rust app host without a TypeScript fallback", () => {
    const handler = handlerOf("executeNodeGraph");
    const call = handler.indexOf("createMainCommands().appExecuteManualFlow(");
    expect(call).toBeGreaterThan(0);
    expect(handler).toContain("appExecuteManualFlow");
    expect(handler).not.toContain('import("./nodeGraphExecutor")');
    expect(handler).not.toContain("if (getNativeBinding())");
  });

});

describe("invalidateLaunchCache", () => {
  it("invalidates through the addon only when it is on", async () => {
    const invalidate = vi.fn(async () => true);
    vi.spyOn(flowsNative, "commands").mockReturnValue({
      ...fakeCommands(vi.fn()),
      flowsInvalidateLaunchCache: invalidate,
    });
    await expect(invalidateLaunchCache("G:/user", "wh3")).resolves.toBe(true);
    expect(invalidate).toHaveBeenCalledWith({ userDataPath: "G:/user", game: "wh3" });
    vi.spyOn(flowsNative, "commands").mockReturnValue(undefined);
    await expect(invalidateLaunchCache("G:/user", "wh3")).resolves.toBe(false);
    expect(invalidate).toHaveBeenCalledOnce();
  });
});
