#!/usr/bin/env node
// Benchmarks the Rust pack_compression_analyze backend command, default vs one worker thread; read-only.
// The TypeScript analyzer was retired with the fallback. Needs `yarn build:native`.
// Bundles the main backend adapter with esbuild into node_modules/.cache.
// Usage: node scripts/benchmark-native-compression-analysis.mjs [pack path ...]
// Default packs: medium vanilla packs with many uncompressed entries.
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dataDir = "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const packs =
  process.argv.length > 2
    ? process.argv.slice(2)
    : ["ui3.pack", "models4.pack", "vfx_models.pack", "0_hero_skills.pack", "terrain_camp_models.pack"].map((n) =>
        path.join(dataDir, n),
      );
const rounds = 3;

fs.mkdirSync(path.join(root, "node_modules", ".cache"), { recursive: true });
process.chdir(root); // the loader and the vanilla CSV are found relative to cwd
const outDir = fs.mkdtempSync(path.join(root, "node_modules", ".cache", "whmm-bench-analyzer-"));
const outfile = path.join(outDir, "backend.cjs");
await build({
  entryPoints: [path.join(root, "src/backend/native.ts")],
  outfile,
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  absWorkingDir: root,
});
const require = createRequire(path.join(root, "package.json"));
const { createNativeBackend } = require(outfile);
const backend = createNativeBackend(() => undefined, () => undefined);
const csvCandidates = [
  path.resolve(root, "scripts/out/vanilla-pack-compression-by-extension.csv"),
  path.resolve(root, "../scripts/out/vanilla-pack-compression-by-extension.csv"),
  path.resolve(root, "../../scripts/out/vanilla-pack-compression-by-extension.csv"),
];
const csvPath = csvCandidates.find((candidate) => fs.existsSync(candidate)) ?? "";

const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const time = async (options) => {
  backend.releaseMemory?.();
  const start = process.hrtime.bigint();
  const json = await backend.command(
    "pack_compression_analyze",
    JSON.stringify({ packs: [currentPack], csvPath }),
    `compression-bench-${process.pid}`,
  );
  const result = JSON.parse(json);
  return { ms: Number(process.hrtime.bigint() - start) / 1e6, result };
};
let currentPack = "";
console.log(`threads available: ${os.availableParallelism()}, median of ${rounds} after a warm-up run`);
for (const pack of packs) {
  if (!fs.existsSync(pack)) continue;
  currentPack = pack;
  const modes = [
    ["native", {}, undefined],
    ["native-1thread", {}, "1"],
  ];
  const cells = [];
  let tested = 0;
  let accepted;
  for (const [label, options, threads] of modes) {
    if (threads) process.env.WHMM_NATIVE_THREADS = threads;
    else delete process.env.WHMM_NATIVE_THREADS;
    const warm = await time(options);
    tested = warm.result.packs[0].testedCount;
    const acceptedNow = `${warm.result.packs[0].acceptedCount}/${warm.result.packs[0].errorCount}`;
    if (accepted !== undefined && accepted !== acceptedNow)
      throw new Error(`${label} disagrees: accepted/errors ${acceptedNow} vs ${accepted}`);
    accepted = acceptedNow;
    const samples = [];
    for (let i = 0; i < rounds; i++) samples.push((await time(options)).ms);
    cells.push(`${label} ${median(samples).toFixed(0)} ms`);
  }
  delete process.env.WHMM_NATIVE_THREADS;
  console.log(`${path.basename(pack)}: ${tested} files benchmarked (accepted/errors ${accepted}), ${cells.join(", ")}`);
}
fs.rmSync(outDir, { recursive: true, force: true });
backend.releaseMemory?.();
