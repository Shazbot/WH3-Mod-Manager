import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { writeRawPack } from "../src/packCore";
import { copyPackNative, createOverwritePack, readPack } from "../src/packFileSerializer";
import { getNativeBinding } from "../src/native/loader";
import { DBNameToDBVersions } from "../src/schema";
import { field } from "./helpers/partialFlowFixtures";
import { writableAppData } from "./helpers/writableAppData";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * An overwrite rule whose target is a `.loc` table (a hand-edited config; the UI offers only `db\` tables).
 * `createOverwritePack` refuses it (a `skipped` reason). Before S11-2 such a write fell back to the Node writer, which
 * put a 4 byte longer size in the index than it wrote, so every entry after the `.loc` was shifted and the pack was
 * corrupt (audit s11/audit.md section 3.3).
 */
const LOC = "text\\db\\overwrite_target.loc";
const T1 = "db\\hdr_tables\\target";
const AFTER = "script\\after.lua";
const AFTER_TEXT = Buffer.from("print('after')\n");
const NEIGHBOUR = "db\\neighbour_tables\\data";

const i32 = (value: number) => {
  const out = Buffer.alloc(4);
  out.writeInt32LE(value);
  return out;
};
const text8 = (value: string) => {
  const length = Buffer.alloc(2);
  length.writeUInt16LE(Buffer.byteLength(value));
  return Buffer.concat([length, Buffer.from(value)]);
};
const text16 = (value: string) => {
  const length = Buffer.alloc(2);
  length.writeUInt16LE(value.length);
  return Buffer.concat([length, Buffer.from(value, "utf16le")]);
};
const tableBytes = (rows: Array<[string, string]>) =>
  Buffer.concat([Buffer.from([1]), i32(rows.length), ...rows.flatMap(([key, val]) => [text8(key), text8(val)])]);
const locBytes = (rows: Array<[string, string]>) =>
  Buffer.concat([
    Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00]),
    i32(1),
    i32(rows.length),
    ...rows.flatMap(([key, value]) => [text16(key), text16(value), Buffer.from([1])]),
  ]);

const originalGame = appData.currentGame;
const registered: Array<{ name: string; original: unknown }> = [];
let directory = "";
/** Neither writer may be reached by a `.loc` rule; with the addon on the Node writer is never reached at all. */
let nodeWrites: ReturnType<typeof vi.spyOn>;
let nativeWrites = 0;
beforeEach(() => {
  nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  nativeWrites = 0;
  const original = copyPackNative.commands.bind(copyPackNative);
  vi.spyOn(copyPackNative, "commands").mockImplementation(() => {
    const commands = original();
    return (
      commands && {
        launchWriteCopyPack: (args, requestId) => {
          nativeWrites += 1;
          return commands.launchWriteCopyPack(args, requestId);
        },
      }
    );
  });
  writableAppData().currentGame = "wh3";
  for (const name of ["hdr_tables", "neighbour_tables"]) {
    registered.push({ name, original: DBNameToDBVersions.wh3[name] });
    DBNameToDBVersions.wh3[name] = [{ version: 0, fields: [field("key"), field("val")] } as never];
  }
  vi.spyOn(console, "log").mockImplementation(() => undefined);
});
afterEach(async () => {
  if (getNativeBinding()) expect(nodeWrites).not.toHaveBeenCalled();
  vi.restoreAllMocks();
  writableAppData().currentGame = originalGame;
  for (const { name, original } of registered.splice(0)) {
    if (original) DBNameToDBVersions.wh3[name] = original as never;
    else delete DBNameToDBVersions.wh3[name];
  }
  if (directory) await rm(directory, { recursive: true, force: true });
  directory = "";
});

/** Source pack: a table, the `.loc`, then entries that follow it in the data section. */
const buildSource = async () => {
  directory = await mkdtemp(path.join(tmpdir(), "whmm-loc-overwrite-"));
  const source = path.join(directory, "source.pack");
  await writeRawPack(
    source,
    [
      { name: T1, buffer: tableBytes([["o1", "10"]]), is_compressed: false },
      {
        name: LOC,
        buffer: locBytes([
          ["k1", "one"],
          ["k2", "two"],
        ]),
        is_compressed: false,
      },
      { name: NEIGHBOUR, buffer: tableBytes([["n1", "1"]]), is_compressed: false },
      { name: AFTER, buffer: AFTER_TEXT, is_compressed: false },
    ],
    { game: "wh3", byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
  );
  return { source, output: path.join(directory, "out.pack") };
};
const locRule = () => ({
  packFilePath: LOC,
  columnsId: "key",
  columnIndices: [0],
  columnValues: ["k1"],
  operation: "REMOVE" as const,
});
/** What a reader can say about the written pack: every entry inside the file, and the entries after the `.loc` intact. */
const inspect = async (output: string) => {
  const bytes = await readFile(output);
  const pack = await readPack(output, { skipParsingTables: true, skipVanillaIndexCache: true });
  const sizes = pack.packedFiles.map((file) => ({ name: file.name, end: file.start_pos + file.file_size }));
  return {
    names: pack.packedFiles.map((file) => file.name).sort(),
    allInside: sizes.every((entry) => entry.end <= bytes.length),
    afterIntact: pack.packedFiles
      .filter((file) => file.name === AFTER)
      .every((file) => bytes.subarray(file.start_pos, file.start_pos + file.file_size).equals(AFTER_TEXT)),
    packedFiles: pack.packedFiles,
    bytes,
  };
};

describe("an overwrite rule that targets a .loc table", () => {
  it("is skipped with a reason and nothing is written", async () => {
    const { source, output } = await buildSource();
    const result = await createOverwritePack(source, output, [locRule()]);
    expect(result.skipped).toHaveLength(1);
    expect(result.skipped[0].table).toBe(LOC);
    expect(result.skipped[0].reason).toBe("localisation (.loc) tables cannot be overwritten");
    // Nothing is left to write for this rule.
    expect(result.written).toBe(false);
    expect(existsSync(output)).toBe(false);
    // The rule never reaches a writer.
    expect(nodeWrites).not.toHaveBeenCalled();
    expect(nativeWrites).toBe(0);
  });

  it("next to a database table: the table is written, the .loc is skipped, nothing is shifted", async () => {
    const { source, output } = await buildSource();
    const dbRule = {
      packFilePath: T1,
      columnsId: "key",
      columnIndices: [0],
      columnValues: ["o1"],
      operation: "REMOVE" as const,
    };
    const result = await createOverwritePack(source, output, [dbRule, locRule()]);
    expect(result.skipped.map((entry) => entry.table)).toEqual([LOC]);
    expect(result.written).toBe(true);
    const written = await inspect(output);
    expect(written.names).toEqual([AFTER, LOC, NEIGHBOUR, T1].sort());
    expect(written.allInside).toBe(true);
    expect(written.afterIntact).toBe(true);
  });

  it("never reaches a writer, and the pack written for a database table next to it reads back in bounds", async () => {
    const { source, output } = await buildSource();
    const original = await inspect(source);
    expect(original.allInside).toBe(true);
    await createOverwritePack(source, output, [locRule()]);
    expect(nodeWrites).not.toHaveBeenCalled();
    expect(nativeWrites).toBe(0);
    const dbRule = {
      packFilePath: NEIGHBOUR,
      columnsId: "key",
      columnIndices: [0],
      columnValues: ["n1"],
      operation: "REMOVE" as const,
    };
    const result = await createOverwritePack(source, output, [locRule(), dbRule]);
    expect(result.written).toBe(true);
    expect(result.skipped.map((entry) => entry.table)).toEqual([LOC]);
    expect(nativeWrites).toBe(getNativeBinding() ? 1 : 0);
    expect(nodeWrites).toHaveBeenCalledTimes(getNativeBinding() ? 0 : 1);
    const written = await inspect(output);
    expect(written.allInside).toBe(true);
    expect(written.afterIntact).toBe(true);
    // The .loc is carried over unchanged.
    const loc = written.packedFiles.find((file) => file.name === LOC)!;
    const before = original.packedFiles.find((file) => file.name === LOC)!;
    expect(written.bytes.subarray(loc.start_pos, loc.start_pos + loc.file_size)).toEqual(
      original.bytes.subarray(before.start_pos, before.start_pos + before.file_size),
    );
  });
});
