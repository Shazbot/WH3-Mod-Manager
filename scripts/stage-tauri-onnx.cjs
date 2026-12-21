const fs = require("node:fs");
const path = require("node:path");

const profile = process.argv[2];
if (profile !== "debug" && profile !== "release") {
  throw new Error("Expected the Tauri Cargo profile (debug or release)");
}

const root = path.resolve(__dirname, "..");
const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "native/target");
const exeDir = path.join(target, profile);

const stageResource = (sourcePath, relativeTarget) => {
  if (!fs.existsSync(sourcePath)) return;
  const targetPath = path.join(exeDir, "resources", relativeTarget);
  fs.mkdirSync(path.dirname(targetPath), { recursive: true });
  fs.copyFileSync(sourcePath, targetPath);
};

if (process.arch === "x64" && (process.platform === "win32" || process.platform === "linux")) {
  const windows = process.platform === "win32";
  const worker = windows ? "whmm-steam.exe" : "whmm-steam";
  const library = windows ? "steam_api64.dll" : "libsteam_api.so";
  stageResource(path.join(root, "native", "whmm-steam-pkg", worker), worker);
  stageResource(path.join(root, "steamworks", "dist", windows ? "win64" : "linux64", library), library);
}

if (process.platform !== "win32") process.exit(0);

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
fs.mkdirSync(exeDir, { recursive: true });
fs.copyFileSync(source, path.join(exeDir, runtimeName));

stageResource(path.join(root, "tools", "WH3AssetHost", "WH3AssetHost.exe"), path.join("WH3AssetHost", "WH3AssetHost.exe"));
stageResource(path.join(root, "scripts", "out", "vanilla-pack-compression-by-extension.csv"), path.join("scripts", "out", "vanilla-pack-compression-by-extension.csv"));
stageResource(path.join(root, "tools", "nativePatchHelper", "WH3NativePatchHelper.exe"), "WH3NativePatchHelper.exe");
stageResource(path.join(root, "tools", "luaSocket", "WH3LuaSocketLate.dll"), path.join("luaSocket", "WH3LuaSocketLate.dll"));
