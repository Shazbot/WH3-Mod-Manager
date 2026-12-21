// Records Linux launcher resolution and spawn behaviour against fake `steam`, `flatpak`, `snap` and
// `protontricks-launch` scripts. Runs natively on Linux (WSL is fine); never starts Steam or a game.
// Usage: node record-linux-shell.cjs <source-root> <new-fixture-root> <output.json> [commit]
// <source-root> holds `src/utility/gameLaunch.ts` and `src/nativePatches/launch.ts` (the pinned reference
// source copy); TypeScript is transpiled in memory with its `typescript` package. The Rust launch commands
// are replaced by a stub, so this records the TypeScript fallback path (the same argv the Rust path spawns).
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const Module = require("node:module");

const [sourceArg, fixtureArg, outputArg, commit = "4248e2e1"] = process.argv.slice(2);
if (process.platform !== "linux") throw new Error("This recorder must run on Linux");
if (!sourceArg || !fixtureArg || !outputArg) throw new Error("usage: node record-linux-shell.cjs <source-root> <fixture-root> <output.json> [commit]");
const sourceRoot = fs.realpathSync(sourceArg);
const referenceRoot = fs.realpathSync(path.resolve(__dirname, "..", "..", "native", "target", "t6-baseline-reference"));
const fixtureRoot = path.resolve(fixtureArg);
// The fixture needs real POSIX permissions: use a fresh `t6-linux-*` directory under the reference
// directory or the user's home (the Windows-mounted drive may not honour the execute bit).
const parent = fs.realpathSync(path.dirname(fixtureRoot));
const underReference = !path.relative(referenceRoot, parent).startsWith("..");
if (!path.basename(fixtureRoot).startsWith("t6-linux-") || !(underReference || parent === fs.realpathSync(os.homedir())))
  throw new Error("fixture root must be a new t6-linux-* directory in the reference directory or the home directory");
if (fs.existsSync(fixtureRoot)) throw new Error(`fixture root already exists: ${fixtureRoot}`);
fs.mkdirSync(fixtureRoot, { recursive: true });
const launcherScript = path.join(__dirname, "fake-launcher.sh");

const ts = require(path.join(sourceRoot, "node_modules", "typescript"));
const stubs = new Map([[path.join(sourceRoot, "src", "utility", "launchIoNative.ts"), {
  launchIoNative: { commands: () => undefined },
  nativeError: (message) => new Error(message),
  rethrowNativeError: (error) => { throw error; },
  toUtf16Units: (text) => Array.from(text, (character) => character.charCodeAt(0)),
}]]);
const originalLoad = Module._extensions[".js"];
Module._extensions[".ts"] = (module, filename) => {
  if (stubs.has(filename)) { module.exports = stubs.get(filename); return; }
  const output = ts.transpileModule(fs.readFileSync(filename, "utf8"), {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022, esModuleInterop: true },
  });
  module._compile(output.outputText, filename);
};
void originalLoad;
const gameLaunch = require(path.join(sourceRoot, "src", "utility", "gameLaunch.ts"));
const patchLaunch = require(path.join(sourceRoot, "src", "nativePatches", "launch.ts"));

const launcherNames = ["steam", "flatpak", "snap", "protontricks-launch"];
const buildBin = (name, present, options = {}) => {
  const bin = path.join(fixtureRoot, "bins", name);
  fs.mkdirSync(bin, { recursive: true });
  for (const launcher of present) {
    const target = path.join(bin, launcher);
    fs.writeFileSync(target, fs.readFileSync(launcherScript));
    fs.chmodSync(target, options.nonExecutable?.includes(launcher) ? 0o644 : 0o755);
  }
  return bin;
};
const decodeRecord = (file) => {
  if (!fs.existsSync(file)) return null;
  const lines = fs.readFileSync(file, "utf8").split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  const [command, ...args] = lines;
  return { command, args: args.map((arg) => Buffer.from(arg, "base64").toString("utf8")) };
};
const clean = (value) => JSON.parse(JSON.stringify(value)
  .split(`Z:${fixtureRoot.split("/").join("\\\\")}`).join("<fixture-wine>")
  .split(fixtureRoot).join("<fixture>"));
const gameDirectory = path.join(fixtureRoot, "game");
fs.mkdirSync(gameDirectory);

const launchCases = {};
const run = async (name, present, { saveName, exitCode, nonExecutable, probeExitCodes } = {}) => {
  const bin = buildBin(`launch-${name}`, present, { nonExecutable });
  const record = path.join(fixtureRoot, `${name}.record`);
  process.env.WHMM_FAKE_LAUNCHER_RECORD = record;
  process.env.WHMM_FAKE_LAUNCHER_EXIT_CODE = String(exitCode ?? 0);
  const plan = gameLaunch.resolveGameLaunchPlan({
    gameExecutablePath: path.join(gameDirectory, "Warhammer3.exe"),
    steamId: "1142710",
    modListFileName: "used_mods.txt",
    saveName,
    platform: "linux",
    findExecutable: (command) => gameLaunch.findExecutableOnPath(command, bin),
    // Probe-failure cases: the fake package manager exits non-zero for `info`/`list`.
    isLauncherAvailable: probeExitCodes
      ? (launcher, executable) => {
          const code = probeExitCodes[launcher];
          if (code === undefined) return true;
          process.env.WHMM_FAKE_LAUNCHER_EXIT_CODE = String(code);
          const available = gameLaunch.isLinuxLauncherAvailable(launcher, executable);
          process.env.WHMM_FAKE_LAUNCHER_EXIT_CODE = String(exitCode ?? 0);
          return available;
        }
      : gameLaunch.isLinuxLauncherAvailable,
  });
  const entry = { present, plan };
  if (plan.kind === "launch") entry.result = await gameLaunch.launchGame(plan.candidates, gameDirectory, { earlyExitMs: 1500 });
  entry.launcherRecord = decodeRecord(record);
  launchCases[name] = clean(entry);
};

(async () => {
  await run("steam-native", ["steam"]);
  await run("steam-save-name", ["steam"], { saveName: "my save;1" });
  await run("steam-exits-nonzero", ["steam", "flatpak", "protontricks-launch"], { exitCode: 9 });
  await run("steam-not-executable", ["steam", "protontricks-launch"], { nonExecutable: ["steam"] });
  await run("flatpak-only", ["flatpak"]);
  await run("flatpak-probe-fails", ["flatpak", "protontricks-launch"], { probeExitCodes: { flatpak: 1 } });
  await run("snap-only", ["snap"]);
  await run("snap-probe-fails", ["snap"], { probeExitCodes: { snap: 1 } });
  await run("protontricks-only", ["protontricks-launch"]);
  await run("all-launchers-priority", launcherNames);
  await run("no-launcher", []);

  // The native-patch helper runs through protontricks (native or Flatpak) with Wine paths.
  const patchCases = {};
  const helperSource = path.join(fixtureRoot, "helper-source", "WH3NativePatchHelper.exe");
  fs.mkdirSync(path.dirname(helperSource));
  fs.writeFileSync(helperSource, "inert helper bytes\n");
  const appData = path.join(fixtureRoot, "appdata");
  const runDirectory = path.join(appData, "nativePatchRuns", "run-1");
  const planFiles = {
    runDirectory,
    planPath: path.join(runDirectory, "plan.json"), statusPath: path.join(runDirectory, "status.json"),
    releasePath: path.join(runDirectory, "release.signal"), cancelPath: path.join(runDirectory, "cancel.signal"),
    decisionPath: path.join(runDirectory, "decision.json"),
  };
  const patch = (name, present, probeExit) => {
    const bin = buildBin(`patch-${name}`, present);
    process.env.WHMM_FAKE_LAUNCHER_RECORD = path.join(fixtureRoot, `patch-${name}.record`);
    process.env.WHMM_FAKE_LAUNCHER_EXIT_CODE = String(probeExit ?? 0);
    try {
      patchCases[name] = clean({
        present,
        invocation: patchLaunch.resolveNativePatchLaunchInvocation({
          appDataPath: appData, helperResourcePath: helperSource, planFiles, platform: "linux", steamId: "1142710",
          findExecutable: (command) => gameLaunch.findExecutableOnPath(command, bin),
        }),
        probeRecord: decodeRecord(path.join(fixtureRoot, `patch-${name}.record`)),
      });
    } catch (error) {
      patchCases[name] = clean({ present, error: error.message });
    }
  };
  patch("protontricks-native", ["protontricks-launch", "flatpak"]);
  patch("protontricks-flatpak", ["flatpak"]);
  patch("flatpak-probe-fails", ["flatpak"], 1);
  patch("no-protontricks", []);

  const bundle = {
    provenance: {
      commit, platform: "linux", release: os.release(), node: process.version,
      path: "TypeScript fallback with the Rust launch commands stubbed out (no Linux addon or Electron runtime)",
      launcherRecordFormat: "command name, then each argument as base64; see fake-launcher.sh",
    },
    launch: launchCases,
    nativePatchInvocation: patchCases,
  };
  fs.writeFileSync(outputArg, `${JSON.stringify(bundle, null, 2)}\n`);
  console.log(Object.entries(launchCases).map(([key, value]) => `${key}: ${value.result ? (value.result.started ? "started " + value.result.launch.launcher : "failed") : value.plan.kind}`).join("\n"));
})().catch((error) => { console.error(error); process.exitCode = 1; });
