/* Opt-in Windows release-addon WVPI store benchmark. Reads installed packs, writes only beneath %TEMP%\s9bench. */
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const { monitorEventLoopDelay } = require("node:perf_hooks");

const tempBenchRoot = path.resolve(os.tmpdir(), "s9bench");
const runRoot = path.resolve(process.env.WHMM_S9_BENCH_DIR || path.join(tempBenchRoot, `native-wvpi-${Date.now()}-${process.pid}`));
if (runRoot !== tempBenchRoot && !runRoot.startsWith(`${tempBenchRoot}${path.sep}`)) throw new Error("Output must be beneath %TEMP%\\s9bench");
const dataFolder = path.resolve(process.env.WHMM_WVPI_BENCH_DATA || "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data");
const addonPath = path.resolve(process.env.WHMM_WVPI_BENCH_ADDON || path.join(__dirname, "..", "..", "native", "target", "release", "whmm_node.dll"));
const tsReference = process.env.WHMM_WVPI_BENCH_TS_REFERENCE ? path.resolve(process.env.WHMM_WVPI_BENCH_TS_REFERENCE) : undefined;
if (tsReference && !tsReference.startsWith(`${tempBenchRoot}${path.sep}`)) throw new Error("TS reference must be beneath %TEMP%\\s9bench");
const samplesPath = path.join(runRoot, "samples.json");

function readPackNames() {
  const manifest = fs.readFileSync(path.join(dataFolder, "manifest.txt"), "utf8");
  return [...new Set(manifest.split(/\r?\n/).map((line) => line.match(/([^\s]+)/)?.[1]).filter((name) => name?.endsWith(".pack")))];
}

function inventory(names) {
  const paths = [path.join(dataFolder, "manifest.txt"), ...names.map((name) => path.join(dataFolder, name))];
  const rows = paths.map((file) => {
    try { const stat = fs.statSync(file); return [path.relative(dataFolder, file).replaceAll("\\", "/"), stat.size, stat.mtimeMs]; }
    catch { return [path.relative(dataFolder, file).replaceAll("\\", "/"), null, null]; }
  });
  return { entries: rows.length, sha256: crypto.createHash("sha256").update(JSON.stringify(rows)).digest("hex") };
}

async function child(mode) {
  const binding = require(addonPath);
  const events = [];
  const backend = new binding.NativeBackend((name, json) => events.push([name, json]), () => undefined);
  const userDataPath = process.env.WHMM_WVPI_BENCH_USER_DATA;
  const packNames = readPackNames();
  const args = { game: "wh3", dataFolder, packNames, userDataPath, generation: 1, retryFailedSave: true };
  const cachePath = path.join(userDataPath, "vanilla-pack-index-wh3.bin");
  const before = fs.existsSync(cachePath) ? fs.statSync(cachePath) : undefined;
  const rssBefore = process.memoryUsage().rss;
  let peakRssBytes = rssBefore;
  let maxMainThreadGapMs = 0;
  let lastTick = performance.now();
  const delay = monitorEventLoopDelay({ resolution: 10 });
  delay.enable();
  const sampleTimer = setInterval(() => {
    const now = performance.now();
    maxMainThreadGapMs = Math.max(maxMainThreadGapMs, now - lastTick);
    lastTick = now;
    peakRssBytes = Math.max(peakRssBytes, process.memoryUsage().rss);
  }, 10);
  const cpuBefore = process.cpuUsage();
  const started = process.hrtime.bigint();
  let result;
  try {
    result = JSON.parse(await backend.command("vanilla_pack_index_ensure", JSON.stringify(args)));
  } finally {
    clearInterval(sampleTimer);
    delay.disable();
  }
  const elapsedMs = Number(process.hrtime.bigint() - started) / 1e6;
  maxMainThreadGapMs = Math.max(maxMainThreadGapMs, delay.max / 1e6);
  const cpu = process.cpuUsage(cpuBefore);
  const rssAfter = process.memoryUsage().rss;
  if (!result.path || !result.identity || !Number.isFinite(result.confirmation)) throw new Error(`WVPI was not confirmed: ${JSON.stringify(result)}`);
  const after = fs.statSync(cachePath);
  if (mode === "warm" && (!before || before.size !== after.size || before.mtimeMs !== after.mtimeMs)) throw new Error("Warm disk hit rewrote the WVPI file");
  const opened = JSON.parse(await backend.command("vanilla_pack_index_open", JSON.stringify({ path: cachePath, identity: result.identity })));
  if (opened.status !== "ready") throw new Error(`Generated v2 index failed to reopen: ${JSON.stringify(opened)}`);
  return {
    mode, elapsedMs, cpuUserMs: cpu.user / 1000, cpuSystemMs: cpu.system / 1000,
    rssBefore, rssAfter, peakRssBytes, rssDelta: rssAfter - rssBefore,
    maxMainThreadGapMs, processMaxRss: process.resourceUsage().maxRSS,
    cacheBytes: after.size, netCacheGrowthBytes: mode === "cold" ? after.size - (before?.size || 0) : 0,
    fileCount: opened.fileCount, packCount: result.identity.packCount,
    eventCount: events.filter(([name]) => name === "vanilla_pack_index_build_progress").length,
  };
}

if (process.argv[2] === "--child") {
  child(process.argv[3]).then((sample) => process.stdout.write(`${JSON.stringify(sample)}\n`)).catch((error) => {
    process.stderr.write(`${error.stack || error}\n`);
    process.exitCode = 1;
  });
} else {
  fs.mkdirSync(runRoot, { recursive: true });
  const copiedAddon = path.join(runRoot, "whmm_node.node");
  fs.copyFileSync(addonPath, copiedAddon);
  const names = readPackNames();
  const beforeInputs = inventory(names);
  const samples = [];
  for (let iteration = 1; iteration <= 3; iteration++) {
    const userDataPath = path.join(runRoot, `sample-${iteration}`, "userData");
    fs.mkdirSync(userDataPath, { recursive: true });
    for (const mode of ["cold", "warm"]) {
      const result = spawnSync(process.execPath, [__filename, "--child", mode], {
        encoding: "utf8",
        env: { ...process.env, WHMM_WVPI_BENCH_USER_DATA: userDataPath, WHMM_WVPI_BENCH_ADDON: copiedAddon },
      });
      if (result.status !== 0) throw new Error(`${mode} sample ${iteration} failed:\n${result.stderr}`);
      samples.push(JSON.parse(result.stdout.trim()));
    }
  }
  const afterInputs = inventory(names);
  let referenceParity;
  if (tsReference) {
    const rustCache = path.join(runRoot, "sample-1", "userData", "vanilla-pack-index-wh3.bin");
    const tsBytes = fs.readFileSync(tsReference);
    const rustBytes = fs.readFileSync(rustCache);
    referenceParity = {
      tsReference,
      rustCache,
      tsBytes: tsBytes.length,
      rustBytes: rustBytes.length,
      exactBytes: tsBytes.equals(rustBytes),
      tsSha256: crypto.createHash("sha256").update(tsBytes).digest("hex"),
      rustSha256: crypto.createHash("sha256").update(rustBytes).digest("hex"),
    };
    if (!referenceParity.exactBytes) throw new Error(`Rust WVPI differs from TS cache: ${JSON.stringify(referenceParity)}`);
  }
  const medians = Object.fromEntries(["cold", "warm"].map((mode) => {
    const values = samples.filter((sample) => sample.mode === mode).map((sample) => sample.elapsedMs).sort((a, b) => a - b);
    return [mode, values[1]];
  }));
  const report = { dataFolder, packNames: names.length, beforeInputs, afterInputs, inputsUnchanged: beforeInputs.sha256 === afterInputs.sha256, referenceParity, mediansMs: medians, samples };
  fs.writeFileSync(samplesPath, `${JSON.stringify(report, null, 2)}\n`);
  process.stdout.write(`${JSON.stringify({ samplesPath, ...report }, null, 2)}\n`);
}
