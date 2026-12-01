import * as fs from "node:fs";
import * as path from "node:path";
import { beforeEach, describe, expect, it } from "vitest";
import { analyzeCompressionPacks, clearCompressionAnalysisCacheForTests } from "../../src/compressionAnalysis/analyzer";
import { getNativeBinding } from "../../src/native/loader";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();
// Medium vanilla packs with many uncompressed entries (UI, model, vfx and table files).
const packNames = (
  env.WHMM_FIDELITY_PACKS ?? "ui3.pack,models4.pack,vfx_models.pack,0_hero_skills.pack,terrain_camp_models.pack"
)
  .split(",")
  .map((name) => name.trim())
  .filter((name) => name && fs.existsSync(path.join(dataDir, name)));

beforeEach(() => clearCompressionAnalysisCacheForTests());

// Opt-in: WHMM_FIDELITY=1. The analyzer only reads the pack; its caches live in memory, so nothing is
// written under the game folder. The TypeScript/npm oracle is gone (frames are pinned by the codec goldens), so this
// checks that a real pack analyses without errors, that the decisions and sizes are stable across runs and thread
// counts, and prints timings.
describe.skipIf(!enabled)("native compression analysis on real packs", () => {
  it("is deterministic across runs and thread counts, without codec errors", async () => {
    const lines: string[] = [];
    const differences: string[] = [];
    const errors: string[] = [];
    for (const name of packNames) {
      const packPath = path.join(dataDir, name);
      const started = Date.now();
      const first = await analyzeCompressionPacks([packPath]);
      const firstMs = Date.now() - started;
      clearCompressionAnalysisCacheForTests();
      const previous = env.WHMM_NATIVE_THREADS;
      env.WHMM_NATIVE_THREADS = "1";
      const secondStarted = Date.now();
      const second = await analyzeCompressionPacks([packPath]);
      const secondMs = Date.now() - secondStarted;
      if (previous === undefined) delete env.WHMM_NATIVE_THREADS;
      else env.WHMM_NATIVE_THREADS = previous;
      const a = first.packs[0].fileResults;
      const b = second.packs[0].fileResults;
      expect(b).toHaveLength(a.length);
      let benchmarked = 0;
      for (const [i, expected] of a.entries()) {
        const actual = b[i];
        if (expected.lz4 || expected.zstd) benchmarked++;
        for (const codec of ["lz4", "zstd"] as const) {
          if (expected[codec]?.compressedBytes !== actual[codec]?.compressedBytes) {
            differences.push(
              `${name}:${expected.fileName} ${codec} ${expected[codec]?.compressedBytes} vs ${actual[codec]?.compressedBytes}`,
            );
          }
          const error = (expected[codec] as { error?: string } | undefined)?.error;
          if (error) errors.push(`${name}:${expected.fileName} ${codec} ${error}`);
        }
        if (
          expected.status !== actual.status ||
          expected.selectedCodec !== actual.selectedCodec ||
          expected.skipReason !== actual.skipReason
        ) {
          differences.push(
            `${name}:${expected.fileName} ${expected.status}/${expected.selectedCodec} vs ${actual.status}/${actual.selectedCodec}`,
          );
        }
      }
      lines.push(
        `${name}: ${a.length} entries, ${benchmarked} benchmarked, default threads ${firstMs} ms, 1 thread ${secondMs} ms, accepted ${first.packs[0].acceptedCount}`,
      );
    }
    console.log(
      [
        ...lines,
        `differences: ${differences.length}`,
        ...differences.slice(0, 20),
        `codec errors: ${errors.length}`,
      ].join("\n"),
    );
    expect(differences).toEqual([]);
    expect(errors).toEqual([]);
    expect(lines.length).toBeGreaterThan(0);
  }, 1_800_000);
});
