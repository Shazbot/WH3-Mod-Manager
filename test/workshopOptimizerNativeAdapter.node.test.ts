import { describe, expect, it, vi } from "vitest";

import type { Commands, OptimizerModRecord } from "../src/backend/bindings";
import { BackendCommandError } from "../src/backend/client";
import { NativeWorkshopOptimizer, runNativeVisualAssetCheck, type OptimizerCacheApi } from "../src/workshopModOptimizer/nativeOptimizer";
import { DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS } from "../src/workshopModOptimizer/options";
import type {
  WorkshopStagingOptimizerContext,
  WorkshopStagingOptimizerMod,
} from "../src/utility/workshopModStaging";

const production = vi.hoisted(() => ({
  commands: undefined as unknown,
  backend: undefined as unknown,
}));

vi.mock("../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/backend/main")>();
  return {
    ...actual,
    createMainCommands: () => production.commands,
    getMainBackend: () => production.backend,
  };
});

const units = (value: string) => Array.from({ length: value.length }, (_, index) => value.charCodeAt(index));
const record = (path: string): OptimizerModRecord => ({ path, relevantConsumers: [] });
const mod: WorkshopStagingOptimizerMod = {
  name: "units.pack",
  path: "C:\\workshop\\units.pack",
  sourceFingerprint: { size: 12, mtimeMs: 456.5 },
};
const cache: OptimizerCacheApi = {
  root: "C:\\game\\whmm_optimized_mods",
  getInfo: async () => ({ size: 0, entryCount: 0, hasContents: false }),
  clear: async () => undefined,
  housekeep: async () => ({ removed: {}, skipped: 0 }),
  unpinAll: async () => undefined,
  evict: async () => undefined,
  reportPathFor: (name) => `C:\\game\\whmm_optimized_mods\\reports\\${name}.report.txt`,
};

const openArgs = {
  gameFolderUnits: units("C:\\game"),
  cacheRootUnits: null,
  dataFolderUnits: units("C:\\game\\data"),
  hostExeUnits: units("C:\\host\\WH3AssetHost.exe"),
  schemaPathUnits: null,
  userDataUnits: units("C:\\userData"),
  game: "wh3",
  vanillaPackNames: ["data.pack"],
  wvfcGeneration: 7,
  options: { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS },
  compressRigidModels: true,
  lowPriority: false,
  parentPid: 10,
  loadOrder: [{ name: mod.name, pathUnits: units(mod.path), workshopId: null, reqModIdToName: null, dependencyPacks: null }],
};

const harness = (
  overrides: Partial<Commands> = {},
  available = true,
  background?: { joinOrPreempt: () => Promise<"joined" | "preempted" | "none"> },
  seams: {
    cancelRequest?: (requestId: string) => void;
    subscribeProgress?: (listener: (name: string, payload: string) => void) => () => void;
  } = {},
) => {
  const commands = {
    workshopOptimizerOpen: vi.fn(async () => ({ ok: true })),
    workshopOptimizerPrepare: vi.fn(async () => ({ logLines: [], warnings: [], records: [record(mod.path)] })),
    workshopOptimizerPlan: vi.fn(async () => ({
      plan: { planId: "plan-1", key: "key-1", cached: false }, logLines: [], warnings: [], record: record(mod.path),
    })),
    workshopOptimizerRestore: vi.fn(async () => ({ result: null, record: record(mod.path), logLines: [], warnings: [] })),
    workshopOptimizerProduce: vi.fn(async () => ({
      result: { status: "ready" as const, packPathUnits: units("C:\\game\\cache\\units.pack"), fromCache: false, warnings: [] },
      record: record(mod.path), logLines: [], warnings: [],
    })),
    workshopOptimizerClose: vi.fn(async () => ({ records: [record(mod.path)], warnings: [] })),
    ...overrides,
  } as unknown as Commands;
  const optimizer = new NativeWorkshopOptimizer({
    cache, loadOrder: [{ name: mod.name, path: mod.path }], dataFolder: "C:\\game\\data",
    hostExecutablePath: "C:\\host\\WH3AssetHost.exe", vanillaPackNames: ["data.pack"], schemaPath: undefined,
    optimizerOptions: { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS }, openArgs, background,
    subscribeProgress: seams.subscribeProgress,
  }, commands, available, seams.cancelRequest ?? (() => undefined));
  return { optimizer, commands };
};

const context = (overrides: Partial<WorkshopStagingOptimizerContext> = {}): WorkshopStagingOptimizerContext => ({
  compress: async () => ({ name: mod.name, status: "noEligibleFiles", success: true, compressedFileCount: 0, warnings: [] }),
  onProgress: () => undefined,
  ...overrides,
});

describe("native workshop optimizer adapter", () => {
  it("routes prepare, plan, background join, produce and close through generated commands", async () => {
    const { optimizer, commands } = harness();
    await optimizer.prepare([mod]);
    const plan = await optimizer.plan(mod);
    expect(plan).toMatchObject({ key: "key-1", cached: false });
    const result = await optimizer.produce(mod, plan!, context());

    expect(result).toMatchObject({ status: "ready", fromCache: false, packPath: "C:\\game\\cache\\units.pack" });
    expect(commands.workshopOptimizerOpen).toHaveBeenCalledWith(expect.objectContaining({ handleId: expect.any(String), wvfcGeneration: 7 }));
    expect(commands.workshopOptimizerPrepare).toHaveBeenCalledOnce();
    expect(commands.workshopOptimizerPlan).toHaveBeenCalledOnce();
    expect(commands.workshopOptimizerRestore).toHaveBeenCalledOnce();
    expect(commands.workshopOptimizerProduce).toHaveBeenCalledWith(expect.objectContaining({ afterJoin: false }), expect.any(String));
    await optimizer.close();
    expect(commands.workshopOptimizerClose).toHaveBeenCalledOnce();
  });

  it("uses afterJoin after a joined background job", async () => {
    const joinOrPreempt = vi.fn(async () => "joined" as const);
    const { optimizer, commands } = harness({}, true, { joinOrPreempt });
    await optimizer.prepare([mod]);
    const plan = await optimizer.plan(mod);
    const result = await optimizer.produce(mod, plan!, context());
    expect(result.status).toBe("ready");
    expect(joinOrPreempt).toHaveBeenCalledOnce();
    expect(commands.workshopOptimizerProduce).toHaveBeenCalledWith(expect.objectContaining({ afterJoin: true }), expect.any(String));
  });

  it("correlates progress and cancels a skipped produce with its request id", async () => {
    let requestId = "";
    let rejectProduce: ((error: unknown) => void) | undefined;
    let emit: ((name: string, payload: string) => void) | undefined;
    const progress: Array<{ stage?: string; fraction?: number }> = [];
    const cancelRequest = vi.fn((id: string) => rejectProduce?.(new BackendCommandError("CANCELLED", "cancelled")));
    const commands = {
      workshopOptimizerProduce: vi.fn((_args: unknown, id: string) => {
        requestId = id;
        return new Promise((_resolve, reject) => { rejectProduce = reject; });
      }),
    } as unknown as Partial<Commands>;
    const { optimizer } = harness(commands, true, undefined, {
      cancelRequest,
      subscribeProgress: (listener) => { emit = listener; return () => { emit = undefined; }; },
    });
    await optimizer.prepare([mod]);
    const plan = await optimizer.plan(mod);
    const skip = new AbortController();
    const pending = optimizer.produce(mod, plan!, context({ skipSignal: skip.signal, onProgress: (value) => progress.push(value) }));
    while (!requestId) await Promise.resolve();
    emit!("workshop_optimizer_progress", JSON.stringify({ requestId: "unrelated", stage: "ignored", fraction: 0.1 }));
    emit!("workshop_optimizer_progress", JSON.stringify({ requestId, stage: "Producing", fraction: 0.5 }));
    expect(progress).toEqual([{ stage: "Producing", fraction: 0.5 }]);
    skip.abort();
    expect(await pending).toEqual({ status: "skipped" });
    expect(cancelRequest).toHaveBeenCalledExactlyOnceWith(requestId);
    expect(emit).toBeUndefined();
  });

  it("uses the production backend cancellation path when commands are not injected", async () => {
    const injected = harness();
    let requestId = "";
    let rejectProduce: ((error: unknown) => void) | undefined;
    const produce = vi.fn((_args: unknown, id?: string) => {
      requestId = id ?? "";
      return new Promise((_resolve, reject) => { rejectProduce = reject; });
    });
    const commands = { ...injected.commands, workshopOptimizerProduce: produce } as unknown as Commands;
    production.commands = commands;
    const cancel = vi.fn((id: string) => rejectProduce?.(new BackendCommandError("CANCELLED", "cancelled")));
    production.backend = { cancel };
    const optimizer = new NativeWorkshopOptimizer({
      cache, loadOrder: [{ name: mod.name, path: mod.path }], dataFolder: "C:\\game\\data",
      hostExecutablePath: "C:\\host\\WH3AssetHost.exe", vanillaPackNames: ["data.pack"], schemaPath: undefined,
      optimizerOptions: { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS }, openArgs,
    }, undefined, true);
    try {
      await optimizer.prepare([mod]);
      const plan = await optimizer.plan(mod);
      const skip = new AbortController();
      const pending = optimizer.produce(mod, plan!, context({ skipSignal: skip.signal }));
      while (!requestId) await Promise.resolve();
      skip.abort();
      expect(await pending).toEqual({ status: "skipped" });
      expect(cancel).toHaveBeenCalledExactlyOnceWith(requestId);
    } finally {
      production.commands = undefined;
      production.backend = undefined;
    }
  });

  it("returns immediate addon-off visual failure and routes available checks through the native command", async () => {
    const options = {
      dataFolder: "C:\\game\\data", hostExecutablePath: "C:\\host\\WH3AssetHost.exe",
      reportsDirectory: "C:\\userData\\reports", tempDirectory: "C:\\userData\\tmp", hostCacheDirectory: "C:\\userData\\host-cache",
      nativeAvailable: false, vanillaFileIndexPath: "C:\\userData\\vanilla-index.json", userDataPath: "C:\\userData",
      game: "wh3", vanillaPackNames: ["data.pack"], wvfcGeneration: 7,
    };
    const unavailable = await runNativeVisualAssetCheck(mod, options);
    expect(unavailable).toMatchObject({ status: "failed", code: "HOST_MISSING" });

    let requestId = "";
    let emit: ((name: string, payload: string) => void) | undefined;
    const visualReport = {
      modName: mod.name, modPath: mod.path, generatedAt: null, elapsedSeconds: null, summary: { errors: 0, warnings: 0, infos: 0, byCode: {}, byCategory: {} },
      findings: [], reportPath: "C:\\userData\\reports\\units.check.txt", vmdCount: 0, wsModelCount: 0, rigidCount: 0, materialCount: 0,
    };
    const workshopVisualCheckRun = vi.fn(async (_args: unknown, id?: string) => {
      requestId = id ?? "";
      emit!("workshop_visual_check_progress", JSON.stringify({ requestId: "unrelated", stage: "ignored", fraction: 0.1 }));
      emit!("workshop_visual_check_progress", JSON.stringify({ requestId, stage: "Indexing", item: "unit", fraction: 0.4 }));
      return { status: "done" as const, report: visualReport };
    });
    const progress: Array<{ stage: string; item?: string; fraction: number }> = [];
    const done = await runNativeVisualAssetCheck(mod, {
      ...options, nativeAvailable: true, commands: { workshopVisualCheckRun } as unknown as Commands,
      subscribeProgress: (listener) => { emit = listener; return () => { emit = undefined; }; },
      onProgress: (value) => progress.push(value),
    });
    expect(done).toEqual({ status: "done", report: visualReport });
    expect(workshopVisualCheckRun).toHaveBeenCalledOnce();
    expect(requestId).toMatch(/^workshop-visual-check-/);
    expect(progress).toEqual([{ stage: "Indexing", item: "unit", fraction: 0.4 }]);
    expect(emit).toBeUndefined();
  });

  it("returns plain-copy planning when native is off and handles evicted session errors", async () => {
    const off = harness({}, false);
    await off.optimizer.prepare([mod]);
    expect(await off.optimizer.plan(mod)).toBeUndefined();
    expect(off.commands.workshopOptimizerOpen).not.toHaveBeenCalled();

    const goneCommands = {
      workshopOptimizerPlan: vi.fn(async () => { throw new BackendCommandError("HANDLE_GONE", "handle gone"); }),
    };
    const gone = harness(goneCommands);
    expect(await gone.optimizer.plan(mod)).toBeUndefined();
    expect(gone.optimizer.getRecord(mod.path)?.skipReason).toBe("host-unavailable");

    const produceGone = harness({
      workshopOptimizerRestore: vi.fn(async () => ({ result: null, record: record(mod.path), logLines: [], warnings: [] })),
      workshopOptimizerProduce: vi.fn(async () => { throw new BackendCommandError("HANDLE_GONE", "handle gone"); }),
    });
    const plan = await produceGone.optimizer.plan(mod);
    expect(await produceGone.optimizer.produce(mod, plan!, context())).toEqual({ status: "skipped" });
    expect(produceGone.optimizer.getRecord(mod.path)?.skipReason).toBe("host-unavailable");
  });
});
