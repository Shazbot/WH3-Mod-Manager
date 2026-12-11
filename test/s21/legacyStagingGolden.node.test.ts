import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, describe, expect, it } from "vitest";
import {
  buildWorkshopStagingPlan,
  stageWorkshopMods,
  WORKSHOP_MOD_STAGING_FOLDER,
  WORKSHOP_MOD_STAGING_MANIFEST_FILENAME,
} from "../helpers/legacyStaging/workshopModStaging";

const roots: string[] = [];
const golden = JSON.parse(
  fs.readFileSync(nodePath.join(__dirname, "../fixtures/s21WorkshopStagingGolden.json"), "utf8"),
) as {
  result: unknown;
  manifest: unknown;
  stagingFiles: string[];
  progress: unknown[];
  optimizerSkip: unknown;
  cancel: unknown;
};
afterEach(() => {
  for (const root of roots.splice(0)) fs.rmSync(root, { recursive: true, force: true });
});

describe("S21 executable legacy staging oracle", () => {
  it("freezes fractional and integral mtimes, optional omission, manifest bytes and result fields", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-legacy-stage-"));
    roots.push(root);
    const workshop = nodePath.join(root, "workshop");
    const game = nodePath.join(root, "game");
    fs.mkdirSync(workshop);
    const mods = [
      { name: "alpha.pack", contents: "alpha", mtimeSeconds: 1767323045.0 },
      { name: "beta.pack", contents: "bravo!!", mtimeSeconds: 1767323045.123456 },
    ].map(({ name, contents, mtimeSeconds }) => {
      const sourcePath = nodePath.join(workshop, name);
      fs.writeFileSync(sourcePath, contents);
      fs.utimesSync(sourcePath, mtimeSeconds, mtimeSeconds);
      return { name, path: sourcePath, isEnabled: true };
    });
    const progress: unknown[] = [];
    const result = await stageWorkshopMods({
      gameFolder: game,
      mode: "copy",
      workshopMods: mods,
      getFreeBytes: async () => 1000,
      onProgress: (item) => progress.push(item),
    });
    const manifestPath = nodePath.join(result.destinationPath, WORKSHOP_MOD_STAGING_MANIFEST_FILENAME);
    const normalize = (value: unknown): unknown => {
      if (typeof value === "string") return value.split(root).join("$ROOT");
      if (Array.isArray(value)) return value.map(normalize);
      if (value && typeof value === "object") {
        return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item)]));
      }
      return value;
    };
    const rawManifestBytes = fs.readFileSync(manifestPath, "utf8");
    const escapedRoot = JSON.stringify(root).slice(1, -1);
    const actual = {
      result: normalize(result),
      manifestBytes: rawManifestBytes.split(escapedRoot).join("$ROOT"),
      stagingFiles: fs.readdirSync(nodePath.join(game, WORKSHOP_MOD_STAGING_FOLDER)).sort(),
      progress: normalize(progress),
    };
    expect(actual).toEqual({
      result: golden.result,
      manifestBytes: JSON.stringify(golden.manifest, null, 2) + "\n",
      stagingFiles: golden.stagingFiles,
      progress: golden.progress,
    });
  });

  it("keeps legacy no-manifest reuse limited to matching uncompressed copy mode", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-legacy-folder-"));
    roots.push(root);
    const workshop = nodePath.join(root, "workshop");
    const game = nodePath.join(root, "game");
    const destination = nodePath.join(game, WORKSHOP_MOD_STAGING_FOLDER);
    fs.mkdirSync(workshop);
    fs.mkdirSync(destination, { recursive: true });
    const sourcePath = nodePath.join(workshop, "old.pack");
    const stagedPath = nodePath.join(destination, "old.pack");
    fs.writeFileSync(sourcePath, "unchanged");
    fs.copyFileSync(sourcePath, stagedPath);
    const sourceStat = fs.statSync(sourcePath);
    fs.utimesSync(stagedPath, sourceStat.atime, sourceStat.mtime);
    const workshopMods = [{ name: "old.pack", path: sourcePath, isEnabled: true }];

    const copyPlan = await buildWorkshopStagingPlan({
      gameFolder: game,
      mode: "copy",
      workshopMods,
      getFreeBytes: async () => 0,
    });
    const compressionPlan = await buildWorkshopStagingPlan({
      gameFolder: game,
      mode: "copy",
      compressMods: true,
      workshopMods,
      getFreeBytes: async () => 100,
    });

    expect(copyPlan.entries[0].action).toBe("unchanged");
    expect(compressionPlan.entries[0].action).toBe("copy");
    expect(fs.existsSync(nodePath.join(destination, WORKSHOP_MOD_STAGING_MANIFEST_FILENAME))).toBe(false);
  });

  it("freezes optimizer skip progress, copy-compress fallback, and its manifest checkpoint", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-legacy-skip-"));
    roots.push(root);
    const workshop = nodePath.join(root, "workshop");
    const game = nodePath.join(root, "game");
    fs.mkdirSync(workshop);
    const sourcePath = nodePath.join(workshop, "skip.pack");
    fs.writeFileSync(sourcePath, "unchanged");
    const skipController = new AbortController();
    const progress: Array<{ phase: string; message?: string }> = [];
    let compressionCalls = 0;
    const optimizer = {
      prepare: async () => undefined,
      plan: async () => ({ key: "skip-key", cached: false }),
      produce: async (_mod: unknown, _plan: unknown, context: { onProgress: (item: { stage: string; fraction: number }) => void; skipSignal?: AbortSignal }) => {
        context.onProgress({ stage: "Optimizing pack", fraction: 0.4 });
        skipController.abort();
        expect(context.skipSignal?.aborted).toBe(true);
        return { status: "skipped" as const };
      },
    };
    const result = await stageWorkshopMods({
      gameFolder: game,
      mode: "copy",
      compressMods: true,
      optimizerProfile: "s21-test-profile",
      optimizer,
      skipOptimizationSignal: skipController.signal,
      workshopMods: [{ name: "skip.pack", path: sourcePath, isEnabled: true }],
      getFreeBytes: async () => 1000,
      compressionRunner: async (packPath) => {
        compressionCalls++;
        return {
          status: "noEligibleFiles" as const,
          success: true,
          packPath,
          originalSize: 9,
          compressedSize: 9,
          compressedFileCount: 0,
          warnings: [],
        };
      },
      onProgress: (item) => progress.push({ phase: item.phase, message: item.message }),
    });
    const manifest = JSON.parse(fs.readFileSync(result.manifestPath, "utf8")) as {
      entries: Record<string, { compressionStatus: string; optimizerKey?: string }>;
    };
    const actual = {
      phases: progress.map((item) => item.phase),
      optimizerStatuses: result.optimizerResults.map((item) => item.status),
      compressionStatuses: result.compressionResults.map((item) => item.status),
      compressionCalls,
      manifestCompressionStatus: manifest.entries["skip.pack"].compressionStatus,
      manifestOptimizerKey: manifest.entries["skip.pack"].optimizerKey ?? null,
      stagedBytes: fs.readFileSync(nodePath.join(result.destinationPath, "skip.pack"), "utf8"),
    };
    expect(actual).toEqual(golden.optimizerSkip);
  });

  it("freezes cancel before the first checkpoint and preserves the source", async () => {
    const root = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-s21-legacy-cancel-"));
    roots.push(root);
    const workshop = nodePath.join(root, "workshop");
    const game = nodePath.join(root, "game");
    fs.mkdirSync(workshop);
    const sourcePath = nodePath.join(workshop, "cancel.pack");
    fs.writeFileSync(sourcePath, "cancel-me");
    const controller = new AbortController();
    const phases: string[] = [];
    const error = await stageWorkshopMods({
      gameFolder: game,
      mode: "copy",
      workshopMods: [{ name: "cancel.pack", path: sourcePath, isEnabled: true }],
      getFreeBytes: async () => 1000,
      signal: controller.signal,
      onProgress: (item) => {
        phases.push(item.phase);
        if (item.bytesCopied !== undefined) controller.abort();
      },
    }).then(() => undefined, (caught: unknown) => caught as Error & { code?: string });
    const destination = nodePath.join(game, WORKSHOP_MOD_STAGING_FOLDER);
    const actual = {
      code: error?.code,
      phases,
      sourceBytes: fs.readFileSync(sourcePath, "utf8"),
      stagedExists: fs.existsSync(nodePath.join(destination, "cancel.pack")),
      manifestExists: fs.existsSync(nodePath.join(destination, WORKSHOP_MOD_STAGING_MANIFEST_FILENAME)),
      temporaryFiles: fs.readdirSync(destination).filter((name) => name.endsWith(".tmp")),
    };
    expect(actual).toEqual(golden.cancel);
  });
});
