// Regenerates the TypeScript-sourced texts the Rust launch pack preparation embeds or is compared with:
// - `native/crates/whmm-backend/src/app/launch_prep/*.lua`: the auto-start scripts of `src/helperPackData.ts`;
// - `lua-socket-loader-golden.json`: `luaSocketLoaderScript` of `src/luaSocket.ts` for Windows paths.
// Run `node test/launch-baseline/launch-prep-resources.cjs` (esbuild needs the binary of the platform node runs on).
const fs = require("node:fs");
const path = require("node:path");
const esbuild = require("esbuild");

const ROOT = path.resolve(__dirname, "../..");
const bundle = (contents) => {
  const { outputFiles } = esbuild.buildSync({
    stdin: { contents, resolveDir: ROOT, loader: "ts" },
    bundle: true,
    platform: "node",
    format: "cjs",
    write: false,
    logLevel: "silent",
    external: ["electron"],
  });
  const loaded = { exports: {} };
  new Function("module", "exports", "require", outputFiles[0].text)(loaded, loaded.exports, require);
  return loaded.exports;
};

const scripts = bundle(
  'export { autoStartCustomBattleScript, autoStartNewCampaignScript, autoStartNewCampaignContinueScript } from "./src/helperPackData";',
);
const prepDir = path.join(ROOT, "native/crates/whmm-backend/src/app/launch_prep");
fs.mkdirSync(prepDir, { recursive: true });
fs.writeFileSync(path.join(prepDir, "pj_auto_custom_battles.lua"), scripts.autoStartCustomBattleScript);
fs.writeFileSync(path.join(prepDir, "pj_auto_new_campaign.lua"), scripts.autoStartNewCampaignScript);
fs.writeFileSync(path.join(prepDir, "pj_auto_new_campaign_continue.lua"), scripts.autoStartNewCampaignContinueScript);

// `src/luaSocket.ts` imports `nativePatches/launch`, which is heavy; the loader text needs neither of them.
const source = fs
  .readFileSync(path.join(ROOT, "src/luaSocket.ts"), "utf8")
  .replace('import { toWinePath } from "./nativePatches/launch";', "const toWinePath = (value: string) => value;");
const { luaSocketLoaderScript } = bundle(source.replace(/^import .*$/gm, (line) => (line.includes("toWinePath") ? "" : line)));
const dllPaths = [
  'C:\\Users\\a "b"\\AppData\\wh3mm\\luaSocket\\ed7a99cf09959d7e\\WH3LuaSocketLate.dll',
  "D:\\whmm\\luaSocket\\0123456789abcdef\\WH3LuaSocketLate.dll",
];
fs.writeFileSync(
  path.join(__dirname, "lua-socket-loader-golden.json"),
  `${JSON.stringify({ generatedWith: "src/luaSocket.ts luaSocketLoaderScript(dll, 'win32')", cases: dllPaths.map((dll) => ({ dll, script: luaSocketLoaderScript(dll, "win32") })) }, null, 1)}\n`,
);
console.log("wrote launch_prep/*.lua and lua-socket-loader-golden.json");
