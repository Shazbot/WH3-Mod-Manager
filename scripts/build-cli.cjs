"use strict";

/**
 * Builds `whmm-cli`, the headless pack tools (command line and MCP server).
 *
 *   node scripts/build-cli.cjs [--profile release|fast-dev] [--run <arguments of whmm-cli>]
 *   node scripts/build-cli.cjs --no-build --run <arguments of whmm-cli>
 *
 * Release builds keep the MSVC linker; fast-dev on Windows uses the faster one that comes with Rust.
 */
const { spawnSync } = require("node:child_process");
const path = require("node:path");

const root = path.resolve(__dirname, "..");
const nativeDirectory = path.join(root, "native");
const PROFILES = ["release", "fast-dev"];

/** Where cargo puts the program of a profile. */
function cliPath(profile = "release") {
  return path.resolve(
    nativeDirectory,
    process.env.CARGO_TARGET_DIR || "target",
    profile,
    process.platform === "win32" ? "whmm-cli.exe" : "whmm-cli",
  );
}

function buildCli(profile = "release") {
  if (!PROFILES.includes(profile)) throw new Error(`[build-cli] unsupported profile ${profile}`);
  const env = { ...process.env };
  if (profile === "fast-dev") env.CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER ??= "rust-lld.exe";
  // Run from native/ so rust-toolchain.toml is honoured. Cargo writes to stderr, so stdout stays the program's.
  const result = spawnSync("cargo", ["build", "--profile", profile, "-p", "whmm-cli"], {
    cwd: nativeDirectory,
    env,
    stdio: "inherit",
    windowsHide: true,
  });
  if (result.error) throw new Error(`[build-cli] cargo could not run: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`[build-cli] cargo failed with exit code ${result.status ?? result.signal}`);
  return cliPath(profile);
}

module.exports = { buildCli, cliPath };

if (require.main === module) {
  const args = process.argv.slice(2);
  const runAt = args.indexOf("--run");
  const own = runAt < 0 ? args : args.slice(0, runAt);
  const profile = own.includes("--profile") ? own[own.indexOf("--profile") + 1] : "release";
  const program = own.includes("--no-build") ? cliPath(profile) : buildCli(profile);
  if (runAt >= 0) {
    const result = spawnSync(program, args.slice(runAt + 1), { stdio: "inherit" });
    if (result.error) console.error(`[build-cli] ${program} could not run: ${result.error.message}`);
    process.exit(result.status ?? 1);
  }
}
