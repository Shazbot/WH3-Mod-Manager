"use strict";

/**
 * `whmm-cli` of the packaged apps. As the `postPackage` hook of Electron Forge (`yarn package`, `yarn make`) it builds
 * the program and puts it beside `wh3mm.exe`, from where `whmm-cli` starts that app.
 */
const fs = require("node:fs/promises");
const path = require("node:path");

const { buildCli } = require("./build-cli.cjs");
const { assertPeArchitecture } = require("./pe-architecture.cjs");

function fail(message) {
  throw new Error(`[packaged CLI] ${message}`);
}

async function packageWindowsCli({ platform, arch, outputPaths }) {
  if (platform !== "win32") return;
  if (arch !== "x64") fail(`unsupported Windows architecture "${arch}": only x64 is built`);
  if (!Array.isArray(outputPaths) || outputPaths.length === 0) {
    fail("Forge did not provide package outputPaths; cannot stage the CLI into the Windows app.");
  }
  const program = buildCli("release");
  assertPeArchitecture(program, 0x8664, "whmm-cli.exe");
  for (const outputPath of outputPaths) {
    const appDirectory = path.resolve(outputPath);
    try {
      await fs.access(path.join(appDirectory, "wh3mm.exe"));
    } catch {
      fail(`packaged wh3mm.exe is missing in ${appDirectory}. Re-run Electron Forge packaging before staging the CLI.`);
    }
    await fs.copyFile(program, path.join(appDirectory, "whmm-cli.exe"));
    console.log(`[packaged CLI] staged whmm-cli.exe in ${appDirectory}`);
  }
}

module.exports = async function postPackageHook(_forgeConfig, packageResult) {
  return packageWindowsCli(packageResult);
};
module.exports.packageWindowsCli = packageWindowsCli;
