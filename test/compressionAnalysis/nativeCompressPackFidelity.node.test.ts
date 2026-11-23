import * as fs from "node:fs";
import * as nodePath from "node:path";
import { tmpdir } from "node:os";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import {
  analyzeCompressionPacks,
  clearCompressionAnalysisCacheForTests,
} from "../../src/compressionAnalysis/analyzer";
import { compressAnalyzedPack } from "../../src/compressionAnalysis/compressor";
import { getNativeBinding } from "../../src/native/loader";
import { decompressPackedPayload } from "../../src/packCore/compression";
import { readPackIndex, readRawPayload } from "../../src/packCore/packFile";
import { createHash } from "node:crypto";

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

const sha = (buf: Buffer) => createHash("sha256").update(buf).digest("hex");
const logicalHashes = async (packPath: string): Promise<Map<string, string>> => {
  const pack = readPackIndex(packPath, { game: "wh3" });
  const hashes = new Map<string, string>();
  for (const entry of pack.entries) {
    const raw = readRawPayload(pack, entry);
    hashes.set(entry.name, sha(entry.is_compressed ? await decompressPackedPayload(raw, entry.name, 1024 ** 3) : raw));
  }
  return hashes;
};

// Opt-in: WHMM_FIDELITY=1. Sources are only read (copied to a temp dir first); outputs go to temp dirs. The npm codec
// oracle is gone (frames are pinned by the codec goldens), so this checks the read-back validity of the written pack:
// every entry decodes to the source payload, and a second run writes the same bytes.
describe.skipIf(!enabled)("native compressAnalyzedPack on real packs", () => {
  it("writes packs that read back to the source payloads, deterministically", async () => {
    const lines: string[] = [];
    for (const source of candidates) {
      const directory = fs.mkdtempSync(nodePath.join(tmpdir(), "whmm-compress-fidelity-"));
      tempDirectories.push(directory);
      const packPath = nodePath.join(directory, nodePath.basename(source));
      fs.copyFileSync(source, packPath);
      clearCompressionAnalysisCacheForTests();
      const analysis = (await analyzeCompressionPacks([packPath])).packs[0];
      const firstOut = nodePath.join(directory, "out", "first.pack");
      const secondOut = nodePath.join(directory, "out", "second.pack");
      const started = Date.now();
      const first = await compressAnalyzedPack(packPath, analysis, directory, true, { outputPath: firstOut });
      const firstMs = Date.now() - started;
      const second = await compressAnalyzedPack(packPath, analysis, directory, true, { outputPath: secondOut });
      expect(first.success).toBe(true);
      expect(second.success).toBe(true);
      if (!first.success || !second.success) continue;
      expect(fs.readFileSync(firstOut).equals(fs.readFileSync(secondOut))).toBe(true);
      expect(first.compressedFileCount).toBe(second.compressedFileCount);
      const sourceHashes = await logicalHashes(packPath);
      const outputHashes = await logicalHashes(firstOut);
      expect([...outputHashes.keys()]).toEqual([...sourceHashes.keys()]);
      const wrong = [...sourceHashes].filter(([name, hash]) => outputHashes.get(name) !== hash).map(([name]) => name);
      expect(wrong.slice(0, 20)).toEqual([]);
      lines.push(
        `${nodePath.basename(source)}: ${(first.originalSize / 1048576).toFixed(0)} MiB -> ${(first.compressedSize / 1048576).toFixed(0)} MiB, ${first.compressedFileCount} files compressed, read back ok, ${firstMs} ms`,
      );
      fs.rmSync(directory, { recursive: true, force: true });
    }
    console.log(lines.join("\n"));
    expect(lines.length).toBeGreaterThan(0);
  }, 3_600_000);
});
