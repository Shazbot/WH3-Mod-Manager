const fs = require("node:fs");
const path = require("node:path");
const { runtimeFiles } = require("./tauri-runtime-files.cjs");

const profile = process.argv[2];
if (profile !== "debug" && profile !== "release") {
  throw new Error("Expected the Tauri Cargo profile (debug or release)");
}

const root = path.resolve(__dirname, "..");
const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "native/target");
const exeDir = path.join(target, profile);

// Development staging is lenient: a missing optional file is skipped. The ONNX Runtime library is needed.
for (const file of runtimeFiles()) {
  const sourcePath = path.join(root, file.source);
  if (!fs.existsSync(sourcePath) && file.target !== "onnxruntime.dll") continue;
  const targetPath = path.join(exeDir, file.target);
  fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  fs.copyFileSync(sourcePath, targetPath);
}
