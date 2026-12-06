/* Opt-in S9-0 Step 4 and WVFC comparison runner. Run with Windows Node from repo root. */
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const repoWin = "K:\\projects\\whmm-rust-backend";
const repo = repoWin;
const testFile = "test/profiling/step4CacheBench.node.test.ts";
const runRoot = path.join(
  os.tmpdir(),
  "s9-5-wvfc",
  `run-${new Date().toISOString().replaceAll(":", "-")}-${process.pid}`,
);
const sampleRoot = path.join(runRoot, "samples");
const logRoot = path.join(runRoot, "logs");
fs.mkdirSync(sampleRoot, { recursive: true });
fs.mkdirSync(logRoot, { recursive: true });

const roots = {
  gameData: "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data",
  workshop: "K:\\SteamLibrary\\steamapps\\workshop\\content\\1142710",
  modding: "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\modding",
  realWhmmCache: path.join(process.env.APPDATA || "", "wh3mm"),
};

function inventory(root) {
  const rows = [];
  function walk(dir, relative = "") {
    let entries;
    try {
      entries = fs.readdirSync(dir, { withFileTypes: true });
    } catch {
      return;
    }
    entries.sort((a, b) => a.name.localeCompare(b.name));
    for (const entry of entries) {
      const rel = relative ? `${relative}/${entry.name}` : entry.name;
      const full = path.join(dir, entry.name);
      try {
        const stat = fs.statSync(full);
        rows.push([rel, entry.isDirectory() ? "d" : "f", stat.size, stat.mtimeMs]);
        if (entry.isDirectory()) walk(full, rel);
      } catch {
        /* transient metadata race */
      }
    }
  }
  walk(root);
  const canonical = JSON.stringify(rows);
  return {
    exists: fs.existsSync(root),
    entries: rows.length,
    sha256: crypto.createHash("sha256").update(canonical).digest("hex"),
  };
}

const before = Object.fromEntries(Object.entries(roots).map(([name, root]) => [name, inventory(root)]));
const allScenarios = [
  "wvpi-cold",
  "wvpi-warm",
  "wdbc-cold",
  "wdbc-warm",
  "wlcc-cold",
  "wlcc-warm",
  "wvfc-empty",
  "wvfc-full",
  "wvfc-data-packs",
  "default-versions-cold",
  "default-versions-disk",
  "header-scan-cold",
  "header-scan-warm",
  "customizable-cold",
  "customizable-warm",
];
const runnerArgs = process.argv.slice(2);
const fidelityMode = process.env.WHMM_FIDELITY === "1" || runnerArgs.includes("--fidelity");
const preserveTempCache = runnerArgs.includes("--preserve-cache");
const selectedScenarios = runnerArgs
  .flatMap((value) => value.split(","))
  .filter((value) => value !== "--fidelity" && value !== "--preserve-cache")
  .filter(Boolean);
const scenarios = selectedScenarios?.length
  ? allScenarios.filter((scenario) => selectedScenarios.includes(scenario))
  : allScenarios;
const samples = [];
const failures = [];

function median(values) {
  const sorted = [...values].sort((a, b) => a - b);
  return sorted[Math.floor(sorted.length / 2)];
}

for (const scenario of scenarios) {
  for (let iteration = 1; iteration <= 3; iteration++) {
    const engines = scenario.startsWith("wvfc-") ? ["typescript", "rust"] : [undefined];
    for (const engine of engines) {
      const sampleLabel = engine ? `${scenario}-${engine}-${iteration}` : `${scenario}-${iteration}`;
      const samplePath = path.join(sampleRoot, `${sampleLabel}.json`);
      const logPath = path.join(logRoot, `${sampleLabel}.log`);
      const childEnv = {
        ...process.env,
        WHMM_S9_BENCH: "1",
        WHMM_S9_BENCH_CASE: scenario,
        WHMM_S9_BENCH_ROOT: path.join(runRoot, sampleLabel),
        WHMM_S9_BENCH_SAMPLE: samplePath,
        ...(fidelityMode ? { WHMM_FIDELITY: "1" } : {}),
        ...(preserveTempCache && scenario === "wvfc-empty" && iteration === 1 && engine === "rust"
          ? { WHMM_S9_BENCH_KEEP_USER_DATA: "1" }
          : {}),
      };
      if (engine) childEnv.WHMM_S9_BENCH_WVFC_ENGINE = engine;
      else delete childEnv.WHMM_S9_BENCH_WVFC_ENGINE;
      const vitestUrl = `file:///${repoWin.replaceAll("\\", "/")}/node_modules/vitest/vitest.mjs`;
      const bootstrap = `process.chdir(${JSON.stringify(repoWin)}); await import(${JSON.stringify(vitestUrl)});`;
      const result = spawnSync(
        process.execPath,
        [
          "--input-type=module",
          "-e",
          bootstrap,
          "--",
          "run",
          "--config",
          "vitest.config.mjs",
          "--configLoader",
          "native",
          testFile,
          "--no-file-parallelism",
        ],
        { cwd: "C:\\", encoding: "utf8", env: childEnv, windowsHide: true },
      );
      fs.writeFileSync(logPath, `${result.stdout || ""}\n${result.stderr || ""}`, "utf8");
      if (result.status !== 0 || !fs.existsSync(samplePath)) {
        failures.push({ scenario, engine, iteration, status: result.status, signal: result.signal, logPath });
        continue;
      }
      samples.push({ ...JSON.parse(fs.readFileSync(samplePath, "utf8")), engine: engine ?? "baseline" });
    }
  }
}

const after = Object.fromEntries(Object.entries(roots).map(([name, root]) => [name, inventory(root)]));
const unchangedRealDirectories = Object.keys(roots).every(
  (name) => JSON.stringify(before[name]) === JSON.stringify(after[name]),
);
const summaries = Object.fromEntries(
  scenarios.flatMap((scenario) => {
    const engines = scenario.startsWith("wvfc-") ? ["typescript", "rust"] : ["baseline"];
    return engines.map((engine) => {
      const rows = samples.filter((sample) => sample.scenario === scenario && sample.engine === engine);
      const metrics = ["ms", "maxMainThreadGapMs", "peakRssBytes", "netCacheGrowthBytes", "outputBytes"];
      return [
        `${scenario}:${engine}`,
        {
          n: rows.length,
          ...Object.fromEntries(metrics.map((key) => [key, rows.length ? median(rows.map((row) => row[key])) : null])),
        },
      ];
    });
  }),
);
const fidelity = Object.fromEntries(
  scenarios
    .filter((scenario) => scenario.startsWith("wvfc-"))
    .map((scenario) => {
      const byEngine = Object.fromEntries(
        ["typescript", "rust"].map((engine) => [
          engine,
          samples.filter((sample) => sample.scenario === scenario && sample.engine === engine),
        ]),
      );
      const all = [...byEngine.typescript, ...byEngine.rust];
      let firstRecordMismatch;
      const tsSample = byEngine.typescript[0];
      const rustSample = byEngine.rust[0];
      if (tsSample && rustSample) {
        const tsRecords = tsSample.cacheRecordFingerprints || {};
        const rustRecords = rustSample.cacheRecordFingerprints || {};
        for (const packPath of [...new Set([...Object.keys(tsRecords), ...Object.keys(rustRecords)])].sort()) {
          if (!tsRecords[packPath] || !rustRecords[packPath]) {
            firstRecordMismatch = {
              packPath,
              field: "record",
              typescript: !!tsRecords[packPath],
              rust: !!rustRecords[packPath],
            };
            break;
          }
          for (const field of Object.keys(tsRecords[packPath])) {
            if (JSON.stringify(tsRecords[packPath][field]) !== JSON.stringify(rustRecords[packPath][field])) {
              firstRecordMismatch = {
                packPath,
                field,
                typescript: tsRecords[packPath][field],
                rust: rustRecords[packPath][field],
              };
              break;
            }
          }
          if (firstRecordMismatch) break;
        }
        if (!firstRecordMismatch) {
          const tsOrder = tsSample.cacheRecordOrder || [];
          const rustOrder = rustSample.cacheRecordOrder || [];
          const orderLength = Math.max(tsOrder.length, rustOrder.length);
          for (let index = 0; index < orderLength; index++) {
            if (tsOrder[index] !== rustOrder[index]) {
              firstRecordMismatch = {
                packPath: tsOrder[index] || rustOrder[index],
                field: `record order at index ${index}`,
                typescript: tsOrder[index] ?? null,
                rust: rustOrder[index] ?? null,
              };
              break;
            }
          }
        }
      }
      const decodedHashes = [...new Set(all.map((sample) => sample.cacheDecodedSha256))];
      const compressedHashes = Object.fromEntries(
        Object.entries(byEngine).map(([engine, rows]) => [
          engine,
          [...new Set(rows.map((sample) => sample.cacheCompressedSha256))],
        ]),
      );
      const decodedParity = all.length === 6 && decodedHashes.length === 1;
      const recordCountsMatch =
        all.length === 6 && all.every((sample) => sample.cacheRecordCount === sample.expectedCacheRecordCount);
      const compressedStable = Object.values(compressedHashes).every((hashes) => hashes.length === 1);
      if (fidelityMode && (!decodedParity || !recordCountsMatch || !compressedStable)) {
        failures.push({
          scenario,
          fidelityFailure: { decodedParity, recordCountsMatch, compressedStable, firstRecordMismatch },
        });
      }
      return [
        scenario,
        {
          decodedParityAcrossAllRuns: decodedParity,
          decodedSha256: decodedHashes.length === 1 ? decodedHashes[0] : null,
          compressedSha256ByEngine: compressedHashes,
          compressedEqualAcrossEngines:
            compressedHashes.typescript?.length === 1 && compressedHashes.typescript[0] === compressedHashes.rust?.[0],
          compressedStableAcrossEachEngine: compressedStable,
          recordCounts: all.map(({ engine, cacheRecordCount, expectedCacheRecordCount }) => ({
            engine,
            cacheRecordCount,
            expectedCacheRecordCount,
          })),
          firstRecordMismatch,
        },
      ];
    }),
);
const report = {
  generatedAt: new Date().toISOString(),
  node: process.version,
  processCountPerEngine: 3,
  coldDiskCaveat: "Cold means an empty temporary cache; Windows OS file cache may be warm.",
  cacheWrites: "temporary userData only; real %APPDATA%\\wh3mm cache was inventoried but not read or written",
  realDirectoryInventories: { roots, before, after, unchanged: unchangedRealDirectories },
  limitations: [
    "WVPI/WDBC/WLCC/WVFC/default-version scenarios exercise actual TypeScript stores or entry points; native payload construction remains the installed baseline implementation.",
    "Header scan and customizable-mod scenarios use source-pinned test equivalents because the production closures are private; see sample.engine and privateClosures.",
    "Peak RSS is sampled every 10 ms and can miss shorter peaks; processMaxRss is also recorded in platform-native units.",
    "WVPI cold resolves and persists before timing ends; any separate WVFC companion-cache flush is deliberately after timing. WVFC full is primed, flushed, and released before its disk-hit measurement.",
  ],
  failures,
  fidelityMode,
  fidelity,
  summaries,
  samples,
};
const output = path.join(runRoot, "summary.json");
fs.writeFileSync(output, JSON.stringify(report, null, 2), "utf8");
console.log(`S9 baseline: ${output}`);
console.log(
  `Samples: ${samples.length}; failures: ${failures.length}; real directories unchanged: ${unchangedRealDirectories}`,
);
for (const [scenario, summary] of Object.entries(summaries))
  console.log(
    `${scenario}: ${summary.n} samples, median ${summary.ms} ms, gap ${summary.maxMainThreadGapMs} ms, peak RSS ${summary.peakRssBytes}, net cache growth ${summary.netCacheGrowthBytes} bytes`,
  );
if (
  failures.length ||
  !unchangedRealDirectories ||
  samples.length !== scenarios.reduce((sum, scenario) => sum + (scenario.startsWith("wvfc-") ? 6 : 3), 0)
)
  process.exitCode = 1;
