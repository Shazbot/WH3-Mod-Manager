// CDP driver for one Electron or Tauri startGame call against a disposable configured fixture.
// Usage: node record-start-game.cjs <port> <fixture-game-root> <trace.json> [options.json]
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const crypto = require("node:crypto");

const [portText, expectedGameRoot, tracePath, optionsPath] = process.argv.slice(2);
const port = Number(portText);
if (!Number.isInteger(port) || port < 1 || port > 65535 || !expectedGameRoot || !tracePath) {
  throw new Error("usage: node record-start-game.cjs <port> <fixture-game-root> <trace.json> [options.json]");
}
const options = optionsPath ? JSON.parse(fs.readFileSync(optionsPath, "utf8")) : {};
const mods = Array.isArray(options.mods) ? options.mods : [];
if (options.cancelStaging === true && options.skipOptimization === true) {
  throw new Error("cancelStaging and skipOptimization cannot be used together");
}
const stagingAction = options.cancelStaging === true
  ? "cancelWorkshopModStaging"
  : options.skipOptimization === true
    ? "skipWorkshopModOptimization"
    : null;
const launchOptions = options.launchOptions || Object.fromEntries(
  Object.entries(options).filter(([key]) => !["shell", "case", "captureMs", "mods", "provenance", "fakeGameRecordPath", "saveName", "cancelStaging", "skipOptimization", "concurrentLaunches"].includes(key)),
);
const getJson = (url) => new Promise((resolve, reject) => {
  http.get(url, (response) => {
    let body = "";
    response.on("data", (chunk) => { body += chunk; });
    response.on("end", () => {
      try { resolve(JSON.parse(body)); } catch (error) { reject(error); }
    });
  }).on("error", reject);
});
const sha256File = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const treeManifest = (root, includeUserDataLaunchFiles = false) => {
  const entries = [];
  const transientFsCodes = new Set(["EBUSY", "EPERM", "ENOENT"]);
  const volatileSegments = new Set([
    "cache", "code cache", "gpucache", "dawngraphitecache", "dawnwebgpucache", "crashpad",
    "local storage", "session storage", "blob_storage", "network", "webview2",
  ]);
  const walk = (directory) => {
    let names;
    try { names = fs.readdirSync(directory).sort(); }
    catch (error) {
      if (transientFsCodes.has(error.code)) {
        entries.push({ path: path.relative(root, directory).split(path.sep).join("/"), type: "skipped", reason: error.code });
        return;
      }
      throw error;
    }
    for (const name of names) {
      const file = path.join(directory, name);
      const relativePath = path.relative(root, file).split(path.sep).join("/");
      const lower = name.toLowerCase();
      if (volatileSegments.has(lower) || lower.startsWith("singleton") || lower.endsWith(".log")) continue;
      if (includeUserDataLaunchFiles) {
        const parts = relativePath.toLowerCase().split("/");
        const launchRoots = new Set(["temppacks", "workshop-optimizer", "nativepatchhelper", "luasocket", "mixer-startpos", "nativepatchruns"]);
        const launchFiles = new Set(["config.json", "workshop-optimizer-last-run.json", "vanilla-pack-files-cache.bin", "flow-execution-cache.bin"]);
        if (!(parts.length === 1 && launchFiles.has(lower)) && !parts.some((part) => launchRoots.has(part))) continue;
      }
      try {
        const stat = fs.lstatSync(file);
        if (stat.isSymbolicLink()) entries.push({ path: relativePath, type: "symlink", target: fs.readlinkSync(file) });
        else if (stat.isDirectory()) walk(file);
        else if (stat.isFile()) entries.push({ path: relativePath, type: "file", bytes: stat.size, sha256: sha256File(file) });
      } catch (error) {
        if (!transientFsCodes.has(error.code)) throw error;
        entries.push({ path: relativePath, type: "skipped", reason: error.code });
      }
    }
  };
  walk(root);
  return entries;
};
const normalize = (value, replacements) => {
  if (typeof value === "string") return replacements.reduce((result, [from, to]) => {
    const escaped = from.replace(/\\/g, "\\\\");
    return result.split(from).join(to).split(escaped).join(to);
  }, value);
  if (Array.isArray(value)) return value.map((item) => normalize(item, replacements));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalize(item, replacements)]));
  return value;
};

async function main() {
  if (!path.isAbsolute(expectedGameRoot)) throw new Error("fixture-game-root must be an absolute path");
  const realExpectedRoot = fs.realpathSync(expectedGameRoot);
  const referenceRoot = fs.realpathSync(path.resolve(__dirname, "..", "..", ".codex-t6-reference"));
  const referenceRelative = path.relative(referenceRoot, realExpectedRoot);
  if (!referenceRelative || referenceRelative === ".." || referenceRelative.startsWith(`..${path.sep}`) || path.isAbsolute(referenceRelative))
    throw new Error("fixture-game-root must be inside .codex-t6-reference");
  const fixtureRoot = fs.realpathSync(path.dirname(realExpectedRoot));
  for (const mod of mods) {
    if (typeof mod.path !== "string" || !path.isAbsolute(mod.path))
      throw new Error(`mod ${mod.name || "(unnamed)"} must have an absolute fixture path`);
    const realModPath = fs.realpathSync(mod.path);
    const modRelative = path.relative(fixtureRoot, realModPath);
    if (modRelative === ".." || modRelative.startsWith(`..${path.sep}`) || path.isAbsolute(modRelative))
      throw new Error(`mod ${mod.name || mod.path} resolves outside the disposable fixture`);
  }
  const pages = await getJson(`http://127.0.0.1:${port}/json`);
  const isTauri = options.shell === "tauri";
  const page = pages.find((item) => {
    if (item.type !== "page") return false;
    let url;
    try { url = new URL(item.url); } catch { return false; }
    return url.pathname.includes("/main_window") && (isTauri
      ? url.protocol === "http:" && url.hostname === "tauri.localhost"
      : url.protocol === "file:" || (url.protocol === "http:" && ["localhost", "127.0.0.1"].includes(url.hostname)));
  });
  if (!page) throw new Error(isTauri
    ? "WHMM Tauri main_window CDP page not found at tauri.localhost"
    : "Electron main_window CDP page not found at a file or localhost URL");
  const socket = new WebSocket(page.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    socket.onopen = resolve;
    socket.onerror = reject;
  });
  let id = 0;
  const pending = new Map();
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (message.id && pending.has(message.id)) {
      pending.get(message.id)(message);
      pending.delete(message.id);
    }
  };
  const evaluate = (expression, timeout = 120000) => new Promise((resolve, reject) => {
    const requestId = ++id;
    const timer = setTimeout(() => { pending.delete(requestId); reject(new Error("CDP evaluation timed out")); }, timeout);
    pending.set(requestId, (message) => {
      clearTimeout(timer);
      if (message.error) return reject(new Error(message.error.message));
      const response = message.result;
      if (response?.exceptionDetails) return reject(new Error(response.exceptionDetails.text));
      resolve(response?.result?.value);
    });
    socket.send(JSON.stringify({ id: requestId, method: "Runtime.evaluate", params: {
      expression, awaitPromise: true, returnByValue: true,
    } }));
  });
  const setup = `(() => {
    if (typeof window.api?.startGame !== "function") throw new Error("WHMM startGame API is unavailable");
    const events = [];
    const record = (name) => (_event, payload) => events.push({ name, payload });
    window.api.handleLog(record("handleLog"));
    window.api.addToast(record("addToast"));
    window.api.setIsWH3Running(record("setIsWH3Running"));
    window.api.onWorkshopModStagingProgress(record("workshopModStagingProgress"));
    window.api.onWorkshopOptimizerBackgroundStatus(record("workshopOptimizerBackgroundStatus"));
    window.api.onWorkshopOptimizerLastRun(record("workshopOptimizerLastRun"));
    window.api.onWorkshopOptimizerRunReport(record("workshopOptimizerRunReport"));
    window.__t6Events = events;
    window.__t6Config = null;
    window.api.fromAppConfig((_event, config) => { window.__t6Config = config; });
    window.api.sendApiExists();
    window.api.readAppConfig();
    return 1;
  })()`;
  try {
    const setupResult = await evaluate(setup);
    if (setupResult !== 1) throw new Error("could not install launch listeners");
    const configResult = await evaluate(`new Promise((resolve) => {
      const deadline = Date.now() + 10000;
      const poll = () => window.__t6Config ? resolve(window.__t6Config) :
        (Date.now() >= deadline ? resolve(null) : setTimeout(poll, 50));
      poll();
    })`, 15000);
    if (!configResult) throw new Error("WHMM app config event was not observed; refusing to launch");
    const appFolderPaths = configResult.appFolderPaths;
    const gameRoot = appFolderPaths?.gamePath;
    const dataFolder = appFolderPaths?.dataFolder;
    const contentFolder = appFolderPaths?.contentFolder;
    const normalized = (value) => path.resolve(value).replace(/[\\/]+$/, "").toLowerCase();
    if (configResult.currentGame !== "wh3")
      throw new Error(`active game is not WH3 (${configResult.currentGame}); refusing to launch`);
    if (!gameRoot || normalized(fs.realpathSync(gameRoot)) !== normalized(realExpectedRoot)) {
      throw new Error(`configured WH3 game root does not match fixture (${gameRoot || "missing"})`);
    }
    if (dataFolder && normalized(fs.realpathSync(dataFolder)) !== normalized(path.join(realExpectedRoot, "data")))
      throw new Error(`configured WH3 data folder does not match fixture (${dataFolder})`);
    const expectedContentFolder = path.join(path.dirname(realExpectedRoot), "workshop", "content");
    if (!contentFolder || normalized(fs.realpathSync(contentFolder)) !== normalized(expectedContentFolder))
      throw new Error(`configured WH3 content folder does not match fixture (${contentFolder})`);
    const userDataRoot = path.join(fixtureRoot, "userdata");
    const replacements = [[userDataRoot, "<userData>"], [fixtureRoot, "<fixture>"]];
    const beforeArtifacts = { game: treeManifest(realExpectedRoot), userData: treeManifest(userDataRoot, true) };
    await evaluate(`(() => {
      const stagingAction = ${JSON.stringify(stagingAction)};
      if (stagingAction) {
        window.__t6UnsubscribeStagingAction = window.api.onWorkshopModStagingProgress((_event, progress) => {
          if (progress?.status !== "running" || !progress.runId) return;
          window.__t6UnsubscribeStagingAction();
          window.__t6UnsubscribeStagingAction = undefined;
          window.api[stagingAction](progress.runId);
        });
      }
      for (let index = 0; index < ${Math.max(1, Math.min(Number(options.concurrentLaunches) || 1, 3))}; index++)
        window.api.startGame(${JSON.stringify(mods)}, false, ${JSON.stringify(launchOptions)}, ${JSON.stringify(options.saveName)});
    })()`);
    const captureMs = Math.max(1000, Math.min(Number(options.captureMs) || 15000, 60000));
    await new Promise((resolve) => setTimeout(resolve, captureMs));
    const events = await evaluate("window.__t6Events");
    const fakeGameRecordPath = options.fakeGameRecordPath
      ? path.resolve(options.fakeGameRecordPath)
      : path.join(fixtureRoot, "fake-game.json");
    const afterArtifacts = { game: treeManifest(realExpectedRoot), userData: treeManifest(userDataRoot, true) };
    const fakeGameRecord = fs.existsSync(fakeGameRecordPath) ? JSON.parse(fs.readFileSync(fakeGameRecordPath, "utf8")) : null;
    fs.mkdirSync(path.dirname(path.resolve(tracePath)), { recursive: true });
    fs.writeFileSync(tracePath, `${JSON.stringify({
      provenance: options.provenance || null,
      case: options.case || "plain-launch",
      saveName: options.saveName ?? null,
      configuredGameRoot: "<fixture>/game",
      configuredDataFolder: "<fixture>/game/data",
      configuredContentFolder: "<fixture>/workshop/content",
      events: normalize(events, replacements),
      fakeGame: normalize(fakeGameRecord, replacements),
      artifacts: { before: beforeArtifacts, after: afterArtifacts },
    }, null, 2)}\n`);
  } finally {
    if (stagingAction && socket.readyState === WebSocket.OPEN) {
      await evaluate("window.__t6UnsubscribeStagingAction?.()", 1000).catch(() => undefined);
    }
    socket.close();
  }
}

main().catch((error) => { console.error(error); process.exitCode = 1; });
