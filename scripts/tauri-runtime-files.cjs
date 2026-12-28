"use strict";

/**
 * The files that ship beside `wh3mm.exe` and are copied from the repository. One list for both users:
 * `stage-tauri-onnx.cjs` (development, skips what is not there) and `package-tauri.cjs` (release, every file required).
 * The built programs (wh3mm.exe, whmm-cli.exe) are listed by the packaging script.
 */
const ASSET_HOST_FILES = ["WH3AssetHost.exe", "host-build.txt", "readme.txt", "THIRD-PARTY-NOTICES.txt"];
const LUA_SOCKET_FILES = ["WH3LuaSocketLate.dll", "LUA-LICENSE", "LUASOCKET-LICENSE", "readme.txt"];
const MIMALLOC_FILES = ["WHMMMimalloc.dll", "MIMALLOC-LICENSE", "readme.txt"];

/** `getSchemaFileName` of whmm-platform: the only schema files the app reads. */
const SCHEMA_FILES = ["wh3", "wh2", "3k", "att", "troy", "ph", "ph_dyn", "rom2", "sho2", "tob"].map(
  (game) => `schema_${game}.json.zst`,
);

/** Sources are relative to the repository, targets to the folder of the executable; both use `/`. */
function runtimeFiles(platform = process.platform, arch = process.arch) {
  const files = [];
  const add = (source, target) => files.push({ source, target });
  const windows = platform === "win32";
  if (arch !== "x64" || (!windows && platform !== "linux")) return files;

  const worker = windows ? "whmm-steam.exe" : "whmm-steam";
  const library = windows ? "steam_api64.dll" : "libsteam_api.so";
  add(`native/whmm-steam-pkg/${worker}`, `resources/${worker}`);
  add(`steamworks/dist/${windows ? "win64" : "linux64"}/${library}`, `resources/${library}`);
  if (windows) {
    add("node_modules/onnxruntime-node/bin/napi-v6/win32/x64/onnxruntime.dll", "onnxruntime.dll");
  } else {
    add("node_modules/onnxruntime-node/bin/napi-v6/linux/x64/libonnxruntime.so.1", "libonnxruntime.so.1");
  }
  // The LuaSocket and mimalloc DLLs, the native patch helper and the asset host are Windows programs on Linux too: they run under Proton.
  for (const name of LUA_SOCKET_FILES) add(`tools/luaSocket/${name}`, `resources/luaSocket/${name}`);
  for (const name of MIMALLOC_FILES) add(`tools/mimalloc/${name}`, `resources/mimalloc/${name}`);
  add("tools/nativePatchHelper/WH3NativePatchHelper.exe", "resources/WH3NativePatchHelper.exe");
  for (const name of ASSET_HOST_FILES) add(`tools/WH3AssetHost/${name}`, `resources/WH3AssetHost/${name}`);
  const csv = "scripts/out/vanilla-pack-compression-by-extension.csv";
  add(csv, `resources/${csv}`);
  return files;
}

module.exports = { runtimeFiles, ASSET_HOST_FILES, LUA_SOCKET_FILES, SCHEMA_FILES };
