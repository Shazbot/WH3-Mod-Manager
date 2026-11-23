import * as fs from "node:fs";
import * as path from "node:path";
import { beforeEach, describe, expect, it } from "vitest";
import { analyzeCompressionPacks, clearCompressionAnalysisCacheForTests } from "../../src/compressionAnalysis/analyzer";
import { getNativeBinding } from "../../src/native/loader";
import { createNpmCodecs } from "./npmCodecs";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!getNativeBinding();
// Medium vanilla packs with many uncompressed entries (UI, model, vfx and table files).
const packNames = (env.WHMM_FIDELITY_PACKS ?? "ui3.pack,models4.pack,vfx_models.pack,0_hero_skills.pack,terrain_camp_models.pack")
  .split(",")
  .map((name) => name.trim())
  .filter((name) => name && fs.existsSync(path.join(dataDir, name)));

beforeEach(() => clearCompressionAnalysisCacheForTests());

// Opt-in: WHMM_FIDELITY=1. The analyzer only reads the pack; its caches live in memory, so nothing is
// written under the game folder.
describe.skipIf(!enabled)("TS vs native compression analysis on real packs", () => {
  it("makes the same decisions and measures the same sizes", async () => {
    const lines: string[] = [];
    const sizeMismatches: string[] = [];
    const decisionChanges: string[] = [];
    for (const name of packNames) {
      const packPath = path.join(dataDir, name);
      const started = Date.now();
      // Injecting codecs selects the sequential test seam; the npm codecs are the oracle.
      const ts = await analyzeCompressionPacks([packPath], {
        codecs: createNpmCodecs(),
        getPackSize: async (file) => (await fs.promises.stat(file)).size,
      });
      const tsMs = Date.now() - started;
      clearCompressionAnalysisCacheForTests();
      const nativeStarted = Date.now();
      const native = await analyzeCompressionPacks([packPath]);
      const nativeMs = Date.now() - nativeStarted;
      const tsFiles = ts.packs[0].fileResults;
      const nativeFiles = native.packs[0].fileResults;
      expect(nativeFiles).toHaveLength(tsFiles.length);
      let tested = 0;
      for (const [i, expected] of tsFiles.entries()) {
        const actual = nativeFiles[i];
        if (expected.lz4 || expected.zstd) tested++;
        for (const codec of ["lz4", "zstd"] as const) {
          if (expected[codec]?.compressedBytes !== actual[codec]?.compressedBytes) {
            sizeMismatches.push(
              `${name}:${expected.fileName} ${codec} ts=${expected[codec]?.compressedBytes} native=${actual[codec]?.compressedBytes}`,
            );
          }
        }
        if (
          expected.status !== actual.status ||
          expected.selectedCodec !== actual.selectedCodec ||
          expected.skipReason !== actual.skipReason
        ) {
          decisionChanges.push(
            `${name}:${expected.fileName} ts=${expected.status}/${expected.selectedCodec}/${expected.skipReason} native=${actual.status}/${actual.selectedCodec}/${actual.skipReason}`,
          );
        }
      }
      lines.push(
        `${name}: ${tsFiles.length} entries, ${tested} benchmarked, ts ${tsMs} ms, native ${nativeMs} ms, accepted ts=${ts.packs[0].acceptedCount} native=${native.packs[0].acceptedCount}`,
      );
    }
    console.log(
      [
        ...lines,
        `size mismatches: ${sizeMismatches.length}`,
        ...sizeMismatches.slice(0, 20),
        `decision changes: ${decisionChanges.length}`,
        ...decisionChanges.slice(0, 20),
      ].join("\n"),
    );
    expect(decisionChanges).toEqual([]);
    expect(sizeMismatches).toEqual([]);
  }, 1_800_000);
});
