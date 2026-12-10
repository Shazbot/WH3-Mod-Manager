import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { vi } from "vitest";

import type {
  WorkshopStagingOptimizerMod,
  WorkshopStagingOptimizerPlan,
} from "../../../src/utility/workshopModStaging";
import { DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS, type WorkshopOptimizerOptions } from "../../../src/workshopModOptimizer/options";
import { CLOCK_START, dumpCacheRoot, stampClockFiles } from "./cacheScript";
import { makePathNormalizer, mapStrings } from "./goldenIo";
import type { OptimizerModules } from "./modules";
import { makeScriptedHost, type HostCallRecord, type HostScript, type ScriptedHostControl } from "./scriptedHost";

export interface DecisionMod {
  name: string;
  /** Default `C:\ws\<name>`; never touched on disk. */
  path?: string;
  size?: number;
  mtimeMs?: number;
  /** Whether the pack has visual assets (default true). */
  visual?: boolean;
  /** The pack cannot be statted: it is dropped from the load order's consumers. */
  unreadable?: boolean;
  workshopId?: string;
  reqModIdToName?: [string, string][];
  dependencyPacks?: string[];
}

export interface DecisionSetup {
  /** The enabled mods in load order. */
  mods: DecisionMod[];
  /** Mods the steps may plan that are not in the load order. */
  outsideMods?: DecisionMod[];
  options?: Partial<WorkshopOptimizerOptions>;
  compressRigidModels?: boolean;
  gameIdentity?: string;
  schemaDigest?: string;
  dbSchemaPath?: string;
  parentProcessId?: number;
  lowPriority?: boolean;
  hostExists?: boolean;
  /** `ensureVanillaIndex` fails on these 1-based calls, or on every call. */
  vanillaIndexFails?: number[] | "always";
  budgetBytes?: number;
  maxEntriesPerSource?: number;
  /** Files created in the cache root before the first step (`mtimeMs` set explicitly). */
  cacheFiles?: { path: string; text: string; mtimeMs?: number }[];
  clock?: number;
  host?: HostScript;
}

export interface BackgroundScript {
  answer: "joined" | "preempted" | "none";
  /** Commit a result for the plan's key while joining, like the job that finished. */
  commits?: { bytes: number; fill?: number };
  progress?: { stage: string; fraction: number }[];
  /** Abort a controller of the step while joining. */
  abort?: "signal" | "skip";
}

export type DecisionStep =
  | { call: "prepare"; mods?: string[]; preAbort?: "signal" }
  | { call: "plan"; mod: string; as?: string; preAbort?: "signal" }
  | {
      call: "produce";
      mod: string;
      plan?: string | { key: string; cached?: boolean };
      background?: BackgroundScript;
      preAbort?: "signal" | "skip";
    }
  | { call: "newOptimizer"; mods?: string[]; keepPlans?: boolean }
  | { call: "advance"; ms: number }
  | { call: "unpinAll" }
  | { call: "evict" };

export interface DecisionScenario {
  name: string;
  setup: DecisionSetup;
  steps: DecisionStep[];
  /** Rows S20-1 expects to behave differently; Rust must produce the new value there. */
  changesIn?: { decision: "D-SKIP-JOIN" | "D-FAILMARK" | "D-PRODUCE-FAILED"; step: number; note: string }[];
}

export const MOD_DEFAULT_MTIME = 1_700_000_000_000;

const resolveMod = (mod: DecisionMod, index: number) => ({
  ...mod,
  path: mod.path ?? `C:\\ws\\${mod.name}`,
  size: mod.size ?? 1000 + index * 7,
  mtimeMs: mod.mtimeMs ?? MOD_DEFAULT_MTIME + index * 1000 + 0.25,
  visual: mod.visual ?? true,
});

const errorOf = (error: unknown) => ({
  name: error instanceof Error ? error.name : "unknown",
  message: error instanceof Error ? error.message : String(error),
});

export const runDecisionScenario = async (modules: OptimizerModules, scenario: DecisionScenario) => {
  const { setup } = scenario;
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-cache-"));
  const hostDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-host-"));
  const hostPath = path.join(hostDirectory, "WH3AssetHost.exe");
  if (setup.hostExists !== false) fs.writeFileSync(hostPath, "host");
  const normalizeText = makePathNormalizer([
    [root, "$CACHE"],
    [hostDirectory, "$HOST"],
  ]);
  const normalizeValue = (value: unknown) => mapStrings(value, normalizeText);

  let clock = setup.clock ?? CLOCK_START;
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(clock);
  const advance = (ms: number) => {
    clock += ms;
    vi.setSystemTime(clock);
  };

  const allMods = [...setup.mods, ...(setup.outsideMods ?? [])].map(resolveMod);
  const byName = new Map(allMods.map((mod) => [mod.name, mod]));
  const loadOrderNames = setup.mods.map((mod) => mod.name);
  const comparable = (file: string) => file.replace(/\//g, "\\").toLowerCase();
  const byPath = new Map(allMods.map((mod) => [comparable(mod.path), mod]));

  const cache = new modules.cache.WorkshopOptimizerCache({
    root,
    now: () => clock,
    budgetBytes: setup.budgetBytes,
    maxEntriesPerSource: setup.maxEntriesPerSource,
  });
  const applyClockMtimes = () => stampClockFiles([root], clock);
  for (const file of setup.cacheFiles ?? []) {
    const full = path.join(root, ...file.path.split("/"));
    fs.mkdirSync(path.dirname(full), { recursive: true });
    fs.writeFileSync(full, file.text);
    if (file.mtimeMs !== undefined) fs.utimesSync(full, file.mtimeMs / 1000, file.mtimeMs / 1000);
  }
  applyClockMtimes();

  const log: string[] = [];
  const calls: HostCallRecord[] = [];
  let ensureCalls = 0;
  let current: { signal: AbortController; skip: AbortController } = { signal: new AbortController(), skip: new AbortController() };
  const control = (): ScriptedHostControl => ({ signal: current.signal, skip: current.skip, advance, normalizeText, normalizeValue });
  const runHostFake = makeScriptedHost(modules, setup.host ?? {}, calls, control);

  const makeOptimizer = (names: string[]) => {
    const loadOrder = names.map((name) => {
      const mod = byName.get(name)!;
      return {
        name: mod.name,
        path: mod.path,
        ...(mod.workshopId ? { workshopId: mod.workshopId } : {}),
        ...(mod.reqModIdToName ? { reqModIdToName: mod.reqModIdToName } : {}),
        ...(mod.dependencyPacks ? { dependencyPacks: mod.dependencyPacks } : {}),
      };
    });
    let background: import("../../../src/workshopModOptimizer/optimizer").OptimizerBackgroundJoin | undefined;
    const optimizer = new modules.optimizer.WorkshopModOptimizer({
      cache,
      hostExecutablePath: hostPath,
      vanillaFileIndexPath: "K:\\userdata\\vanilla-pack-files-cache.bin",
      ensureVanillaIndex: async () => {
        ensureCalls++;
        const fails = setup.vanillaIndexFails;
        if (fails === "always" || fails?.includes(ensureCalls)) throw new Error("vanilla index failed");
      },
      gameDataFolder: "K:\\game\\data",
      ...(setup.dbSchemaPath ? { dbSchemaPath: setup.dbSchemaPath } : {}),
      gameIdentity: async () => setup.gameIdentity ?? "g".repeat(32),
      schemaDigest: async () => setup.schemaDigest ?? "none",
      compressRigidModels: setup.compressRigidModels ?? true,
      ...(setup.options ? { options: { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS, ...setup.options } as WorkshopOptimizerOptions } : {}),
      loadOrder,
      hasVisualAssets: async (packPath) => byPath.get(comparable(packPath))?.visual ?? false,
      parentProcessId: setup.parentProcessId,
      runHost: runHostFake,
      statFile: async (packPath) => {
        const mod = byPath.get(comparable(packPath));
        if (!mod || mod.unreadable) throw new Error("ENOENT");
        return { size: mod.size, mtimeMs: mod.mtimeMs };
      },
      log: (message) => log.push(message),
      lowPriority: setup.lowPriority,
      get background() {
        return background;
      },
    });
    return {
      optimizer,
      setBackground: (value: typeof background) => {
        background = value;
      },
    };
  };

  let instance = makeOptimizer(loadOrderNames);
  const instances: { warnings: string[]; records: Record<string, unknown> }[] = [];
  const closeInstance = () =>
    instances.push({
      warnings: [...instance.optimizer.warnings],
      records: normalizeValue(Object.fromEntries(instance.optimizer.records)) as Record<string, unknown>,
    });

  const fingerprint = (name: string): WorkshopStagingOptimizerMod => {
    const mod = byName.get(name);
    if (!mod) throw new Error(`unknown mod ${name}`);
    return { name: mod.name, path: mod.path, sourceFingerprint: { size: mod.size, mtimeMs: mod.mtimeMs } };
  };
  const plans = new Map<string, WorkshopStagingOptimizerPlan>();
  const stepResults: Record<string, unknown>[] = [];

  try {
    for (const step of scenario.steps) {
      current = { signal: new AbortController(), skip: new AbortController() };
      const entry: Record<string, unknown> = { call: step.call };
      const events: unknown[] = [];
      try {
        switch (step.call) {
          case "prepare": {
            entry.mods = step.mods ?? loadOrderNames;
            if (step.preAbort) current.signal.abort();
            await instance.optimizer.prepare((step.mods ?? loadOrderNames).map(fingerprint), current.signal.signal);
            break;
          }
          case "plan": {
            entry.mod = step.mod;
            if (step.preAbort) current.signal.abort();
            const plan = await instance.optimizer.plan(fingerprint(step.mod), current.signal.signal);
            if (plan) plans.set(step.as ?? step.mod, plan);
            entry.result = plan ? { key: plan.key, cached: plan.cached } : null;
            break;
          }
          case "produce": {
            entry.mod = step.mod;
            const mod = fingerprint(step.mod);
            const plan =
              typeof step.plan === "object"
                ? ({ ...step.plan } as WorkshopStagingOptimizerPlan)
                : plans.get(step.plan ?? step.mod);
            if (!plan) throw new Error(`no plan for ${step.mod}`);
            const background: unknown[] = [];
            if (step.background) {
              const script = step.background;
              instance.setBackground({
                joinOrPreempt: async (key, onProgress, signal) => {
                  background.push({ key, signalAborted: !!signal?.aborted });
                  for (const progress of script.progress ?? []) onProgress(progress);
                  if (script.abort === "signal") current.signal.abort();
                  if (script.abort === "skip") current.skip.abort();
                  if (script.commits) {
                    await cache.ensureDirectories();
                    const temporary = cache.newTempPath(mod.name);
                    fs.writeFileSync(temporary, Buffer.alloc(script.commits.bytes, script.commits.fill ?? 9));
                    await cache.commit(key, temporary, {
                      sourceName: mod.name,
                      sourcePath: mod.path,
                      profile: modules.hostRunner.WORKSHOP_OPTIMIZER_PROFILE_ID,
                      hostVersion: "bg",
                      outputVersion: 1,
                    });
                  }
                  return script.answer;
                },
              });
            } else instance.setBackground(undefined);
            if (step.preAbort === "signal") current.signal.abort();
            if (step.preAbort === "skip") current.skip.abort();
            try {
              const result = await instance.optimizer.produce(mod, plan, {
                signal: current.signal.signal,
                skipSignal: current.skip.signal,
                compress: async () => {
                  throw new Error("compress is never called");
                },
                onProgress: (progress) =>
                  events.push({
                    stage: progress.stage,
                    item: progress.item ?? null,
                    fraction: progress.fraction === undefined ? null : String(progress.fraction),
                    fromCache: progress.fromCache ?? null,
                  }),
              });
              entry.result = normalizeValue(result);
            } finally {
              if (background.length > 0) entry.backgroundCalls = background;
            }
            entry.progress = events;
            break;
          }
          case "newOptimizer":
            closeInstance();
            instance = makeOptimizer(step.mods ?? loadOrderNames);
            if (!step.keepPlans) plans.clear();
            break;
          case "advance":
            advance(step.ms);
            break;
          case "unpinAll":
            cache.unpinAll();
            break;
          case "evict":
            entry.result = await cache.evict();
            break;
        }
      } catch (error) {
        entry.error = errorOf(error);
        if (events.length > 0) entry.progress = events;
      }
      applyClockMtimes();
      stepResults.push(entry);
    }
    closeInstance();
    return {
      name: scenario.name,
      setup: scenario.setup,
      steps: scenario.steps,
      ...(scenario.changesIn ? { changesIn: scenario.changesIn } : {}),
      expect: {
        steps: stepResults,
        instances,
        log,
        hostCalls: calls,
        vanillaIndexCalls: ensureCalls,
        files: dumpCacheRoot(root, normalizeText, normalizeValue),
      },
    };
  } finally {
    vi.useRealTimers();
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(hostDirectory, { recursive: true, force: true });
  }
};
