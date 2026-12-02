import { spawn, type ChildProcess } from "node:child_process";
import { mkdtemp, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { writeRawPack } from "../src/packCore";
import { getNativeBinding } from "../src/native/loader";
import { copyPackNative, writeCopyPack } from "../src/packFileSerializer";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * The Rust `writeCopyPack` publishes atomically. A target another process holds without sharing makes the final
 * rename fail, a source held without sharing cannot be read: either way the write rejects with a Node lock code, the
 * held file keeps its bytes and no temp file is left. Windows only; needs the addon (the Node writer writes in place).
 */
const windowsNative = process.platform === "win32" && !!getNativeBinding();
const LOCK_CODES = ["EBUSY", "EPERM", "EACCES"];

const directories: string[] = [];
const children: ChildProcess[] = [];
afterEach(async () => {
  vi.restoreAllMocks();
  for (const child of children.splice(0)) {
    if (child.exitCode !== null || child.signalCode !== null) continue;
    const exited = new Promise<void>((resolve) => child.once("exit", () => resolve()));
    child.kill();
    await exited;
  }
  for (const directory of directories.splice(0)) await rm(directory, { recursive: true, force: true });
});

/** A child process holds `target` open with FileShare.None until afterEach kills it. */
const holdOpenWithoutSharing = async (target: string) => {
  const child = spawn(
    "powershell.exe",
    [
      "-NoProfile",
      "-Command",
      `$ErrorActionPreference='Stop'; $f=[IO.File]::Open($env:WHMM_TEST_LOCK_PATH,'Open','ReadWrite','None'); Write-Output LOCKED; Start-Sleep -Seconds 60`,
    ],
    { stdio: ["ignore", "pipe", "ignore"], env: { ...process.env, WHMM_TEST_LOCK_PATH: target } },
  );
  children.push(child);
  await new Promise<void>((resolve, reject) => {
    child.stdout!.on("data", (chunk: Buffer) => chunk.toString().includes("LOCKED") && resolve());
    child.on("error", reject);
    child.on("exit", () => reject(new Error("lock holder exited early")));
  });
};

const setup = async () => {
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-copy-locked-"));
  directories.push(directory);
  const source = path.join(directory, "source.pack");
  const target = path.join(directory, "target.pack");
  await writeRawPack(
    source,
    [
      { name: "script\\a.lua", buffer: Buffer.from("print('a')") },
      { name: "script\\b.lua", buffer: Buffer.from("print('b')") },
    ],
    { game: "wh3", byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
  );
  await writeFile(target, "OLD TARGET BYTES");
  const added = {
    name: "script\\added.lua",
    file_size: 5,
    start_pos: 0,
    schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from("added") }] }],
  };
  return { directory, source, target, added: [added] as never };
};

describe("writeCopyPack with a locked file", () => {
  it.skipIf(!windowsNative)(
    "rejects with a lock code when the target is held, leaving it and the folder alone",
    async () => {
      const { directory, source, target, added } = await setup();
      const sourceBytes = await readFile(source);
      await holdOpenWithoutSharing(target);
      const calls = vi.fn();
      const original = copyPackNative.commands.bind(copyPackNative);
      vi.spyOn(copyPackNative, "commands").mockImplementation(() => {
        calls();
        return original();
      });
      const error = await writeCopyPack(source, target, added).then(
        () => undefined,
        (reason: unknown) => reason as { code?: string; message: string },
      );
      expect(calls).toHaveBeenCalled();
      expect(error).toBeDefined();
      expect(LOCK_CODES).toContain(error?.code);
      expect((await readdir(directory)).sort()).toEqual(["source.pack", "target.pack"]);
      expect(await readFile(source)).toEqual(sourceBytes);
    },
  );

  it.skipIf(!windowsNative)(
    "rejects with a lock code when the source cannot be read, leaving the target alone",
    async () => {
      const { directory, source, target, added } = await setup();
      // read the index before the lock, as the launch does, so the failure is the native read of the held source
      const { readPack } = await import("../src/packFileSerializer");
      const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true });
      await holdOpenWithoutSharing(source);
      const error = await writeCopyPack(source, target, added, sourceMod).then(
        () => undefined,
        (reason: unknown) => reason as { code?: string; message: string },
      );
      expect(error).toBeDefined();
      expect(LOCK_CODES).toContain(error?.code);
      expect(error?.message).toMatch(/\S/);
      expect(await readFile(target, "utf8")).toBe("OLD TARGET BYTES");
      expect((await readdir(directory)).sort()).toEqual(["source.pack", "target.pack"]);
    },
  );
});
