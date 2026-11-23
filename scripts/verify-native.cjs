const fs = require("fs");
const path = require("path");

const root = path.resolve(__dirname, "..");
const { nativeFileName } = require("../native/whmm-node-pkg/platform.cjs");

const fileName = nativeFileName();
if (!fileName) {
  console.error(`Native addon is not built for ${process.platform}-${process.arch}.`);
  process.exit(1);
}
const nodePath = path.join(root, "native", "whmm-node-pkg", fileName);

function fail(message) {
  console.error(message);
  process.exit(1);
}

try {
  if (!fs.statSync(nodePath).isFile() || fs.statSync(nodePath).size === 0) throw new Error("empty");
} catch {
  fail(`Native addon is required for packaged WHMM builds.\nExpected: ${nodePath}\nRun yarn build:native.`);
}

const cargoToml = fs.readFileSync(path.join(root, "native", "crates", "whmm-node", "Cargo.toml"), "utf8");
const workspaceToml = fs.readFileSync(path.join(root, "native", "Cargo.toml"), "utf8");
const own = /^version\s*=\s*"([^"]+)"/m.exec(cargoToml);
const expected = own ? own[1] : /^version\s*=\s*"([^"]+)"/m.exec(workspaceToml)?.[1]; // version.workspace = true
if (!expected) fail("Could not determine the whmm-node crate version.");

let actual;
try {
  actual = require(nodePath).nativeVersion();
} catch (error) {
  fail(`Failed to load ${nodePath}: ${error && error.message}`);
}
if (actual !== expected) fail(`Native version mismatch: binary ${actual}, Cargo ${expected}. Run yarn build:native.`);
console.log(`native addon ok: ${actual}`);
