#!/usr/bin/env node
// Benchmarks the TypeScript and Rust builders of the vanilla DB cache (WDBC) and loc cache (WLCC) on the real game
// data. Read-only: both caches are built in memory, nothing is written. Needs `yarn build:native`.
// Usage: node scripts/benchmark-native-vanilla-caches.mjs [data dir] [runs]
import { createRequire } from "node:module";
import * as fs from "node:fs";
import * as os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { build } from "esbuild";

const { nativeFileName } = createRequire(import.meta.url)("../native/whmm-node-pkg/platform.cjs");

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const dataDir = process.argv[2] ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const runs = Number(process.argv[3] ?? 3);
const require = createRequire(import.meta.url);
const { decompress } = require("@mongodb-js/zstd");

const outDir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-bench-vanilla-"));
const bundle = path.join(outDir, "bundle.cjs");
await build({
  stdin: {
    contents: `
      export * from "./src/vanillaDbCache/exactBuild";
      export * from "./src/vanillaLocCache/nativeBuild";
      export * from "./src/vanillaLocCache/exactSource";
      export * from "./src/vanillaLocCache/build";
      export { readPackIndex } from "./src/packCore";
      export { getNativeBinding } from "./src/native/loader";`,
    resolveDir: root,
    loader: "ts",
  },
  outfile: bundle,
  bundle: true,
  platform: "node",
  format: "cjs",
  target: "node24",
  external: ["@mongodb-js/zstd", "lz4-napi", "electron"],
  logLevel: "error",
});
process.env.WHMM_NATIVE_PATH ??= path.join(root, "native", "whmm-node-pkg", nativeFileName());
const lib = require(bundle);
const binding = lib.getNativeBinding();
if (!binding?.buildVanillaDbCacheNative) throw new Error("native binding unavailable or without the M6 cache builders");

const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const time = async (fn) => {
  const samples = [];
  let result;
  for (let i = 0; i < runs; i++) {
    const start = performance.now();
    result = await fn();
    samples.push(performance.now() - start);
  }
  return { ms: median(samples), result };
};

// --- DB cache ---
const schemaFile = path.join(root, "schema", "schema_wh3.json.zst");
const definitions = JSON.parse(Buffer.from(await decompress(fs.readFileSync(schemaFile))).toString("utf8")).definitions;
for (const versions of Object.values(definitions)) versions.sort((a, b) => b.version - a.version);
const nativeSchema = binding.NativeSchema.load(schemaFile);

const dbPackPath = path.join(dataDir, "db.pack");
const stat = fs.statSync(dbPackPath);
const identity = {
  game: "wh3",
  dbPackPath,
  dbPackSize: stat.size,
  dbPackMtimeMs: stat.mtimeMs,
  schemaHash: "bench",
  sourceFormat: "packCore-exact",
  decoderRevision: "packCore-db-v2",
};
const pack = lib.readPackIndex(dbPackPath, { game: "wh3" });
const entries = lib.selectVanillaDbTableEntries(pack);
const input = { game: "wh3", dbPackPath, pack, entries, identity };

await lib.buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions });
await lib.buildVanillaDbCacheExactNative(binding, { ...input, nativeSchema });
const dbTs = await time(() => lib.buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: definitions }));
const dbNative = await time(() => lib.buildVanillaDbCacheExactNative(binding, { ...input, nativeSchema }));
const dbIdentical = Buffer.from(dbTs.result.bytes).equals(Buffer.from(dbNative.result.bytes));

// --- LOC cache ---
const locPaths = fs
  .readdirSync(dataDir)
  .filter((name) => /^local_en.*\.pack$/.test(name))
  .sort()
  .map((name) => path.join(dataDir, name));
const packSet = lib.indexExactVanillaLocPackSet(locPaths, "wh3", "gui");
const locTs = await time(async () => lib.buildVanillaLocCacheBytes(await lib.readExactVanillaLocEntries(packSet)));
const locNative = await time(() => lib.buildVanillaLocCacheBytesNative(binding, packSet));
const locIdentical = Buffer.from(locTs.result).equals(Buffer.from(locNative.result));

const rows = dbTs.result.meta.tables.reduce((total, table) => total + table.rowCount, 0);
const fmt = (ms) => ms.toFixed(0);
console.log(`| Cache | Size | Contents | TS ms | Rust ms | Speedup | Byte-identical |`);
console.log(`| --- | --- | --- | --- | --- | --- | --- |`);
console.log(
  `| WDBC (db.pack) | ${(dbTs.result.bytes.length / 1048576).toFixed(1)} MiB | ${dbTs.result.meta.tables.length} tables, ${rows} rows, ${dbTs.result.skipped.length} skipped | ${fmt(dbTs.ms)} | ${fmt(dbNative.ms)} | ${(dbTs.ms / dbNative.ms).toFixed(1)}x | ${dbIdentical} |`,
);
console.log(
  `| WLCC (${locPaths.map((p) => path.basename(p)).join(", ")}) | ${(locTs.result.length / 1048576).toFixed(1)} MiB | ${packSet.packs.reduce((n, p) => n + p.locEntries.length, 0)} loc files | ${fmt(locTs.ms)} | ${fmt(locNative.ms)} | ${(locTs.ms / locNative.ms).toFixed(1)}x | ${locIdentical} |`,
);
fs.rmSync(outDir, { recursive: true, force: true });
