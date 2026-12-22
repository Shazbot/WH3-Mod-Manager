// `yarn tauri:smoke`: runs the release Tauri exe once with a temp user data folder and `WHMM_TAURI_SMOKE`, then
// prints the result file. Exit 0 when the main window mounted, called app_info and got one backend_event round trip.
// Never touches the real %APPDATA%\wh3mm (WHMM_USER_DATA points at a fresh temp folder, removed afterwards).
const { spawn } = require("child_process");
const fs = require("fs");
const os = require("os");
const path = require("path");

const exe = path.join(
  __dirname,
  "..",
  "native",
  "target",
  "release",
  process.platform === "win32" ? "wh3mm.exe" : "wh3mm",
);
if (!fs.existsSync(exe)) {
  console.error(`Missing ${exe}. Run: yarn tauri:build`);
  process.exit(2);
}

const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-tauri-smoke-"));
const resultFile = path.join(root, "result.json");
const userData = path.join(root, "user-data");
const limitMs = 90_000;
const onnxPack = path.join(root, "onnx.pack");
fs.copyFileSync(
  path.join(__dirname, "..", "test", "fixtures", "flowParity", "onnx-standalone-manual", "packs", "onnx_mod.pack"),
  onnxPack,
);

// The synthetic game folder of the skills and technology windows (the saved packs go there too).
const gameDir = path.join(root, "game");
fs.cpSync(path.join(__dirname, "..", "test", "fixtures", "tauriSmokeGame"), gameDir, { recursive: true });

const child = spawn(exe, [], {
  env: {
    ...process.env,
    WHMM_USER_DATA: userData,
    WHMM_TAURI_SMOKE: resultFile,
    WHMM_TAURI_SMOKE_ONNX_PACK: onnxPack,
    WHMM_TAURI_SMOKE_GAME_DIR: gameDir,
  },
  stdio: "ignore",
  windowsHide: false,
});
const killer = setTimeout(() => child.kill(), limitMs);

child.on("exit", (code, signal) => {
  clearTimeout(killer);
  let result = "(no result file)";
  let t5Verified = false;
  let treesVerified = false;
  try {
    result = fs.readFileSync(resultFile, "utf8");
    t5Verified = JSON.parse(result).report?.t5Verified === true;
    treesVerified = JSON.parse(result).report?.treesVerified === true;
  } catch {}
  console.log(result);
  console.log(`wh3mm exit code ${code}${signal ? ` (${signal})` : ""}`);
  // The app log file (electron-log's path and line format) must exist with the start-up lines.
  let logOk = false;
  try {
    const text = fs.readFileSync(path.join(userData, "logs", "main.log"), "utf8");
    const lines = text.split(/\r?\n/).filter(Boolean);
    logOk =
      /^\[\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d{3}\] \[info\]  isAdmin: (true|false)$/m.test(text) &&
      text.includes("[startup] Main renderer React mounted after");
    console.log(
      `main.log: ${lines.length} lines, format ${logOk ? "ok" : "MISSING START-UP LINES"}; first: ${lines[0]}`,
    );
  } catch (error) {
    console.log(`main.log: unreadable (${error.message})`);
  }
  try {
    fs.rmSync(root, { recursive: true, force: true });
  } catch {}
  process.exit(code === 0 ? (logOk && t5Verified && treesVerified ? 0 : 3) : code || 1);
});
