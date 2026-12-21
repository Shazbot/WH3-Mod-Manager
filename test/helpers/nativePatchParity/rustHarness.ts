import fs from "node:fs";
import path from "node:path";
import { createHash } from "node:crypto";

import { createMainCommands } from "../../../src/backend/main";
import { buildPackFolder, createTempRoot, disposeRoot } from "./build";
import { resolveBytes } from "./bytes";
import { createPathNormalizer } from "./normalize";
import type { DecodeInput, ParityInput, PlannerInput } from "./types";

export const runFrozenNativePatchFixture = async (input: ParityInput): Promise<unknown> => {
  const commands = createMainCommands();
  if (input.kind === "decoder") return runDecoder(input, commands);
  if (input.kind === "planner") return runPlanner(input, commands);
  if (input.kind === "templates-ipc") return runTemplates(input, commands);
  return runProtocol(input as any, commands);
};

const hash = (value: Uint8Array | string) => createHash("sha256").update(value).digest("hex");
const errorOf = (error: unknown) => ({
  class: error instanceof Error ? error.constructor.name : "non-error",
  message: error instanceof Error ? error.message : String(error),
});

const labelPaths = (value: unknown, roots: Array<{ variants: string[]; label: string }>): unknown => {
  const escape = (text: string) => text.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const patterns = roots.flatMap((item) => item.variants
    .flatMap((root) => [root, root.replace(/\\/g, "/"), root.replace(/\\/g, "\\\\")])
    .map((root) => ({ pattern: new RegExp(`${escape(root)}(?:[\\\\/])?`, "gi"), label: `${item.label}/` })))
    .sort((a, b) => b.pattern.source.length - a.pattern.source.length);
  const text = (value: string) => patterns.reduce((current, item) => current.replace(item.pattern, item.label), value)
    .replace(/<(TMP|PLAN)>[\\/]+/g, "<$1>/");
  if (typeof value === "string") return text(value);
  if (Array.isArray(value)) return value.map((item) => labelPaths(item, roots));
  if (value && typeof value === "object") return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, labelPaths(item, roots)]));
  return value;
};

const snapshotFolder = (directory: string): Record<string, { size: number; text?: string }> => {
  const result: Record<string, { size: number; text?: string }> = {};
  const walk = (current: string) => {
    for (const entry of fs.readdirSync(current, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) walk(full);
      else {
        const relative = path.relative(directory, full).replace(/\\/g, "/");
        const size = fs.statSync(full).size;
        const textual = ["status.json", "release.signal", "cancel.signal", "decision.json"].includes(relative);
        result[relative] = textual ? { size, text: fs.readFileSync(full, "utf8") } : { size };
      }
    }
  };
  if (fs.existsSync(directory)) walk(directory);
  return result;
};

const octal = (target: string) => {
  try { return (fs.statSync(target).mode & 0o777).toString(8); } catch { return undefined; }
};

const runProtocol = async (input: any, commands: ReturnType<typeof createMainCommands>) => {
  const root = createTempRoot();
  const appData = path.join(root.root, "app");
  const game = path.join(root.root, "game");
  const source = path.join(root.root, "source", "WH3NativePatchHelper.exe");
  fs.mkdirSync(appData, { recursive: true });
  fs.mkdirSync(game, { recursive: true });
  const names = (value: unknown, planVariants: string[] = []) => labelPaths(value, [
    { variants: planVariants, label: "<PLAN>" },
    { variants: root.variants, label: "<TMP>" },
  ]);
  const call = async (args: Record<string, unknown>) => {
    const response = await commands.nativePatchesProtocolRun(args as any);
    if (response.engine !== "rust") throw new Error("native patch protocol did not report engine: rust");
    return JSON.parse(response.resultJson) as any;
  };
  try {
    if (input.kind === "helper-ensure") {
      fs.mkdirSync(path.dirname(source), { recursive: true });
      if (input.source === "present") fs.writeFileSync(source, "helper bytes v2");
      if (input.source === "directory") fs.mkdirSync(source);
      const targetDirectory = path.join(appData, "nativePatchHelper");
      const target = path.join(targetDirectory, "WH3NativePatchHelper.exe");
      const oldTime = new Date("2001-02-03T04:05:06Z");
      if (input.existing !== "none") {
        fs.mkdirSync(targetDirectory, { recursive: true });
        if (input.existing === "directory") fs.mkdirSync(target);
        else {
          fs.writeFileSync(target, input.existing === "identical" ? "helper bytes v2" : "older helper bytes");
          fs.utimesSync(target, oldTime, oldTime);
        }
      }
      const response = await call({ step: "ensureHelper", appDataPath: appData, helperResourcePath: source });
      let result: Record<string, unknown>;
      if (response.error) result = { error: names(errorOf(new Error(response.error.message))) };
      else {
        const isFile = fs.existsSync(target) && fs.statSync(target).isFile();
        result = {
          helperPath: names(response.helperPath),
          copySha256: isFile ? hash(fs.readFileSync(target)) : undefined,
          mtimeUnchanged: input.existing === "none" ? undefined : isFile && fs.statSync(target).mtimeMs === oldTime.getTime(),
        };
      }
      return { engine: "rust", result: { ...result, expectedSourceSha256: input.source === "present" ? hash("helper bytes v2") : undefined } };
    }

    if (input.kind === "helper-invocation") {
      if (input.helperSource === "present") {
        fs.mkdirSync(path.dirname(source), { recursive: true });
        fs.writeFileSync(source, "fake helper bytes");
      }
      const runDirectory = path.join(appData, "nativePatchRuns", "run-x");
      const response = await call({
        step: "resolveInvocation", appDataPath: appData, helperResourcePath: source, runDirectory,
        platform: input.platform, steamId: input.steamId,
        testFinder: Object.entries(input.finder).map(([command, found]) => ({ command, path: found ?? undefined })),
        testFlatpakProbe: input.flatpakProbe,
      });
      const probeCalls = (response.probeCalls ?? []).map((item: any) => ({
        file: item.file, args: item.args, options: { stdio: "ignore", timeout: 3000 },
      }));
      return { engine: "rust", result: names({ result: response.result, finderCalls: response.finderCalls, probeCalls }) };
    }

    if (input.kind === "helper-messages") {
      const warnings = input.skipNotices.filter((item: any) => item.policy === "warn");
      const response = await call({
        step: "messages",
        messageCases: [
          ...input.userMessages,
          ...warnings.map((item: any) => ({ outcome: "skipped", packages: [item] })),
        ],
      });
      const warningMessages = response.messages.slice(input.userMessages.length);
      let warningIndex = 0;
      return { engine: "rust", result: {
        userMessages: response.messages.slice(0, input.userMessages.length),
        skipNotices: input.skipNotices.map((notice: any) => ({
          text: `Native patch '${notice.packageId}' from '${notice.sourceModName || notice.sourcePackPath || "unknown mod"}' was skipped: ${notice.message}`,
          userMessage: notice.policy === "warn" ? warningMessages[warningIndex++] : null,
          channel: notice.policy === "warn" ? "reportGameLaunchError" : "console.log",
        })),
      } };
    }

    if (input.kind === "helper-plan-files") return await protocolPlanFiles(input, commands, root);
    if (input.kind === "helper-lifecycle") return await runLifecycle(input, commands, root);

    throw new Error(`Rust protocol fixture not yet implemented: ${input.kind} (${input.name})`);
  } finally {
    disposeRoot(root.root);
  }
};

const runDecoder = async (input: DecodeInput, commands: ReturnType<typeof createMainCommands>) => {
  const folder = createTempRoot();
  const packPath = path.join(folder.root, "decode.pack");
  const normalize = createPathNormalizer(folder.variants);
  try {
    if (!input.missingFile) fs.writeFileSync(packPath, resolveBytes(input.file));
    const result = await commands.nativePatchesDecodeEntry({
      packPath,
      entry: input.entry,
      maxDecodedBytes: input.maxDecodedBytes,
      expectedDecodedBytes: input.expectedDecodedBytes,
      simulateShortReadBy: input.shortRead ? 1 : undefined,
    });
    if (result.engine !== "rust") throw new Error("native patch decoder did not report engine: rust");
    const observation = result.ok
      ? { engine: "rust", outcome: "ok", ok: { length: result.length, sha256: result.sha256 } }
      : { engine: "rust", outcome: "error", error: { class: "Error", message: normalize.text(result.error ?? "") } };
    return JSON.parse(JSON.stringify(observation));
  } finally {
    disposeRoot(folder.root);
  }
};

const runPlanner = async (input: PlannerInput, commands: ReturnType<typeof createMainCommands>) => {
  const { folder, built } = await buildPackFolder(input.packs);
  const targetPath = path.join(folder.root, "Warhammer3.exe");
  const normalize = createPathNormalizer(folder.variants);
  try {
    if (input.target) fs.writeFileSync(targetPath, resolveBytes(input.target));
    const byId = (id: string) => {
      const pack = built.get(id);
      if (!pack) throw new Error(`fixture ${input.name} refers to missing pack ${id}`);
      return pack;
    };
    const enabled = input.enabled.map((id) => {
      const item = input.packs.find((candidate) => candidate.id === id)!;
      return {
        path: byId(id).path,
        priority: item.priority,
        displayName: item.displayName,
        sourcePaths: [] as string[],
        entries: byId(id).handIndex,
      };
    });
    const contributions = (input.runtimeContributions ?? []).map((contribution) => {
      const sourcePackPath = "ref" in contribution.sourcePack ? byId(contribution.sourcePack.ref).path : contribution.sourcePack.path;
      const ownerName = path.basename(sourcePackPath).toLowerCase();
      const owner = enabled.find((pack) => path.basename(pack.path).toLowerCase() === ownerName);
      if (owner && owner.path !== sourcePackPath) owner.sourcePaths.push(sourcePackPath);
      return {
        sourcePackPath,
        sourceModName: contribution.sourceModName,
        fileName: contribution.fileName,
        bytesBase64: resolveBytes(contribution.data).toString("base64"),
      };
    });
    const effective = (input.effective ?? input.enabled.map((id) => ({
      pack: id,
      priority: input.packs.find((candidate) => candidate.id === id)!.priority,
    }))).map((item) => {
      const spec = input.packs.find((candidate) => candidate.id === item.pack)!;
      return { path: byId(item.pack).path, priority: item.priority, displayName: spec.displayName, entries: byId(item.pack).handIndex };
    });
    const result = await commands.nativePatchesInspectPlan({
      runId: input.runId,
      targetPath,
      packs: enabled,
      effective,
      runtimeContributions: contributions,
    });
    if (result.engine !== "rust") throw new Error("native patch planner did not report engine: rust");
    const error = result.error;
    const observation = {
      engine: "rust",
      outcome: error ? "error" : result.plan ? "plan" : "undefined",
      plan: result.plan ? {
        protocol: result.plan.protocol,
        runId: result.plan.runId === input.runId ? "<RUN>" : result.plan.runId,
        targetPath: result.plan.targetPath,
        targetSha256: result.plan.targetSha256,
        packages: result.plan.packages.map((item) => ({
          manifestPath: item.manifestPath,
          sourcePackPath: item.sourcePackPath,
          sourceModName: item.sourceModName,
          sourcePackPaths: item.sourcePackPaths,
          contentHash: item.contentHash,
          manifest: result.plan!.packages.length > 16 ? undefined : JSON.parse(item.manifestJson),
          manifestJsonSha256: item.manifestJsonSha256,
          blocks: item.blocks.map(({ id, size, alignment, protection, bytes }) => ({ id, size, alignment, protection, bytes })),
        })),
      } : undefined,
      skipped: result.notices,
      error: error ? error.kind === "package" ? {
        class: "NativePatchPackageError", message: error.message, packageIds: error.packageIds,
        packages: error.packages, stage: "plan",
      } : { class: "Error", message: error.message, stage: error.kind === "pack" ? "index" : "plan" } : undefined,
      packsRead: result.packsRead,
      effectiveContentCalls: result.effectiveContentCalls ?? undefined,
    };
    return JSON.parse(JSON.stringify(normalize.deep(observation)));
  } finally {
    disposeRoot(folder.root);
  }
};

const runTemplates = async (input: Extract<ParityInput, { kind: "templates-ipc" }>, commands: ReturnType<typeof createMainCommands>) => {
  const { folder, built } = await buildPackFolder([input.pack]);
  const normalize = createPathNormalizer(folder.variants);
  try {
    const result = await commands.nativePatchesListFlowTemplates({ packPath: built.get(input.pack.id)!.path, game: "wh3" });
    if (result.engine !== "rust") throw new Error("native patch template listing did not report engine: rust");
    return JSON.parse(JSON.stringify(normalize.deep({ engine: "rust", result: result.result })));
  } finally {
    disposeRoot(folder.root);
  }
};

const makePlannerProtocolArgs = async (spec: any) => {
  const planner: PlannerInput = {
    kind: "planner", name: "helper-protocol-plan", description: "", covers: [],
    runId: spec.runId, target: spec.target, packs: spec.packs, enabled: spec.enabled, effective: spec.effective,
  };
  const { folder, built } = await buildPackFolder(planner.packs);
  const targetPath = path.join(folder.root, "Warhammer3.exe");
  if (planner.target) fs.writeFileSync(targetPath, resolveBytes(planner.target));
  const byId = (id: string) => {
    const item = built.get(id);
    if (!item) throw new Error(`helper planner refers to missing pack ${id}`);
    return item;
  };
  const enabled = planner.enabled.map((id) => {
    const spec = planner.packs.find((candidate) => candidate.id === id)!;
    return { path: byId(id).path, priority: spec.priority, displayName: spec.displayName, sourcePaths: [] as string[], entries: byId(id).handIndex };
  });
  const effective = (planner.effective ?? planner.enabled.map((id) => ({ pack: id, priority: planner.packs.find((p) => p.id === id)!.priority })))
    .map((item) => {
      const spec = planner.packs.find((candidate) => candidate.id === item.pack)!;
      return { path: byId(item.pack).path, priority: item.priority, displayName: spec.displayName, entries: byId(item.pack).handIndex };
    });
  const args = {
    runId: planner.runId,
    targetPath,
    packs: enabled,
    effective,
    runtimeContributions: [],
  };
  return { args, folder };
};

const protocolPlanFiles = async (input: any, commands: ReturnType<typeof createMainCommands>, root: ReturnType<typeof createTempRoot>) => {
  const { args, folder } = await makePlannerProtocolArgs(input.planner);
  const appData = path.join(root.root, "app");
  const game = path.join(root.root, "game");
  const runFolder = path.join(appData, "nativePatchRuns", input.planner.runId);
  fs.mkdirSync(appData, { recursive: true });
  fs.mkdirSync(game, { recursive: true });
  if (input.preexistingRunFolder) fs.mkdirSync(runFolder, { recursive: true });
  if (input.preexistingPayload) {
    const payloadPath = path.join(runFolder, "payloads", input.preexistingPayload);
    fs.mkdirSync(path.dirname(payloadPath), { recursive: true });
    fs.writeFileSync(payloadPath, "occupied fixture payload");
  }
  const gameWorkingDirectory = input.gameWorkingDirectory === "<GAME>" ? game : input.gameWorkingDirectory;
  const result = await commands.nativePatchesProtocolRun({
    step: "writeFiles", appDataPath: appData, platform: input.platform,
    gameArgumentUnits: input.gameArguments.map((value: string) => Array.from({ length: value.length }, (_item, index) => value.charCodeAt(index))),
    gameWorkingDirectory,
    testPlannerArgsJson: JSON.stringify(args),
    testCorruptBlock: input.corruptBlock ? [input.corruptBlock.package, input.corruptBlock.block] : undefined,
  } as any);
  if (result.engine !== "rust") throw new Error("native patch protocol did not report engine: rust");
  const response = JSON.parse(result.resultJson) as any;
  const planPath = path.join(runFolder, "plan.json");
  const planJsonText = fs.existsSync(planPath) ? fs.readFileSync(planPath, "utf8") : undefined;
  const planJsonNormalized = planJsonText === undefined ? undefined : labelPaths(planJsonText, [{ variants: folder.variants, label: "<PLAN>" }, { variants: root.variants, label: "<TMP>" }]);
  const planObject = planJsonText === undefined ? undefined : labelPaths(JSON.parse(planJsonText), [{ variants: folder.variants, label: "<PLAN>" }, { variants: root.variants, label: "<TMP>" }]);
  const snapshot = fs.existsSync(runFolder) ? snapshotFolder(runFolder) : undefined;
  const folderView = snapshot ? Object.fromEntries(Object.entries(snapshot).map(([key, value]) => [key, {
    size: key === "plan.json" ? undefined : value.size,
    sha256: key.endsWith(".bin") ? hash(fs.readFileSync(path.join(runFolder, key))) : undefined,
  }])) : undefined;
  const modes = { runDirectory: octal(runFolder), payloads: octal(path.join(runFolder, "payloads")), plan: octal(planPath) };
  const output = {
    error: response.error ? namesError(response.error, [{ variants: folder.variants, label: "<PLAN>" }, { variants: root.variants, label: "<TMP>" }]) : undefined,
    files: response.files ? labelPaths(response.files, [{ variants: folder.variants, label: "<PLAN>" }, { variants: root.variants, label: "<TMP>" }]) : undefined,
    runFolderExists: fs.existsSync(runFolder),
    folder: folderView,
    modes,
    planJsonText: planJsonNormalized,
    planJsonSha256: planJsonNormalized === undefined ? undefined : hash(planJsonNormalized as string),
    planJsonBytes: planJsonNormalized === undefined ? undefined : Buffer.byteLength(planJsonNormalized as string, "utf8"),
    planKeyOrder: planObject && typeof planObject === "object" ? Object.keys(planObject) : undefined,
    plan: planObject,
  };
  disposeRoot(folder.root);
  return { engine: "rust", result: JSON.parse(JSON.stringify(labelPaths(output, [{ variants: root.variants, label: "<TMP>" }])))};
};

const namesError = (error: any, roots: Array<{ variants: string[]; label: string }>) => labelPaths({
  class: "Error", message: error.message,
}, roots);

const FAKE_HELPER_SCRIPT = `
const fs = require("node:fs");
const cfg = JSON.parse(process.argv[1]);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
const write = (step) => {
  const body = { protocol: 1, runId: step.runId === "other" ? "other-run" : step.runId === "empty" ? "" : cfg.runId, state: step.state };
  for (const key of ["message", "failedPackageIds", "terminationConfirmed", "retryable"]) if (step[key] !== undefined) body[key] = step[key];
  fs.writeFileSync(cfg.paths.status + ".tmp", JSON.stringify(body));
  fs.renameSync(cfg.paths.status + ".tmp", cfg.paths.status);
};
if (cfg.ready) fs.writeFileSync(cfg.ready, "1");
(async () => {
  const safety = setTimeout(() => process.exit(9), 20000);
  for (const step of cfg.steps) {
    if (step.op === "status") write(step);
    else if (step.op === "waitFor") {
      const end = Date.now() + (step.maxMs ?? 8000);
      while (!fs.existsSync(cfg.paths[step.file]) && Date.now() < end) await sleep(5);
    } else if (step.op === "sleep") await sleep(step.ms);
    else if (step.op === "exit") process.exit(step.code);
    else if (step.op === "hang") await new Promise(() => {});
  }
  clearTimeout(safety);
  process.exit(0);
})();
`;

const runLifecycle = async (input: any, commands: ReturnType<typeof createMainCommands>, root: ReturnType<typeof createTempRoot>) => {
  const { args, folder } = await makePlannerProtocolArgs(input.planner);
  const appData = path.join(root.root, "app");
  const game = path.join(root.root, "game");
  const source = path.join(root.root, "source", "WH3NativePatchHelper.exe");
  fs.mkdirSync(appData, { recursive: true });
  fs.mkdirSync(game, { recursive: true });
  if (!input.helperMissing) {
    fs.mkdirSync(path.dirname(source), { recursive: true });
    fs.writeFileSync(source, "fake helper bytes");
  }
  const readyDirectory = path.join(root.root, "ready");
  fs.mkdirSync(readyDirectory, { recursive: true });
  const response = await commands.nativePatchesProtocolRun({
    step: input.driver === "plan" ? "launchPlan" : "launchHelper",
    testPlannerArgsJson: JSON.stringify(args),
    testCorruptBlock: input.corruptBlock ? [input.corruptBlock.package, input.corruptBlock.block] : undefined,
    appDataPath: appData,
    platform: input.driver === "plan" ? input.platform : "win32",
    steamId: "1142710",
    gameArgumentUnits: input.driver === "plan" ? [Array.from("launch.txt", (character) => character.charCodeAt(0))] : [],
    gameWorkingDirectory: game,
    helperResourcePath: source,
    testLauncher: input.launcher ?? "windows",
    testTimeoutMs: input.timeoutMs,
    testSpawnThrows: input.spawnThrows,
    testHelperProgram: process.execPath,
    testHelperArgs: ["-e", FAKE_HELPER_SCRIPT],
    testAttempts: input.attempts.map((steps: unknown) => JSON.stringify(steps)),
    testReadyDir: readyDirectory,
    testFinder: [{ command: "protontricks-launch", path: "/fake/bin/protontricks-launch" }],
    testTimeScale: input.timeScale,
    testRunIds: Array.from({ length: 64 }, (_value, index) => `attempt-${String(index + 1).padStart(4, "0")}`),
  } as any);
  disposeRoot(folder.root);
  if (response.engine !== "rust") throw new Error("native patch protocol did not report engine: rust");
  const result = JSON.parse(response.resultJson) as any;
  const runsRoot = path.join(appData, "nativePatchRuns");
  const remaining: Record<string, unknown> = {};
  if (fs.existsSync(runsRoot)) {
    for (const name of fs.readdirSync(runsRoot).sort()) {
      const directory = path.join(runsRoot, name);
      if (fs.statSync(directory).isDirectory()) remaining[name] = { removed: false, files: snapshotFolder(directory) };
    }
  }
  const roots = [{ variants: folder.variants, label: "<PLAN>" }, { variants: root.variants, label: "<TMP>" }];
  const runFolders = { ...(result.removed ?? {}), ...remaining };
  const sortedFolders = Object.fromEntries(Object.entries(runFolders).sort(([a], [b]) => a.localeCompare(b)));
  const output = {
    result: result.result ?? null,
    spawns: result.spawns ?? [],
    attemptCallbacks: result.attemptCallbacks ?? 0,
    skipped: result.skipped ?? [],
    runFolders: sortedFolders,
  };
  const normalized = labelPaths(output, roots);
  disposeRoot(root.root);
  return { engine: "rust", result: normalized };
};
