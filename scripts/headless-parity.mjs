// Records what the headless CLI and MCP server answer and compares another implementation with it.
//
//   node scripts/headless-parity.mjs --impl node [--filter <text>] [--record]
//   node scripts/headless-parity.mjs --cli "<program> [args]" --mcp "<program> [args]" [--filter <text>] [--groups <a,b>]
//   node scripts/headless-parity.mjs --impl node --real --real-dir <directory> [--record]
//
// Cases:   test/fixtures/headlessParity/cases/*.json (one file per operation group)
// Goldens: test/fixtures/headlessParity/golden/<group>.json, plus <group>.win32.json for the
//          cases whose result differs on Windows.
// Intended: test/fixtures/headlessParity/intended.json, { "<case id>": { reason, expected } }: where --cli and --mcp
//           deliberately differ from the Node tools, the result they must give instead of the golden.
//
// A case is { id, argv, input?, files?, env?, setup?, app?, platforms?, raw?, note? }:
//   argv    CLI arguments; "--format json" is added unless raw is true. {root} is the case folder,
//           {data} and {workshop} the fake game folders inside it.
//   input   written to request.json and passed as "--input request.json".
//   files   extra files to write first (string content, or an object written as JSON).
//   env     extra environment variables; null removes one.
//   setup   [["copy"|"hardlink"|"symlink"|"mkdir", from, to?]]
//   app     { replies: [...] }: run a fake WHMM app (not on Windows, see below).
//
// Every case runs in a fresh folder holding a copy of the corpus, with an isolated HOME, APPDATA,
// LOCALAPPDATA and XDG folders. The app commands never run on Windows: the Windows control pipe is
// named after the signed-in user and cannot be pointed away from a running WHMM.

import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import fs from "node:fs";
import net from "node:net";
import os from "node:os";
import path from "node:path";
import { parseArgs } from "node:util";
import { fileURLToPath } from "node:url";
import zlib from "node:zlib";

const projectRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const fixtureRoot = path.join(projectRoot, "test", "fixtures", "headlessParity");
const casesDirectory = path.join(fixtureRoot, "cases");
const goldenDirectory = path.join(fixtureRoot, "golden");
const intendedFile = path.join(fixtureRoot, "intended.json");
const corpusDirectory = path.join(fixtureRoot, "corpus");
const isWindows = process.platform === "win32";
const DATA = "corpus/game/steamapps/common/Total War WARHAMMER III/data";
const WORKSHOP = "corpus/game/steamapps/workshop/content/1142710";
const APP_COMMANDS = new Set(["app", "mods", "presets", "game"]);
const APP_TOOLS = new Set([
  "app_status",
  "mods_list",
  "presets_list",
  "presets_get",
  "mods_set",
  "game_launch",
  "game_stop",
]);
const CASE_TIMEOUT_MS = 120_000;

// ---- normalization -------------------------------------------------------------------------
// The only things that may differ between two runs or two machines. Keep every rule here.
//   1. the case folder (any spelling: given or real path, either separator, escaped) -> <ROOT>,
//      and the separators of the rest of that path -> "/";
//   2. the temporary publication suffix ".<pid>.<uuid>.tmp" -> ".<PID>.<UUID>.tmp";
//   3. other UUIDs (app request ids) -> <UUID>.
// Internal pack paths keep their backslashes: rule 1 only touches text that starts with the folder.

const escapeRegExp = (value) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

const makeNormalizer = (roots) => {
  const spellings = [...new Set(roots.map((root) => root.split(/[\\/]/).join("\u0000")))];
  const patterns = spellings
    .sort((a, b) => b.length - a.length)
    .map(
      (spelling) =>
        new RegExp(
          `${spelling.split("\u0000").map(escapeRegExp).join("(?:\\\\{1,4}|/)")}((?:(?:\\\\{1,4}|/)[^\\\\/"'\\n:*?<>|]+)*(?:\\\\{1,4}|/)?)`,
          isWindows ? "gi" : "g",
        ),
    );
  const text = (value) => {
    let result = value;
    for (const pattern of patterns)
      result = result.replace(pattern, (_match, rest) => `<ROOT>${rest.replace(/\\+/g, "/")}`);
    return result
      .replace(/\.\d+\.[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.tmp/g, ".<PID>.<UUID>.tmp")
      .replace(/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/g, "<UUID>");
  };
  const value = (input) => {
    if (typeof input === "string") return text(input);
    if (Array.isArray(input)) return input.map(value);
    if (input && typeof input === "object")
      return Object.fromEntries(Object.entries(input).map(([key, item]) => [text(key), value(item)]));
    return input;
  };
  return { text, value };
};

// ---- output files --------------------------------------------------------------------------

const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

const lz4Block = (input, output) => {
  let at = 0;
  while (at < input.length) {
    const token = input[at++];
    let literals = token >> 4;
    if (literals === 15)
      do literals += input[at];
      while (input[at++] === 255);
    for (let i = 0; i < literals; i++) output.push(input[at++]);
    if (at >= input.length) break;
    const offset = input[at] | (input[at + 1] << 8);
    at += 2;
    let length = token & 15;
    if (length === 15)
      do length += input[at];
      while (input[at++] === 255);
    for (let i = 0; i < length + 4; i++) output.push(output[output.length - offset]);
  }
};

const lz4Frame = (frame) => {
  const flags = frame[4];
  let at = 7 + (flags & 8 ? 8 : 0) + (flags & 1 ? 4 : 0);
  const output = [];
  for (;;) {
    const size = frame.readUInt32LE(at);
    at += 4;
    if (!size) return Buffer.from(output);
    const length = size & 0x7fffffff;
    const block = frame.subarray(at, at + length);
    if (size & 0x80000000) for (const byte of block) output.push(byte);
    else lz4Block(block, output);
    at += length + (flags & 16 ? 4 : 0);
  }
};

/** The logical bytes of a compressed entry: u32 size, then a zstd, LZ4, zlib or raw deflate stream. */
const logicalPayload = (stored) => {
  const frame = stored.subarray(4);
  const magic = frame.length >= 4 ? frame.readUInt32LE(0) : 0;
  for (const decode of [
    () => (magic === 0xfd2fb528 ? zlib.zstdDecompressSync(frame) : undefined),
    () => (magic === 0x184d2204 ? lz4Frame(frame) : undefined),
    () => zlib.inflateSync(frame),
    () => zlib.inflateRawSync(frame),
  ]) {
    try {
      const result = decode();
      if (result) return result;
    } catch {
      // try the next format
    }
  }
  return undefined;
};

/** Independent PFH5 reader, so a pack is judged by its content and not by the implementation under test. */
const listPack = (bytes) => {
  if (bytes.length < 28 || bytes.toString("latin1", 0, 4) !== "PFH5") return undefined;
  const byteMask = bytes.readInt32LE(4);
  const dependencySize = bytes.readInt32LE(12);
  const count = bytes.readInt32LE(16);
  const indexSize = bytes.readInt32LE(20);
  const hashed = (byteMask & 0x40) !== 0;
  let at = 28;
  const dependencies = bytes
    .toString("utf8", at, at + dependencySize)
    .split("\0")
    .filter(Boolean);
  at += dependencySize;
  const entries = [];
  let data = at + indexSize;
  for (let i = 0; i < count; i++) {
    const size = bytes.readInt32LE(at);
    at += 4;
    const hash = hashed ? bytes.readUInt32LE(at) : undefined;
    if (hashed) at += 4;
    const compressed = bytes[at++] === 1;
    const end = bytes.indexOf(0, at);
    const name = bytes.toString("utf8", at, end);
    at = end + 1;
    const stored = bytes.subarray(data, data + size);
    data += size;
    const logical = compressed ? logicalPayload(stored) : stored;
    entries.push({
      path: name,
      ...(hash === undefined ? {} : { hash }),
      compressed,
      size: logical?.length ?? null,
      sha256: logical ? sha256(logical) : null,
    });
  }
  return { byteMask, dependencies, trailingBytes: bytes.length - data, entries };
};

const listFiles = (root, directory = "", found = new Map()) => {
  for (const entry of fs.readdirSync(path.join(root, directory), { withFileTypes: true })) {
    const relative = directory ? `${directory}/${entry.name}` : entry.name;
    // The isolated user folders hold caches whose names and contents depend on file identity.
    if (!directory && (entry.name === "home" || entry.name === "tmp" || entry.name === "run")) continue;
    if (entry.isDirectory()) listFiles(root, relative, found);
    else if (entry.isFile()) found.set(relative, sha256(fs.readFileSync(path.join(root, relative))));
    else found.set(relative, "link");
  }
  return found;
};

const pngSignature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);

/** An 8-bit RGBA PNG by its size and decoded pixels: encoders compress the same pixels into different bytes. */
const describePng = (bytes) => {
  if (!bytes.subarray(0, 8).equals(pngSignature)) return undefined;
  const data = [];
  let width;
  let height;
  for (let at = 8; at + 12 <= bytes.length; at += 12 + bytes.readUInt32BE(at)) {
    const type = bytes.toString("latin1", at + 4, at + 8);
    const body = bytes.subarray(at + 8, at + 8 + bytes.readUInt32BE(at));
    if (zlib.crc32(bytes.subarray(at + 4, at + 8 + body.length)) !== bytes.readUInt32BE(at + 8 + body.length))
      return undefined;
    if (type === "IHDR") {
      [width, height] = [body.readUInt32BE(0), body.readUInt32BE(4)];
      if (body[8] !== 8 || body[9] !== 6 || body[12] !== 0) return undefined;
    } else if (type === "IDAT") data.push(body);
  }
  if (!width || !height || !data.length) return undefined;
  const scanlines = zlib.inflateSync(Buffer.concat(data));
  const stride = width * 4;
  if (scanlines.length !== (stride + 1) * height) return undefined;
  const pixels = Buffer.alloc(stride * height);
  for (let y = 0; y < height; y++) {
    const filter = scanlines[y * (stride + 1)];
    for (let x = 0; x < stride; x++) {
      const at = y * stride + x;
      const left = x >= 4 ? pixels[at - 4] : 0;
      const up = y ? pixels[at - stride] : 0;
      const corner = x >= 4 && y ? pixels[at - stride - 4] : 0;
      const guess = left + up - corner;
      const nearest = [left, up, corner].reduce((best, value) =>
        Math.abs(guess - value) < Math.abs(guess - best) ? value : best,
      );
      const predicted = [0, left, up, (left + up) >> 1, nearest][filter];
      if (predicted === undefined) return undefined;
      pixels[at] = scanlines[y * (stride + 1) + 1 + x] + predicted;
    }
  }
  return { width, height, pixelsSha256: sha256(pixels) };
};

const describeFile = (root, relative, hash, normalize) => {
  if (hash === "link") return { link: true };
  const bytes = fs.readFileSync(path.join(root, relative));
  const pack = relative.endsWith(".pack") ? listPack(bytes) : undefined;
  if (pack) return { sha256: hash, pack };
  const png = describePng(bytes);
  if (png) return { png };
  const content = bytes.toString("utf8");
  if (bytes.length < 256 * 1024 && /^[[{]/.test(content)) {
    try {
      return { json: normalize.value(JSON.parse(content)) };
    } catch {
      // not JSON
    }
  }
  const normalized = normalize.text(content);
  return normalized === content ? { sha256: hash } : { normalizedSha256: sha256(Buffer.from(normalized)) };
};

const fileChanges = (root, before, normalize) => {
  const after = listFiles(root);
  const changes = {};
  for (const name of [...after.keys()].sort())
    if (before.get(name) !== after.get(name)) changes[name] = describeFile(root, name, after.get(name), normalize);
  for (const name of [...before.keys()].sort()) if (!after.has(name)) changes[name] = { removed: true };
  return changes;
};

// ---- running a case ------------------------------------------------------------------------

const baseEnvironment = (root, extra = {}) => {
  const home = path.join(root, "home");
  const temporary = path.join(root, "tmp");
  const env = {};
  const inherited = isWindows
    ? [
        "Path",
        "PATH",
        "SystemRoot",
        "SystemDrive",
        "windir",
        "ComSpec",
        "PATHEXT",
        "PROCESSOR_ARCHITECTURE",
        "NUMBER_OF_PROCESSORS",
        "USERNAME",
        "USERDOMAIN",
        "ProgramData",
      ]
    : ["PATH"];
  for (const name of inherited) if (process.env[name] !== undefined) env[name] = process.env[name];
  Object.assign(env, {
    HOME: home,
    USERPROFILE: home,
    APPDATA: path.join(home, "AppData", "Roaming"),
    LOCALAPPDATA: path.join(home, "AppData", "Local"),
    XDG_CONFIG_HOME: path.join(home, ".config"),
    XDG_CACHE_HOME: path.join(home, ".cache"),
    XDG_DATA_HOME: path.join(home, ".local", "share"),
    XDG_RUNTIME_DIR: path.join(root, "run"),
    TEMP: temporary,
    TMP: temporary,
    TMPDIR: temporary,
    LANG: "C.UTF-8",
    TZ: "UTC",
    // Always set: without it Windows discovery would ask the registry for the real Steam folder.
    WHMM_GAME_DATA_PATH: path.join(root, DATA),
  });
  for (const [name, value] of Object.entries(extra)) {
    if (value === null) delete env[name];
    else env[name] = value;
  }
  return env;
};

const makeCaseFolder = (parent, index) => {
  const root = path.join(parent, `c${index}`);
  for (const name of ["home", "tmp", "run", "out"]) fs.mkdirSync(path.join(root, name), { recursive: true });
  copyTree(path.join(parent, "corpus"), path.join(root, "corpus"));
  return root;
};

const placeholders = (root) => (value) =>
  value
    .replaceAll("{root}", root)
    .replaceAll("{data}", path.join(root, DATA))
    .replaceAll("{workshop}", path.join(root, WORKSHOP));

const deepPlaceholders = (value, fill) => {
  if (typeof value === "string") return fill(value);
  if (Array.isArray(value)) return value.map((item) => deepPlaceholders(item, fill));
  if (value && typeof value === "object")
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, deepPlaceholders(item, fill)]));
  return value;
};

/** fs.cpSync aborts the whole process now and then on a mounted drive (Node 24), so copy by hand. */
const copyTree = (source, target) => {
  if (!fs.statSync(source).isDirectory()) return fs.copyFileSync(source, target);
  fs.mkdirSync(target, { recursive: true });
  for (const name of fs.readdirSync(source)) copyTree(path.join(source, name), path.join(target, name));
};

const prepare = (root, definition, fill) => {
  for (const [kind, from, to] of definition.setup ?? []) {
    const source = path.resolve(root, fill(from));
    const target = to === undefined ? undefined : path.resolve(root, fill(to));
    if (target) fs.mkdirSync(path.dirname(target), { recursive: true });
    if (kind === "mkdir") fs.mkdirSync(source, { recursive: true });
    else if (kind === "copy") copyTree(source, target);
    else if (kind === "hardlink") fs.linkSync(source, target);
    else if (kind === "symlink") fs.symlinkSync(source, target);
    else throw new Error(`Unknown setup step ${kind}`);
  }
  for (const [name, content] of Object.entries(definition.files ?? {})) {
    const target = path.resolve(root, name);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(
      target,
      typeof content === "string" ? fill(content) : JSON.stringify(deepPlaceholders(content, fill)),
    );
    if (name.endsWith(".sh")) fs.chmodSync(target, 0o755);
  }
};

const appPipeName = () => `wh3mm-control-${os.userInfo().username.toLowerCase()}`;

/** Answers each request with the next reply (the last one repeats). "close" hangs up, "garbage" answers junk. */
const startFakeApp = async (root, replies, requests) => {
  let count = 0;
  const server = net.createServer((socket) => {
    let buffer = "";
    socket.setEncoding("utf8");
    socket.on("error", () => undefined);
    socket.on("data", (chunk) => {
      buffer += chunk;
      const newline = buffer.indexOf("\n");
      if (newline < 0) return;
      const request = JSON.parse(buffer.slice(0, newline));
      requests.push(request);
      const reply = replies[Math.min(count++, replies.length - 1)];
      if (reply === "close") socket.end();
      else if (reply === "garbage") socket.end("not json\n");
      else if (reply !== "silent") socket.end(`${JSON.stringify({ v: 1, id: request.id, ...reply })}\n`);
    });
  });
  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(path.join(root, "run", `${appPipeName()}.sock`), resolve);
  });
  return server;
};

const spawnProcess = (command, args, options, onPid) =>
  new Promise((resolve, reject) => {
    const started = process.hrtime.bigint();
    const child = spawn(command, args, { ...options, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    const stdout = [];
    const stderr = [];
    child.stdout.on("data", (chunk) => stdout.push(chunk));
    child.stderr.on("data", (chunk) => stderr.push(chunk));
    const timer = setTimeout(() => child.kill("SIGKILL"), options.timeoutMs ?? CASE_TIMEOUT_MS);
    const finishWatching = onPid?.(child.pid);
    child.on("error", reject);
    child.on("close", async (code, signal) => {
      clearTimeout(timer);
      resolve({
        code: code ?? signal,
        stdout: Buffer.concat(stdout).toString("utf8"),
        stderr: Buffer.concat(stderr).toString("utf8"),
        milliseconds: Number((process.hrtime.bigint() - started) / 1000000n),
        peakMemoryBytes: await finishWatching?.(),
      });
    });
  });

const parseStdout = (stdout, normalize) => {
  try {
    return { json: normalize.value(JSON.parse(stdout)) };
  } catch {
    return stdout ? { text: normalize.text(stdout) } : {};
  }
};

const lines = (value) => value.split(/\r?\n/).filter(Boolean);

const caseArguments = (definition, fill) => {
  const argv = definition.argv.map(fill);
  if (definition.input !== undefined) argv.push("--input", "request.json");
  if (!definition.raw) argv.push("--format", "json");
  return argv;
};

const usesApp = (definition) => Boolean(definition.app) || definition.argv.some((item) => APP_COMMANDS.has(item));

const runCliCase = async (definition, root, command) => {
  const fill = placeholders(root);
  prepare(root, definition, fill);
  if (definition.input !== undefined)
    fs.writeFileSync(path.join(root, "request.json"), JSON.stringify(deepPlaceholders(definition.input, fill)));
  const normalize = makeNormalizer([root, fs.realpathSync.native(root), fs.realpathSync(root)]);
  const requests = [];
  const server = definition.app?.replies ? await startFakeApp(root, definition.app.replies, requests) : undefined;
  try {
    const before = listFiles(root);
    const env = baseEnvironment(root, deepPlaceholders(definition.env ?? {}, fill));
    const run = await spawnProcess(command[0], [...command.slice(1), ...caseArguments(definition, fill)], {
      cwd: root,
      env,
    });
    const files = fileChanges(root, before, normalize);
    const stderr = lines(normalize.text(run.stderr));
    return {
      exit: run.code,
      stdout: parseStdout(run.stdout, normalize),
      ...(stderr.length ? { stderr } : {}),
      ...(Object.keys(files).length ? { files } : {}),
      ...(requests.length ? { appRequests: normalize.value(requests) } : {}),
    };
  } finally {
    server?.close();
  }
};

// ---- MCP sessions --------------------------------------------------------------------------

/**
 * A session is { id, args, steps, platforms?, app?, setup?, files? }. A step is
 * { send: message } (waits for the response when the message has an id),
 * { burst: [messages], expect: [ids] } (written together, waits for those ids), or { raw: text }.
 */
const runMcpSession = async (session, root, command) => {
  const fill = placeholders(root);
  prepare(root, session, fill);
  const normalize = makeNormalizer([root, fs.realpathSync.native(root), fs.realpathSync(root)]);
  const requests = [];
  const server = session.app?.replies ? await startFakeApp(root, session.app.replies, requests) : undefined;
  const before = listFiles(root);
  const child = spawn(command[0], [...command.slice(1), ...session.args.map(fill)], {
    cwd: root,
    env: baseEnvironment(root, session.env),
    stdio: ["pipe", "pipe", "pipe"],
    windowsHide: true,
  });
  let buffer = "";
  let stderr = "";
  const received = [];
  const waiters = new Set();
  const wake = () => waiters.forEach((waiter) => waiter());
  child.stdout.setEncoding("utf8");
  child.stdout.on("data", (chunk) => {
    buffer += chunk;
    for (let newline = buffer.indexOf("\n"); newline >= 0; newline = buffer.indexOf("\n")) {
      const line = buffer.slice(0, newline).trim();
      buffer = buffer.slice(newline + 1);
      if (!line) continue;
      try {
        received.push(JSON.parse(line));
      } catch {
        received.push({ notJson: line });
      }
    }
    wake();
  });
  child.stderr.on("data", (chunk) => (stderr += chunk));
  let exitCode;
  const closed = new Promise((resolve) =>
    child.on("close", (code, signal) => {
      exitCode = code ?? signal;
      wake();
      resolve();
    }),
  );
  child.stdin.on("error", () => undefined);
  const waitFor = (ids) =>
    new Promise((resolve) => {
      const done = () => {
        if (exitCode === undefined && !ids.every((id) => received.some((message) => message.id === id))) return;
        clearTimeout(timer);
        waiters.delete(done);
        resolve();
      };
      const timer = setTimeout(() => {
        waiters.delete(done);
        received.push({ timedOutWaitingFor: ids });
        resolve();
      }, 30_000);
      waiters.add(done);
      done();
    });
  const exchanges = [];
  for (const step of session.steps) {
    const start = received.length;
    if (step.raw !== undefined) {
      child.stdin.write(`${step.raw}\n`);
      await new Promise((resolve) => setTimeout(resolve, 300));
    } else {
      const messages = (step.burst ?? [step.send]).map((message) => deepPlaceholders(message, fill));
      child.stdin.write(messages.map((message) => `${JSON.stringify(message)}\n`).join(""));
      const ids = step.expect ?? messages.filter((message) => message.id !== undefined).map((message) => message.id);
      if (ids.length) await waitFor(ids);
    }
    const responses = received
      .slice(start)
      // Progress notifications are throttled by time; only their distinct phases are stable.
      .filter((message) => message.method !== "notifications/progress")
      .sort((a, b) => (a.id ?? 0) - (b.id ?? 0));
    const phases = [
      ...new Set(
        received
          .slice(start)
          .filter((message) => message.method === "notifications/progress")
          .map((message) => message.params.message),
      ),
    ];
    exchanges.push({
      sent: step.raw ?? step.burst ?? step.send,
      received: normalize.value(responses),
      ...(phases.length ? { progressPhases: normalize.value(phases) } : {}),
    });
  }
  child.stdin.end();
  const timer = setTimeout(() => child.kill("SIGKILL"), 15_000);
  await closed;
  clearTimeout(timer);
  server?.close();
  const files = fileChanges(root, before, normalize);
  const errors = lines(normalize.text(stderr));
  return {
    exit: exitCode,
    exchanges,
    ...(errors.length ? { stderr: errors } : {}),
    ...(Object.keys(files).length ? { files } : {}),
    ...(requests.length ? { appRequests: normalize.value(requests) } : {}),
  };
};

// ---- comparison ----------------------------------------------------------------------------

/** The first few differing paths between two JSON values, ignoring object key order. */
const differences = (expected, actual, at = "$", found = []) => {
  if (found.length >= 6 || expected === actual) return found;
  const isObject = (value) => value && typeof value === "object";
  if (!isObject(expected) || !isObject(actual) || Array.isArray(expected) !== Array.isArray(actual)) {
    const show = (value) => (value === undefined ? "(absent)" : JSON.stringify(value).slice(0, 160));
    found.push(`${at}: expected ${show(expected)}, got ${show(actual)}`);
    return found;
  }
  for (const key of new Set([...Object.keys(expected), ...Object.keys(actual)]))
    differences(expected[key], actual[key], Array.isArray(expected) ? `${at}[${key}]` : `${at}.${key}`, found);
  return found;
};

/** A pack with compressed entries may be re-encoded differently; its decoded content must still match. */
const ignoreRecompressedHashes = (result) => {
  const copy = structuredClone(result);
  for (const file of Object.values(copy.files ?? {}))
    if (file.pack?.entries.some((entry) => entry.compressed)) delete file.sha256;
  return copy;
};

const compare = (expected, actual) => {
  const a = ignoreRecompressedHashes(expected);
  const b = ignoreRecompressedHashes(actual);
  const found = differences(a, b);
  if (found.length) return { kind: "result", found };
  if (JSON.stringify(a) !== JSON.stringify(b)) return { kind: "key order", found: ["same values, different order"] };
  return undefined;
};

// ---- loading and storing -------------------------------------------------------------------

const readJson = (file, fallback) => (fs.existsSync(file) ? JSON.parse(fs.readFileSync(file, "utf8")) : fallback);

const loadGroups = (filter) =>
  fs
    .readdirSync(casesDirectory)
    .filter((name) => name.endsWith(".json") && name !== "real.json")
    .sort()
    .map((name) => {
      const group = name.slice(0, -5);
      const content = readJson(path.join(casesDirectory, name));
      return {
        group,
        kind: group.startsWith("mcp") ? "mcp" : "cli",
        cases: content.cases.filter((item) => !filter || item.id.includes(filter)),
        all: content.cases,
      };
    })
    .filter((group) => group.cases.length);

const applies = (definition, kind) => {
  if (definition.platforms && !definition.platforms.includes(process.platform)) return false;
  if (!isWindows) return true;
  if (kind === "cli") return !usesApp(definition);
  return !definition.steps.some((step) =>
    (step.burst ?? [step.send]).some((message) => APP_TOOLS.has(message?.params?.name)),
  );
};

const goldenPaths = (group) => ({
  base: path.join(goldenDirectory, `${group}.json`),
  windows: path.join(goldenDirectory, `${group}.win32.json`),
});

/** One case per line keeps the files small and diffs readable. */
const writeGolden = (file, entries) => {
  if (!Object.keys(entries).length) return fs.rmSync(file, { force: true });
  const body = Object.entries(entries)
    .map(([id, result]) => `${JSON.stringify(id)}: ${JSON.stringify(result)}`)
    .join(",\n");
  fs.writeFileSync(file, `{\n${body}\n}\n`);
};

const pool = async (items, size, work) => {
  let next = 0;
  await Promise.all(
    Array.from({ length: size }, async () => {
      while (next < items.length) {
        const index = next++;
        await work(items[index], index);
      }
    }),
  );
};

const splitCommand = (value) =>
  [...value.matchAll(/"([^"]*)"|'([^']*)'|(\S+)/g)].map((match) => match[1] ?? match[2] ?? match[3]);

// ---- real packs ----------------------------------------------------------------------------

/** Peak memory of a child: /proc on Linux, a PowerShell watcher on Windows. */
const watchMemory = (pid) => {
  if (!isWindows) {
    let peak = 0;
    const sample = () => {
      try {
        const found = /VmHWM:\s+(\d+) kB/.exec(fs.readFileSync(`/proc/${pid}/status`, "utf8"));
        if (found) peak = Math.max(peak, Number(found[1]) * 1024);
      } catch {
        // the process has exited
      }
    };
    const timer = setInterval(sample, 20);
    return async () => {
      clearInterval(timer);
      return peak || undefined;
    };
  }
  const watcher = spawn(
    "powershell.exe",
    [
      "-NoProfile",
      "-NonInteractive",
      "-Command",
      `$p=Get-Process -Id ${pid} -ErrorAction SilentlyContinue; if($p){$m=0; while(-not $p.HasExited){$p.Refresh(); if($p.PeakWorkingSet64 -gt $m){$m=$p.PeakWorkingSet64}; Start-Sleep -Milliseconds 50}; $m}`,
    ],
    { stdio: ["ignore", "pipe", "ignore"], windowsHide: true },
  );
  let output = "";
  watcher.stdout.on("data", (chunk) => (output += chunk));
  const done = new Promise((resolve) => watcher.on("close", resolve));
  return async () => {
    await done;
    return Number(output.trim()) || undefined;
  };
};

const runReal = async ({ command, record, filter, directory, gameData }) => {
  const content = readJson(path.join(casesDirectory, "real.json"));
  const data = gameData ?? content.gameData[process.platform];
  const workshop = path.join(data, "..", "..", "..", "workshop", "content", "1142710");
  fs.mkdirSync(directory, { recursive: true });
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-parity-real-"));
  const summaryPath = path.join(directory, `summary.${process.platform}.json`);
  const summary = readJson(summaryPath, {});
  let failed = 0;
  try {
    let index = 0;
    for (const definition of content.cases.filter((item) => !filter || item.id.includes(filter))) {
      const root = path.join(parent, `c${index++}`);
      for (const name of ["home", "tmp", "run", "out"]) fs.mkdirSync(path.join(root, name), { recursive: true });
      const fill = (value) =>
        value.replaceAll("{root}", root).replaceAll("{data}", data).replaceAll("{workshop}", path.resolve(workshop));
      prepare(root, definition, fill);
      if (definition.input !== undefined)
        fs.writeFileSync(path.join(root, "request.json"), JSON.stringify(deepPlaceholders(definition.input, fill)));
      const normalize = makeNormalizer([root, fs.realpathSync.native(root)]);
      const env = baseEnvironment(root, { WHMM_GAME_DATA_PATH: data });
      const before = listFiles(root);
      const run = await spawnProcess(
        command[0],
        [...command.slice(1), ...caseArguments(definition, fill)],
        { cwd: root, env, timeoutMs: 3_600_000 },
        watchMemory,
      );
      const result = {
        exit: run.code,
        stdout: parseStdout(run.stdout, normalize),
        stderr: lines(normalize.text(run.stderr)),
        files: fileChanges(root, before, normalize),
      };
      const stored = path.join(directory, `${definition.id}.${process.platform}.json.gz`);
      const metrics = {
        exit: run.code,
        milliseconds: run.milliseconds,
        peakMemoryMiB: run.peakMemoryBytes ? Math.round(run.peakMemoryBytes / 1048576) : null,
        stdoutBytes: Buffer.byteLength(run.stdout),
      };
      let verdict = "recorded";
      if (record) {
        fs.writeFileSync(stored, zlib.gzipSync(JSON.stringify(result)));
        summary[definition.id] = metrics;
        fs.writeFileSync(summaryPath, `${JSON.stringify(summary, null, 2)}\n`);
      } else if (!fs.existsSync(stored)) {
        verdict = "no golden";
        failed++;
      } else {
        const difference = compare(JSON.parse(zlib.gunzipSync(fs.readFileSync(stored))), result);
        verdict = difference ? `FAIL (${difference.kind})\n    ${difference.found.join("\n    ")}` : "ok";
        if (difference) failed++;
      }
      console.log(
        `${definition.id}: exit ${run.code}, ${run.milliseconds} ms, ${metrics.peakMemoryMiB ?? "?"} MiB, ${metrics.stdoutBytes} B: ${verdict}`,
      );
      fs.rmSync(root, { recursive: true, force: true });
    }
  } finally {
    fs.rmSync(parent, { recursive: true, force: true });
  }
  return failed ? 1 : 0;
};

// ---- main ----------------------------------------------------------------------------------

const main = async () => {
  const { values } = parseArgs({
    options: {
      impl: { type: "string" },
      cli: { type: "string" },
      mcp: { type: "string" },
      filter: { type: "string" },
      groups: { type: "string" },
      record: { type: "boolean" },
      real: { type: "boolean" },
      "real-dir": { type: "string" },
      "game-data": { type: "string" },
      jobs: { type: "string" },
      keep: { type: "boolean" },
    },
  });
  if (values.impl !== undefined && values.impl !== "node") throw new Error("--impl only knows node");
  if (!values.impl && !values.cli && !values.mcp) throw new Error("Pass --impl node, or --cli and/or --mcp");
  if (values.record && values.impl !== "node") throw new Error("--record requires --impl node");
  const builtin = (name) => [process.execPath, path.join(projectRoot, "dist", name)];
  const commands = {
    cli: values.cli ? splitCommand(values.cli) : values.impl ? builtin("cli/main.js") : undefined,
    mcp: values.mcp ? splitCommand(values.mcp) : values.impl ? builtin("mcp/server.js") : undefined,
  };
  // The tools start the app they find beside them, and some app cases let them look for it.
  for (const program of [commands.cli?.[0], commands.mcp?.[0]]) {
    if (!isWindows && program?.includes("/") && fs.existsSync(path.join(path.dirname(program), "wh3mm")))
      throw new Error(`There is a wh3mm beside ${program}, which the app cases would start; run a copy from its own folder`);
  }
  if (values.real) {
    if (!values["real-dir"]) throw new Error("--real requires --real-dir <directory outside the repository>");
    return runReal({
      command: commands.cli,
      record: values.record,
      filter: values.filter,
      directory: path.resolve(values["real-dir"]),
      gameData: values["game-data"],
    });
  }

  const only = values.groups?.split(",");
  const unknown = only?.find((name) => !fs.existsSync(path.join(casesDirectory, `${name}.json`)));
  if (unknown) throw new Error(`Unknown case group ${unknown}`);
  const groups = loadGroups(values.filter).filter(
    (group) => commands[group.kind] && (only?.includes(group.group) ?? true),
  );
  const intended = values.impl ? {} : readJson(intendedFile, {});
  const work = [];
  let skipped = 0;
  for (const group of groups)
    for (const definition of group.cases) {
      if (applies(definition, group.kind)) work.push({ group, definition });
      else skipped++;
    }
  const ids = groups.flatMap((group) => group.all.map((item) => item.id));
  const duplicate = ids.find((id, index) => ids.indexOf(id) !== index);
  if (duplicate) throw new Error(`Duplicate case id ${duplicate}`);

  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-parity-"));
  const results = new Map();
  try {
    // One copy to the temp drive; the cases copy from there, which is much faster from a mounted drive.
    copyTree(corpusDirectory, path.join(parent, "corpus"));
    await pool(work, Number(values.jobs ?? 4), async ({ group, definition }, index) => {
      const root = makeCaseFolder(parent, index);
      const run = group.kind === "mcp" ? runMcpSession : runCliCase;
      try {
        results.set(definition.id, await run(definition, root, commands[group.kind]));
      } catch (error) {
        results.set(definition.id, { runnerError: String(error?.stack ?? error) });
      }
      if (!values.keep) fs.rmSync(root, { recursive: true, force: true });
    });
  } finally {
    if (values.keep) console.log(`Case folders kept in ${parent}`);
    else fs.rmSync(parent, { recursive: true, force: true });
  }

  const failures = [];
  fs.mkdirSync(goldenDirectory, { recursive: true });
  for (const group of groups) {
    const paths = goldenPaths(group.group);
    const base = readJson(paths.base, {});
    const windows = readJson(paths.windows, {});
    const known = new Set(group.all.map((item) => item.id));
    for (const { id } of group.cases) {
      const actual = results.get(id);
      if (!actual) continue;
      if (actual.runnerError) {
        failures.push({ id, kind: "runner error", found: [actual.runnerError] });
        continue;
      }
      if (values.record) {
        if (!isWindows) base[id] = actual;
        else if (!base[id]) failures.push({ id, kind: "record Linux first", found: [] });
        else if (compare(base[id], actual)) windows[id] = actual;
        else delete windows[id];
        continue;
      }
      const expected = intended[id]?.expected ?? ((isWindows && windows[id]) || base[id]);
      if (!expected) failures.push({ id, kind: "no golden", found: [] });
      else {
        const difference = compare(expected, actual);
        if (difference) failures.push({ id, ...difference });
      }
    }
    if (values.record) {
      const inOrder = (entries) =>
        Object.fromEntries(group.all.filter((item) => entries[item.id]).map((item) => [item.id, entries[item.id]]));
      for (const id of Object.keys(windows)) if (!known.has(id)) delete windows[id];
      if (isWindows) writeGolden(paths.windows, inOrder(windows));
      else writeGolden(paths.base, inOrder(base));
    }
  }

  for (const failure of failures.slice(0, 25))
    console.log(`FAIL ${failure.id} (${failure.kind})\n  ${failure.found.join("\n  ")}`);
  if (failures.length > 25)
    console.log(
      `... and ${failures.length - 25} more: ${failures
        .slice(25)
        .map((item) => item.id)
        .join(", ")}`,
    );
  const count = (kind) => failures.filter((item) => item.kind === kind).length;
  console.log(
    `${work.length} cases, ${skipped} skipped on ${process.platform}; ${failures.length} failed` +
      ` (result: ${count("result")}, key order: ${count("key order")})${values.record ? "; recorded" : ""}`,
  );
  return failures.length ? 1 : 0;
};

main().then(
  (code) => {
    process.exitCode = code;
  },
  (error) => {
    console.error(error.message ?? error);
    process.exitCode = 2;
  },
);
