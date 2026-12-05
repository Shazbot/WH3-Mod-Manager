import type { ChildProcess, SpawnOptions } from "node:child_process";
import nodeCrypto from "node:crypto";
import fs from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import path from "node:path";
import { vi } from "vitest";

import { nativePatchUserMessage } from "../../../src/nativePatches/messages";
import {
  launchNativePatchHelper,
  launchNativePatchPlan,
  resolveNativePatchLaunchInvocation,
  writeNativePatchLaunchFiles,
  type NativePatchLaunchFiles,
  type NativePatchLaunchInvocation,
} from "../../../src/nativePatches/launch";
import type { NativePatchLaunchPlan } from "../../../src/nativePatches/planner";
import { disposeRoot, createTempRoot } from "./build";
import {
  RustEngineMarkerError,
  defaultRustNativePatchCommands,
  runNativePatchPlanner,
  type RunOptions,
} from "./engine";
import { resolveBytes, sha256Hex } from "./bytes";
import { protocolHooks } from "./protocolHooks";
import type {
  EngineName,
  HelperEnsureInput,
  HelperInput,
  HelperInvocationInput,
  HelperLifecycleInput,
  HelperObservation,
  HelperPlanFilesInput,
  HelperPlanSpec,
  HelperStep,
  MessagesInput,
  PlannerInput,
} from "./types";

/**
 * Every random or time spot of the helper protocol (S8-0 step 2), all pinned from the test and none needing a `src/`
 * change: `crypto.randomUUID` (a new run id per attempt in `launchNativePatchPlan`) returns `attempt-0001`, `attempt-0002`, ...;
 * `Date.now` and `setTimeout` (the 200 ms poll, the 120 s activation, 15 s release and 12 s cancel windows) run `timeScale`
 * times faster, so the real waits stay short while the virtual durations and their order are those of the source.
 * Helper statuses carry no pid or time. `process.platform` is read by the planner and by `toHelperPath` through the
 * `platform` argument only.
 */
export const PROTOCOL_NONDETERMINISM = ["crypto.randomUUID", "Date.now", "setTimeout"] as const;

const spawnedPids: number[] = [];

const SCRIPT = `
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

const unwine = (value: string) => (value.startsWith("Z:") ? value.slice(2) : value);

const argValue = (args: readonly string[], flag: string) => {
  const index = args.indexOf(flag);
  return index >= 0 ? unwine(args[index + 1]) : undefined;
};

interface SpawnRecord {
  index: number;
  command: string;
  args: string[];
  cwd?: string;
  detached?: boolean;
  stdio?: unknown;
  windowsHide?: boolean;
}

/** The fake helper: a Node process that plays the scripted statuses of the attempt it was spawned for. */
const createFakeSpawn = (
  attempts: HelperStep[][],
  records: SpawnRecord[],
  fixedPaths: (NativePatchLaunchFiles & { runId: string }) | undefined,
  gate: StartGate,
) => {
  return (command: string, args: readonly string[], options: SpawnOptions): ChildProcess => {
    const index = records.length;
    records.push({
      index,
      command,
      args: [...args],
      cwd: typeof options.cwd === "string" ? options.cwd : undefined,
      detached: options.detached,
      stdio: options.stdio,
      windowsHide: options.windowsHide,
    });
    const steps = attempts[Math.min(index, attempts.length - 1)] ?? [];
    let paths: Record<string, string>;
    let runId: string;
    if (fixedPaths) {
      paths = {
        status: fixedPaths.statusPath,
        release: fixedPaths.releasePath,
        cancel: fixedPaths.cancelPath,
        decision: fixedPaths.decisionPath,
      };
      runId = fixedPaths.runId;
    } else {
      const planPath = argValue(args, "--plan")!;
      runId = (JSON.parse(fs.readFileSync(planPath, "utf8")) as { runId: string }).runId;
      paths = {
        status: argValue(args, "--status")!,
        release: argValue(args, "--release")!,
        cancel: argValue(args, "--cancel")!,
        decision: argValue(args, "--decision")!,
      };
    }
    const real = protocolHooks.realSpawn!;
    const ready = gate.readyPath(index);
    const child = real(process.execPath, ["-e", SCRIPT, JSON.stringify({ runId, paths, steps, ready })], {
      ...options,
      cwd: options.cwd ?? undefined,
    });
    if (child.pid) spawnedPids.push(child.pid);
    gate.waitReady(ready);
    return child;
  };
};

/**
 * The flake fix (S8-2). The scaled windows (15 s release, 12 s cancel acknowledgement) last well under a second of real
 * time, and a Node child needs far longer than that to start when the machine is loaded (parallel test files). So the
 * virtual clock stands still from the spawn of a fake helper until the script reports (a ready file outside the run
 * folders): what a fixture pins is the order and the virtual length of the waits, not how fast a process starts.
 */
interface StartGate {
  readyPath: (index: number) => string;
  waitReady: (path: string) => void;
}

const installStubs = (timeScale: number, readyDirectory: string) => {
  const restore: Array<() => void> = [];
  const originalNow = Date.now.bind(Date);
  const realSetTimeout = globalThis.setTimeout;
  const t0 = originalNow();
  let pausedMs = 0;
  const nowSpy = vi.spyOn(Date, "now").mockImplementation(() => t0 + (originalNow() - t0 - pausedMs) * timeScale);
  restore.push(() => nowSpy.mockRestore());
  const timeoutSpy = vi
    .spyOn(globalThis, "setTimeout")
    .mockImplementation(((handler: () => void, delay?: number, ...rest: unknown[]) =>
      (realSetTimeout as unknown as (...a: unknown[]) => unknown)(
        handler,
        (delay ?? 0) / timeScale,
        ...rest,
      )) as typeof setTimeout);
  restore.push(() => timeoutSpy.mockRestore());
  const originalUuid = nodeCrypto.randomUUID;
  let counter = 0;
  (nodeCrypto as { randomUUID: unknown }).randomUUID = () => `attempt-${String(++counter).padStart(4, "0")}`;
  syncBuiltinESMExports();
  restore.push(() => {
    (nodeCrypto as { randomUUID: unknown }).randomUUID = originalUuid;
    syncBuiltinESMExports();
  });
  const gate: StartGate = {
    readyPath: (index) => path.join(readyDirectory, `ready-${index}`),
    waitReady: (ready) => {
      const startedAt = originalNow();
      const pause = new Int32Array(new SharedArrayBuffer(4));
      while (!fs.existsSync(ready) && originalNow() - startedAt < 15_000) Atomics.wait(pause, 0, 0, 2);
      pausedMs += originalNow() - startedAt;
    },
  };
  return { gate, restore: () => restore.reverse().forEach((fn) => fn()) };
};

/** Every file under `directory`: size, and text for the small protocol files. */
const snapshotFolder = (directory: string): Record<string, { size: number; text?: string }> => {
  const result: Record<string, { size: number; text?: string }> = {};
  const walk = (current: string) => {
    for (const entry of fs.readdirSync(current, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1))) {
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
  walk(directory);
  return result;
};

const labelPaths = (variants: Array<[string[], string]>) => {
  const escape = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const patterns = variants.flatMap(([roots, label]) =>
    roots
      .flatMap((root) => [root, root.replace(/\\/g, "/"), root.replace(/\\/g, "\\\\")])
      .sort((a, b) => b.length - a.length)
      .map((root) => [new RegExp(`${escape(root)}(?:\\\\\\\\|\\\\|/)?`, "gi"), `${label}/`] as const),
  );
  const text = (value: string) =>
    patterns.reduce((current, [pattern, label]) => current.replace(pattern, label), value);
  const deep = <T>(value: T): T => {
    if (typeof value === "string") return text(value) as T;
    if (Array.isArray(value)) return value.map(deep) as T;
    if (value && typeof value === "object") {
      return Object.fromEntries(Object.entries(value as object).map(([key, item]) => [key, deep(item)])) as T;
    }
    return value;
  };
  return { text, deep };
};

const asPlannerInput = (spec: HelperPlanSpec): PlannerInput => ({
  kind: "planner",
  name: "helper-plan",
  description: "",
  covers: [],
  runId: spec.runId,
  ...(spec.target ? { target: spec.target } : {}),
  packs: spec.packs,
  enabled: spec.enabled,
  ...(spec.effective ? { effective: spec.effective } : {}),
});

const buildPlan = async (spec: HelperPlanSpec): Promise<{ plan: NativePatchLaunchPlan; variants: string[] }> => {
  let captured: { plan: NativePatchLaunchPlan | undefined; rootVariants: string[] } | undefined;
  const observation = await runNativePatchPlanner("ts", asPlannerInput(spec), { capture: (raw) => (captured = raw) });
  if (!captured?.plan) {
    throw new Error(
      `the helper protocol fixture's planner input produced no plan: ${JSON.stringify(observation.error ?? observation.outcome)}`,
    );
  }
  return { plan: captured.plan, variants: captured.rootVariants };
};

const corrupt = (plan: NativePatchLaunchPlan, target?: { package: number; block: number }) => {
  if (!target) return;
  const block = plan.packages[target.package].blocks[target.block];
  block.bytesBase64 = Buffer.concat([Buffer.from(block.bytesBase64, "base64"), Buffer.from([1])]).toString("base64");
};

/** One step on the Rust engine: `native_patches_protocol_run` through the adapter, the marker checked. */
type RustCall = (request: Record<string, unknown>) => Promise<any>;

const units = (value: string) => Array.from({ length: value.length }, (_, index) => value.charCodeAt(index));

const toProtocolPlan = (plan: NativePatchLaunchPlan) => ({
  runId: plan.runId,
  targetPath: plan.targetPath,
  targetSha256: plan.targetSha256,
  packages: plan.packages.map((item) => ({
    manifestJson: JSON.stringify(item.manifest),
    sourcePackPath: item.sourcePackPath,
    sourceModName: item.sourceModName,
    blocks: item.blocks.map((block) => ({
      id: block.id,
      size: block.size,
      alignment: block.alignment,
      protection: block.protection,
      bytesBase64: block.bytesBase64,
    })),
  })),
});

const errorOf = (error: unknown) => ({
  class: error instanceof Error ? error.constructor.name : "non-error",
  message: error instanceof Error ? error.message : String(error),
});

const octal = (target: string) => {
  try {
    return (fs.statSync(target).mode & 0o777).toString(8);
  } catch {
    return undefined;
  }
};

const runPlanFiles = async (input: HelperPlanFilesInput, rust?: RustCall) => {
  const { plan, variants } = await buildPlan(input.planner);
  const root = createTempRoot();
  try {
    const appData = path.join(root.root, "app");
    const game = path.join(root.root, "game");
    fs.mkdirSync(appData, { recursive: true });
    fs.mkdirSync(game, { recursive: true });
    const names = labelPaths([
      [variants, "<PLAN>"],
      [root.variants, "<TMP>"],
    ]);
    corrupt(plan, input.corruptBlock);
    const runFolder = path.join(appData, "nativePatchRuns", plan.runId);
    if (input.preexistingRunFolder) fs.mkdirSync(runFolder, { recursive: true });
    let files: NativePatchLaunchFiles | undefined;
    let error: ReturnType<typeof errorOf> | undefined;
    const gameWorkingDirectory = input.gameWorkingDirectory === "<GAME>" ? game : input.gameWorkingDirectory;
    try {
      if (rust) {
        const response = await rust({
          step: "writeFiles",
          plan: toProtocolPlan(plan),
          appDataPath: appData,
          platform: input.platform,
          gameArgumentUnits: input.gameArguments.map(units),
          gameWorkingDirectory,
        });
        if (response.error) error = names.deep(response.error as ReturnType<typeof errorOf>);
        else files = response.files as NativePatchLaunchFiles;
      } else {
        files = writeNativePatchLaunchFiles({
          plan,
          appDataPath: appData,
          platform: input.platform,
          gameArguments: input.gameArguments,
          gameWorkingDirectory,
        });
      }
    } catch (thrown) {
      error = names.deep(errorOf(thrown));
    }
    const planPath = path.join(runFolder, "plan.json");
    const planText = fs.existsSync(planPath) ? fs.readFileSync(planPath, "utf8") : undefined;
    const normalizedText = planText === undefined ? undefined : names.text(planText);
    let planObject: unknown;
    if (normalizedText !== undefined) {
      const parsed = JSON.parse(planText!) as Record<string, any>;
      planObject = names.deep(parsed);
    }
    return {
      error,
      files: files && {
        runDirectory: names.text(files.runDirectory),
        statusPath: names.text(files.statusPath),
        releasePath: names.text(files.releasePath),
        cancelPath: names.text(files.cancelPath),
        decisionPath: names.text(files.decisionPath),
        planPath: names.text(files.planPath),
      },
      runFolderExists: fs.existsSync(runFolder),
      folder: fs.existsSync(runFolder)
        ? Object.fromEntries(
            Object.entries(snapshotFolder(runFolder)).map(([key, value]) => [
              key,
              {
                size: key === "plan.json" ? undefined : value.size,
                sha256: key.endsWith(".bin") ? sha256Hex(fs.readFileSync(path.join(runFolder, key))) : undefined,
              },
            ]),
          )
        : undefined,
      modes: {
        runDirectory: octal(runFolder),
        payloads: octal(path.join(runFolder, "payloads")),
        plan: octal(planPath),
      },
      planJsonText: normalizedText,
      planJsonSha256: normalizedText === undefined ? undefined : sha256Hex(normalizedText),
      planJsonBytes: normalizedText === undefined ? undefined : Buffer.byteLength(normalizedText, "utf8"),
      planKeyOrder: planObject && typeof planObject === "object" ? Object.keys(planObject as object) : undefined,
      plan: planObject,
    };
  } finally {
    disposeRoot(root.root);
  }
};

const runInvocation = async (input: HelperInvocationInput, rust?: RustCall) => {
  const root = createTempRoot();
  const finderCalls: string[] = [];
  const probeCalls: unknown[] = [];
  try {
    const appData = path.join(root.root, "app");
    fs.mkdirSync(appData, { recursive: true });
    const source = path.join(root.root, "source", "WH3NativePatchHelper.exe");
    if (input.helperSource === "present") {
      fs.mkdirSync(path.dirname(source), { recursive: true });
      fs.writeFileSync(source, "fake helper bytes");
    }
    const runDirectory = path.join(appData, "nativePatchRuns", "run-x");
    const planFiles: NativePatchLaunchFiles = {
      runDirectory,
      planPath: path.join(runDirectory, "plan.json"),
      statusPath: path.join(runDirectory, "status.json"),
      releasePath: path.join(runDirectory, "release.signal"),
      cancelPath: path.join(runDirectory, "cancel.signal"),
      decisionPath: path.join(runDirectory, "decision.json"),
    };
    protocolHooks.findExecutable = (command) => {
      finderCalls.push(command);
      return input.finder[command] ?? undefined;
    };
    protocolHooks.execFileSync = (file, args, options) => {
      probeCalls.push({ file, args: [...args], options });
      if (input.flatpakProbe === "throws") throw new Error("flatpak: not installed");
      return Buffer.alloc(0);
    };
    const names = labelPaths([[root.variants, "<TMP>"]]);
    let result: unknown;
    if (rust) {
      const response = await rust({
        step: "resolveInvocation",
        appDataPath: appData,
        helperResourcePath: source,
        runDirectory,
        platform: input.platform,
        steamId: input.steamId,
        testFinder: Object.entries(input.finder).map(([command, found]) => ({ command, path: found ?? undefined })),
        testFlatpakProbe: input.flatpakProbe,
      });
      for (const command of response.finderCalls as string[]) finderCalls.push(command);
      for (const call of response.probeCalls as Array<{ file: string; args: string[] }>) {
        probeCalls.push({ file: call.file, args: call.args, options: { stdio: "ignore", timeout: 3000 } });
      }
      return { result: names.deep(response.result), finderCalls, probeCalls };
    }
    try {
      const invocation = resolveNativePatchLaunchInvocation({
        appDataPath: appData,
        helperResourcePath: source,
        planFiles,
        platform: input.platform as NodeJS.Platform,
        steamId: input.steamId,
      });
      result = names.deep(invocation);
    } catch (thrown) {
      result = { error: names.deep(errorOf(thrown)) };
    }
    return { result, finderCalls, probeCalls };
  } finally {
    protocolHooks.findExecutable = undefined;
    protocolHooks.execFileSync = undefined;
    disposeRoot(root.root);
  }
};

const runEnsure = async (input: HelperEnsureInput, rust?: RustCall) => {
  const root = createTempRoot();
  try {
    const appData = path.join(root.root, "app");
    const sourceDirectory = path.join(root.root, "source");
    fs.mkdirSync(sourceDirectory, { recursive: true });
    const source = path.join(sourceDirectory, "WH3NativePatchHelper.exe");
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
    const runDirectory = path.join(appData, "nativePatchRuns", "run-x");
    const planFiles: NativePatchLaunchFiles = {
      runDirectory,
      planPath: path.join(runDirectory, "plan.json"),
      statusPath: path.join(runDirectory, "status.json"),
      releasePath: path.join(runDirectory, "release.signal"),
      cancelPath: path.join(runDirectory, "cancel.signal"),
      decisionPath: path.join(runDirectory, "decision.json"),
    };
    const names = labelPaths([[root.variants, "<TMP>"]]);
    let result: Record<string, unknown>;
    try {
      let helperPath: string;
      if (rust) {
        const response = await rust({ step: "ensureHelper", appDataPath: appData, helperResourcePath: source });
        if (response.error) throw new Error(response.error.message as string);
        helperPath = response.helperPath as string;
      } else {
        helperPath = resolveNativePatchLaunchInvocation({
          appDataPath: appData,
          helperResourcePath: source,
          planFiles,
          platform: "win32",
          steamId: "1142710",
        }).helperPath;
      }
      const isFile = fs.existsSync(target) && fs.statSync(target).isFile();
      result = {
        helperPath: names.text(helperPath),
        copySha256: isFile ? sha256Hex(fs.readFileSync(target)) : undefined,
        mtimeUnchanged:
          input.existing === "none" ? undefined : isFile && fs.statSync(target).mtimeMs === oldTime.getTime(),
      };
    } catch (thrown) {
      result = { error: names.deep(errorOf(thrown)) };
    }
    return { ...result, expectedSourceSha256: input.source === "present" ? sha256Hex("helper bytes v2") : undefined };
  } finally {
    disposeRoot(root.root);
  }
};

const runLifecycle = async (input: HelperLifecycleInput, rust?: RustCall) => {
  const { plan, variants } = await buildPlan(input.planner);
  corrupt(plan, input.corruptBlock);
  const root = createTempRoot();
  const records: SpawnRecord[] = [];
  const snapshots: Record<string, { removed: boolean; files: Record<string, { size: number; text?: string }> }> = {};
  const skipped: unknown[] = [];
  const attemptsSeen: unknown[] = [];
  const appData = path.join(root.root, "app");
  const game = path.join(root.root, "game");
  fs.mkdirSync(appData, { recursive: true });
  fs.mkdirSync(game, { recursive: true });
  const runsRoot = path.join(appData, "nativePatchRuns");
  const names = labelPaths([
    [variants, "<PLAN>"],
    [root.variants, "<TMP>"],
  ]);
  const source = path.join(root.root, "source", "WH3NativePatchHelper.exe");
  if (!input.helperMissing) {
    fs.mkdirSync(path.dirname(source), { recursive: true });
    fs.writeFileSync(source, "fake helper bytes");
  }
  const readyDirectory = path.join(root.root, "ready");
  fs.mkdirSync(readyDirectory, { recursive: true });
  const stubs = rust ? undefined : installStubs(input.timeScale, readyDirectory);
  const originalRm = fs.rmSync;
  if (!rust) {
    fs.rmSync = ((target: fs.PathLike, options?: fs.RmOptions) => {
      const folder = String(target);
      if (path.dirname(folder).toLowerCase() === runsRoot.toLowerCase() && fs.existsSync(folder)) {
        snapshots[path.basename(folder)] = { removed: true, files: snapshotFolder(folder) };
      }
      return originalRm(target, options);
    }) as typeof fs.rmSync;
    syncBuiltinESMExports();
    protocolHooks.findExecutable = (command) =>
      command === "protontricks-launch" ? "/fake/bin/protontricks-launch" : undefined;
  }
  let result: unknown;
  try {
    if (rust) {
      const response = await rust({
        step: input.driver === "plan" ? "launchPlan" : "launchHelper",
        plan: toProtocolPlan(plan),
        appDataPath: appData,
        platform: input.driver === "plan" ? input.platform : "win32",
        steamId: "1142710",
        gameArgumentUnits: input.driver === "plan" ? [units("launch.txt")] : [],
        gameWorkingDirectory: game,
        helperResourcePath: source,
        testLauncher: input.launcher ?? "windows",
        testTimeoutMs: input.timeoutMs,
        testSpawnThrows: input.spawnThrows,
        testHelperProgram: process.execPath,
        testHelperArgs: ["-e", SCRIPT],
        testAttempts: input.attempts.map((steps) => JSON.stringify(steps)),
        testReadyDir: readyDirectory,
        testFinder: [{ command: "protontricks-launch", path: "/fake/bin/protontricks-launch" }],
        testTimeScale: input.timeScale,
        testRunIds: Array.from({ length: 64 }, (_, index) => `attempt-${String(index + 1).padStart(4, "0")}`),
      });
      result = response.result;
      records.push(...(response.spawns as SpawnRecord[]));
      attemptsSeen.length = response.attemptCallbacks as number;
      skipped.push(...(response.skipped as unknown[]));
      Object.assign(snapshots, response.removed as typeof snapshots);
    } else if (input.driver === "plan") {
      protocolHooks.spawn = createFakeSpawn(input.attempts, records, undefined, stubs!.gate);
      const outcome = await launchNativePatchPlan({
        plan,
        appDataPath: appData,
        platform: input.platform,
        steamId: "1142710",
        gameArguments: ["launch.txt"],
        gameWorkingDirectory: game,
        onSkippedPackage: (notice) => skipped.push(JSON.parse(JSON.stringify(notice))),
        onAttempt: (invocation) => attemptsSeen.push({ launcher: invocation.launcher }),
        ...({ helperResourcePath: source } as object),
      });
      result = outcome;
    } else {
      const files = writeNativePatchLaunchFiles({
        plan,
        appDataPath: appData,
        platform: "win32",
        gameArguments: [],
        gameWorkingDirectory: game,
      });
      const fake = createFakeSpawn(input.attempts, records, { ...files, runId: plan.runId }, stubs!.gate);
      const invocation: NativePatchLaunchInvocation = {
        command: "fake-helper",
        args: ["--fake"],
        helperPath: "fake-helper",
        launcher: input.launcher ?? "windows",
      };
      const outcome = await launchNativePatchHelper({
        invocation,
        planFiles: files,
        runId: plan.runId,
        cwd: game,
        timeoutMs: input.timeoutMs,
        spawnProcess: ((command: string, args: string[], options: SpawnOptions) => {
          if (input.spawnThrows) throw new Error("spawn EACCES");
          return fake(command, args, options);
        }) as never,
      });
      result = outcome;
    }
  } catch (thrown) {
    result = { threw: errorOf(thrown) };
  } finally {
    protocolHooks.spawn = undefined;
    protocolHooks.findExecutable = undefined;
    fs.rmSync = originalRm;
    syncBuiltinESMExports();
    stubs?.restore();
    for (const pid of spawnedPids.splice(0)) {
      try {
        process.kill(pid);
      } catch {
        // already gone
      }
    }
  }
  const remaining: typeof snapshots = {};
  if (fs.existsSync(runsRoot)) {
    for (const entry of fs.readdirSync(runsRoot))
      remaining[entry] = { removed: false, files: snapshotFolder(path.join(runsRoot, entry)) };
  }
  const folders = { ...snapshots, ...remaining };
  const sortedFolders = Object.fromEntries(Object.entries(folders).sort(([a], [b]) => (a < b ? -1 : 1)));
  const data = {
    result: names.deep(JSON.parse(JSON.stringify(result ?? null))),
    spawns: names.deep(records),
    attemptCallbacks: attemptsSeen.length,
    skipped: names.deep(skipped),
    runFolders: names.deep(sortedFolders),
  };
  disposeRoot(root.root);
  return data;
};

const skipNoticeText = (notice: MessagesInput["skipNotices"][number]) =>
  `Native patch '${notice.packageId}' from '${notice.sourceModName || notice.sourcePackPath || "unknown mod"}' was skipped: ${notice.message}`;

const runMessages = async (input: MessagesInput, rust?: RustCall) => {
  // The user message text is `nativePatchUserMessage`; the skip line itself is the caller's own template string.
  const warnNotices = input.skipNotices.filter((notice) => notice.policy === "warn");
  let userMessages: string[];
  let warnMessages: string[];
  if (rust) {
    const response = await rust({
      step: "messages",
      messageCases: [
        ...input.userMessages,
        ...warnNotices.map((notice) => ({ outcome: "skipped", packages: [notice] })),
      ],
    });
    const all = response.messages as string[];
    userMessages = all.slice(0, input.userMessages.length);
    warnMessages = all.slice(input.userMessages.length);
  } else {
    userMessages = input.userMessages.map((item) => nativePatchUserMessage(item.packages, item.outcome));
    warnMessages = warnNotices.map((notice) => nativePatchUserMessage([notice], "skipped"));
  }
  let warnIndex = 0;
  return {
    userMessages,
    skipNotices: input.skipNotices.map((notice) => ({
      text: skipNoticeText(notice),
      // reportNativePatchSkip: warn shows a toast with the user message and logs; silent only logs.
      userMessage: notice.policy === "warn" ? warnMessages[warnIndex++] : null,
      channel: notice.policy === "warn" ? "reportGameLaunchError" : "console.log",
    })),
  };
};

/**
 * Runs a step 2 fixture through one engine. `"ts"` drives today's `launch.ts` with the scripted fake helper; `"rust"` makes
 * the same preparations (plan, temp folders) and runs each protocol step through `native_patches_protocol_run`.
 */
export const runNativePatchHelperProtocol = async (
  engine: EngineName,
  input: HelperInput,
  options: Pick<RunOptions, "rustCommands"> = {},
): Promise<HelperObservation> => {
  const call =
    engine === "rust"
      ? (options.rustCommands ?? defaultRustNativePatchCommands).native_patches_helper_protocol
      : undefined;
  if (engine === "rust" && !call) throw new Error("rust native patch helper protocol not available yet (S8-2)");
  const rust: RustCall | undefined = call
    ? async (request) => {
        const response = await call(request);
        if (response.engine !== "rust") throw new RustEngineMarkerError();
        return response.result;
      }
    : undefined;
  let result: unknown;
  if (input.kind === "helper-plan-files") result = await runPlanFiles(input, rust);
  else if (input.kind === "helper-invocation") result = await runInvocation(input, rust);
  else if (input.kind === "helper-ensure") result = await runEnsure(input, rust);
  else if (input.kind === "helper-lifecycle") result = await runLifecycle(input, rust);
  else result = await runMessages(input, rust);
  return { engine, result: JSON.parse(JSON.stringify(result)) };
};

export { resolveBytes };
