import * as fs from "fs";
import * as os from "os";
import * as nodePath from "path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { GameLogTail } from "../src/gameLogTail";

const directories: string[] = [];
const tails: GameLogTail[] = [];

afterEach(async () => {
  tails.splice(0).forEach((tail) => tail.close());
  await Promise.all(
    directories.splice(0).map((directory) => fs.promises.rm(directory, { recursive: true, force: true })),
  );
  vi.restoreAllMocks();
});

const pollNow = (tail: GameLogTail) => (tail as unknown as { poll: () => Promise<void> }).poll();

describe("game log tail", () => {
  it("does not start polling if the tail closes during its initial read", async () => {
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

  it("keeps split UTF-8 bytes until a complete line can be decoded", async () => {
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-utf8-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    const appended: string[][] = [];
    const tail = new GameLogTail(file, {
      intervalMs: 60_000,
      onAppend: (lines) => appended.push(lines),
    });
    tails.push(tail);

    const encodedLine = Buffer.from("value €\n", "utf8");
    const euroStart = encodedLine.indexOf(0xe2);
    await fs.promises.writeFile(file, encodedLine.subarray(0, euroStart + 1));
    expect(await tail.open()).toEqual([]);

    await fs.promises.appendFile(file, encodedLine.subarray(euroStart + 1));
    await pollNow(tail);
    expect(appended).toEqual([["value €"]]);
  });

  it("strips a UTF-8 BOM and preserves blank complete lines", async () => {
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-bom-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    await fs.promises.writeFile(file, Buffer.concat([Buffer.from([0xef, 0xbb, 0xbf]), Buffer.from("first\n\n")]));

    const tail = new GameLogTail(file, { intervalMs: 60_000, onAppend: vi.fn() });
    tails.push(tail);
    expect(await tail.open()).toEqual(["first", ""]);
  });

  it("falls back to latin1 for a complete line with invalid UTF-8", async () => {
    const directory = await fs.promises.mkdtemp(nodePath.join(os.tmpdir(), "whmm-log-tail-latin1-"));
    directories.push(directory);
    const file = nodePath.join(directory, "script_log_010126_1200.txt");
    await fs.promises.writeFile(file, Buffer.from([0x63, 0x61, 0x66, 0xe9, 0x0a]));

    const tail = new GameLogTail(file, { intervalMs: 60_000, onAppend: vi.fn() });
    tails.push(tail);
    expect(await tail.open()).toEqual(["café"]);
  });

  it("emits complete lines, carries partial ones, and resends after truncation", async () => {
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
