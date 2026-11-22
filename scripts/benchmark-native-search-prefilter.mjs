#!/usr/bin/env node
// Benchmarks global-search file scanning on vanilla packs (read-only): the TS scan of every wanted
// file (read + decompress + decode + scan, as searchPackFiles does) versus the Rust pre-filter
// followed by the same TS scan of the files it could not rule out.
// Needs `yarn build:native`. Bundles the TS scanners with esbuild into node_modules/.cache.
// Usage: node scripts/benchmark-native-search-prefilter.mjs [pack name ...]
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dataDir = process.env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const packs = process.argv.length > 2 ? process.argv.slice(2) : ["data_script.pack", "data.pack", "anim2.pack", "models4.pack"];
const queries = (process.env.WHMM_BENCH_QUERIES ?? "faction,hellebron,zzqqxx_absent_query").split(",");
const rounds = 3;
const MAX_FILE_BYTES = 32 * 1024 * 1024;

fs.mkdirSync(path.join(root, "node_modules", ".cache"), { recursive: true });
process.chdir(root);
const outDir = fs.mkdtempSync(path.join(root, "node_modules", ".cache", "whmm-bench-prefilter-"));
const outfile = path.join(outDir, "entry.cjs");
await build({
  stdin: {
    contents: `
      export { scanBytesForMatches } from "./src/globalSearch/byteScan";
      export { scanTextForMatches } from "./src/globalSearch/textScan";
      export { createSearchMatcher } from "./src/globalSearch/matcher";
      export { createNativePackPrefilter } from "./src/globalSearch/nativePrefilter";
      export { readPackIndex, readPayload } from "./src/packCore/packFile";
      export { decodePackedTextBuffer, isTextPackedFilePath } from "./src/utility/packFileViewing";
    `,
    resolveDir: root,
    loader: "ts",
  },
  outfile,
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  external: ["@mongodb-js/zstd", "lz4-napi"],
  absWorkingDir: root,
});
const require = createRequire(path.join(root, "package.json"));
const m = require(outfile);
const prefilter = m.createNativePackPrefilter({ game: "wh3", isCanceled: () => false });

const isRigid = (lower) => lower.endsWith(".rigid_model_v2");
const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];

const scanFiles = async (pack, entries, matcher, skip) => {
  let matches = 0;
  let read = 0;
  for (const entry of entries) {
    if (skip?.has(entry.name)) continue;
    let buffer;
    try {
      buffer = await m.readPayload(pack, entry, { game: "wh3" });
    } catch {
      continue;
    }
    read++;
    const lower = entry.name.replace(/\//g, "\\").toLowerCase();
    matches += isRigid(lower)
      ? m.scanBytesForMatches(buffer, matcher, { maxMatches: 20 }).length
      : m.scanTextForMatches(m.decodePackedTextBuffer(buffer), matcher, { maxMatches: 20 }).length;
  }
  return { matches, read };
};

const timed = async (run) => {
  const start = process.hrtime.bigint();
  const value = await run();
  return { ms: Number(process.hrtime.bigint() - start) / 1e6, value };
};

console.log(`threads available: ${os.availableParallelism()}, median of ${rounds} after a warm-up run, case-insensitive`);
console.log("| Pack | Query | Wanted files | Claimed no match | TS only (ms) | Rust pre-filter (ms) | TS on candidates (ms) | Total with pre-filter (ms) | Matches |");
console.log("| --- | --- | --- | --- | --- | --- | --- | --- | --- |");
for (const name of packs) {
  const packPath = path.join(dataDir, name);
  if (!fs.existsSync(packPath)) continue;
  const pack = m.readPackIndex(packPath, { game: "wh3" });
  const entries = pack.entries.filter((e) => {
    const lower = e.name.replace(/\//g, "\\").toLowerCase();
    return (m.isTextPackedFilePath(lower) || isRigid(lower)) && e.file_size <= MAX_FILE_BYTES;
  });
  for (const query of queries) {
    const matcher = m.createSearchMatcher(query, { caseSensitive: false });
    const options = { query, caseSensitive: false, text: true, rigid: true, maxFileBytes: MAX_FILE_BYTES };
    const tsRuns = [];
    const nativeRuns = [];
    const candRuns = [];
    let tsResult;
    let claimed;
    let candResult;
    for (let i = 0; i <= rounds; i++) {
      const ts = await timed(() => scanFiles(pack, entries, matcher));
      const pre = await timed(() => prefilter(packPath, options));
      const cand = await timed(() => scanFiles(pack, entries, matcher, pre.value));
      if (i === 0) continue; // warm-up
      tsRuns.push(ts.ms);
      nativeRuns.push(pre.ms);
      candRuns.push(cand.ms);
      tsResult = ts.value;
      claimed = pre.value.size;
      candResult = cand.value;
    }
    if (tsResult.matches !== candResult.matches) throw new Error(`${name} ${query}: match counts differ ${tsResult.matches} vs ${candResult.matches}`);
    const [t, n, c] = [median(tsRuns), median(nativeRuns), median(candRuns)];
    console.log(
      `| ${name} | ${query} | ${entries.length} | ${claimed} | ${t.toFixed(0)} | ${n.toFixed(0)} | ${c.toFixed(0)} | ${(n + c).toFixed(0)} | ${tsResult.matches} |`,
    );
  }
}
fs.rmSync(outDir, { recursive: true, force: true });
