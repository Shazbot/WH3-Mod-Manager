import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  analyzeCompressionPacks,
  clearCompressionAnalysisCacheForTests,
  createDefaultCompressionCodecs,
} from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack } from "../../src/compressionAnalysis/compressor";
import { getNativeBinding } from "../../src/native/loader";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const workshopMod =
  env.WHMM_FIDELITY_MOD ?? "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710\\2873961274\\ovn_albion.pack";
const enabled = env.WHMM_FIDELITY === "1" && !!getNativeBinding();
const candidates = [
  ...(env.WHMM_FIDELITY_PACKS ?? "ui3.pack,models4.pack").split(",").map((name) => nodePath.join(dataDir, name.trim())),
  workshopMod,
].filter((file) => fs.existsSync(file));

const tempDirectories: string[] = [];
beforeEach(() => clearCompressionAnalysisCacheForTests());
afterEach(() => {
  for (const directory of tempDirectories.splice(0)) fs.rmSync(directory, { recursive: true, force: true });
});

// Opt-in: WHMM_FIDELITY=1. Sources are only read (copied to a temp dir first); outputs go to temp dirs.
describe.skipIf(!enabled)("native vs TypeScript compressAnalyzedPack on real packs", () => {
  it("writes byte-identical packs", async () => {
    const lines: string[] = [];
    for (const source of candidates) {
      const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-compress-fidelity-"));
      tempDirectories.push(directory);
      const packPath = nodePath.join(directory, nodePath.basename(source));
      fs.copyFileSync(source, packPath);
      clearCompressionAnalysisCacheForTests();
      const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
      const nativeOut = nodePath.join(directory, "out", "native.pack");
      const tsOut = nodePath.join(directory, "out", "ts.pack");
      // Two rounds in opposite order so the OS file cache does not favour either side; times are the best of two.
      const runNative = async () => {
        const started = Date.now();
        const response = await compressAnalyzedPack(packPath, analysis, directory, true, { outputPath: nativeOut });
        return { response, ms: Date.now() - started };
      };
      const runTs = async () => {
        const started = Date.now();
        const response = await compressAnalyzedPack(packPath, analysis, directory, true, {
          outputPath: tsOut,
          codecs: createDefaultCompressionCodecs(),
        });
        return { response, ms: Date.now() - started };
      };
      const first = await runNative();
      const firstTs = await runTs();
      const secondTs = await runTs();
      const secondNative = await runNative();
      const nativeResponse = secondNative.response;
      const tsResponse = secondTs.response;
      const nativeMs = Math.min(first.ms, secondNative.ms);
      const tsMs = Math.min(firstTs.ms, secondTs.ms);
      expect(nativeResponse.success).toBe(true);
      expect(tsResponse.success).toBe(true);
      if (!nativeResponse.success || !tsResponse.success) continue;
      expect(fs.readFileSync(nativeOut).equals(fs.readFileSync(tsOut))).toBe(true);
      expect(nativeResponse.compressedFileCount).toBe(tsResponse.compressedFileCount);
      lines.push(
        `${nodePath.basename(source)}: ${(nativeResponse.originalSize / 1048576).toFixed(0)} MiB -> ${(nativeResponse.compressedSize / 1048576).toFixed(0)} MiB, ${nativeResponse.compressedFileCount} files compressed, byte-identical, ts ${tsMs} ms, native ${nativeMs} ms`,
      );
      fs.rmSync(directory, { recursive: true, force: true });
    }
    console.log(lines.join("\n"));
    expect(lines.length).toBeGreaterThan(0);
  }, 3_600_000);
});
