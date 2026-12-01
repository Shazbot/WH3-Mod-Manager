import { spawnSync } from "node:child_process";
import fs from "node:fs";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const { nativeFileName, cargoLibName } = createRequire(import.meta.url)("../native/whmm-node-pkg/platform.cjs");

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pkgDir = path.join(root, "native", "whmm-node-pkg");
const outName = nativeFileName();
const libName = cargoLibName();
if (!outName || !libName) {
  console.error(
    `build-native: unsupported platform ${process.platform}-${process.arch}; only win32 and linux are built.`,
  );
  process.exit(1);
}
const output = path.join(pkgDir, outName);
if (process.argv.includes("--if-missing") && fs.existsSync(output)) process.exit(0);

// Run from native/ so rust-toolchain.toml is honoured.
const result = spawnSync(
  process.platform === "win32" ? "cargo.exe" : "cargo",
  ["build", "--release", "-p", "whmm-node", "--manifest-path", "Cargo.toml"],
  {
    cwd: path.join(root, "native"),
    stdio: "inherit",
  },
);
if (result.status !== 0) process.exit(result.status ?? 1);
const targetDir = process.env.CARGO_TARGET_DIR
  ? path.resolve(process.env.CARGO_TARGET_DIR)
  : path.join(root, "native", "target");
const built = path.join(targetDir, "release", libName);
try {
  fs.copyFileSync(built, output);
} catch {
  fs.writeFileSync(output, fs.readFileSync(built)); // copyFile can fail across filesystems (e.g. WSL -> /mnt drive)
}
console.log(`build-native: wrote ${path.relative(root, output)}`);
