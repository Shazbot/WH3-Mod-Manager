import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as nodePath from "node:path";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { bootRustAppState } from "./helpers/rustAppState";

/**
 * The renderer's game log channels (`src/gameLogIpc.ts`) over the Rust game logs
 * (`native/crates/whmm-backend/src/app/game_logs.rs`). The results equal what the TypeScript implementation gave
 * (fixtures `search.json` and `ipc.json`, generated from it before it was deleted). Needs the addon.
 */
vi.setConfig({ testTimeout: 60_000 });

const ipc = vi.hoisted(() => ({
  handlers: new Map<string, (...args: unknown[]) => unknown>(),
  root: "",
}));
vi.mock("electron", () => {
  const stub = (): (() => unknown) =>
    new Proxy(function () {}, {
      get: (_target, key) => (key === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: { getPath: () => ipc.root, getVersion: () => "0.0.0", isPackaged: false, on: () => undefined },
    ipcMain: {
      handle: (name: string, handler: (...args: unknown[]) => unknown) => ipc.handlers.set(name, handler),
      removeHandler: (name: string) => ipc.handlers.delete(name),
      on: () => undefined,
      removeAllListeners: () => undefined,
    },
    BrowserWindow: Object.assign(stub(), { getAllWindows: () => [] }),
  };
});

type Fixture = Record<string, any>;
const readFixture = async (name: string): Promise<Fixture> =>
  JSON.parse(await fs.readFile(new URL(`./fixtures/gameLogs/${name}`, import.meta.url), "utf8")) as Fixture;

const sent: [string, any][] = [];
let closeWindow: (() => void) | undefined;
const mainWindow = {
  isDestroyed: () => false,
  webContents: { isDestroyed: () => false, send: (channel: string, payload: unknown) => sent.push([channel, payload]) },
  once: (_event: string, listener: () => void) => {
    closeWindow = listener;
  },
};
const eventsOf = (channel: string) => sent.filter(([name]) => name === channel).map(([, payload]) => payload);
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
const until = async (what: string, condition: () => boolean | Promise<boolean>) => {
  for (let i = 0; i < 600; i++) {
    if (await condition()) return;
    await sleep(25);
  }
  throw new Error(`timed out waiting for ${what}`);
};

const call = (channel: string, ...args: unknown[]) => {
  const handler = ipc.handlers.get(channel);
  if (!handler) throw new Error(`Missing IPC handler: ${channel}`);
  return handler({ sender: mainWindow.webContents }, ...args) as Promise<any>;
};

const directories: string[] = [];
const makeDirectory = async (tag: string) => {
  const directory = await fs.mkdtemp(nodePath.join(os.tmpdir(), `whmm-gamelog-${tag}-`));
  directories.push(directory);
  return directory;
};
const setMtime = (path: string, mtimeMs: number) => fs.utimes(path, mtimeMs / 1000, mtimeMs / 1000);
/** Rust holds a lone surrogate as U+FFFD; so does the expectation. */
const noLoneSurrogates = <T>(value: T): T =>
  JSON.parse(JSON.stringify(value).replace(/\\ud[89ab][0-9a-f]{2}(?!\\ud[c-f][0-9a-f]{2})/gi, "\\ufffd")) as T;

let userData = "";
const setGame = async (gamePath: string | undefined) => {
  await bootRustAppState({
    userDataDir: userData,
    fields: { currentGame: "wh3", gamesToGameFolderPaths: { wh3: { gamePath: gamePath ?? "" } } },
    mainWindow,
  });
};

const hasAddon = !!getNativeBinding();

describe.skipIf(!hasAddon)("game log channels over Rust", () => {
  beforeAll(async () => {
    userData = await makeDirectory("userdata");
    ipc.root = userData;
    await setGame(undefined);
    const { registerGameLogIpc } = await import("../src/gameLogIpc");
    registerGameLogIpc(mainWindow as never);
  });
  afterAll(async () => {
    closeWindow?.();
    await sleep(100);
    await Promise.all(directories.map((directory) => fs.rm(directory, { recursive: true, force: true })));
  });

  it("registers the five channels", () => {
    for (const channel of ["gameLogList", "gameLogOpen", "gameLogClose", "gameLogStopWatching", "gameLogSearch"])
      expect(ipc.handlers.has(channel), channel).toBe(true);
  });

  it("answers the searches of the frozen TypeScript results", async () => {
    const fixture = noLoneSurrogates(await readFixture("search.json"));
    const byName = (result: any) => ({
      ...result,
      ...(result.matches
        ? { matches: result.matches.map((m: any) => ({ ...m, file: nodePath.basename(m.file) })) }
        : {}),
    });
    const dir = await makeDirectory("search");
    for (const file of fixture.files) {
      const path = nodePath.join(dir, file.name);
      await fs.writeFile(path, Buffer.from(file.base64, "base64"));
      await setMtime(path, file.mtimeMs);
    }
    await setGame(dir);
    for (const item of fixture.cases)
      expect(byName(await call("gameLogSearch", item.request)), item.name).toEqual(item.expected);
    for (const item of fixture.invalid)
      expect(
        await call("gameLogSearch", item.request === "undefined" ? undefined : item.request),
        String(item.request),
      ).toEqual(item.expected);
    expect(byName(await call("gameLogSearch", fixture.looseFlags.request))).toEqual(fixture.looseFlags.expected);

    const total = await makeDirectory("search-total");
    for (const file of fixture.total.files)
      await fs.writeFile(nodePath.join(total, file.name), Buffer.from(file.base64, "base64"));
    await setGame(total);
    expect(byName(await call("gameLogSearch", fixture.total.request))).toEqual(fixture.total.expected);

    await setGame(undefined);
    expect(await call("gameLogSearch", { query: "x" })).toEqual(fixture.noGame);
  });

  it.skipIf(process.platform !== "win32")("validates the log named by the renderer like the TypeScript", async () => {
    const fixture = await readFixture("ipc.json");
    const dir = await makeDirectory("open");
    for (const file of fixture.files) {
      const path = nodePath.join(dir, file.name);
      await fs.mkdir(nodePath.dirname(path), { recursive: true });
      await fs.writeFile(path, file.text);
    }
    for (const changes of Object.values<any[]>(fixture.stepChanges)) {
      for (const change of changes) {
        const path = nodePath.join(dir, change.name);
        if (change.remove) await fs.rm(path);
        else if (change.append) await fs.appendFile(path, change.append);
        else await fs.writeFile(path, change.text);
      }
    }
    await setGame(dir);
    const fill = (text: string) => text.replace("{dir}", dir);
    const drive = dir[0].toLowerCase() + dir.slice(1);
    const nonStrings: Record<string, unknown> = {
      "non-string undefined": undefined,
      "non-string null": null,
      "non-string 5": 5,
      "non-string {}": {},
    };
    for (const item of fixture.open) {
      const path: unknown =
        item.key === "slash"
          ? `${dir.replaceAll("\\", "/")}/script_log_010124_1200.txt`
          : item.key === "parent"
            ? nodePath.join(dir, "..", "script_log_010124_1200.txt")
            : item.key === "lowercase drive letter"
              ? nodePath.join(drive, "script_log_010124_1200.txt")
              : item.key.startsWith("non-string")
                ? nonStrings[item.key]
                : fill(item.path);
      const result = await call("gameLogOpen", path);
      const expected = item.result;
      expect({ success: result.success, error: result.error, lines: result.lines?.length }, item.key).toEqual({
        success: expected.success,
        error: expected.error && fill(expected.error),
        lines: expected.lines?.length,
      });
      await call("gameLogClose");
    }
    await setGame(undefined);
    expect(await call("gameLogOpen", nodePath.join(dir, "script_log_010124_1200.txt"))).toEqual(fixture.noGameOpen);
    expect(await call("gameLogList")).toEqual(fixture.noGameList);
  });

  it("lists the logs, counts their errors in the background and keeps the cache file", async () => {
    const dir = await makeDirectory("list");
    const write = async (name: string, text: string, mtimeMs: number) => {
      await fs.writeFile(nodePath.join(dir, name), text);
      await setMtime(nodePath.join(dir, name), mtimeMs);
    };
    await write("script_log_010124_1200.txt", "SCRIPT ERROR one\nok\n", 1_700_000_010_000);
    await write("lua_mod_log.txt", "lua Error: attempt to index\n", 1_700_000_030_000);
    await setGame(dir);
    sent.length = 0;
    const first = await call("gameLogList");
    expect(first.success).toBe(true);
    expect(first.logs.map((log: { name: string }) => log.name).sort()).toEqual([
      "lua_mod_log.txt",
      "script_log_010124_1200.txt",
    ]);
    expect(first.errorCounts).toEqual({});
    await until("both counts", () => eventsOf("gameLogErrorCounts").length >= 2);
    expect(Object.assign({}, ...eventsOf("gameLogErrorCounts"))).toEqual({
      [nodePath.join(dir, "script_log_010124_1200.txt")]: 1,
      [nodePath.join(dir, "lua_mod_log.txt")]: 1,
    });
    const cacheFile = nodePath.join(userData, "game-log-error-counts.bin");
    await until("the cache file", async () => (await fs.stat(cacheFile).catch(() => undefined))?.isFile() === true);
    await sleep(300);
    sent.length = 0;
    // The second listing already knows the counts.
    const second = await call("gameLogList");
    expect(second.errorCounts).toEqual({
      [nodePath.join(dir, "script_log_010124_1200.txt")]: 1,
      [nodePath.join(dir, "lua_mod_log.txt")]: 1,
    });
    await sleep(300);
    expect(eventsOf("gameLogErrorCounts")).toEqual([]);
    await call("gameLogStopWatching");
  });

  it("follows an open log to the main window, and the newest open wins", async () => {
    const dir = await makeDirectory("tail");
    const first = nodePath.join(dir, "script_log_010124_1200.txt");
    const second = nodePath.join(dir, "script_log_020124_1200.txt");
    await fs.writeFile(first, "one\r\ntwo\npartial");
    await fs.writeFile(second, "other\n");
    await setGame(dir);
    sent.length = 0;
    const older = call("gameLogOpen", first);
    const newer = call("gameLogOpen", second);
    expect(await newer).toEqual({ success: true, lines: ["other"] });
    expect([
      { success: false, error: "Game log open was cancelled." },
      { success: true, lines: ["one", "two"] },
    ]).toContainEqual(await older);
    await fs.appendFile(second, "more\n");
    await until("the appended line", () => eventsOf("gameLogAppend").length > 0);
    expect(eventsOf("gameLogAppend").every((event) => event.path === second)).toBe(true);
    expect(eventsOf("gameLogAppend").at(-1)).toEqual({ path: second, lines: ["more"], isReset: false });
    expect(await call("gameLogClose")).toEqual({ success: true });
    sent.length = 0;
    await fs.appendFile(second, "after close\n");
    await sleep(700);
    expect(eventsOf("gameLogAppend")).toEqual([]);

    // A partial line waits for its newline; a truncation sends the whole file again.
    expect((await call("gameLogOpen", first)).lines).toEqual(["one", "two"]);
    await sleep(600);
    expect(eventsOf("gameLogAppend")).toEqual([]);
    await fs.appendFile(first, " line\n");
    await until("the completed line", () => eventsOf("gameLogAppend").length > 0);
    expect(eventsOf("gameLogAppend")[0]).toEqual({ path: first, lines: ["partial line"], isReset: false });
    await fs.writeFile(first, "new\n");
    await until("the reset", () => eventsOf("gameLogAppend").length > 1);
    expect(eventsOf("gameLogAppend")[1]).toEqual({ path: first, lines: ["new"], isReset: true });
    await call("gameLogClose");
  });

  it("tells the renderer once when the list of logs changes, and stops with the main window and on quit", async () => {
    const dir = await makeDirectory("watch");
    const log = nodePath.join(dir, "script_log_010124_1200.txt");
    await fs.writeFile(log, "x\n");
    await setGame(dir);
    expect((await call("gameLogList")).success).toBe(true);
    await sleep(1500);
    sent.length = 0;
    await fs.writeFile(nodePath.join(dir, "notes.txt"), "not a log");
    await sleep(2500);
    expect(eventsOf("gameLogListChanged")).toEqual([]);
    await fs.writeFile(nodePath.join(dir, "script_log_020124_1200.txt"), "y\n");
    await fs.writeFile(nodePath.join(dir, "script_log_030124_1200.txt"), "z\n");
    await until("the notification", () => eventsOf("gameLogListChanged").length > 0);
    await sleep(1500);
    expect(eventsOf("gameLogListChanged")).toHaveLength(1);

    // The open tail and the watcher end with the main window.
    expect((await call("gameLogOpen", log)).success).toBe(true);
    closeWindow?.();
    await sleep(300);
    sent.length = 0;
    await fs.appendFile(log, "late\n");
    await fs.writeFile(nodePath.join(dir, "script_log_040124_1200.txt"), "w\n");
    await sleep(2500);
    expect(sent.filter(([channel]) => channel.startsWith("gameLog"))).toEqual([]);

    // The quit path never rejects.
    const { stopGameLogWatchers } = await import("../src/gameLogIpc");
    expect((await call("gameLogList")).success).toBe(true);
    await expect(stopGameLogWatchers()).resolves.toBeUndefined();
  });
});
