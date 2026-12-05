import { readFileSync } from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { BackendCommandError } from "../src/backend/client";
import { getNativeBinding, resetNativeBindingForTests } from "../src/native/loader";
import { DBNameToDBVersions } from "../src/schema";
import {
  RUST_FLOW_NODE_TYPES,
  VANILLA_CACHE_NODE_TYPES,
  buildManualGraphArgs,
  graphNeedsVanillaCaches,
  canRunFlowNatively,
  executeManualGraphNatively,
  flowsNative,
  toManualGraphResult,
  uncoveredNodeTypes,
  type FlowsCommands,
  type ManualGraphRequest,
} from "../src/utility/flowsNative";

const env = process.env;
const isAddonOn = () => getNativeBinding() !== undefined;

const graph = (...types: string[]): ManualGraphRequest => ({
  nodes: types.map((type, index) => ({ id: `n${index}`, type, data: { label: type, type } }) as never),
  connections: [],
});

const fakeCommands = (flowsExecuteGraph: FlowsCommands["flowsExecuteGraph"]): FlowsCommands => ({
  flowsExecuteGraph,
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

  it("reports the uncovered node types sorted and de-duplicated", () => {
    // Nothing is covered yet, so every type is uncovered.
    expect(uncoveredNodeTypes(graph("filter", "allenabledmods", "filter"))).toEqual(
      [...new Set(["filter", "allenabledmods"])].filter((type) => !RUST_FLOW_NODE_TYPES.has(type)).sort(),
    );
    expect(canRunFlowNatively(graph())).toBe(true);
    expect(canRunFlowNatively(graph("definitely_not_a_node_type"))).toBe(false);
  });
});

describe("executeManualGraphNatively", () => {
  it("runs on TypeScript, with the log line, when a node type is uncovered", async () => {
    const run = vi.fn();
    vi.spyOn(flowsNative, "commands").mockReturnValue(fakeCommands(run as never));
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    const request = {
      ...graph("zzz_type", "aaa_type", "zzz_type"),
      flowExecution: { flowFileName: "whmmflows\\my_flow" },
    };
    await expect(executeManualGraphNatively(request)).resolves.toBeUndefined();
    expect(run).not.toHaveBeenCalled();
    expect(log).toHaveBeenCalledWith(
      "Flow whmmflows\\my_flow runs on the TS engine: uncovered node types aaa_type, zzz_type",
    );
    log.mockClear();
    await executeManualGraphNatively(graph("zzz_type"));
    expect(log).toHaveBeenCalledWith("Flow manual-flow runs on the TS engine: uncovered node types zzz_type");
  });

  it("always uses TypeScript with WHMM_NATIVE=off", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    expect(flowsNative.commands()).toBeUndefined();
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    await expect(executeManualGraphNatively(graph())).resolves.toBeUndefined();
    await expect(executeManualGraphNatively(graph("zzz_type"))).resolves.toBeUndefined();
    // With the addon off nothing is routed, so nothing is logged either.
    expect(log).not.toHaveBeenCalled();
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

  it("runs a Save Changes fed by Text and ChangedColumnSelection producers natively", () => {
    const wired = (...types: string[]): ManualGraphRequest => ({
      nodes: types.map((type, index) => ({ id: `n${index}`, type, data: { label: type, type } }) as never),
      connections: types
        .slice(1)
        .map((_, index) => ({ id: `c${index}`, sourceId: `n${index}`, targetId: `n${index + 1}` }) as never),
    });
    expect(uncoveredNodeTypes(wired("tableselection", "columnselection", "numericadjustment", "savechanges"))).toEqual(
      [],
    );
    expect(uncoveredNodeTypes(wired("textsurround", "conditionalbranch", "savechanges"))).toEqual([]);
    expect(canRunFlowNatively(wired("tableselection", "dumptotsv"))).toBe(true);
  });

  it("keeps an Edit Text File node with a positional XML selector on the TypeScript engine", () => {
    const withRules = (textFileRules: unknown[]) => ({
      nodes: [{ id: "a", type: "edittextfile", data: { textFileRules } }] as never,
    });
    expect(uncoveredNodeTypes(withRules([{ mode: "xml", selector: "a:first-child" }]))).toEqual([]);
    expect(uncoveredNodeTypes(withRules([{ mode: "text", selector: ":first" }]))).toEqual([]);
    expect(uncoveredNodeTypes(withRules([{ mode: "xml", selector: ":first", operation: "regexReplace" }]))).toEqual([]);
    expect(uncoveredNodeTypes(withRules([{ mode: "xml", selector: "a:eq(1)" }]))).toEqual(["edittextfile"]);
    expect(uncoveredNodeTypes(withRules([{ mode: "xml", selector: "a:not(:LAST)" }]))).toEqual(["edittextfile"]);
    expect(uncoveredNodeTypes(withRules([{ mode: "xml", selector: "a:\\66irst" }]))).toEqual(["edittextfile"]);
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

  it.skipIf(!isAddonOn())("refuses an uncovered node type at the command with its name", async () => {
    const commands = flowsNative.commands()!;
    const args = buildManualGraphArgs(graph("zzz_type"));
    await expect(commands.flowsExecuteGraph(args)).rejects.toMatchObject({
      code: "UNSUPPORTED_NODE_TYPES",
      message: expect.stringContaining("zzz_type"),
    });
  });
});

describe("the vanilla caches", () => {
  const slim = (extra: Record<string, unknown> = {}) => ({ engine: "rust", runs: [slimRun()], ...extra });

  it("names the node types that need the vanilla caches explicitly, all of them covered", () => {
    expect([...VANILLA_CACHE_NODE_TYPES].sort()).toEqual([
      "deduplicate",
      "deepclone",
      "edittextfile",
      "editxmlfile",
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
    const ensure = vi
      .spyOn(flowsNative, "ensureVanillaCaches")
      .mockResolvedValue({ dbCachePath: "C:\\u\\db.bin", packIndexPath: "C:\\u\\idx.bin" });
    await executeManualGraphNatively(graph());
    expect(ensure).not.toHaveBeenCalled();
    expect((run.mock.calls[0] as unknown as [Record<string, unknown>])[0].vanillaDbCachePath).toBeUndefined();
    await executeManualGraphNatively(graph(...[...VANILLA_CACHE_NODE_TYPES].slice(0, 1)));
    expect(ensure).toHaveBeenCalledTimes(1);
    const args = (run.mock.calls[1] as unknown as [Record<string, unknown>])[0];
    expect(args.vanillaDbCachePath).toBe("C:\\u\\db.bin");
    expect(args.vanillaPackIndexPath).toBe("C:\\u\\idx.bin");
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
    appData.currentGame = "wh3";
    appData.gamesToGameFolderPaths.wh3 = { gamePath: "G", dataFolder: "G\\data", contentFolder: "C" };
    appData.enabledMods = [{ name: "a.pack", path: "C\\a.pack", extra: 1 }] as never;
    appData.allMods = [
      { name: "a.pack", path: "C\\a.pack" },
      { name: "b.pack", path: "C\\b.pack" },
    ] as never;
    appData.allVanillaPackNames = new Set(["data.pack"]);
    appData.moddersPrefix = "pfx";
    DBNameToDBVersions.wh3.flows_native_test_tables = [];
  });
  afterEach(() => {
    appData.currentGame = saved.currentGame;
    appData.gamesToGameFolderPaths.wh3 = saved.paths;
    appData.enabledMods = saved.enabledMods;
    appData.allMods = saved.allMods;
    appData.allVanillaPackNames = saved.vanilla;
    appData.moddersPrefix = saved.prefix;
    if (saved.table) DBNameToDBVersions.wh3.flows_native_test_tables = saved.table;
    else delete DBNameToDBVersions.wh3.flows_native_test_tables;
  });

  it("hands over the appData the flows read and one fresh manual run", () => {
    const request = {
      ...graph("x"),
      flowExecution: { flowFileName: "f", flowSourcePackPath: "C\\a.pack", flowSourcePackName: "a.pack" },
    };
    const args = buildManualGraphArgs(request);
    expect(args).toMatchObject({
      context: "manual",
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
    expect((args.schemas as Record<string, unknown>).flows_native_test_tables).toEqual([]);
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

  it("calls the native adapter first and keeps the TypeScript executor for routing and for addon off", () => {
    const handler = handlerOf("executeNodeGraph");
    const adapter = handler.indexOf('await import("./utility/flowsNative")');
    const call = handler.indexOf("executeManualGraphNatively(graphExecutionRequest)");
    const early = handler.indexOf("if (nativeResult) return nativeResult;");
    const typescript = handler.indexOf('await import("./nodeGraphExecutor")');
    expect(adapter).toBeGreaterThan(0);
    expect(call).toBeGreaterThan(adapter);
    expect(early).toBeGreaterThan(call);
    expect(typescript).toBeGreaterThan(early);
    expect(handler).toContain("await executeNodeGraph({");
    expect(handler).toContain("executionContext.isManualRun = true;");
  });

  it("leaves executeNode and the launch path on TypeScript", () => {
    expect(handlerOf("executeNode")).not.toContain("flowsNative");
    for (const file of ["launchFlows.ts", "launchFlowOutputs.ts", "nodeGraphExecutor.ts", "nodeExecutor.ts"]) {
      expect(readFileSync(path.resolve(__dirname, `../src/${file}`), "utf8")).not.toContain("flowsNative");
    }
    const start = source.indexOf("executeFlowsForPack(");
    expect(start).toBeGreaterThan(0);
    expect(source.slice(start - 400, start + 400)).not.toContain("flowsNative");
  });
});
