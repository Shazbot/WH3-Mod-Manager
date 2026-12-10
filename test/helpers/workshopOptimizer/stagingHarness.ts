import * as fs from "node:fs";
import * as path from "node:path";

import { stageWorkshopMods } from "../../../src/utility/workshopModStaging";
import { WorkshopOptimizerCache } from "../../../src/workshopModOptimizer/cache";
import type { HostRunOutcome, runHost } from "../../../src/workshopModOptimizer/hostRunner";
import { WorkshopModOptimizer } from "../../../src/workshopModOptimizer/optimizer";

/**
 * Shared fake host and optimizer factory for the surviving optimizer tests. S20-2 swaps `createOptimizer`
 * (and the cache type) for the native adapter; the tests themselves only use the harness.
 */

export interface FakeHostCalls {
  probes: number;
  probedSources: string[];
  hostBuild?: string;
  outputVersion?: number;
  optimizations: number;
  relevant: Set<string>;
  failNext: boolean;
  block?: Promise<void>;
  /** The optimize (not probe) requests the host received. */
  requests?: Record<string, unknown>[];
}

export const makeFakeHost =
  (calls: FakeHostCalls) =>
  async (options: Parameters<typeof runHost>[0]): Promise<HostRunOutcome> => {
    if (options.args.includes("--check-dds")) return { kind: "ok" };
    if (options.args.includes("--version")) {
      return { kind: "version", text: `0.6.0+${calls.hostBuild ?? "a"} output=${calls.outputVersion ?? 1} scan=1` };
    }
    const request = JSON.parse(fs.readFileSync(options.args[options.args.indexOf("--request") + 1], "utf8"));
    const consumers: string[] = request.consumerPackPaths ?? [];
    const describe = (list: string[]) =>
      list.map((consumerPath) => ({
        path: consumerPath,
        relevant: calls.relevant.has(path.basename(consumerPath)),
        reasons: { frozenFiles: 0, usedFiles: 0, dbMentions: 0, undecodableTables: 0, vanillaOverridesReached: 0 },
      }));
    const packs = describe(consumers);
    if (request.probeOnly) {
      calls.probes++;
      if (request.probeSources) {
        calls.probedSources.push(...request.probeSources);
        return {
          kind: "probe",
          probe: {
            type: "probe",
            hostVersion: "t",
            consumers: [],
            sources: request.probeSources.map((source: string) => ({
              sourcePackPath: source,
              consumers: describe(consumers.filter((item) => item !== source)),
            })),
          },
        };
      }
      return { kind: "probe", probe: { type: "probe", hostVersion: "t", consumers: packs } };
    }
    calls.optimizations++;
    calls.requests?.push(request);
    options.onProgress?.({ type: "progress", stage: "Loading source pack", current: 0, total: 0 });
    if (calls.block) {
      await Promise.race([
        calls.block,
        new Promise<void>((resolve) => options.signal?.addEventListener("abort", () => resolve(), { once: true })),
      ]);
    }
    if (options.signal?.aborted) {
      fs.writeFileSync(`${request.outputPackPath}.optimizing`, "partial");
      return { kind: "canceled" };
    }
    if (calls.failNext) {
      calls.failNext = false;
      return { kind: "failed", exitCode: 1, message: "host failed" };
    }
    fs.writeFileSync(request.outputPackPath, `optimized:${fs.readFileSync(request.sourcePackPath, "utf8")}`);
    fs.writeFileSync(request.reportPath, "report");
    return {
      kind: "result",
      result: {
        type: "result",
        status: "succeeded",
        outputPackPath: request.outputPackPath,
        reportPath: request.reportPath,
        consumerPacks: packs,
        hostVersion: "t",
        outputVersion: 1,
        summary: {
          sourceBytes: 1000,
          outputBytes: 400,
          textureBytesSaved: 100,
          drawCallsEliminated: 12.4,
          mergedModelsGenerated: 3,
        },
      },
    };
  };

export const newCalls = (overrides: Partial<FakeHostCalls> = {}): FakeHostCalls => ({
  probes: 0,
  probedSources: [],
  optimizations: 0,
  relevant: new Set(),
  failNext: false,
  ...overrides,
});

export interface StagingHarnessMod {
  name: string;
  path: string;
  isEnabled: boolean;
}

/** Builds the loose files, the cache and the optimizer factory a staging test needs. */
export const createStagingHarness = (makeDirectory: () => string) => {
  const setup = (loadOrderNames: string[], calls: FakeHostCalls, cacheRoot = makeDirectory()) => {
    const workshop = makeDirectory();
    const gameFolder = makeDirectory();
    const files = new Map<string, string>();
    const mods = loadOrderNames.map((name) => {
      const filePath = path.join(workshop, name);
      fs.writeFileSync(filePath, `content-${name}`);
      files.set(name, filePath);
      return { name, path: filePath, isEnabled: true };
    });
    const host = path.join(workshop, "host.exe");
    fs.writeFileSync(host, "host");
    const cache = new WorkshopOptimizerCache({ root: cacheRoot });
    const compressionCalls: string[] = [];
    const make = (enabled = mods) =>
      new WorkshopModOptimizer({
        cache,
        hostExecutablePath: host,
        vanillaFileIndexPath: "index.bin",
        ensureVanillaIndex: async () => undefined,
        gameDataFolder: "data",
        gameIdentity: async () => "game",
        schemaDigest: async () => "schema",
        compressRigidModels: true,
        loadOrder: enabled.map((mod) => ({ ...mod })),
        hasVisualAssets: async (packPath) => path.basename(packPath).startsWith("unit"),
        runHost: makeFakeHost(calls),
      });
    const stage = (
      optimizer: WorkshopModOptimizer | undefined,
      extra: Partial<Parameters<typeof stageWorkshopMods>[0]> = {},
    ) =>
      stageWorkshopMods({
        gameFolder,
        mode: "copy",
        workshopMods: mods,
        compressMods: true,
        optimizer,
        optimizerProfile: optimizer ? "wh3-visual-v1" : undefined,
        getFreeBytes: async () => 1e9,
        compressionRunner: async (packPath) => {
          compressionCalls.push(path.basename(packPath));
          fs.appendFileSync(packPath, "+lz4");
          return {
            status: "compressed" as const,
            success: true,
            packPath,
            originalSize: 1,
            compressedSize: 1,
            compressedFileCount: 1,
          };
        },
        ...extra,
      });
    return { mods, cache, make, stage, gameFolder, compressionCalls, files };
  };
  return { setup };
};
