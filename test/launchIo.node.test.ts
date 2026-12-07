import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { spawn } from "node:child_process";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createMainCommands } from "../src/backend/main";
import { getNativeBinding } from "../src/native/loader";
import { launchIoNative } from "../src/utility/launchIoNative";
import {
  findGameProcessIds,
  isWindowsProcessRunning,
  parseLinuxProcesses,
  parseTasklistFind,
  parseTasklistRunning,
  terminateGameProcess,
} from "../src/utility/gameProcess";

import {
  buildExtraModLine,
  buildExtraWorkingDirectoryLine,
  buildGameLaunchArguments,
  buildModListText,
  launchGame,
  writeModListFile,
  type LaunchModList,
  stageLaunchModdingPacks,
  writeSteamAppIdText,
} from "../src/utility/gameLaunch";

/**
 * Byte goldens for the mod-list files the launch writes (C7 part 1), pinned before the Rust port. Inputs are synthetic.
 * Shogun 2 writes used_mods.txt as utf16le (no BOM) and the my_mods.txt fallback as utf8; that mismatch is today's
 * behaviour, preserved and not endorsed. Regenerate only on purpose: WHMM_WRITE_LAUNCH_IO_GOLDENS=1.
 */
const FIXTURE_DIR = path.join(__dirname, "fixtures", "launchIo");
const MANIFEST_PATH = path.join(FIXTURE_DIR, "manifest.json");
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

const GAMES = [
  "wh3",
  "wh2",
  "threeKingdoms",
  "attila",
  "troy",
  "pharaoh",
  "dynasties",
  "rome2",
  "shogun2",
  "thrones",
] as const;

const WORKING_DIRECTORIES = [
  'add_working_directory "Z:/synthetic/workshop/1234";',
  'add_working_directory "C:\\synthetic\\data folder\\mods";',
];
const MODS = ["!!!first.pack", "Zwölf Mönche ü.pack", "mod with spaces.pack", "日本語.pack"];
const extras = (linuxBit: string) =>
  buildExtraWorkingDirectoryLine(path.posix.join("/synthetic/user data", "tempPacks"), linuxBit) +
  buildExtraModLine("!!!!out.pack") +
  buildExtraWorkingDirectoryLine("/synthetic/overwrites ü", linuxBit) +
  buildExtraModLine("overwrite_one.pack") +
  buildExtraWorkingDirectoryLine("/synthetic/flows", linuxBit) +
  buildExtraModLine("flow_one.pack");

type Case = { id: string; text: string; list: LaunchModList };
const fullCase = (id: string, prefix: string): Case => ({
  id,
  text: buildModListText(WORKING_DIRECTORIES, MODS, extras(prefix)),
  list: {
    workingDirectoryLines: WORKING_DIRECTORIES,
    modNames: MODS,
    extras: [
      { kind: "directory", path: prefix + "/synthetic/user data/tempPacks" },
      { kind: "mod", name: "!!!!out.pack" },
      { kind: "directory", path: prefix + "/synthetic/overwrites ü" },
      { kind: "mod", name: "overwrite_one.pack" },
      { kind: "directory", path: prefix + "/synthetic/flows" },
      { kind: "mod", name: "flow_one.pack" },
    ],
  },
});
const CASES: Case[] = [
  { id: "empty", text: "", list: { workingDirectoryLines: [], modNames: [], extras: [] } },
  {
    id: "mods-only",
    text: buildModListText([], MODS, ""),
    list: { workingDirectoryLines: [], modNames: MODS, extras: [] },
  },
  fullCase("full-linux", "Z:"),
  fullCase("full-windows", ""),
];

let dirs: string[] = [];
const tempDir = (prefix: string) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), prefix));
  dirs.push(dir);
  return dir;
};
afterEach(() => {
  for (const dir of dirs) fs.rmSync(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
  dirs = [];
});

/** Primary write: used_mods.txt in a fresh game folder. Fallback: used_mods.txt is a directory, so its write throws. */
const produce = async (game: string, text: string | LaunchModList, kind: "used" | "fallback") => {
  const gamePath = tempDir("whmm-launch-io-");
  if (kind === "fallback") fs.mkdirSync(path.join(gamePath, "used_mods.txt"));
  const name = await writeModListFile(gamePath, text, game);
  return { name, bytes: fs.readFileSync(path.join(gamePath, name)) };
};

const ALL = GAMES.flatMap((game) =>
  CASES.flatMap((testCase) =>
    (["used", "fallback"] as const).map((kind) => ({
      id: `${game}-${testCase.id}-${kind}`,
      game,
      kind,
      text: testCase.text,
      list: testCase.list,
    })),
  ),
);

describe("launch modding-folder staging", () => {
  it("copies bytes and times in order and stops before replacing a newer data copy", async () => {
    const source = tempDir("whmm-modding-source-");
    const data = tempDir("whmm-modding-data-");
    const accessed = new Date("2020-01-02T03:04:05.321Z");
    const modified = new Date("2020-02-02T03:04:05.654Z");
    const mods = ["first.pack", "blocked.pack", "later.pack"].map((name) => {
      const file = path.join(source, name);
      fs.writeFileSync(file, name);
      fs.utimesSync(file, accessed, modified);
      return { name, path: file, isInModding: true };
    });
    const blockedTarget = path.join(data, mods[1].name);
    fs.writeFileSync(blockedTarget, "newer data");
    expect(await stageLaunchModdingPacks(data, mods)).toEqual(mods[1]);

    const first = path.join(data, mods[0].name);
    const stat = fs.statSync(first);
    expect(stat.atimeMs).toBeCloseTo(accessed.getTime(), 1);
    expect(stat.mtimeMs).toBeCloseTo(modified.getTime(), 1);
    expect(fs.readFileSync(first, "utf8")).toBe(mods[0].name);
    expect(fs.readFileSync(blockedTarget, "utf8")).toBe("newer data");
    expect(fs.existsSync(path.join(data, mods[2].name))).toBe(false);
  });

  it("treats timestamps in the same Node Date millisecond as equal", async () => {
    const source = path.join(tempDir("whmm-modding-source-"), "same.pack");
    const data = tempDir("whmm-modding-data-");
    const target = path.join(data, "same.pack");
    const seconds = 1_600_000_000;
    fs.writeFileSync(source, "source");
    fs.writeFileSync(target, "destination");
    fs.utimesSync(source, seconds, seconds + 0.0001);
    fs.utimesSync(target, seconds, seconds + 0.0002);
    expect(fs.statSync(target).mtime).toEqual(fs.statSync(source).mtime);
    expect(
      await stageLaunchModdingPacks(data, [{ name: "same.pack", path: source, isInModding: true }]),
    ).toBeUndefined();
    expect(fs.readFileSync(target, "utf8")).toBe("source");
  });

  it("ignores mods outside the modding folder", async () => {
    const data = tempDir("whmm-modding-data-");
    expect(
      await stageLaunchModdingPacks(data, [
        { name: "unrelated.pack", path: path.join(data, "does-not-exist.pack"), isInModding: false },
      ]),
    ).toBeUndefined();
    expect(fs.readdirSync(data)).toEqual([]);
  });
});

describe("mod-list file goldens", () => {
  if (process.env.WHMM_WRITE_LAUNCH_IO_GOLDENS === "1") {
    it("regenerates the goldens", async () => {
      fs.mkdirSync(FIXTURE_DIR, { recursive: true });
      const manifest: Array<{ id: string; game: string; kind: string; sha256: string; size: number }> = [];
      for (const entry of ALL) {
        const { bytes } = await produce(entry.game, entry.text, entry.kind);
        fs.writeFileSync(path.join(FIXTURE_DIR, `${entry.id}.txt`), bytes);
        manifest.push({ id: entry.id, game: entry.game, kind: entry.kind, sha256: sha(bytes), size: bytes.length });
      }
      fs.writeFileSync(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n");
    });
  }

  it("lists every case in the manifest", () => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as Array<{ id: string }>;
    expect(manifest.map((entry) => entry.id)).toEqual(ALL.map((entry) => entry.id));
  });

  it.each(ALL)("writes $id byte for byte", async (entry) => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as Array<{ id: string; sha256: string }>;
    const golden = fs.readFileSync(path.join(FIXTURE_DIR, `${entry.id}.txt`));
    const { name, bytes } = await produce(entry.game, entry.list, entry.kind);
    expect(name).toBe(entry.kind === "used" ? "used_mods.txt" : "my_mods.txt");
    expect(bytes.equals(golden)).toBe(true);
    expect(manifest.find((item) => item.id === entry.id)?.sha256).toBe(sha(golden));
  });

  it("encodes Shogun 2 as utf16le without a BOM, its fallback and every other game as utf8", async () => {
    const text = CASES[1].text;
    expect((await produce("shogun2", text, "used")).bytes).toEqual(Buffer.from(text, "utf16le"));
    expect((await produce("shogun2", text, "fallback")).bytes).toEqual(Buffer.from(text, "utf8"));
    expect((await produce("wh3", text, "used")).bytes).toEqual(Buffer.from(text, "utf8"));
    expect((await produce("wh3", text, "used")).bytes.subarray(0, 3)).not.toEqual(Buffer.from([0xef, 0xbb, 0xbf]));
  });

  it("uses plain newlines, no trailing newline and an empty file for an empty list", async () => {
    expect(CASES[0].text).toBe("");
    expect((await produce("wh3", "", "used")).bytes.length).toBe(0);
    expect(CASES[2].text).not.toMatch(/\r|\n$/);
    expect(CASES[2].text.split("\n")[0]).toBe('add_working_directory "Z:/synthetic/workshop/1234";');
    expect(CASES[2].text).toContain(
      '\nadd_working_directory "Z:/synthetic/tempPacks"'.replace(
        "synthetic/tempPacks",
        "synthetic/user data/tempPacks",
      ),
    );
    expect(CASES[3].text).not.toContain('"Z:/synthetic/user data');
  });

  it("is what the startGame handler uses for the mod list and its extra lines", () => {
    const handler = fs.readFileSync(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
    expect(handler).toContain("const modList: LaunchModList = {");
    expect(handler).toContain("writeModListFile(gamePath, modList, appData.currentGame, log)");
    expect(handler).not.toContain("writeFileSync(usedModsPath");
    expect(handler).not.toContain('my_mods.txt";\n');
    expect(handler.match(/extraModListLines\.push\(/g)?.length).toBe(5);
  });
});

describe("launching a harmless program with the real spawn", () => {
  const RECORDER = `
const fs = require("fs");
const out = process.argv[2];
let sid = null, pgrp = null;
try {
  const stat = fs.readFileSync("/proc/self/stat", "utf8");
  const fields = stat.slice(stat.lastIndexOf(")") + 2).split(" ");
  pgrp = Number(fields[2]); sid = Number(fields[3]);
} catch {}
let stdinIsCharDevice = null;
try { stdinIsCharDevice = fs.fstatSync(0).isCharacterDevice(); } catch {}
fs.writeFileSync(out + ".tmp", JSON.stringify({ argv: process.argv.slice(3), cwd: process.cwd(), pid: process.pid, sid, pgrp, stdinIsCharDevice }));
fs.renameSync(out + ".tmp", out);
// Safety net: never outlive the test run if the test is interrupted.
setTimeout(() => process.exit(0), 30000);
setInterval(() => {}, 1000);
`;

  const waitFor = async (check: () => boolean, timeoutMs: number) => {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (check()) return true;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    return false;
  };
  const isAlive = (pid: number) => {
    try {
      process.kill(pid, 0);
      return true;
    } catch {
      return false;
    }
  };

  it("passes the exact arguments and working folder, detached with ignored stdio, and is stopped by its own PID", async () => {
    const root = tempDir("whmm launch ü helper ");
    const scriptPath = path.join(root, "recorder script.cjs");
    const recordPath = path.join(root, "record.json");
    fs.writeFileSync(scriptPath, RECORDER);
    const workDir = path.join(root, "game folder ü");
    fs.mkdirSync(workDir);
    const saveName = "My Save ü ;1";
    const modList = "used mods ü.txt";
    const args = buildGameLaunchArguments(modList, saveName);
    expect(args).toEqual(["game_startup_mode", "campaign_load", saveName, ";", `${modList};`]);

    let pid: number | undefined;
    try {
      const result = await launchGame(
        [{ launcher: "direct", command: process.execPath, args: [scriptPath, recordPath, ...args] }],
        workDir,
        { earlyExitMs: 500 },
      );
      expect(result).toMatchObject({ started: true, launch: { launcher: "direct" } });
      expect(await waitFor(() => fs.existsSync(recordPath), 10_000)).toBe(true);
      const record = JSON.parse(fs.readFileSync(recordPath, "utf8")) as {
        argv: string[];
        cwd: string;
        pid: number;
        sid: number | null;
        pgrp: number | null;
        stdinIsCharDevice: boolean | null;
      };
      pid = record.pid;
      expect(record.argv).toEqual(args);
      expect(fs.realpathSync(record.cwd)).toBe(fs.realpathSync(workDir));
      expect(pid).not.toBe(process.pid);
      expect(isAlive(pid)).toBe(true);
      // stdio "ignore" leaves the child's stdin on the null device.
      expect(record.stdinIsCharDevice).toBe(true);
      // detached: on POSIX the child leads its own session. Windows has no such check here, and surviving the
      // parent's exit is not tested (the test runner is the parent).
      if (process.platform !== "win32") {
        expect(record.sid).toBe(pid);
        expect(record.pgrp).toBe(pid);
      }
    } finally {
      if (pid !== undefined && isAlive(pid)) process.kill(pid);
    }
    if (pid !== undefined) expect(await waitFor(() => !isAlive(pid!), 10_000)).toBe(true);
    // Windows keeps the working folder locked for a moment after the process is gone.
    await new Promise((resolve) => setTimeout(resolve, 500));
  }, 30_000);
});

const native = getNativeBinding() !== undefined;

describe("launch I/O runs in Rust when the addon is loaded (C7 part 1)", () => {
  afterEach(() => vi.restoreAllMocks());

  const spyCommands = () => {
    const real = createMainCommands();
    const calls: string[] = [];
    const wrap =
      <K extends keyof typeof real>(name: K) =>
      (...args: never[]) => {
        calls.push(name);
        return (real[name] as (...a: never[]) => unknown)(...args);
      };
    vi.spyOn(launchIoNative, "commands").mockImplementation(
      () =>
        ({
          launchWriteModList: wrap("launchWriteModList"),
          launchWriteSteamAppid: wrap("launchWriteSteamAppid"),
          launchFindGameProcesses: wrap("launchFindGameProcesses"),
          launchIsWindowsProcessRunning: wrap("launchIsWindowsProcessRunning"),
          launchTerminateGameProcess: wrap("launchTerminateGameProcess"),
        }) as never,
    );
    return calls;
  };

  it.skipIf(!native)("writes both files through the Rust commands", async () => {
    const calls = spyCommands();
    const gamePath = tempDir("whmm-launch-io-native-");
    expect(await writeModListFile(gamePath, 'mod "a.pack";', "wh3")).toBe("used_mods.txt");
    await writeSteamAppIdText(path.join(gamePath, "steam_appid.txt"), "34330");
    expect(calls).toEqual(["launchWriteModList", "launchWriteSteamAppid"]);
    expect(fs.readFileSync(path.join(gamePath, "steam_appid.txt"), "utf8")).toBe("34330");
  });

  it.skipIf(!native)(
    "throws when the fallback write fails, with the OS error code, instead of falling back to Node",
    async () => {
      spyCommands();
      const gamePath = tempDir("whmm-launch-io-fail-");
      fs.mkdirSync(path.join(gamePath, "used_mods.txt"));
      fs.mkdirSync(path.join(gamePath, "my_mods.txt"));
      const error = await writeModListFile(gamePath, "x", "wh3").catch((caught: unknown) => caught);
      expect(error).toBeInstanceOf(Error);
      expect((error as NodeJS.ErrnoException).code).toMatch(/^(EACCES|EISDIR|EPERM|OS_\d+)$/);
    },
  );

  it("logs the fallback like the Node code and reports a steam_appid.txt failure as an error", async () => {
    const gamePath = tempDir("whmm-launch-io-log-");
    fs.mkdirSync(path.join(gamePath, "used_mods.txt"));
    const log = vi.fn();
    expect(await writeModListFile(gamePath, "x", "shogun2", log)).toBe("my_mods.txt");
    expect(log.mock.calls.map((call) => call[0])).toEqual([
      "writing used_mods.txt",
      "failed writing to used_mods.txt, trying to use my_mods.txt",
    ]);
    await expect(
      writeSteamAppIdText(path.join(gamePath, "missing folder", "steam_appid.txt"), "1"),
    ).rejects.toMatchObject({ code: "ENOENT" });
  });

  it("encodes lone surrogates like Node: utf8 gets U+FFFD, utf16le keeps the units", async () => {
    const text = "a\ud800b\udc00\ud83d\ude00";
    const utf8 = (await produce("wh3", text, "used")).bytes;
    expect(utf8).toEqual(Buffer.from([0x61, 0xef, 0xbf, 0xbd, 0x62, 0xef, 0xbf, 0xbd, 0xf0, 0x9f, 0x98, 0x80]));
    expect(utf8).toEqual(Buffer.from(text, "utf8"));
    const utf16 = (await produce("shogun2", text, "used")).bytes;
    expect(utf16).toEqual(Buffer.from([0x61, 0, 0x00, 0xd8, 0x62, 0, 0x00, 0xdc, 0x3d, 0xd8, 0x00, 0xde]));
    expect(utf16).toEqual(Buffer.from(text, "utf16le"));
    const list: LaunchModList = {
      workingDirectoryLines: [""],
      modNames: [text],
      extras: [{ kind: "mod", name: text }],
    };
    const assembled = buildModListText([""], [text], buildExtraModLine(text));
    expect((await produce("shogun2", list, "used")).bytes).toEqual(Buffer.from(assembled, "utf16le"));
    expect((await produce("shogun2", list, "fallback")).bytes).toEqual(Buffer.from(assembled, "utf8"));
  });
});

describe.skipIf(!native)("the Rust process-output parsers equal the Node ones", () => {
  const commands = createMainCommands();
  const NAME = "Warhammer3.exe";
  const PS_SAMPLES: string[] = [
    "",
    "\n",
    "  101   20000 /usr/bin/wine Warhammer3.exe -x\n 102 9000 /x/warhammer3.exe\n103 20000 /y/WARHAMMER3.EXE\r\n",
    "104\t30000\tnothing\n  x 5 6 warhammer3.exe\n105 30000 \n106 30000 a\rwarhammer3.exe\n",
    "107 30000 \u2028 warhammer3.exe\n108 10000 warhammer3.exe\n109 10001 warhammer3.exe",
    "007 0020000 warhammer3.exe\r\r\n8 20000 warhammer3.exe\r",
    "\ufeff9 20000\u00a0\u3000warhammer3.exe\u0085\n10 20000 \u0085warhammer3.exe",
    "11 99999999999999999999999 warhammer3.exe\n12345678901234567890 20000 warhammer3.exe",
    "1 20000 İstanbul WARHAMMER3.exe\n2 20000 WARHAMMER3.EXE",
    "4 20000 warhammer3.exe\n\n\n5 20000 warhammer3.exe\n",
  ];
  const TASKLIST_SAMPLES: string[] = [
    "",
    "INFO: No tasks are running which match the specified criteria.\r\n",
    "Warhammer3.exe                9876 Console                    1    1,234,567 K\r\n",
    "warhammer3.exe                9876 Console                    1    1,234,567 K\r\n",
    "Warhammer3.exe  1 Console  1  9 K\r\nWarhammer3.exe  2 Console  1  9 K\r\n",
    "INFORMATION : aucune tâche en cours d'exécution ne correspond aux critères spécifiés.\r\n",
    "WARHAMMER3.EXE",
    "Warhammer3.ex",
  ];

  it("agree on every sample, including none, one, several and odd spacing", async () => {
    for (const output of PS_SAMPLES) {
      for (const name of [NAME, "warhammer3.exe", "", "x"]) {
        const rust = await commands.launchParseProcessOutput({ kind: "ps", output, processName: name });
        expect(rust.pids, JSON.stringify([output, name])).toEqual(parseLinuxProcesses(output, name));
      }
    }
    for (const output of TASKLIST_SAMPLES) {
      for (const name of [NAME, "warhammer3.exe", "x"]) {
        const find = await commands.launchParseProcessOutput({ kind: "tasklistFind", output, processName: name });
        expect(find.pids, JSON.stringify([output, name])).toEqual(parseTasklistFind(output, name));
        const running = await commands.launchParseProcessOutput({ kind: "tasklistRunning", output, processName: name });
        expect(running.running, JSON.stringify([output, name])).toBe(parseTasklistRunning(output, name));
      }
    }
  });

  it("agree on a generated corpus of ps lines with odd white space and line terminators", async () => {
    let seed = 12345;
    const next = (limit: number) => {
      seed = (seed * 1103515245 + 12345) & 0x7fffffff;
      return seed % limit;
    };
    const gaps = [" ", "  ", "\t", "\u00a0", "\u2028", "\r", "\u0085", "\u200b", "\ufeff", ""];
    const numbers = ["0", "7", "10000", "10001", "20000", "00042", "x", "1e5", "-3", "99999999999999999999"];
    const tails = ["warhammer3.exe", "WARHAMMER3.exe -a", "a\rb warhammer3.exe", "\u2029warhammer3.exe", "other", ""];
    let output = "";
    for (let line = 0; line < 400; line += 1) {
      output += `${gaps[next(10)]}${numbers[next(10)]}${gaps[next(10)]}${numbers[next(10)]}${gaps[next(10)]}${tails[next(6)]}${next(4) === 0 ? "\r\n" : "\n"}`;
    }
    const rust = await commands.launchParseProcessOutput({ kind: "ps", output, processName: NAME });
    expect(rust.pids.length).toBeGreaterThan(0);
    expect(rust.pids).toEqual(parseLinuxProcesses(output, NAME));
  });
});

describe.skipIf(process.platform !== "win32")(
  "process checks against a harmless child with a unique image name",
  () => {
    const waitFor = async (check: () => Promise<boolean> | boolean, timeoutMs: number) => {
      const deadline = Date.now() + timeoutMs;
      while (Date.now() < deadline) {
        if (await check()) return true;
        await new Promise((resolve) => setTimeout(resolve, 100));
      }
      return false;
    };

    it("finds it, reports it running, terminates only it by image name, then finds nothing", async () => {
      // A copy of node.exe under a name nothing else has: tasklist/taskkill match this image name only.
      const root = tempDir("whmm-launch-io-proc-");
      // tasklist cuts the listed image name at 25 characters, so the name stays short.
      const image = `whmm-lio-${Math.random().toString(16).slice(2, 10)}.exe`;
      fs.copyFileSync(process.execPath, path.join(root, image));
      const child = spawn(
        path.join(root, image),
        ["-e", "setInterval(()=>{},1000);setTimeout(()=>process.exit(0),60000)"],
        {
          stdio: "ignore",
        },
      );
      const pid = child.pid!;
      try {
        expect(await waitFor(async () => (await findGameProcessIds(image)).length > 0, 15_000)).toBe(true);
        expect(await findGameProcessIds(image)).toEqual([-1]);
        expect(await isWindowsProcessRunning(image)).toBe(true);
        expect(await isWindowsProcessRunning(`whmm-lio-none-${process.pid}.exe`)).toBe(false);
        await terminateGameProcess(image);
        expect(await waitFor(async () => (await findGameProcessIds(image)).length === 0, 15_000)).toBe(true);
        // nothing left to kill: taskkill exits 128 and the call rejects, like the Node code
        await expect(terminateGameProcess(image)).rejects.toThrow();
      } finally {
        try {
          process.kill(pid);
        } catch {
          // already gone
        }
      }
      await new Promise((resolve) => setTimeout(resolve, 500));
    }, 60_000);

    it("does nothing on a platform without a kill command", async () => {
      await expect(terminateGameProcess("x", "darwin")).resolves.toBeUndefined();
    });
  },
);

describe.skipIf(!native)("starting the game through Rust (C7 part 2)", () => {
  afterEach(() => vi.restoreAllMocks());
  const harmless = (script: string) => ({
    launcher: "direct" as const,
    command: process.execPath,
    args: ["-e", script],
  });
  const spyStart = () => {
    const real = createMainCommands();
    const calls: unknown[] = [];
    vi.spyOn(launchIoNative, "commands").mockImplementation(
      () =>
        ({
          ...real,
          launchStartProcess: (args: Parameters<typeof real.launchStartProcess>[0]) => {
            calls.push(args);
            return real.launchStartProcess(args);
          },
        }) as never,
    );
    return calls;
  };

  it("uses the Rust command, and only a spawn failure moves to the next candidate", async () => {
    const calls = spyStart();
    const cwd = tempDir("whmm-launch-start-");
    const missing = { launcher: "steam" as const, command: path.join(cwd, "no-such-launcher.exe"), args: [] };
    const exit0 = harmless("process.exit(0)");
    expect(await launchGame([missing, exit0], cwd)).toMatchObject({ started: true, launch: { launcher: "direct" } });
    expect(calls).toHaveLength(2);
    // exit 7 before the early-exit time: an error, and the next candidate never runs
    calls.length = 0;
    const result = await launchGame([harmless("process.exit(7)"), exit0], cwd);
    expect(result).toMatchObject({ started: false });
    expect((result as { message: string }).message).toContain("direct: exited with code 7");
    expect(calls).toHaveLength(1);
    // nothing can be started: every failure is listed
    const none = await launchGame([missing, { ...missing, launcher: "flatpak" }], cwd);
    expect((none as { message: string }).message).toMatch(/steam: spawn .*ENOENT; flatpak: spawn .*ENOENT/);
  });

  it("survives the process that started it: launched from a separate Node process that then exits", async () => {
    const root = tempDir("whmm launch survive ü ");
    const recordPath = path.join(root, "record.json");
    const recorder = path.join(root, "recorder.cjs");
    fs.writeFileSync(
      recorder,
      `const fs=require("fs");const out=process.argv[2];
fs.writeFileSync(out+".tmp",JSON.stringify({pid:process.pid,ppid:process.ppid,cwd:process.cwd(),argv:process.argv.slice(3)}));
fs.renameSync(out+".tmp",out);setTimeout(()=>process.exit(0),30000);setInterval(()=>{},1000);`,
    );
    const driver = path.join(root, "driver.cjs");
    fs.writeFileSync(
      driver,
      `const binding=require(process.argv[2]);
const backend=new binding.NativeBackend(()=>{},()=>{});
const units=(t)=>Array.from(t,(c)=>c.charCodeAt(0));
backend.command("launch_start_process",JSON.stringify({command:process.execPath,args:[process.argv[3],process.argv[4],"a b",";"],cwdUnits:units(process.argv[5]),earlyExitMs:500}),null)
 .then((r)=>{console.log(r);process.exit(0);},(e)=>{console.error(String(e));process.exit(3);});`,
    );
    const addon = path.join(process.cwd(), "native", "whmm-node-pkg", "index.cjs");
    let pid: number | undefined;
    try {
      const code = await new Promise<number | null>((resolve) => {
        const driverProcess = spawn(process.execPath, [driver, addon, recorder, recordPath, root], { stdio: "ignore" });
        driverProcess.once("exit", resolve);
      });
      expect(code).toBe(0);
      // the driver has exited; the recorder started by Rust must still be there
      const record = JSON.parse(fs.readFileSync(recordPath, "utf8")) as { pid: number; cwd: string; argv: string[] };
      pid = record.pid;
      expect(record.argv).toEqual(["a b", ";"]);
      expect(fs.realpathSync(record.cwd)).toBe(fs.realpathSync(root));
      await new Promise((resolve) => setTimeout(resolve, 1500));
      expect(() => process.kill(pid!, 0)).not.toThrow();
    } finally {
      if (pid !== undefined) {
        try {
          process.kill(pid);
        } catch {
          // already gone
        }
      }
    }
    await new Promise((resolve) => setTimeout(resolve, 700));
  }, 30_000);
});
