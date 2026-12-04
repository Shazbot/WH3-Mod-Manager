import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { fileURLToPath } from "node:url";
import path from "node:path";
import { parseArgs } from "node:util";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const nativeDir = path.join(root, "native");
const { values } = parseArgs({
  options: {
    profile: { type: "string", default: "release" },
    "if-missing": { type: "boolean" },
  },
});

if (values.profile !== "release" && values.profile !== "fast-dev") {
  console.error(`build-steam-worker: unsupported profile ${values.profile}; use release or fast-dev.`);
  process.exit(1);
}

if (process.platform !== "win32" || process.arch !== "x64") {
  console.log(`build-steam-worker: skipped on ${process.platform}-${process.arch}; the sidecar is Windows x64 only.`);
  process.exit(0);
}

const outputDirectory = path.join(nativeDir, "whmm-steam-pkg");
const output = path.join(outputDirectory, "whmm-steam.exe");
if (values["if-missing"] && fs.existsSync(output)) process.exit(0);

const result = spawnSync("cargo.exe", ["build", "-p", "whmm-steam", "--profile", values.profile], {
  cwd: nativeDir,
  stdio: "inherit",
});
if (result.status !== 0) process.exit(result.status ?? 1);

const targetDirectory = process.env.CARGO_TARGET_DIR
  ? path.resolve(nativeDir, process.env.CARGO_TARGET_DIR)
  : path.join(nativeDir, "target");
const built = path.join(targetDirectory, values.profile, "whmm-steam.exe");
fs.mkdirSync(outputDirectory, { recursive: true });
try {
  fs.copyFileSync(built, output);
} catch {
  fs.writeFileSync(output, fs.readFileSync(built));
}

const sdkBuildDirectory = path.join(targetDirectory, values.profile, "build");
const sdkDllCandidates = [];
for (const entry of fs.readdirSync(sdkBuildDirectory, { withFileTypes: true })) {
  if (!entry.isDirectory() || !entry.name.startsWith("steamworks-sys")) continue;
  const crateBuildDirectory = path.join(sdkBuildDirectory, entry.name);
  sdkDllCandidates.push(path.join(crateBuildDirectory, "out", "steam_api64.dll"));
  for (const buildEntry of fs.readdirSync(crateBuildDirectory, { withFileTypes: true })) {
    if (buildEntry.isDirectory()) {
      sdkDllCandidates.push(path.join(crateBuildDirectory, buildEntry.name, "out", "steam_api64.dll"));
    }
  }
}
const sdkDll = sdkDllCandidates.find((candidate) => fs.existsSync(candidate));
if (!sdkDll) {
  console.error("build-steam-worker: could not locate the pinned Steamworks SDK DLL copied by steamworks-sys.");
  process.exit(1);
}

const verify = spawnSync(process.execPath, [path.join(root, "scripts", "verify-steam-worker.cjs"), output, sdkDll], {
  cwd: root,
  stdio: "inherit",
});
if (verify.status !== 0) process.exit(verify.status ?? 1);

console.log(`build-steam-worker: wrote ${path.relative(root, output)}`);
