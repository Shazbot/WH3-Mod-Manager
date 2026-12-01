#!/usr/bin/env node
// Benchmarks TS readPackIndex vs the Rust pack reader on vanilla packs (read-only).
// Needs `yarn build:native` and `node scripts/build-pack-core.mjs` (tools/packCore/dist/index.cjs).
// Usage: node scripts/benchmark-native-pack-index.mjs [data dir]
import { createRequire } from "node:module";
import * as fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const core = require(path.join(root, "tools/packCore/dist/index.cjs"));
const dataDir = process.argv[2] ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const binding = core.getNativeBinding();
if (!binding) throw new Error("native binding unavailable");
const { NativePackReader } = binding;

const ROUNDS = 7;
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

const ctx = { game: "wh3" };
const counts = [];
for (const name of fs.readdirSync(dataDir).filter((n) => n.toLowerCase().endsWith(".pack"))) {
  const file = path.join(dataDir, name);
  try {
    const reader = NativePackReader.open(file, "wh3");
    counts.push({ name, file, entries: reader.entryCount, size: reader.fileSize });
    reader.close();
  } catch {
    // invalid pack, skip
  }
}
counts.sort((a, b) => b.entries - a.entries);
const targets = counts.slice(0, 3);
const db = counts.find((c) => c.name === "db.pack");
if (db && !targets.includes(db)) targets.push(db);

console.log(`median of ${ROUNDS} runs, ms`);
console.log("| Pack | Entries | Size | TS readPackIndex | Rust open | Rust open + toCorePack |");
console.log("| --- | --- | --- | --- | --- | --- |");
for (const t of targets) {
  const ts = time(() => core.readPackIndex(t.file, ctx));
  const open = time(() => NativePackReader.open(t.file, "wh3").close());
  const full = time(() => {
    const r = NativePackReader.open(t.file, "wh3");
    r.toCorePack();
    r.close();
  });
  console.log(
    `| ${t.name} | ${t.entries} | ${(t.size / 1048576).toFixed(0)} MiB | ${ts.toFixed(1)} | ${open.toFixed(1)} | ${full.toFixed(1)} |`,
  );
}

if (db) {
  const pack = core.readPackIndex(db.file, ctx);
  const max = 1024 ** 3;
  const runTs = async () => {
    const session = await core.openRawPackReadSession(pack);
    const start = process.hrtime.bigint();
    let bytes = 0;
    for (const entry of pack.entries) bytes += (await session.readPayload(entry, max)).length;
    const ms = Number(process.hrtime.bigint() - start) / 1e6;
    await session.close();
    return { ms, bytes };
  };
  const runNative = async () => {
    const reader = NativePackReader.open(db.file, "wh3");
    const start = process.hrtime.bigint();
    let bytes = 0;
    for (let i = 0; i < reader.entryCount; i++) bytes += (await reader.readPayload(i, max)).length;
    const ms = Number(process.hrtime.bigint() - start) / 1e6;
    reader.close();
    return { ms, bytes };
  };
  console.log(`\nAll payloads of db.pack (${pack.entries.length} entries), sequential, median of 3 after warm-up`);
  for (const [label, run] of [
    ["ts    ", runTs],
    ["native", runNative],
  ]) {
    await run();
    const samples = [];
    let bytes = 0;
    for (let i = 0; i < 3; i++) {
      const r = await run();
      samples.push(r.ms);
      bytes = r.bytes;
    }
    const ms = median(samples);
    console.log(`${label}: ${ms.toFixed(0)} ms, ${(bytes / 1048576 / (ms / 1000)).toFixed(0)} MiB/s logical output`);
  }
}
