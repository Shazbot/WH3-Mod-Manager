#!/usr/bin/env node
// Benchmarks TS parseDbTable vs the Rust DB codec over every table of vanilla db.pack (read-only).
// Needs `yarn build:native` and `node scripts/build-pack-core.mjs` (tools/packCore/dist/index.cjs).
// Usage: node scripts/benchmark-native-db-codec.mjs [data dir]
import { createRequire } from "node:module";
import * as fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const core = require(path.join(root, "tools/packCore/dist/index.cjs"));
const { decompress } = require("@mongodb-js/zstd");
const dataDir = process.argv[2] ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const binding = core.getNativeBinding();
if (!binding?.NativeSchema) throw new Error("native binding unavailable or without the M4 DB codec");

const schemaFile = path.join(root, "schema", "schema_wh3.json.zst");
const definitions = JSON.parse(Buffer.from(await decompress(fs.readFileSync(schemaFile))).toString("utf8")).definitions;
for (const versions of Object.values(definitions)) versions.sort((a, b) => b.version - a.version);
const nativeSchema = binding.NativeSchema.load(schemaFile);

// Load every parseable table payload once.
const pack = core.readPackIndex(path.join(dataDir, "db.pack"), { game: "wh3" });
const session = await core.openRawPackReadSession(pack);
const tables = [];
let bytes = 0;
for (const entry of pack.entries) {
  const table = entry.name.split("\\")[1];
  const versions = definitions[table];
  if (!versions) continue;
  const buf = Buffer.from(await session.readPayload(entry));
  try {
    const preamble = core.readDbTablePreamble(buf);
    const schema =
      preamble.version === undefined ? versions.find((v) => v.version === 0) : versions.find((v) => v.version === preamble.version);
    if (!schema) continue;
    core.parseDbTable(buf, schema);
    tables.push({ buf, schema, table });
    bytes += buf.length;
  } catch {
    // rejected by TypeScript; the fidelity test checks Rust rejects it identically
  }
}
await session.close();

const ROUNDS = 5;
const median = (values) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const time = (run) => {
  run(); // warm-up
  const samples = [];
  for (let i = 0; i < ROUNDS; i++) {
    const start = process.hrtime.bigint();
    run();
    samples.push(Number(process.hrtime.bigint() - start) / 1e6);
  }
  return median(samples);
};

let rows = 0;
for (const t of tables) rows += core.parseDbTable(t.buf, t.schema).rows.length;
let jsonBytes = 0;
const ts = time(() => {
  for (const t of tables) core.parseDbTable(t.buf, t.schema);
});
const nativeCount = time(() => {
  for (const t of tables) binding.countDbTableCellsWithSchema(t.buf, nativeSchema, t.table);
});
const nativeOnly = time(() => {
  jsonBytes = 0;
  for (const t of tables) jsonBytes += binding.parseDbTableWithSchemaJson(t.buf, nativeSchema, t.table).length;
});
const nativeParse = time(() => {
  for (const t of tables) JSON.parse(binding.parseDbTableWithSchemaJson(t.buf, nativeSchema, t.table));
});

console.log(`db.pack: ${tables.length} tables, ${rows} rows, ${(bytes / 1048576).toFixed(0)} MiB payload, JSON ${(jsonBytes / 1048576).toFixed(0)} MiB`);
console.log(`median of ${ROUNDS} runs after a warm-up, ms for the whole pack`);
console.log("| TS parseDbTable | Rust parse only (cell count) | Rust parse to JSON string | Rust parse + JSON.parse |");
console.log("| --- | --- | --- | --- |");
console.log(`| ${ts.toFixed(0)} | ${nativeCount.toFixed(0)} | ${nativeOnly.toFixed(0)} | ${nativeParse.toFixed(0)} |`);
