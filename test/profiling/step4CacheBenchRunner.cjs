/* Opt-in S9-0 Step 4 baseline runner. Run with Windows Node from repo root. */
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
  "s9bench",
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
  "default-versions-cold",
  "default-versions-disk",
  "header-scan-cold",
  "header-scan-warm",
  "customizable-cold",
  "customizable-warm",
];
const selectedScenarios = process.argv
  .slice(2)
  .flatMap((value) => value.split(","))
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
    const samplePath = path.join(sampleRoot, `${scenario}-${iteration}.json`);
    const logPath = path.join(logRoot, `${scenario}-${iteration}.log`);
    const childEnv = {
      ...process.env,
      WHMM_S9_BENCH: "1",
      WHMM_S9_BENCH_CASE: scenario,
      WHMM_S9_BENCH_ROOT: path.join(runRoot, `${scenario}-${iteration}`),
      WHMM_S9_BENCH_SAMPLE: samplePath,
    };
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
      failures.push({ scenario, iteration, status: result.status, signal: result.signal, logPath });
      continue;
    }
    samples.push(JSON.parse(fs.readFileSync(samplePath, "utf8")));
  }
}

const after = Object.fromEntries(Object.entries(roots).map(([name, root]) => [name, inventory(root)]));
const unchangedRealDirectories = Object.keys(roots).every(
  (name) => JSON.stringify(before[name]) === JSON.stringify(after[name]),
);
const summaries = Object.fromEntries(
  scenarios.map((scenario) => {
    const rows = samples.filter((sample) => sample.scenario === scenario);
    const metrics = ["ms", "maxMainThreadGapMs", "peakRssBytes", "netCacheGrowthBytes", "outputBytes"];
    return [
      scenario,
      {
        n: rows.length,
        ...Object.fromEntries(metrics.map((key) => [key, rows.length ? median(rows.map((row) => row[key])) : null])),
      },
    ];
  }),
);
const report = {
  generatedAt: new Date().toISOString(),
  node: process.version,
  processCountPerScenario: 3,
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
if (failures.length || !unchangedRealDirectories || samples.length !== scenarios.length * 3) process.exitCode = 1;
