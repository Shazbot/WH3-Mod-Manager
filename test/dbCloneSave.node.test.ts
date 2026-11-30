import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { createBackendCommands } from "../src/backend/client";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { readPackIndex, rewritePackFromIndex, writeRawPack } from "../src/packCore/packFile";
import { describeDBCloneSaveError } from "../src/utility/dbCloneSave";
import { comparePackedFileNames } from "../src/utility/packFileSorting";
import { resolveCompatPackPaths } from "./helpers/compatPacks";

const game = "wh3";
const tableName = "db\\clone_test_tables\\cloned";
const locName = "text\\db\\cloned.loc";
const locNameWithSuffix = "text\\db\\cloned_.loc";
const tableBytes = Buffer.from([1, 1, 0, 0, 0, 3, 0, 99, 97, 116]);
const locBytes = Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
const files = [
  { name: locName, buffer: locBytes },
  { name: tableName, buffer: tableBytes },
];
const encodeFiles = (entries: typeof files) =>
  entries.map(({ name, buffer }) => ({ name, bytesBase64: buffer.toString("base64") }));
const metadata = {
  game,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
  dependencies: [],
} as const;

const withBackend = async (run: (dir: string, commands: ReturnType<typeof createBackendCommands>) => Promise<void>) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-dbclone-"));
  const backend = createNativeBackend(
    () => undefined,
    () => undefined,
  );
  const commands = createBackendCommands((name, args, requestId) => backend.command(name, args, requestId ?? null));
  try {
    await run(dir, commands);
  } finally {
    backend.releaseMemory?.();
    await fs.rm(dir, { recursive: true, force: true });
  }
};

describe.skipIf(!getNativeBinding())("native DB Clone pack output", () => {
  it("creates a missing destination and replaces the output for a non-append save", () =>
    withBackend(async (dir, commands) => {
      const actual = path.join(dir, "cloned.pack");
      const expected = path.join(dir, "expected.pack");
      await writeRawPack(expected, [files[1], files[0]], metadata);
      const expectedBytes = await fs.readFile(expected);

      await commands.dbCloneWrite({ path: actual, game, append: true, files: encodeFiles(files) });
      expect(await fs.readFile(actual)).toEqual(expectedBytes);
      expect(await commands.packFilesList({ path: actual, game })).toEqual([tableName, locName]);

      await commands.dbCloneWrite({ path: actual, game, append: false, files: encodeFiles([files[1]]) });
      expect(await commands.packFilesList({ path: actual, game })).toEqual([tableName]);
      expect(
        (await commands.packReadFile({ path: actual, game, fileName: tableName, wantBytes: true })).bytesBase64,
      ).toBe(tableBytes.toString("base64"));
      expect((await fs.readdir(dir)).sort()).toEqual(["cloned.pack", "expected.pack"]);
    }));

  it("appends with collision suffixes, preserves original bytes, and leaves viewer edits staged", () =>
    withBackend(async (dir, commands) => {
      const actual = path.join(dir, "cloned.pack");
      const expected = path.join(dir, "expected.pack");
      const oldBytes = Buffer.from("existing payload");
      await writeRawPack(
        actual,
        [tableName, locName, locNameWithSuffix].map((name) => ({ name, buffer: oldBytes })),
        { ...metadata, byteMask: 4, dependencies: ["old_dependency.pack"], trailingBytes: Buffer.alloc(4) },
      );
      const staged = await commands.packStage({
        path: actual,
        game,
        operations: [{ kind: "upsertText", name: "script\\pending.lua", text: "pending" }],
      });
      const added = [
        { name: `${tableName}_`, buffer: tableBytes },
        { name: "text\\db\\cloned__.loc", buffer: locBytes },
      ];
      await rewritePackFromIndex(expected, readPackIndex(actual, { game }), added);

      await commands.dbCloneWrite({ path: actual, game, append: true, files: encodeFiles(files) });
      expect(await fs.readFile(actual)).toEqual(await fs.readFile(expected));
      expect(await commands.packStaging({ path: actual })).toEqual(staged);
      await expect(commands.packSave({ path: actual, game })).rejects.toMatchObject({ code: "PACK_SOURCE_CHANGED" });
    }));

  it("adds a DB version and row count without interpreting the encoded cells", () =>
    withBackend(async (dir, commands) => {
      const target = path.join(dir, "cloned.pack");
      const cells = Buffer.alloc(16);
      cells.writeBigInt64LE(9007199254740993n);
      cells.writeBigInt64LE(-9007199254740993n, 8);
      const dbFile = { name: tableName, version: 12, rowCount: 2, cellsBase64: cells.toString("base64") };
      await commands.dbCloneWrite({
        path: target,
        game,
        append: false,
        dbFiles: [dbFile],
        files: encodeFiles([files[0]]),
      });
      const expected = Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 12, 0, 0, 0, 1, 2, 0, 0, 0]), cells]);
      expect(
        (await commands.packReadFile({ path: target, game, fileName: tableName, wantBytes: true })).bytesBase64,
      ).toBe(expected.toString("base64"));

      const original = await fs.readFile(target);
      await expect(
        commands.dbCloneWrite({
          path: target,
          game,
          append: true,
          dbFiles: [{ ...dbFile, rowCount: 0x80000000 }],
          files: [],
        }),
      ).rejects.toMatchObject({ code: "INVALID_ARGS" });
      expect(await fs.readFile(target)).toEqual(original);
    }));

  it("preserves the target if the writer rejects an incoming entry", () =>
    withBackend(async (dir, commands) => {
      const target = path.join(dir, "cloned.pack");
      await writeRawPack(target, files, metadata);
      const original = await fs.readFile(target);

      await expect(
        commands.dbCloneWrite({
          path: target,
          game,
          append: true,
          files: [{ name: "invalid\0name", bytesBase64: locBytes.toString("base64") }],
        }),
      ).rejects.toThrow();
      expect(await fs.readFile(target)).toEqual(original);
      expect(await fs.readdir(dir)).toEqual(["cloned.pack"]);
    }));

  it.skipIf(process.env.WHMM_FIDELITY !== "1")(
    "matches a TypeScript append onto an installed pack copy",
    { timeout: 20_000 },
    () =>
      withBackend(async (dir, commands) => {
        const { modPaths } = resolveCompatPackPaths();
        const source = modPaths.find((file) => path.basename(file) === "!b_mixer.pack");
        if (!source) throw new Error("!b_mixer.pack is required for DB Clone append parity");
        const actual = path.join(dir, "cloned.pack");
        const expected = path.join(dir, "expected.pack");
        await fs.copyFile(source, actual);
        const original = readPackIndex(source, { game });
        const additions = [...files].sort((a, b) => comparePackedFileNames(a.name, b.name));
        const tsStart = performance.now();
        await rewritePackFromIndex(expected, original, additions);
        const tsMs = performance.now() - tsStart;
        const rustStart = performance.now();
        await commands.dbCloneWrite({ path: actual, game, append: true, files: encodeFiles(files) });
        const rustMs = performance.now() - rustStart;
        const [actualBytes, expectedBytes] = await Promise.all([fs.readFile(actual), fs.readFile(expected)]);
        expect(actualBytes.equals(expectedBytes), "Rust and TypeScript append results differ").toBe(true);
        console.info(
          `DB Clone append matched TypeScript on ${path.basename(source)} (${original.entries.length} original entries). ` +
            `TypeScript ${tsMs.toFixed(1)} ms, Rust ${rustMs.toFixed(1)} ms.`,
        );
      }),
  );
});

it.each(["ENOSPC", "PACK_DISK_FULL"])("turns %s into an actionable DB Clone message", (code) => {
  const error = Object.assign(new Error("write failed"), { code });
  expect(describeDBCloneSaveError(error, "C:\\data\\clone.pack")).toContain("Not enough free disk space");
});
