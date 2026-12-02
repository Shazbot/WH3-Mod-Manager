import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterEach, describe, expect, it } from "vitest";

import {
  buildExtraModLine,
  buildExtraWorkingDirectoryLine,
  buildGameLaunchArguments,
  buildModListText,
  launchGame,
  writeModListFile,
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

type Case = { id: string; text: string };
const CASES: Case[] = [
  { id: "empty", text: buildModListText([], [], "") },
  { id: "mods-only", text: buildModListText([], MODS, "") },
  { id: "full-linux", text: buildModListText(WORKING_DIRECTORIES, MODS, extras("Z:")) },
  { id: "full-windows", text: buildModListText(WORKING_DIRECTORIES, MODS, extras("")) },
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
const produce = (game: string, text: string, kind: "used" | "fallback") => {
  const gamePath = tempDir("whmm-launch-io-");
  if (kind === "fallback") fs.mkdirSync(path.join(gamePath, "used_mods.txt"));
  const name = writeModListFile(gamePath, text, game);
  return { name, bytes: fs.readFileSync(path.join(gamePath, name)) };
};

const ALL = GAMES.flatMap((game) =>
  CASES.flatMap((testCase) =>
    (["used", "fallback"] as const).map((kind) => ({
      id: `${game}-${testCase.id}-${kind}`,
      game,
      kind,
      text: testCase.text,
    })),
  ),
);

describe("mod-list file goldens", () => {
  if (process.env.WHMM_WRITE_LAUNCH_IO_GOLDENS === "1") {
    it("regenerates the goldens", () => {
      fs.mkdirSync(FIXTURE_DIR, { recursive: true });
      const manifest = ALL.map((entry) => {
        const { bytes } = produce(entry.game, entry.text, entry.kind);
        fs.writeFileSync(path.join(FIXTURE_DIR, `${entry.id}.txt`), bytes);
        return { id: entry.id, game: entry.game, kind: entry.kind, sha256: sha(bytes), size: bytes.length };
      });
      fs.writeFileSync(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n");
    });
  }

  it("lists every case in the manifest", () => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as Array<{ id: string }>;
    expect(manifest.map((entry) => entry.id)).toEqual(ALL.map((entry) => entry.id));
  });

  it.each(ALL)("writes $id byte for byte", (entry) => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST_PATH, "utf8")) as Array<{ id: string; sha256: string }>;
    const golden = fs.readFileSync(path.join(FIXTURE_DIR, `${entry.id}.txt`));
    const { name, bytes } = produce(entry.game, entry.text, entry.kind);
    expect(name).toBe(entry.kind === "used" ? "used_mods.txt" : "my_mods.txt");
    expect(bytes.equals(golden)).toBe(true);
    expect(manifest.find((item) => item.id === entry.id)?.sha256).toBe(sha(golden));
  });

  it("encodes Shogun 2 as utf16le without a BOM, its fallback and every other game as utf8", () => {
    const text = CASES[1].text;
    expect(produce("shogun2", text, "used").bytes).toEqual(Buffer.from(text, "utf16le"));
    expect(produce("shogun2", text, "fallback").bytes).toEqual(Buffer.from(text, "utf8"));
    expect(produce("wh3", text, "used").bytes).toEqual(Buffer.from(text, "utf8"));
    expect(produce("wh3", text, "used").bytes.subarray(0, 3)).not.toEqual(Buffer.from([0xef, 0xbb, 0xbf]));
  });

  it("uses plain newlines, no trailing newline and an empty file for an empty list", () => {
    expect(CASES[0].text).toBe("");
    expect(produce("wh3", "", "used").bytes.length).toBe(0);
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
    expect(handler).toContain("buildModListText(");
    expect(handler).toContain("writeModListFile(gamePath, text, appData.currentGame, log)");
    expect(handler).not.toContain("writeFileSync(usedModsPath");
    expect(handler).not.toContain('my_mods.txt";\n');
    expect(handler).not.toContain("extraEnabledMods += `");
    expect(handler.match(/buildExtraWorkingDirectoryLine\(/g)?.length).toBe(3);
    expect(handler.match(/buildExtraModLine\(/g)?.length).toBe(3);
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
