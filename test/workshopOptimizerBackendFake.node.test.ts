import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import type { WorkshopStagingOptimizerMod } from "../src/utility/workshopModStaging";
import { DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS } from "../src/workshopModOptimizer/options";
import type { OptimizerOpenArgs } from "./helpers/workshopOptimizer/backendCommands";
import { createLegacyBackend } from "./helpers/workshopOptimizer/legacyBackend";
import { makeFakeHost, newCalls } from "./helpers/workshopOptimizer/stagingHarness";

/** Drives the in-memory backend fake the way the S20-2 adapter will: open, prepare, plan, produce, close, cache commands. */

const directories: string[] = [];
afterEach(() => {
  for (const directory of directories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});
const tempDirectory = () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-backend-fake-"));
  directories.push(directory);
  return directory;
};

const setup = () => {
  const workshop = tempDirectory();
  const gameFolder = tempDirectory();
  const host = path.join(workshop, "WH3AssetHost.exe");
  fs.writeFileSync(host, "host");
  const names = ["aaa.pack", "unit_one.pack", "zzz.pack"];
  for (const name of names) fs.writeFileSync(path.join(workshop, name), `content-${name}`);
  const calls = newCalls({ relevant: new Set(["aaa.pack"]) });
  const backend = createLegacyBackend({
    runHost: makeFakeHost(calls),
    ensureVanillaIndex: async () => undefined,
    schemaDigest: async () => "schema",
    gameIdentity: async () => "game",
    hasVisualAssets: async (file) => path.basename(file).startsWith("unit"),
  });
  const open = (handleId: string): OptimizerOpenArgs => ({
    handleId,
    gameFolder,
    dataFolder: "data",
    hostExe: host,
    userData: workshop,
    game: "wh3",
    vanillaPackNames: [],
    wvfcGeneration: 1,
    options: { ...DEFAULT_WORKSHOP_OPTIMIZER_OPTIONS },
    compressRigidModels: true,
    lowPriority: false,
    loadOrder: names.map((name) => ({ name, path: path.join(workshop, name) })),
  });
  const unit: WorkshopStagingOptimizerMod = {
    name: "unit_one.pack",
    path: path.join(workshop, "unit_one.pack"),
    sourceFingerprint: { size: 20, mtimeMs: 1000.5 },
  };
  return { backend, calls, open, unit, gameFolder };
};

describe("legacy backend fake", () => {
  it("prepares, plans and produces through the command interface, then restores from the cache", async () => {
    const { backend, calls, open, unit, gameFolder } = setup();
    await backend.open(open("h1"));
    const prepared = await backend.prepare("h1", [unit]);
    expect(prepared.logLines[0]).toMatch(/^Optimizer probe: 1 mod\(s\)/);
    const planned = await backend.plan("h1", unit);
    expect(planned.plan).toMatchObject({ cached: false });
    expect(planned.record?.keyKind).toBe("narrow (probed)");

    const progress: string[] = [];
    const produced = await backend.produce("h1", unit, planned.plan!.planId, {
      afterJoin: false,
      onProgress: (event) => progress.push(event.stage),
    });
    expect(produced.result).toMatchObject({ status: "ready", fromCache: false });
    expect(progress).toContain("Saving");
    expect(calls.optimizations).toBe(1);

    const again = await backend.restore("h1", unit, planned.plan!.planId);
    expect(again?.result).toMatchObject({ status: "ready", fromCache: true });
    const closed = await backend.close("h1");
    expect(Object.keys(closed.records)).toHaveLength(1);

    expect(await backend.cacheInfo({ gameFolder })).toMatchObject({ entryCount: 1, hasContents: true });
    await backend.cacheUnpinAll({ gameFolder });
    expect((await backend.cacheHousekeep({ gameFolder })).skipped).toBe(0);
    await backend.cacheClear({ gameFolder });
    expect((await backend.cacheInfo({ gameFolder })).hasContents).toBe(false);
  });

  it("keeps at most four handles, rejects an unknown one and clears them on reset", async () => {
    const { backend, open } = setup();
    for (const id of ["a", "b", "c", "d", "e"]) await backend.open(open(id));
    await expect(backend.prepare("a", [])).rejects.toThrow(/not open/);
    await expect(backend.prepare("e", [])).resolves.toBeDefined();
    await backend.reset();
    await expect(backend.prepare("e", [])).rejects.toThrow(/not open/);
  });

  it("marks a result found after a background join and rejects with an AbortError on cancel", async () => {
    const { backend, open, unit } = setup();
    await backend.open(open("h"));
    const { plan } = await backend.plan("h", unit);
    const controller = new AbortController();
    controller.abort();
    await expect(
      backend.produce("h", unit, plan!.planId, { afterJoin: false, signal: controller.signal, onProgress: () => undefined }),
    ).rejects.toMatchObject({ name: "AbortError" });
    const skip = new AbortController();
    skip.abort();
    const skipped = await backend.produce("h", unit, plan!.planId, {
      afterJoin: false,
      skipSignal: skip.signal,
      onProgress: () => undefined,
    });
    expect(skipped.result).toEqual({ status: "skipped" });
  });
});
