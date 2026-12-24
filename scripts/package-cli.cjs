"use strict";

/**
 * `whmm-cli` of the packaged apps. As the `postPackage` hook of Electron Forge (`yarn package`, `yarn make`) it builds
 * the program and puts it beside `wh3mm.exe`, from where `whmm-cli` starts that app; the Tauri packaging scripts use
 * the checks here.
 */
const fs = require("node:fs/promises");
const fsSync = require("node:fs");
const path = require("node:path");

const { buildCli } = require("./build-cli.cjs");

function fail(message) {
  throw new Error(`[packaged CLI] ${message}`);
}

function assertPeArchitecture(filePath, expectedMachine, label) {
  const bytes = fsSync.readFileSync(filePath);
  if (bytes.length < 0x40 || bytes.toString("ascii", 0, 2) !== "MZ") {
    fail(`${label} is not a valid Windows PE file: ${filePath}`);
  }
  const peOffset = bytes.readUInt32LE(0x3c);
  if (peOffset + 6 > bytes.length || bytes.toString("ascii", peOffset, peOffset + 4) !== "PE\0\0") {
    fail(`${label} is not a valid Windows PE file: ${filePath}`);
  }
  const machine = bytes.readUInt16LE(peOffset + 4);
  if (machine !== expectedMachine) {
    fail(
      `${label} has PE machine 0x${machine.toString(16)}, which does not match the requested architecture (expected 0x${expectedMachine.toString(16)}): ${filePath}`,
    );
  }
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
module.exports.assertPeArchitecture = assertPeArchitecture;
