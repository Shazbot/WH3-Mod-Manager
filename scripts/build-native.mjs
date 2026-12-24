import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";

const { nativeFileName, cargoLibName } = createRequire(import.meta.url)("../native/whmm-node-pkg/platform.cjs");

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const nativeDir = path.join(root, "native");
const pkgDir = path.join(nativeDir, "whmm-node-pkg");
const { values } = parseArgs({
  options: {
    profile: { type: "string", default: "release" },
    "if-missing": { type: "boolean" },
  },
});
const profile = values.profile;
if (profile !== "release" && profile !== "fast-dev") {
  console.error(`build-native: unsupported profile ${profile}; use release or fast-dev.`);
  process.exit(1);
}
const outName = nativeFileName();
const libName = cargoLibName();
if (!outName || !libName) {
  console.error(
    `build-native: unsupported platform ${process.platform}-${process.arch}; only win32 and linux are built.`,
  );
  process.exit(1);
}
const output = path.join(pkgDir, outName);
if (values["if-missing"] && fs.existsSync(output)) process.exit(0);

// Development builds on Windows use the faster linker that comes with Rust; release builds keep the MSVC one.
const env = { ...process.env };
if (profile === "fast-dev") env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER ??= "rust-lld.exe";

// Run from native/ so rust-toolchain.toml is honoured.
const result = spawnSync(
  process.platform === "win32" ? "cargo.exe" : "cargo",
  ["build", "--profile", profile, "-p", "whmm-node"],
  {
    cwd: nativeDir,
    env,
    stdio: "inherit",
  },
);
if (result.status !== 0) process.exit(result.status ?? 1);
const targetDir = process.env.CARGO_TARGET_DIR
  ? path.resolve(nativeDir, process.env.CARGO_TARGET_DIR)
  : path.join(nativeDir, "target");
const built = path.join(targetDir, profile, libName);
try {
  fs.copyFileSync(built, output);
} catch {
  fs.writeFileSync(output, fs.readFileSync(built)); // copyFile can fail across filesystems (e.g. WSL -> /mnt drive)
}
console.log(`build-native: wrote ${path.relative(root, output)}`);
