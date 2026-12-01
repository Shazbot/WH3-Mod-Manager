import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { createBackendCommands } from "../src/backend/client";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { compress } from "../src/native/zstd";
import { readPackIndex, rewritePackFromIndex, writeRawPack } from "../src/packCore/packFile";
import type { DBField, DBVersion } from "../src/packFileTypes";
import { resolveCompatPackPaths } from "./helpers/compatPacks";

const game = "wh3";
const binding = getNativeBinding();
const env = process.env;
const dbEntry = "db\\staging_test_tables\\rows";
const brokenEntry = "db\\staging_test_tables\\broken";
const locEntry = "text\\db\\staging.loc";
const originalTextEntry = "script\\staging.lua";
const removedEntry = "text\\remove.txt";
const addedEntry = "misc\\new.bin";

const field = (name: string, field_type: DBField["field_type"], is_key = false): DBField => ({
  name,
  field_type,
  is_key,
  default_value: "",
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const dbSchema: DBVersion = {
  version: 0,
  fields: [
    field("key", "StringU8", true),
    field("exact", "I64"),
    field("wide", "StringU16"),
    field("count", "I32"),
    field("optional", "OptionalStringU8"),
  ],
};

const stringCell = (value: string, encoding: "utf8" | "utf16le") => {
  const text = Buffer.from(value, encoding);
  const length = Buffer.alloc(2);
  length.writeUInt16LE(encoding === "utf8" ? text.length : value.length);
  return Buffer.concat([length, text]);
};

const dbBytes = (count: number, key = "row-é", exactValue = 9_007_199_254_740_993n) => {
  const exact = Buffer.alloc(8);
  exact.writeBigInt64LE(exactValue);
  const quantity = Buffer.alloc(4);
  quantity.writeInt32LE(count);
  return Buffer.concat([
    Buffer.from([1, 1, 0, 0, 0]),
    stringCell(key, "utf8"),
    exact,
    stringCell("wide\uD800text", "utf16le"),
    quantity,
    Buffer.from([7]),
  ]);
};

const locBytes = (text: string) =>
  Buffer.concat([
    Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0, 1, 0, 0, 0]),
    stringCell("key", "utf16le"),
    stringCell(text, "utf16le"),
    Buffer.from([0]),
  ]);

const withPack = async (run: (fixture: Awaited<ReturnType<typeof makeFixture>>) => Promise<void>) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-pack-staging-"));
  const backend = createNativeBackend(
    () => undefined,
    () => undefined,
  );
  try {
    await run(await makeFixture(dir, backend));
  } finally {
    backend.releaseMemory?.();
    await fs.rm(dir, { recursive: true, force: true });
  }
};

const makeFixture = async (dir: string, backend: ReturnType<typeof createNativeBackend>) => {
  const commands = createBackendCommands((name, args, requestId) => backend.command(name, args, requestId ?? null));
  const source = path.join(dir, "source.pack");
  const schemaPath = path.join(dir, "schema_wh3.json.zst");
  await fs.writeFile(
    schemaPath,
    Buffer.from(
      await compress(
        Buffer.from(
          JSON.stringify({
            definitions: { staging_test_tables: [dbSchema] },
          }),
        ),
      ),
    ),
  );
  const original = dbBytes(1);
  const broken = original.subarray(0, -2);
  await writeRawPack(
    source,
    [
      { name: dbEntry, buffer: original },
      { name: brokenEntry, buffer: broken },
      { name: locEntry, buffer: locBytes("original") },
      { name: originalTextEntry, buffer: Buffer.from("first\r\nsecond\r\n") },
      { name: removedEntry, buffer: Buffer.from("remove me") },
    ],
    {
      game,
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: ["dependency.pack"],
    },
  );
  const read = (pack: string, fileName: string) =>
    commands.packReadFile({ path: pack, game, fileName, wantBytes: true, wantText: false });
  const view = async (name: string) => {
    const result = await commands.packView({
      path: source,
      game,
      schemaPath,
      selector: { kind: "file", fileName: name },
      getLocs: name.endsWith(".loc"),
    });
    const table = result?.packedFiles[name];
    if (!table) throw new Error("Missing test entry " + name);
    return table;
  };
  return { commands, dir, source, schemaPath, broken, read, view };
};

describe.skipIf(!binding)("Rust pack staging and save", () => {
  it("preserves untouched cells and malformed files while publishing the edited pack", () =>
    withPack(async ({ commands, dir, source, schemaPath, broken, read, view }) => {
      const edited = await view(dbEntry);
      expect(edited.schemaFields[2].fields[0].val).toBe("wide\uD800text");
      edited.schemaFields[3].fields[0].val = 7;
      edited.schemaFields[3].resolvedKeyValue = "7";
      const loc = await view(locEntry);
      loc.schemaFields[1].fields[0].val = "edited";
      loc.schemaFields[1].resolvedKeyValue = "edited";
      const addedBytes = Buffer.from([42, 0, 127, 255]);
      const staged = await commands.packStage({
        path: source,
        game,
        schemaPath,
        operations: [
          { kind: "upsertDb", ...edited },
          { kind: "upsertLoc", name: loc.name, schemaFields: loc.schemaFields, tableSchema: loc.tableSchema },
          { kind: "upsertBytes", name: addedEntry, bytesBase64: addedBytes.toString("base64") },
          { kind: "delete", name: removedEntry.toUpperCase().replaceAll("\\", "/") },
        ],
      });
      expect(staged.upserts.map(({ name }) => name)).toEqual([dbEntry, locEntry, addedEntry]);
      expect((await read(source, dbEntry)).bytesBase64).toBe(dbBytes(7).toString("base64"));
      expect((await read(source, removedEntry)).found).toBe(false);
      const rows = await commands.packRowsForSave({
        path: source,
        game,
        schemaPath,
        tables: ["staging_test_tables"],
        includeLocs: true,
      });
      expect(rows.rowsByTable.staging_test_tables).toEqual([
        { key: "row-é", exact: "9007199254740992", wide: "wide\uD800text", count: "7", optional: "7" },
      ]);
      expect(rows.rowsByTable.__loc__).toMatchObject([{ key: "key", text: "edited" }]);
      expect(rows.fileNames).not.toContain(removedEntry);

      const brokenView = await view(brokenEntry);
      expect(brokenView.readOnly).toBe(true);
      delete brokenView.readOnly;
      await expect(
        commands.packStage({
          path: source,
          game,
          schemaPath,
          operations: [
            { kind: "delete", name: originalTextEntry },
            { kind: "upsertDb", ...brokenView },
          ],
        }),
      ).rejects.toThrow();
      expect(await commands.packStaging({ path: source })).toEqual(staged);
      await commands.packInvalidate({ path: source });
      expect(await commands.packStaging({ path: source })).toEqual(staged);
      await expect(commands.packSave({ path: source, game, destination: source })).rejects.toMatchObject({
        code: "PACK_TARGET_EXISTS",
      });
      expect(await commands.packStaging({ path: source })).toEqual(staged);

      const expected = path.join(dir, "expected.pack");
      await rewritePackFromIndex(
        expected,
        readPackIndex(source, { game }),
        [
          { name: dbEntry, buffer: dbBytes(7) },
          { name: addedEntry, buffer: addedBytes },
          { name: locEntry, buffer: locBytes("edited") },
        ],
        { replaceDuplicates: true, removedFileNames: [removedEntry] },
      );
      expect(await commands.packSave({ path: source, game })).toMatchObject({
        savedPath: source,
        replacedOriginal: true,
      });
      expect(await fs.readFile(source)).toEqual(await fs.readFile(expected));
      expect((await read(source, brokenEntry)).bytesBase64).toBe(broken.toString("base64"));
      expect(await commands.packStaging({ path: source })).toEqual({ upserts: [], deleted: [] });
    }));

  it("clears text edits on a normalized revert and copies an untouched pack byte-for-byte", () =>
    withPack(async ({ commands, dir, source, read }) => {
      await commands.packStage({
        path: source,
        game,
        operations: [{ kind: "upsertText", name: originalTextEntry, text: "new text" }],
      });
      expect((await read(source, originalTextEntry)).bytesBase64).toBe(Buffer.from("new text").toString("base64"));
      expect(
        await commands.packStage({
          path: source,
          game,
          operations: [{ kind: "upsertText", name: "SCRIPT/STAGING.LUA", text: "first\nsecond\n" }],
        }),
      ).toEqual({ upserts: [], deleted: [] });
      const destination = path.join(dir, "copied.pack");
      await commands.packSave({ path: source, game, destination });
      expect(await fs.readFile(destination)).toEqual(await fs.readFile(source));
      const before = await fs.readFile(source);
      await expect(
        commands.packSave({ path: source, game, destination: source, overwrite: true }),
      ).resolves.toMatchObject({
        savedPath: source,
      });
      expect(await fs.readFile(source)).toEqual(before);
    }));

  it("matches preserved cells to the surviving row after deletion", () =>
    withPack(async ({ commands, source, schemaPath, read, view }) => {
      const remaining = dbBytes(2, "other", 9_007_199_254_740_992n);
      const rows = Buffer.concat([Buffer.from([1, 2, 0, 0, 0]), dbBytes(1).subarray(5), remaining.subarray(5)]);
      await writeRawPack(source, [{ name: dbEntry, buffer: rows }], {
        game,
        byteMask: 3,
        refFileCount: 0,
        headerBuffer: Buffer.from([255, 255, 255, 127]),
        dependencies: [],
      });
      const edited = await view(dbEntry);
      edited.schemaFields = edited.schemaFields.slice(dbSchema.fields.length);
      await commands.packStage({ path: source, game, schemaPath, operations: [{ kind: "upsertDb", ...edited }] });
      expect((await read(source, dbEntry)).bytesBase64).toBe(remaining.toString("base64"));
    }));

  it("keeps staged edits after a failed or declined save and publishes a memory pack with Save As", () =>
    withPack(async ({ commands, dir, source, read }) => {
      const memory = "memory://staging-test";
      const bytesBase64 = Buffer.from("from memory").toString("base64");
      const staged = await commands.packStage({
        path: memory,
        game,
        operations: [{ kind: "upsertBytes", name: addedEntry, bytesBase64 }],
      });
      const before = await fs.readFile(source);
      await expect(commands.packSave({ path: memory, game, destination: source })).rejects.toMatchObject({
        code: "PACK_TARGET_EXISTS",
      });
      expect(await fs.readFile(source)).toEqual(before);
      await expect(
        commands.packSave({ path: memory, game, destination: path.join(dir, "missing", "out.pack") }),
      ).rejects.toThrow();
      expect(await commands.packStaging({ path: memory })).toEqual(staged);
      const destination = path.join(dir, "created.pack");
      expect(await commands.packSave({ path: memory, game, destination })).toMatchObject({
        savedPath: destination,
        replacedOriginal: false,
      });
      expect((await read(destination, addedEntry)).bytesBase64).toBe(bytesBase64);
      expect(await commands.packStaging({ path: memory })).toEqual({ upserts: [], deleted: [] });
    }));

  it("rejects a changed source and lets the caller explicitly discard its staging", () =>
    withPack(async ({ commands, source }) => {
      const staged = await commands.packStage({
        path: source,
        game,
        operations: [{ kind: "upsertText", name: originalTextEntry, text: "pending" }],
      });
      const before = await fs.readFile(source);
      const stamp = await fs.stat(source);
      await fs.utimes(source, stamp.atime, new Date(stamp.mtimeMs + 60_000));
      await expect(commands.packSave({ path: source, game })).rejects.toMatchObject({ code: "PACK_SOURCE_CHANGED" });
      expect(await fs.readFile(source)).toEqual(before);
      expect(await commands.packStaging({ path: source })).toEqual(staged);
      await commands.packDiscard({ path: source });
      expect(await commands.packStaging({ path: source })).toEqual({ upserts: [], deleted: [] });
    }));

  it("publishes only one concurrent Save As when overwrite is disabled", () =>
    withPack(async ({ commands, dir, read }) => {
      const left = "memory://staging-left";
      const right = "memory://staging-right";
      const leftBytes = Buffer.from("left").toString("base64");
      const rightBytes = Buffer.from("right").toString("base64");
      for (const [key, bytesBase64] of [
        [left, leftBytes],
        [right, rightBytes],
      ]) {
        await commands.packStage({
          path: key,
          game,
          operations: [{ kind: "upsertBytes", name: addedEntry, bytesBase64 }],
        });
      }
      const destination = path.join(dir, "winner.pack");
      const results = await Promise.allSettled([
        commands.packSave({ path: left, game, destination }),
        commands.packSave({ path: right, game, destination }),
      ]);
      const leftWon = results[0].status === "fulfilled";
      expect(results.filter((result) => result.status === "fulfilled")).toHaveLength(1);
      expect(results[leftWon ? 1 : 0]).toMatchObject({ status: "rejected", reason: { code: "PACK_TARGET_EXISTS" } });
      expect((await read(destination, addedEntry)).bytesBase64).toBe(leftWon ? leftBytes : rightBytes);
      expect((await commands.packStaging({ path: leftWon ? right : left })).upserts).toHaveLength(1);
    }));

  it.skipIf(env.WHMM_FIDELITY !== "1")("matches a TypeScript Save As over an installed pack", async () => {
    const { modPaths } = resolveCompatPackPaths();
    const candidates = await Promise.all(modPaths.map(async (file) => ({ file, size: (await fs.stat(file)).size })));
    const sample = candidates.filter(({ size }) => size <= 64 * 1024 * 1024).sort((a, b) => b.size - a.size)[0];
    if (!sample) throw new Error("No installed profiling pack under 64 MiB for the Save As parity check");

    await withPack(async ({ commands, dir }) => {
      const { file } = sample;
      const sourceIndex = readPackIndex(file, { game });
      const removed = sourceIndex.entries[0].name;
      const name = "whmm_staging_parity\\added.txt";
      const payload = Buffer.from("staging parity é");
      const actual = path.join(dir, "native-save-as.pack");
      const expected = path.join(dir, "ts-save-as.pack");
      await commands.packStage({
        path: file,
        game,
        operations: [
          { kind: "upsertBytes", name, bytesBase64: payload.toString("base64") },
          { kind: "delete", name: removed },
        ],
      });
      const rustStarted = performance.now();
      await commands.packSave({ path: file, game, destination: actual });
      const rustMs = performance.now() - rustStarted;
      const tsStarted = performance.now();
      await rewritePackFromIndex(expected, sourceIndex, [{ name, buffer: payload }], {
        replaceDuplicates: true,
        removedFileNames: [removed],
      });
      const tsMs = performance.now() - tsStarted;
      expect((await fs.readFile(actual)).equals(await fs.readFile(expected))).toBe(true);
      console.info(
        "Save As matched TypeScript for %s (%d entries, %s MiB). TypeScript %d ms, Rust %d ms.",
        path.basename(file),
        sourceIndex.entries.length,
        (sample.size / 1024 ** 2).toFixed(1),
        Math.round(tsMs),
        Math.round(rustMs),
      );
    });
  });
});
