import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const pkgDir = path.join(root, "native", "whmm-node-pkg");
const targets = {
  win32: { lib: "whmm_node.dll", out: `whmm_node.win32-${process.arch}-msvc.node` },
};
const target = targets[process.platform];
if (!target) {
  console.error(`build-native: unsupported platform ${process.platform}; only Windows is built.`);
  process.exit(1);
}
const output = path.join(pkgDir, target.out);
if (process.argv.includes("--if-missing") && fs.existsSync(output)) process.exit(0);

// Run from native/ so rust-toolchain.toml is honoured.
const result = spawnSync(process.platform === "win32" ? "cargo.exe" : "cargo", ["build", "--release", "-p", "whmm-node", "--manifest-path", "Cargo.toml"], {
  cwd: path.join(root, "native"),
  stdio: "inherit",
});
if (result.status !== 0) process.exit(result.status ?? 1);
fs.copyFileSync(path.join(root, "native", "target", "release", target.lib), output);
console.log(`build-native: wrote ${path.relative(root, output)}`);
