import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import type { WorkshopStagingOptimizerMod } from "../src/utility/workshopModStaging";
import { productionModules, type OptimizerModules } from "./helpers/workshopOptimizer/modules";
import { makeScriptedHost, type HostCallRecord } from "./helpers/workshopOptimizer/scriptedHost";

/**
 * Timing of one prepare + plan pass over 20 mods through the scripted fake host (S20 baseline for the Rust
 * fake-host run). Opt-in: `WHMM_S20_BENCH=1`; prints a markdown row.
 */
const run = process.env.WHMM_S20_BENCH === "1" ? describe : describe.skip;

const MODS = Array.from({ length: 20 }, (_, index) => ({
  name: `unit_${String(index).padStart(2, "0")}.pack`,
  path: `C:\\ws\\unit_${String(index).padStart(2, "0")}.pack`,
  size: 1000 + index * 7,
  mtimeMs: 1_700_000_000_000 + index * 1000 + 0.25,
}));

const median = (values: number[]) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];

const measure = async (modules: OptimizerModules, warm: boolean) => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-bench-"));
  const hostDirectory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s20-benchhost-"));
  const hostPath = path.join(hostDirectory, "WH3AssetHost.exe");
  fs.writeFileSync(hostPath, "host");
  try {
    const cache = new modules.cache.WorkshopOptimizerCache({ root });
    const byPath = new Map(MODS.map((mod) => [mod.path.toLowerCase(), mod]));
    const make = () => {
      const calls: HostCallRecord[] = [];
      const runHost = makeScriptedHost(modules, { probe: { lines: [{ auto: "probe", relevant: ["unit_03.pack"] }] } }, calls, () => ({
        advance: () => undefined,
        normalizeText: (text) => text,
        normalizeValue: (value) => value,
      }));
      return new modules.optimizer.WorkshopModOptimizer({
        cache,
        hostExecutablePath: hostPath,
        vanillaFileIndexPath: "K:\\ud\\vanilla.bin",
        ensureVanillaIndex: async () => undefined,
        gameDataFolder: "K:\\game\\data",
        gameIdentity: async () => "g".repeat(32),
        schemaDigest: async () => "none",
        compressRigidModels: true,
        loadOrder: MODS.map(({ name, path: modPath }) => ({ name, path: modPath })),
        hasVisualAssets: async () => true,
        runHost,
        statFile: async (file) => byPath.get(file.toLowerCase())!,
      });
    };
    const fingerprints: WorkshopStagingOptimizerMod[] = MODS.map((mod) => ({
      name: mod.name,
      path: mod.path,
      sourceFingerprint: { size: mod.size, mtimeMs: mod.mtimeMs },
    }));
    if (warm) {
      const first = make();
      await first.prepare(fingerprints);
      for (const mod of fingerprints) {
        const plan = await first.plan(mod);
        await first.produce(mod, plan!, {
          onProgress: () => undefined,
          compress: async () => ({
            name: mod.name,
            status: "noEligibleFiles",
            success: true,
            compressedFileCount: 0,
            originalSize: 0,
            compressedSize: 0,
            warnings: [],
          }),
        });
      }
      cache.unpinAll();
    }
    const optimizer = make();
    const started = performance.now();
    await optimizer.prepare(fingerprints);
    const plans = [];
    for (const mod of fingerprints) plans.push(await optimizer.plan(mod));
    const elapsed = performance.now() - started;
    expect(plans.every((plan) => plan?.cached === warm)).toBe(true);
    return elapsed;
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
    fs.rmSync(hostDirectory, { recursive: true, force: true });
  }
};

run("fake host timing", () => {
  it("prepare + plan over 20 mods", async () => {
    const results: Record<string, number[]> = { miss: [], hit: [] };
    for (let round = 0; round < 7; round++) {
      results.miss.push(await measure(productionModules, false));
      results.hit.push(await measure(productionModules, true));
    }
    const row =
      `| Fake host (TS), prepare + plan, 20 mods | cache miss ${median(results.miss).toFixed(0)} ms (probe + 20 plans), cache hit ${median(results.hit).toFixed(0)} ms | runs miss ${results.miss.map((value) => value.toFixed(0)).join(" ")}; hit ${results.hit.map((value) => value.toFixed(0)).join(" ")} |`;
    if (process.env.WHMM_S20_BENCH_OUT) fs.writeFileSync(process.env.WHMM_S20_BENCH_OUT, row);
    else console.log(row);
  }, 300_000);
});
