import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { GameLogTail } from "../src/gameLogTail";
import { getNativeBinding } from "../src/native/loader";
import { gameLogsNative } from "../src/utility/gameLogsNative";

const directories: string[] = [];
const tails: GameLogTail[] = [];
type TailFixtureSet = {
  version: number;
  cases: {
    name: string;
    initialBytes: number[];
    expectedOpenLines: string[];
    appendBytes: number[];
    expectedAppendLines: string[];
  }[];
};

afterEach(async () => {
  tails.splice(0).forEach((tail) => tail.close());
  await Promise.all(
    directories.splice(0).map((directory) => fs.promises.rm(directory, { recursive: true, force: true })),
  );
  vi.restoreAllMocks();
});

/** The timer path of the tail (Node reads, or Rust reads in `gameLogReadTail`), whatever the addon state. */
const useTimerPath = () => {
  const native = gameLogsNative.commands();
  vi.spyOn(gameLogsNative, "commands").mockReturnValue(native && { ...native, gameLogTailStart: undefined });
};

const pollNow = (tail: GameLogTail) => (tail as unknown as { poll: () => Promise<void> }).poll();

describe("game log tail", () => {
  it("does not start polling if the tail closes during its initial read", async () => {
    vi.spyOn(gameLogsNative, "commands").mockReturnValue(undefined);
    let finishStat!: (stats: fs.Stats) => void;
    const statResult = new Promise<fs.Stats>((resolve) => {
      finishStat = resolve;
    });
    const handle = {
      stat: vi.fn(() => statResult),
      read: vi.fn(),
      close: vi.fn(async () => undefined),
    };
    vi.spyOn(fs.promises, "open").mockResolvedValue(handle as never);
    const setInterval = vi.spyOn(globalThis, "setInterval");
    const tail = new GameLogTail("unused.log", { onAppend: vi.fn() });
    tails.push(tail);

    const opening = tail.open();
    await Promise.resolve();
    tail.close();
    finishStat({ size: 0 } as fs.Stats);

    expect(await opening).toEqual([]);
    expect(setInterval).not.toHaveBeenCalled();
    expect(handle.close).toHaveBeenCalledOnce();
  });

  it("matches the shared byte-decoding fixtures", async () => {
    useTimerPath();
    const fixtures = JSON.parse(
      await fs.promises.readFile(new URL("./fixtures/gameLogs/tail.json", import.meta.url), "utf8"),
    ) as TailFixtureSet;
    expect(fixtures.version).toBe(1);

    for (const [index, fixture] of fixtures.cases.entries()) {
      const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), `whmm-log-tail-bytes-${index}-`));
      directories.push(directory);
      const file = nodePath.join(directory, "script_log_010126_1200.txt");
      await fs.promises.writeFile(file, Buffer.from(fixture.initialBytes));

      const appended: string[][] = [];
      const tail = new GameLogTail(file, {
        intervalMs: 60_000,
        onAppend: (lines) => appended.push(lines),
      });
      tails.push(tail);
      expect(await tail.open(), fixture.name).toEqual(fixture.expectedOpenLines);

      if (fixture.appendBytes.length > 0) {
        await fs.promises.appendFile(file, Buffer.from(fixture.appendBytes));
        await pollNow(tail);
      }
      expect(appended.flat(), fixture.name).toEqual(fixture.expectedAppendLines);
    }
  });

  it("emits complete lines, carries partial ones, and resends after truncation", async () => {
    useTimerPath();
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    await fs.promises.writeFile(file, "one\r\ntwo\r\npartial");

    const appended: string[][] = [];
    const resets: string[][] = [];
    const tail = new GameLogTail(file, {
      intervalMs: 60_000,
      onAppend: (lines) => appended.push(lines),
      onReset: (lines) => resets.push(lines),
    });
    tails.push(tail);

    expect(await tail.open()).toEqual(["one", "two"]);

    await fs.promises.appendFile(file, " line\nthree\nfour");
    await pollNow(tail);
    expect(appended.flat()).toEqual(["partial line", "three"]);

    await fs.promises.appendFile(file, "\n");
    await pollNow(tail);
    expect(appended.flat()).toEqual(["partial line", "three", "four"]);

    await fs.promises.writeFile(file, "fresh\n");
    await pollNow(tail);
    expect(resets[0]).toEqual(["fresh"]);
  });

  it("uses size-only checks across same-size replacement, removal, and a larger replacement", async () => {
    useTimerPath();
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-replaced-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    const replacement = nodePath.join(directory, "replacement.txt");
    const appended: string[][] = [];
    const resets: string[][] = [];
    await fs.promises.writeFile(file, "old\n");

    const tail = new GameLogTail(file, {
      intervalMs: 60_000,
      onAppend: (lines) => appended.push(lines),
      onReset: (lines) => resets.push(lines),
    });
    tails.push(tail);
    expect(await tail.open()).toEqual(["old"]);

    await fs.promises.writeFile(replacement, "new\n");
    await fs.promises.rename(replacement, file);
    await pollNow(tail);
    expect(appended).toEqual([]);
    expect(resets).toEqual([]);

    await fs.promises.rm(file);
    await pollNow(tail);
    expect(appended).toEqual([]);
    expect(resets).toEqual([]);

    await fs.promises.writeFile(replacement, "new content\n");
    await fs.promises.rename(replacement, file);
    await pollNow(tail);
    expect(appended).toEqual([["content"]]);
    expect(resets).toEqual([]);
  });
});

describe.skipIf(!getNativeBinding())("game log tail through the Rust command", () => {
  const waitFor = async (condition: () => boolean) => {
    for (let attempt = 0; attempt < 300 && !condition(); attempt += 1) await new Promise((r) => setTimeout(r, 10));
    expect(condition()).toBe(true);
  };

  it("starts the Rust command, sends whole lines, resets on shrink and stops after close", async () => {
    const native = gameLogsNative.commands()!;
    const start = vi.spyOn(native, "gameLogTailStart");
    vi.spyOn(gameLogsNative, "commands").mockReturnValue(native);
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-native-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    await fs.promises.writeFile(file, "one\r\ntwo\r\npartial");
    const appended: string[][] = [];
    const resets: string[][] = [];
    const tail = new GameLogTail(file, {
      intervalMs: 20,
      onAppend: (lines) => appended.push(lines),
      onReset: (lines) => resets.push(lines),
    });
    tails.push(tail);

    expect(await tail.open()).toEqual(["one", "two"]);
    expect(start).toHaveBeenCalledOnce();
    // Only whole lines: the partial one waits for its newline.
    await new Promise((resolve) => setTimeout(resolve, 100));
    expect(appended).toEqual([]);
    await fs.promises.appendFile(file, " line\nthree\nfour");
    await waitFor(() => appended.flat().length >= 2);
    expect(appended.flat()).toEqual(["partial line", "three"]);
    await fs.promises.appendFile(file, "\n");
    await waitFor(() => appended.flat().length >= 3);
    expect(appended.flat()).toEqual(["partial line", "three", "four"]);
    // A shrink re-reads from the start as a reset.
    await fs.promises.writeFile(file, "fresh\n");
    await waitFor(() => resets.length === 1);
    expect(resets[0]).toEqual(["fresh"]);
    expect(appended.flat()).toHaveLength(3);

    await tail.close();
    await fs.promises.appendFile(file, "after close\n");
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(appended.flat()).toHaveLength(3);
    expect(resets).toHaveLength(1);
  });

  it("rejects open with the file error and closes without a command left running", async () => {
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-native-missing-"));
    directories.push(directory);
    const tail = new GameLogTail(nodePath.join(directory, "script_log_missing.txt"), { onAppend: vi.fn() });
    tails.push(tail);
    await expect(tail.open()).rejects.toMatchObject({ code: "ENOENT" });
    await tail.close();
  });
});
