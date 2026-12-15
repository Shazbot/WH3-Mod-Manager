// Tables the reader cannot decode (a field type the DB codec does not support, such as OptionalStringU16 or the object
// type SequenceU32, or a file version no schema version matches) must never be re-serialised from a partial parse: the rows that were read would be written back as
// a table with missing rows. The paths covered are the ones a flow's Save Changes node takes.
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../../src/appData";
import { executeNodeAction } from "../../src/nodeExecutor";
import { getPacksTableData, isUndecodableDBTable, readPack, writePack } from "../../src/packFileSerializer";
import { DBNameToDBVersions } from "../../src/schema";
import { parseEditedCellValue } from "../../src/utility/dbRowCells";
import { findUnsupportedFieldType } from "../../src/packCore/dbCodec";
import type { DBVersion, NewPackedFile, Pack, PackedFile } from "../../src/packFileTypes";
import { writableAppData } from "../helpers/writableAppData";

vi.mock("../../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({ default: false }));

const field = (name: string, field_type: unknown, is_key = false) => ({ name, field_type, is_key });
const sequence = { SequenceU32: { fields: [{ name: "x", field_type: "F32" }] } };
const versions: Record<string, DBVersion[]> = {
  farms_tables: [
    { version: 0, fields: [field("key", "StringU8", true), field("n", "I32"), field("opt", "OptionalStringU16")] },
  ] as DBVersion[],
  sound_events_tables: [{ version: 0, fields: [field("key", "OptionalStringU16")] }] as DBVersion[],
  models_tables: [
    { version: 3, fields: [field("key", "StringU8", true), field("n", "I32"), field("lines", sequence)] },
  ] as DBVersion[],
  // The file is version 2: older than the only schema version, and there is no version 0 to fall back to.
  gap_tables: [{ version: 4, fields: [field("key", "StringU8", true), field("n", "I32")] }] as DBVersion[],
  things_tables: [{ version: 0, fields: [field("key", "StringU8", true), field("n", "I32")] }] as DBVersion[],
};

const header = (version: number, rows: number) => {
  const out = Buffer.alloc(13);
  out.set([0xfc, 0xfd, 0xfe, 0xff]);
  out.writeInt32LE(version, 4);
  out[8] = 1;
  out.writeUInt32LE(rows, 9);
  return out;
};
const s8 = (text: string) => Buffer.concat([Buffer.from(new Uint16Array([text.length]).buffer), Buffer.from(text)]);
const i32 = (value: number) => {
  const out = Buffer.alloc(4);
  out.writeInt32LE(value);
  return out;
};
const opt16 = (text: string) =>
  Buffer.concat([Buffer.from([1]), Buffer.from(new Uint16Array([text.length]).buffer), Buffer.from(text, "utf16le")]);

const unsupported: Record<string, Buffer> = {
  "db\\farms_tables\\data__": Buffer.concat([header(0, 2), s8("a"), i32(5), opt16("t1"), s8("b"), i32(6), opt16("")]),
  "db\\sound_events_tables\\data__": Buffer.concat([header(0, 2), opt16("one"), opt16("two")]),
  "db\\gap_tables\\data__": Buffer.concat([header(2, 2), s8("a"), i32(5), s8("b"), i32(6)]),
  "db\\models_tables\\data__": Buffer.concat([
    header(3, 1),
    s8("m1"),
    i32(7),
    Buffer.from([2, 0, 0, 0, 0, 0, 0x80, 0x3f]),
  ]),
};
const things = () => Buffer.concat([header(0, 1), s8("k"), i32(1)]);

let outputDirectory: string | undefined;
const originalGame = appData.currentGame;
const originalGamePath = appData.gamesToGameFolderPaths.wh3.gamePath;
const originalVersions = Object.fromEntries(Object.keys(versions).map((name) => [name, DBNameToDBVersions.wh3[name]]));

beforeEach(async () => {
  outputDirectory = await mkdtemp(path.join(tmpdir(), "whmm-unsupported-"));
  await mkdir(path.join(outputDirectory, "data"));
  writableAppData().currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3.gamePath = outputDirectory;
  for (const [name, tableVersions] of Object.entries(versions)) DBNameToDBVersions.wh3[name] = tableVersions;
});

afterEach(async () => {
  writableAppData().currentGame = originalGame;
  appData.gamesToGameFolderPaths.wh3.gamePath = originalGamePath;
  for (const [name, tableVersions] of Object.entries(originalVersions)) {
    if (tableVersions) DBNameToDBVersions.wh3[name] = tableVersions;
    else delete DBNameToDBVersions.wh3[name];
  }
  if (outputDirectory) await rm(outputDirectory, { recursive: true, force: true });
  outputDirectory = undefined;
});

const files = (entries: Record<string, Buffer>): NewPackedFile[] =>
  Object.entries(entries).map(([name, buffer]) => ({ name, buffer, file_size: buffer.length }));

/** The raw payload of every entry of a pack, read without parsing any table. */
const rawEntries = async (packPath: string): Promise<Record<string, Buffer>> => {
  const { readPackedFileBuffersFromIndex } = await import("../../src/packFileSerializer");
  const pack = await readPack(packPath, { skipParsingTables: true });
  const buffers = await readPackedFileBuffersFromIndex(
    pack,
    pack.packedFiles.map((file) => file.name),
  );
  return Object.fromEntries(buffers);
};

const saveTable = (table: PackedFile, name: string, packName: string) =>
  executeNodeAction({
    nodeId: "save_1",
    nodeType: "savechanges",
    textValue: "",
    config: { packName, openInWindows: false },
    inputData: {
      type: "TableSelection",
      sourceFiles: [],
      tableCount: 1,
      tables: [{ name, fileName: table.name, sourceFile: {} as Pack, table }],
    },
  });

describe("tables the reader cannot decode", () => {
  it("findUnsupportedFieldType flags the unsupported versions and nothing else", () => {
    expect(findUnsupportedFieldType(versions.things_tables[0])).toBeUndefined();
    expect(findUnsupportedFieldType(versions.farms_tables[0])).toBe("OptionalStringU16");
    expect(findUnsupportedFieldType(versions.models_tables[0])).toContain("SequenceU32");
  });

  it("only tables that were read and could not be decoded count as undecodable", async () => {
    const source = path.join(outputDirectory as string, "source.pack");
    const empty = "db\\things_tables\\empty";
    await writePack(files({ ...unsupported, [empty]: header(0, 0) }), source);
    const pack = await readPack(source);
    const undecodable = pack.packedFiles.filter(isUndecodableDBTable).map((file) => file.name);
    expect(undecodable.sort()).toEqual(Object.keys(unsupported).sort());

    // A table with no rows is still a normal table.
    getPacksTableData([pack], ["db\\things_tables"]);
    expect(pack.packedFiles.find((file) => file.name === empty)?.schemaFields).toEqual([]);

    // Without a read there is no version to judge the file by.
    const unread = await readPack(source, { skipParsingTables: true });
    expect(isUndecodableDBTable(unread.packedFiles.find((file) => file.name.includes("gap_tables"))!)).toBe(false);
  });

  it.each(Object.keys(unsupported))("%s: a flow never re-serialises it with missing rows", async (name) => {
    const source = path.join(outputDirectory as string, "source.pack");
    await writePack(files(unsupported), source);
    const tableName = name.split("\\")[1];
    const pack = await readPack(source, { tablesToRead: [`db\\${tableName}`] });
    getPacksTableData([pack], [`db\\${tableName}`]);
    const table = pack.packedFiles.find((file) => file.name === name) as PackedFile;
    expect(table).toBeDefined();
    // the table the flow sees has no decoded cells
    expect(table.schemaFields ?? []).toHaveLength(0);

    const result = await saveTable(table, `db\\${tableName}`, "flow-out");
    expect(result.success).toBe(true);
    const savedPath = path.join(outputDirectory as string, "data", "flow-out.pack");
    const saved = await rawEntries(savedPath).catch(() => ({}) as Record<string, Buffer>);
    // either nothing was written for it, or what was written is the original table
    expect(Object.keys(saved), "an unsupported table was written").toEqual([]);
    for (const [savedName, buffer] of Object.entries(saved)) {
      expect(
        buffer.equals(unsupported[name]),
        `${savedName} was rewritten: ${buffer.length} bytes (${buffer.toString("hex")}) instead of ${unsupported[name].length}`,
      ).toBe(true);
    }
  });

  it("appending another table to an output pack keeps the unsupported entries byte for byte", async () => {
    const outputPack = path.join(outputDirectory as string, "data", "out.pack");
    await writePack(files({ ...unsupported, "db\\things_tables\\data__": things() }), outputPack);

    const result = await executeNodeAction({
      nodeId: "save_2",
      nodeType: "savechanges",
      textValue: "",
      config: { packName: "out", openInWindows: false },
      inputData: {
        type: "TableSelection",
        sourceFiles: [],
        tableCount: 1,
        tables: [
          {
            name: "db\\things_tables",
            fileName: "db\\things_tables\\other",
            sourceFile: {} as Pack,
            table: {
              name: "db\\things_tables\\other",
              version: 0,
              tableSchema: versions.things_tables[0],
              schemaFields: [
                { name: "key", ...parseEditedCellValue("StringU8", "z") },
                { name: "n", ...parseEditedCellValue("I32", 2) },
              ],
            } as unknown as PackedFile,
          },
        ],
      },
    });
    expect(result.success).toBe(true);
    const saved = await rawEntries(outputPack);
    for (const [name, buffer] of Object.entries(unsupported)) {
      expect(saved[name], `${name} is missing`).toBeDefined();
      expect(
        saved[name].equals(buffer),
        `${name} was rewritten: ${saved[name].length} bytes (${saved[name].toString("hex")}) instead of ${buffer.length}`,
      ).toBe(true);
    }
    expect(Object.keys(saved)).toHaveLength(6);
  });
});
