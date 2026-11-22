#!/usr/bin/env node
// Benchmarks TS vs native decompression over every compressed entry of a pack (read-only).
// Needs `yarn build:native` and `node scripts/build-pack-core.mjs` (tools/packCore/dist/index.cjs).
// Usage: node scripts/benchmark-native-decompress.mjs [pack path]
import { createRequire } from "node:module";
import { monitorEventLoopDelay } from "node:perf_hooks";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const require = createRequire(import.meta.url);
const core = require(path.join(root, "tools/packCore/dist/index.cjs"));
const packPath =
  process.argv[2] ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\db.pack";
const binding = core.getNativeBinding();
if (!binding) throw new Error("native binding unavailable");

const pack = core.readPackIndex(packPath, { game: "wh3" });
const raws = pack.entries.filter((e) => e.is_compressed).map((e) => ({ name: e.name, raw: core.readRawPayload(pack, e) }));
const storedBytes = raws.reduce((n, r) => n + r.raw.length, 0);
console.log(`${path.basename(packPath)}: ${raws.length} compressed entries, ${(storedBytes / 1048576).toFixed(1)} MiB stored`);

const max = 1024 ** 3;
const run = async (label, decode) => {
  const histogram = monitorEventLoopDelay({ resolution: 1 });
  histogram.enable();
  const start = process.hrtime.bigint();
  let outBytes = 0;
  for (const { name, raw } of raws) outBytes += (await decode(raw, name)).length;
  const ms = Number(process.hrtime.bigint() - start) / 1e6;
  histogram.disable();
  console.log(
    `${label}: ${ms.toFixed(0)} ms, ${(outBytes / 1048576 / (ms / 1000)).toFixed(0)} MiB/s output, ` +
      `worst event-loop delay ${(histogram.max / 1e6).toFixed(1)} ms`,
  );
};

for (let round = 0; round < 2; round++) {
  console.log(`-- round ${round + 1}${round === 0 ? " (warm-up)" : ""}`);
  await run("ts    ", (raw, name) => core.decompressPackedPayloadTs(raw, name, max));
  await run("native", (raw, name) => core.decompressPackedPayloadNative(binding, raw, name, max));
}
