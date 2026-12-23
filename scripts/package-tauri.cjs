"use strict";

/**
 * `yarn package:tauri` (Windows x64; Linux x64 continues in `package-tauri-linux.cjs`): builds everything and writes
 * `out/make/zip/win32/x64/wh3mm-win32-x64-<version>.zip`. Every file of the zip is required and named in the manifest;
 * the finished zip is read back and compared with what was staged. See docs/NATIVE.md, "Tauri package".
 */
const crypto = require("node:crypto");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");

const { runtimeFiles, SCHEMA_FILES } = require("./tauri-runtime-files.cjs");
const { thirdPartyNotices } = require("./third-party-notices.cjs");
const { nativeFileName } = require("../native/whmm-node-pkg/platform.cjs");

const root = path.resolve(__dirname, "..");

/** The Node.js runtime of the CLI and MCP server. Hash: nodejs.org/dist/v<version>/SHASUMS256.txt. */
const NODE = {
  version: "24.24.0",
  sha256: "97cde0e6f2bfc44422cdb37ea507ca06f257b8bd70852ee532d44684e46561fc",
};
const nodeArchiveName = `node-v${NODE.version}-win-x64`;

/**
 * Microsoft's Evergreen WebView2 Bootstrapper (x86), which the app runs when the runtime is missing. Microsoft allows
 * packaging it with an app. The link is permanent and the file behind it changes, so it is checked by signature.
 */
const WEBVIEW2 = {
  url: "https://go.microsoft.com/fwlink/p/?LinkId=2124703",
  file: "resources/MicrosoftEdgeWebview2Setup.exe",
  publisher: "Microsoft Corporation",
};

const RELEASE_MARKER = "whmm-build-kind=release";
const DEVELOPMENT_MARKER = "whmm-build-kind=development";
const TEST_ENDPOINT_VARIABLE = "WHMM_UPDATE_TEST_RELEASE_URL";

/** Files in the zip that are not copied straight from the repository. */
const BUILT_FILES = [
  "wh3mm.exe",
  "whmm-cli.exe",
  "node.exe",
  "LICENSE",
  "licenses/Node.js-LICENSE.txt",
  "licenses/THIRD-PARTY-NOTICES.txt",
  WEBVIEW2.file,
  "resources/headless/cli/main.js",
  "resources/headless/mcp/server.js",
  "resources/headless/schema/schema_wh3.json.zst",
  `resources/headless/native/${nativeFileName("win32", "x64")}`,
];

function fail(message) {
  throw new Error(`[package:tauri] ${message}`);
}

/** Every file of the zip, relative to its root. */
function manifest() {
  return [
    ...BUILT_FILES,
    ...runtimeFiles("win32", "x64").map((file) => file.target),
    ...SCHEMA_FILES.map((name) => `schema/${name}`),
  ].sort();
}

/**
 * Problems of a list of zip (or folder) entries `{ name, size }` against the expected files. Directory entries are
 * allowed only for folders that hold an expected file.
 */
function checkManifest(expected, entries) {
  const problems = [];
  const folders = new Set();
  for (const name of expected) {
    const parts = name.split("/");
    for (let length = 1; length < parts.length; length += 1) folders.add(`${parts.slice(0, length).join("/")}/`);
  }
  const seen = new Set();
  for (const { name, size } of entries) {
    if (name.includes("\\")) problems.push(`backslash in entry name: ${name}`);
    if (seen.has(name)) problems.push(`listed twice: ${name}`);
    seen.add(name);
    if (name.endsWith("/")) {
      if (!folders.has(name)) problems.push(`not expected: ${name}`);
    } else if (!expected.includes(name)) problems.push(`not expected: ${name}`);
    else if (!(size > 0)) problems.push(`empty: ${name}`);
  }
  for (const name of expected) if (!seen.has(name)) problems.push(`missing: ${name}`);
  return problems;
}

/** The app version, which every place that carries it must agree on. */
function appVersion(projectRoot = root) {
  const read = (file) => fs.readFileSync(path.join(projectRoot, file), "utf8");
  const versions = {
    "package.json": JSON.parse(read("package.json")).version,
    "native/whmm-node-pkg/package.json": JSON.parse(read("native/whmm-node-pkg/package.json")).version,
    "native/Cargo.toml": /^\[workspace\.package\][^[]*?^version\s*=\s*"([^"]+)"/ms.exec(read("native/Cargo.toml"))?.[1],
    "src/mcp/server.ts": /name: "wh3mm-pack-tools", version: "([^"]+)"/.exec(read("src/mcp/server.ts"))?.[1],
  };
  const version = versions["package.json"];
  if (!/^\d+\.\d+\.\d+$/.test(version ?? "")) fail(`package.json has no MAJOR.MINOR.PATCH version: ${version}`);
  const differing = Object.entries(versions).filter(([, value]) => value !== version);
  if (differing.length > 0) {
    fail(`version mismatch, expected ${version}: ${differing.map(([file, value]) => `${file}=${value}`).join(", ")}`);
  }
  return version;
}

/** Refuses a `wh3mm.exe` that is not a release build: debug, `devUrl` or with the updater's test endpoint. */
function checkReleaseExe(bytes) {
  if (bytes.includes(TEST_ENDPOINT_VARIABLE)) fail(`wh3mm.exe contains ${TEST_ENDPOINT_VARIABLE} (test updater build)`);
  if (bytes.includes(DEVELOPMENT_MARKER) || !bytes.includes(RELEASE_MARKER)) {
    fail("wh3mm.exe is not a release build (debug build or devUrl build)");
  }
}

function requireInput(file) {
  const stat = fs.statSync(path.join(root, file), { throwIfNoEntry: false });
  if (!stat?.isFile() || stat.size === 0) fail(`required input is missing or empty: ${file}`);
}

/** The inputs that are in the repository or installed, checked before the slow builds. */
function preflight() {
  const built = /^native\/whmm-steam-pkg\//;
  for (const { source } of runtimeFiles("win32", "x64")) if (!built.test(source)) requireInput(source);
  for (const name of SCHEMA_FILES) requireInput(`schema/${name}`);
  requireInput("LICENSE");
}

const sha256 = (file) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");

function run(command, args, label, options = {}) {
  console.log(`[package:tauri] ${label}`);
  const result = spawnSync(command, args, { cwd: root, stdio: "inherit", windowsHide: true, ...options });
  if (result.error) fail(`${label} could not run: ${result.error.message}`);
  if (result.status !== 0) fail(`${label} failed with exit code ${result.status ?? result.signal}`);
  return result;
}

const runScript = (script, ...args) => run(process.execPath, [path.join(root, "scripts", script), ...args], script);

/** Windows' own bsdtar; another `tar` on PATH (Git's) cannot write zip files. */
const tar = (args, label) =>
  run(path.join(process.env.SystemRoot || "C:\\Windows", "System32", "tar.exe"), args, label);

/** The pinned Node.js archive from the cache outside the repository, downloaded if needed and verified every time. */
async function nodeArchive() {
  const cache = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "whmm-build-cache", "node");
  const archive = path.join(cache, `${nodeArchiveName}.zip`);
  if (fs.existsSync(archive)) {
    if (sha256(archive) === NODE.sha256) return archive;
    console.warn(`[package:tauri] discarding a cached Node.js archive with a wrong SHA-256: ${archive}`);
    fs.rmSync(archive);
  }
  const url = `https://nodejs.org/dist/v${NODE.version}/${nodeArchiveName}.zip`;
  console.log(`[package:tauri] downloading ${url}`);
  const response = await fetch(url);
  if (!response.ok) fail(`download of ${url} failed with HTTP ${response.status}`);
  const bytes = Buffer.from(await response.arrayBuffer());
  const hash = crypto.createHash("sha256").update(bytes).digest("hex");
  if (hash !== NODE.sha256) fail(`${url} has SHA-256 ${hash}, expected ${NODE.sha256}`);
  fs.mkdirSync(cache, { recursive: true });
  const temporary = `${archive}.${process.pid}.tmp`;
  fs.writeFileSync(temporary, bytes);
  fs.renameSync(temporary, archive);
  return archive;
}

/** Refuses a file without a valid Authenticode signature of `publisher`; returns its file version. */
function checkSignature(file, publisher = WEBVIEW2.publisher) {
  const script = [
    "$f=$env:WHMM_SIGNATURE_OF",
    "$s=Get-AuthenticodeSignature -LiteralPath $f",
    "$n=if ($s.SignerCertificate) { $s.SignerCertificate.GetNameInfo('SimpleName', $false) }",
    '"$($s.Status)|$n|$((Get-Item -LiteralPath $f).VersionInfo.FileVersion)"',
  ].join("; ");
  const env = { ...process.env, WHMM_SIGNATURE_OF: file };
  // A PSModulePath of PowerShell 7 would keep Windows PowerShell from loading Get-AuthenticodeSignature.
  for (const name of Object.keys(env)) if (name.toLowerCase() === "psmodulepath") delete env[name];
  const result = spawnSync("powershell.exe", ["-NoProfile", "-NonInteractive", "-Command", script], {
    encoding: "utf8",
    windowsHide: true,
    env,
  });
  if (result.status !== 0) fail(`could not check the signature of ${file}: ${result.stderr}`);
  const [status, signer, version] = result.stdout.trim().split("|");
  if (status !== "Valid" || signer !== publisher) {
    fail(`${file} has no valid signature of ${publisher}: status ${status}, signer "${signer}"`);
  }
  return version;
}

/** The bootstrapper from the build cache, downloaded if it is not there or not Microsoft's; checked on every use. */
async function webview2Bootstrapper() {
  const cache = path.join(process.env.LOCALAPPDATA || os.tmpdir(), "whmm-build-cache", "webview2");
  const cached = path.join(cache, path.basename(WEBVIEW2.file));
  if (fs.existsSync(cached)) {
    try {
      checkSignature(cached);
      return cached;
    } catch (error) {
      console.warn(`[package:tauri] discarding the cached bootstrapper: ${error.message}`);
      fs.rmSync(cached);
    }
  }
  console.log(`[package:tauri] downloading ${WEBVIEW2.url}`);
  const response = await fetch(WEBVIEW2.url);
  if (!response.ok) fail(`download of ${WEBVIEW2.url} failed with HTTP ${response.status}`);
  fs.mkdirSync(cache, { recursive: true });
  // Ends in ".exe": the signature check goes by the extension.
  const temporary = path.join(cache, `${process.pid}.tmp.exe`);
  fs.writeFileSync(temporary, Buffer.from(await response.arrayBuffer()));
  try {
    checkSignature(temporary);
    fs.renameSync(temporary, cached);
  } finally {
    fs.rmSync(temporary, { force: true });
  }
  return cached;
}

const copy = (source, target) => {
  fs.mkdirSync(path.dirname(target), { recursive: true });
  fs.copyFileSync(source, target);
};

function listFiles(folder, prefix = "") {
  return fs.readdirSync(path.join(folder, prefix), { withFileTypes: true }).flatMap((entry) => {
    const name = prefix ? `${prefix}/${entry.name}` : entry.name;
    return entry.isDirectory() ? listFiles(folder, name) : [{ name, size: fs.statSync(path.join(folder, name)).size }];
  });
}

/** Name and version from the Windows version resource. */
function versionInfo(file) {
  const result = spawnSync(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      '$v=(Get-Item -LiteralPath $env:WHMM_VERSION_OF).VersionInfo; "$($v.ProductName)|$($v.ProductVersion)"',
    ],
    { encoding: "utf8", windowsHide: true, env: { ...process.env, WHMM_VERSION_OF: file } },
  );
  if (result.status !== 0) fail(`could not read the version resource of ${file}: ${result.stderr}`);
  const [productName, productVersion] = result.stdout.trim().split("|");
  return { productName, productVersion };
}

function checkStage(stage, version) {
  const problems = checkManifest(manifest(), listFiles(stage));
  if (problems.length > 0) fail(`staged files differ from the manifest:\n  ${problems.join("\n  ")}`);

  const { assertPeArchitecture } = require("./package-cli.cjs");
  for (const name of manifest()) {
    // The bootstrapper is Microsoft's 32-bit program, which installs the runtime of the machine's architecture.
    if (/\.(exe|dll|node)$/i.test(name)) {
      assertPeArchitecture(path.join(stage, name), name === WEBVIEW2.file ? 0x014c : 0x8664, name);
    }
  }

  checkReleaseExe(fs.readFileSync(path.join(stage, "wh3mm.exe")));
  for (const [file, productName] of [
    ["wh3mm.exe", "wh3mm"],
    ["whmm-cli.exe", "WH3 Mod Manager"],
  ]) {
    const info = versionInfo(path.join(stage, file));
    if (info.productName !== productName || info.productVersion !== version) {
      fail(`${file} is "${info.productName}" ${info.productVersion}, expected "${productName}" ${version}`);
    }
  }

  // The bundled Node.js is the pinned one and loads the addon of this version; then the launcher starts the CLI.
  const addon = path.join(stage, "resources", "headless", "native", nativeFileName("win32", "x64"));
  const probe = spawnSync(
    path.join(stage, "node.exe"),
    ["-e", "process.stdout.write(process.version + ' ' + require(process.argv[1]).nativeVersion())", addon],
    { encoding: "utf8", windowsHide: true },
  );
  if (probe.status !== 0 || probe.stdout !== `v${NODE.version} ${version}`) {
    fail(`bundled node.exe with whmm-node: expected "v${NODE.version} ${version}", got ${probe.stdout}${probe.stderr}`);
  }
  run(path.join(stage, "whmm-cli.exe"), ["--help"], "whmm-cli.exe --help", { stdio: "ignore", cwd: stage });
}

/** Reads the zip back: the manifest exactly, and every entry byte for byte as staged. */
async function verifyZip(zipPath, stage, expected = manifest()) {
  const yauzl = require("yauzl");
  const zip = await new Promise((resolve, reject) =>
    yauzl.open(zipPath, { lazyEntries: true }, (error, file) => (error ? reject(error) : resolve(file))),
  );
  const entries = [];
  const differing = [];
  await new Promise((resolve, reject) => {
    zip.on("error", reject);
    zip.on("end", resolve);
    zip.on("entry", (entry) => {
      entries.push({ name: entry.fileName, size: entry.uncompressedSize });
      if (![0, 8].includes(entry.compressionMethod)) differing.push(`compression method of ${entry.fileName}`);
      if (entry.fileName.endsWith("/") || !expected.includes(entry.fileName)) return zip.readEntry();
      zip.openReadStream(entry, (error, stream) => {
        if (error) return reject(error);
        const hash = crypto.createHash("sha256");
        stream.on("error", reject);
        stream.on("data", (chunk) => hash.update(chunk));
        stream.on("end", () => {
          if (hash.digest("hex") !== sha256(path.join(stage, entry.fileName))) differing.push(entry.fileName);
          zip.readEntry();
        });
      });
    });
    zip.readEntry();
  });
  const problems = [...checkManifest(expected, entries), ...differing.map((name) => `differs: ${name}`)];
  if (problems.length > 0) fail(`the zip differs from the manifest:\n  ${problems.join("\n  ")}`);
}

async function main() {
  if (process.platform === "linux" && process.arch === "x64") return require("./package-tauri-linux.cjs").main();
  if (process.platform !== "win32" || process.arch !== "x64") fail("only Windows x64 and Linux x64 can be packaged");
  const version = appVersion();
  preflight();
  const archive = await nodeArchive();
  const bootstrapper = await webview2Bootstrapper();

  runScript("typecheck-full.cjs");
  runScript("verify-wh3-asset-host.cjs");
  runScript("build-native.mjs");
  runScript("verify-native.cjs");
  runScript("build-steam-worker.mjs");
  runScript("stage-tauri-onnx.cjs", "release");
  run(
    process.execPath,
    [
      require.resolve("@tauri-apps/cli/tauri.js"),
      "build",
      "--no-bundle",
      "--config",
      "native/crates/whmm-tauri/tauri.conf.json",
    ],
    "tauri build",
  );

  const work = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-package-tauri-"));
  try {
    const stage = path.join(work, "stage");
    const { buildHeadlessBundle, stageWhmmNative, buildLauncher, windowsArch } = require("./package-cli.cjs");
    const headless = path.join(stage, "resources", "headless");
    const headlessInputs = await buildHeadlessBundle(headless, { mcp: true });
    await stageWhmmNative(headless);
    const launcher = await buildLauncher(path.join(work, "launcher"), windowsArch("x64"), { node: true });

    const target = path.resolve(root, process.env.CARGO_TARGET_DIR || "native/target", "release");
    copy(path.join(target, "wh3mm.exe"), path.join(stage, "wh3mm.exe"));
    copy(launcher, path.join(stage, "whmm-cli.exe"));
    for (const file of runtimeFiles("win32", "x64")) {
      requireInput(file.source);
      copy(path.join(root, file.source), path.join(stage, file.target));
    }
    for (const name of SCHEMA_FILES) copy(path.join(root, "schema", name), path.join(stage, "schema", name));
    const staged = path.join(stage, WEBVIEW2.file);
    copy(bootstrapper, staged);
    console.log(`[package:tauri] WebView2 bootstrapper ${checkSignature(staged)}, SHA-256 ${sha256(staged)}`);
    copy(path.join(root, "LICENSE"), path.join(stage, "LICENSE"));
    const unpacked = path.join(work, "node");
    fs.mkdirSync(unpacked);
    tar(
      ["-xf", archive, "-C", unpacked, `${nodeArchiveName}/node.exe`, `${nodeArchiveName}/LICENSE`],
      "unpack Node.js",
    );
    copy(path.join(unpacked, nodeArchiveName, "node.exe"), path.join(stage, "node.exe"));
    copy(path.join(unpacked, nodeArchiveName, "LICENSE"), path.join(stage, "licenses", "Node.js-LICENSE.txt"));

    const rendererInputs = JSON.parse(fs.readFileSync(path.join(root, "dist-tauri", "renderer-inputs.json"), "utf8"));
    const notices = thirdPartyNotices([...rendererInputs, ...headlessInputs]);
    fs.writeFileSync(path.join(stage, "licenses", "THIRD-PARTY-NOTICES.txt"), notices.text);
    console.log(
      `[package:tauri] third-party notices: ${notices.components.length} components; licences to check:\n  ${notices.unusual.join("\n  ") || "none"}`,
    );

    checkStage(stage, version);

    const outputDirectory = path.join(root, "out", "make", "zip", "win32", "x64");
    fs.mkdirSync(outputDirectory, { recursive: true });
    const output = path.join(outputDirectory, `wh3mm-win32-x64-${version}.zip`);
    const partial = path.join(outputDirectory, `wh3mm-win32-x64-${version}.partial.zip`);
    fs.rmSync(partial, { force: true });
    fs.rmSync(output, { force: true });
    // The top level names, not ".", so that no entry starts with "./".
    tar(["-a", "-cf", partial, "-C", stage, ...fs.readdirSync(stage)], "zip");
    await verifyZip(partial, stage);
    fs.renameSync(partial, output);
    const unpackedSize = listFiles(stage).reduce((sum, file) => sum + file.size, 0);
    console.log(
      `[package:tauri] ${output}\n[package:tauri] ${manifest().length} files, zip ${fs.statSync(output).size} bytes, unpacked ${unpackedSize} bytes`,
    );
  } finally {
    fs.rmSync(work, { recursive: true, force: true });
  }
}

module.exports = {
  manifest,
  checkManifest,
  appVersion,
  checkReleaseExe,
  checkSignature,
  preflight,
  verifyZip,
  requireInput,
  run,
  runScript,
  sha256,
  listFiles,
  copy,
  fail,
  NODE,
  WEBVIEW2,
};

if (require.main === module) {
  main().catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
