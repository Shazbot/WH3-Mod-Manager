import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as nodePath from "node:path";
import { performance } from "node:perf_hooks";
import { afterEach, expect, it, vi } from "vitest";

import { scanGameLogErrorCount } from "../src/gameLogErrorCounts";
import { GameLogTail } from "../src/gameLogTail";
import { getNativeBinding } from "../src/native/loader";
import { gameLogsNative } from "../src/utility/gameLogsNative";
import type { GameLogInfo } from "../src/utility/gameLogTypes";

const shouldBenchmark = process.env.WHMM_GAMELOG_BENCH === "1";
let directory: string | undefined;
let rawSamplesPath: string | undefined;

afterEach(async () => {
  if (directory) await fs.rm(directory, { recursive: true, force: true });
  directory = undefined;
  vi.restoreAllMocks();
});

const pollNow = (tail: GameLogTail) => (tail as unknown as { poll: () => Promise<void> }).poll();

const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 0 ? (sorted[middle - 1] + sorted[middle]) / 2 : sorted[middle];
};

const time = async (operation: () => Promise<unknown>) => {
  const start = performance.now();
  await operation();
  return performance.now() - start;
};

it.skipIf(!shouldBenchmark || !getNativeBinding())(
  "benchmarks paired Game Log TS and Rust integration paths",
  async () => {
    directory = await fs.mkdtemp(nodePath.join(os.tmpdir(), "whmm-game-log-bench-"));
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    const targetBytes = 4 * 1024 * 1024;
    const lines: string[] = [];
    let inputBytes = 0;
    for (let index = 0; inputBytes < targetBytes; index += 1) {
      const line =
        index % 200 === 0
          ? `SCRIPT ERROR: failure-${index} at\t${"x".repeat(65)}\n`
          : `routine line-${index}\t${"y".repeat(75)}\n`;
      lines.push(line);
      inputBytes += Buffer.byteLength(line, "ascii");
    }
    const initial = Buffer.from(lines.join(""), "ascii");
    await fs.writeFile(file, initial);
    const stat = await fs.stat(file);
    const log: GameLogInfo = {
      name: nodePath.basename(file),
      path: file,
      size: stat.size,
      mtimeMs: stat.mtimeMs,
      isScriptLog: false,
    };

    const rustCommands = gameLogsNative.commands();
    expect(rustCommands).toBeDefined();
    const commandMode = vi.spyOn(gameLogsNative, "commands");
    const setMode = (mode: "typescript" | "rust") =>
      commandMode.mockReturnValue(mode === "rust" ? rustCommands : undefined);
    const times = {
      initialOpen: { typescript: [] as number[], rust: [] as number[] },
      fullCount: { typescript: [] as number[], rust: [] as number[] },
      warmAppend: { typescript: [] as number[], rust: [] as number[] },
      idlePoll: { typescript: [] as number[], rust: [] as number[] },
    };

    // Warm file system and module paths before collecting twelve paired samples.
    for (const mode of ["typescript", "rust"] as const) {
      setMode(mode);
      const tail = new GameLogTail(file, { intervalMs: 60_000, onAppend: () => undefined });
      await tail.open();
      tail.close();
      await scanGameLogErrorCount(log, undefined);
    }

    for (let iteration = 0; iteration < 12; iteration += 1) {
      const order = iteration % 2 === 0 ? (["typescript", "rust"] as const) : (["rust", "typescript"] as const);
      for (const mode of order) {
        setMode(mode);
        const tail = new GameLogTail(file, { intervalMs: 60_000, onAppend: () => undefined });
        times.initialOpen[mode].push(await time(async () => tail.open()));
        tail.close();
      }
      for (const mode of order) {
        setMode(mode);
        times.fullCount[mode].push(await time(() => scanGameLogErrorCount(log, undefined)));
      }
    }

    const appendPath = nodePath.join(directory, "append.txt");
    await fs.copyFile(file, appendPath);
    const appendTails = {} as Record<"typescript" | "rust", GameLogTail>;
    const appendEvents = { typescript: [] as string[], rust: [] as string[] };
    for (const mode of ["typescript", "rust"] as const) {
      setMode(mode);
      appendTails[mode] = new GameLogTail(appendPath, {
        intervalMs: 60_000,
        onAppend: (added) => appendEvents[mode].push(...added),
      });
      await appendTails[mode].open();
    }
    const appendLine = `routine append\t${"z".repeat(70)}`;
    const appended = Buffer.from(`${appendLine}\n`.repeat(100), "ascii");
    for (let iteration = 0; iteration < 12; iteration += 1) {
      await fs.appendFile(appendPath, appended);
      const order = iteration % 2 === 0 ? (["typescript", "rust"] as const) : (["rust", "typescript"] as const);
      for (const mode of order) {
        setMode(mode);
        const previousLines = appendEvents[mode].length;
        times.warmAppend[mode].push(await time(() => pollNow(appendTails[mode])));
        expect(appendEvents[mode].slice(previousLines)).toEqual(Array.from({ length: 100 }, () => appendLine));
      }
    }
    appendTails.typescript.close();
    appendTails.rust.close();

    const idleTails = {} as Record<"typescript" | "rust", GameLogTail>;
    for (const mode of ["typescript", "rust"] as const) {
      setMode(mode);
      idleTails[mode] = new GameLogTail(appendPath, { intervalMs: 60_000, onAppend: () => undefined });
      await idleTails[mode].open();
    }
    for (let iteration = 0; iteration < 12; iteration += 1) {
      const order = iteration % 2 === 0 ? (["typescript", "rust"] as const) : (["rust", "typescript"] as const);
      for (const mode of order) {
        setMode(mode);
        times.idlePoll[mode].push(
          await time(async () => {
            for (let poll = 0; poll < 50; poll += 1) await pollNow(idleTails[mode]);
          }),
        );
      }
    }
    idleTails.typescript.close();
    idleTails.rust.close();

    const summary = Object.fromEntries(
      Object.entries(times).map(([name, modes]) => [
        name,
        Object.fromEntries(
          Object.entries(modes).map(([mode, samples]) => [mode, { medianMs: median(samples), samplesMs: samples }]),
        ),
      ]),
    );
    const report = {
      addon: process.env.WHMM_NATIVE_PATH ?? "native/whmm-node-pkg current Windows release addon",
      fileBytes: initial.byteLength,
      lineCount: lines.length,
      warmAppendBytes: appended.byteLength,
      idlePollsPerSample: 50,
      pairCount: 12,
      summary,
    };
    rawSamplesPath = nodePath.join(os.tmpdir(), `whmm-game-log-benchmark-${Date.now()}.json`);
    await fs.writeFile(rawSamplesPath, JSON.stringify(report, null, 2));
    console.log(`Game Log benchmark raw samples: ${rawSamplesPath}`);
    console.log(JSON.stringify({ fileBytes: report.fileBytes, summary }, null, 2));
    expect(rawSamplesPath).toBeDefined();
  },
);
