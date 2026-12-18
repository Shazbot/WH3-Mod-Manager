const fs = require("node:fs");
const path = require("node:path");

if (process.platform !== "win32") process.exit(0);

const profile = process.argv[2];
if (profile !== "debug" && profile !== "release") {
  throw new Error("Expected the Tauri Cargo profile (debug or release)");
}

const root = path.resolve(__dirname, "..");
const runtimeName = "onnxruntime.dll";
const source = path.join(
  root,
  "node_modules",
  "onnxruntime-node",
  "bin",
  "napi-v6",
  "win32",
  process.arch,
  runtimeName,
);
const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "native/target");
const exeDir = path.join(target, profile);

fs.mkdirSync(exeDir, { recursive: true });
fs.copyFileSync(source, path.join(exeDir, runtimeName));
