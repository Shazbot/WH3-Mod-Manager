import { createHash } from "node:crypto";
import { mkdir, readdir, readFile, stat, truncate, writeFile } from "node:fs/promises";
import path from "node:path";
import { deflateRawSync } from "node:zlib";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { writeRawPack } from "../src/packCore";
import {
  addFakeUpdate,
  copyPackNative,
  createOverwritePack,
  fakeUpdateModPack,
  findUnreadableOverwriteTarget,
  readPackedFileBuffersFromIndex,
  readPack,
} from "../src/packFileSerializer";
import {
  createEnvironment,
  dbBytes,
  registerSchema,
  restoreEnvironment,
  twoColumnSchema,
  writeTestPack,
  type TestEnvironment,
} from "./helpers/partialFlowFixtures";

vi.mock("../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

let environment: TestEnvironment | undefined;
afterEach(async () => {
  vi.restoreAllMocks();
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

const TARGET = "db\\hdr_tables\\target";
const SECOND = "db\\hdr2_tables\\second";
const NEIGHBOUR = "db\\neighbour_tables\\data";
const BINARY = "text\\blob.bin";
const SCRIPT = "script\\after.lua";
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");
const i32 = (value: number) => {
  const out = Buffer.alloc(4);
  out.writeInt32LE(value);
  return out;
};
// The reader takes the guid's length in two-byte units.
const GUID = "0123456789abcdef0123456789abcdef0123";
const guidMarker = () =>
  Buffer.concat([Buffer.from([0xfd, 0xfe, 0xfc, 0xff]), Buffer.from([GUID.length / 2, 0]), Buffer.from(GUID)]);
const versionMarker = (version: number) => Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff]), i32(version)]);

type Header = { guid: boolean; version: number | undefined; versionFirst?: boolean; flag?: number };
const preambleOf = ({ guid, version, versionFirst, flag = 1 }: Header) => {
  const markers = [...(guid ? [guidMarker()] : []), ...(version === undefined ? [] : [versionMarker(version)])];
  if (versionFirst) markers.reverse();
  return Buffer.concat([...markers, Buffer.from([flag])]);
};
const ROWS: Array<[string, string]> = [
  ["o1", "10"],
  ["o2", "20"],
  ["o3", "30"],
];
const rowBytes = (rows: Array<[string, string]>) => dbBytes(rows).subarray(5);
const tableBytes = (header: Header, rows = ROWS) =>
  Buffer.concat([preambleOf(header), i32(rows.length), rowBytes(rows)]);
const expectedBytes = (header: Header, rows: Array<[string, string]>) => tableBytes(header, rows);

const neighbour = () => tableBytes({ guid: false, version: undefined }, [["n1", "1"]]);
const blob = () => Buffer.from([0, 255, 1, 254, 0xfc, 0xfd, 0xfe, 0xff, 9, 0, 0, 7]);
const script = () => Buffer.from("print('after')\n");

const remove = (table: string, key: string): PackDataOverwrite => ({
  packFilePath: table,
  columnsId: "key",
  columnIndices: [0],
  columnValues: [key],
  operation: "REMOVE",
});
const edit = (table: string, key: string, value: string): PackDataOverwrite => ({
  ...remove(table, key),
  operation: "EDIT",
  overwriteIndex: 1,
  overwriteData: value,
});

type Entry = { name: string; buffer: Buffer };
const schemaVersionFor = (version: number | undefined) => (version ? version : 0);

/** Writes `entries` as a pack, runs the overwrites and returns the output pack's raw entries and file length. */
const run = async (entries: Entry[], overwrites: PackDataOverwrite[], compressed: string[] = []) => {
  environment = await createEnvironment([]);
  const source = path.join(path.dirname(environment.packPath), "src.pack");
  if (compressed.length === 0) await writeTestPack(source, entries);
  else
    await writeRawPack(
      source,
      entries.map((entry) =>
        compressed.includes(entry.name)
          ? {
              name: entry.name,
              is_compressed: true,
              buffer: Buffer.concat([i32(entry.buffer.length), deflateRawSync(entry.buffer)]),
            }
          : { ...entry, is_compressed: false },
      ),
      { game: "wh3", byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
    );
  const output = path.join(environment.directory, "out.pack");
  await createOverwritePack(source, output, overwrites);
  const index = await readPack(output, { skipParsingTables: true });
  const raw = await readPackedFileBuffersFromIndex(
    index,
    index.packedFiles.map((file) => file.name),
  );
  const end = Math.max(...index.packedFiles.map((file) => file.start_pos + file.file_size));
  return { output, index, raw, end, length: (await stat(output)).size };
};
const rowsOf = async (output: string, table: string) => {
  const pack = await readPack(output, { tablesToRead: [table] });
  const file = pack.packedFiles.find((entry) => entry.name === table)!;
  expect(file.parseError).toBeUndefined();
  const cells = (file.schemaFields ?? []).map((field) => String(field.fields[field.fields.length - 1].val));
  const rows: Array<[string, string]> = [];
  for (let i = 0; i < cells.length; i += 2) rows.push([cells[i], cells[i + 1]]);
  return rows;
};
const standardEntries = (target: Buffer): Entry[] => [
  { name: TARGET, buffer: target },
  { name: NEIGHBOUR, buffer: neighbour() },
  { name: BINARY, buffer: blob() },
  { name: SCRIPT, buffer: script() },
];
const expectOthersUntouched = (raw: Map<string, Buffer>, length: number, end: number) => {
  expect(raw.get(NEIGHBOUR)?.equals(neighbour())).toBe(true);
  expect(raw.get(BINARY)?.equals(blob())).toBe(true);
  expect(raw.get(SCRIPT)?.equals(script())).toBe(true);
  expect(length).toBe(end);
};

const versions = [undefined, 0, 3] as const;
const label = (header: Header) =>
  `guid ${header.guid ? "present" : "none"}, version ${header.version === undefined ? "none" : header.version}${
    header.versionFirst ? ", version marker first" : ""
  }${header.flag !== undefined && header.flag !== 1 ? `, flag ${header.flag}` : ""}`;
const headers: Header[] = [
  ...versions.flatMap((version) => [false, true].map((guid) => ({ guid, version }))),
  // The reader accepts either marker order.
  ...([0, 3] as const).map((version) => ({ guid: true, version, versionFirst: true })),
  { guid: false, version: undefined, flag: 0 },
  { guid: false, version: undefined, flag: 7 },
  { guid: true, version: 3, flag: 7 },
];

describe("overwrite packs keep the table's original header", () => {
  it.each(headers.map((header) => [label(header), header] as const))("%s", async (_name, header) => {
    registerSchema("hdr_tables", { ...twoColumnSchema(), version: schemaVersionFor(header.version) });
    const original = tableBytes(header);
    const { output, raw, end, length } = await run(standardEntries(original), [remove(TARGET, "o1")]);
    expect(raw.get(TARGET)?.toString("hex")).toBe(
      expectedBytes(header, [
        ["o2", "20"],
        ["o3", "30"],
      ]).toString("hex"),
    );
    expectOthersUntouched(raw, length, end);
    expect(await rowsOf(output, TARGET)).toEqual([
      ["o2", "20"],
      ["o3", "30"],
    ]);
  });

  it("keeps the header when an EDIT changes a row", async () => {
    const header: Header = { guid: false, version: 0 };
    registerSchema("hdr_tables", { ...twoColumnSchema(), version: 0 });
    const { output, raw, end, length } = await run(standardEntries(tableBytes(header)), [edit(TARGET, "o2", "99")]);
    const rows: Array<[string, string]> = [ROWS[0], ["o2", "99"], ROWS[2]];
    expect(raw.get(TARGET)?.equals(expectedBytes(header, rows))).toBe(true);
    expectOthersUntouched(raw, length, end);
    expect(await rowsOf(output, TARGET)).toEqual(rows);
  });

  it("keeps the header when every row is removed", async () => {
    const header: Header = { guid: false, version: undefined };
    registerSchema("hdr_tables", { ...twoColumnSchema(), version: 0 });
    const { output, raw, end, length } = await run(standardEntries(tableBytes(header)), [
      remove(TARGET, "o1"),
      remove(TARGET, "o2"),
      remove(TARGET, "o3"),
    ]);
    expect(raw.get(TARGET)?.equals(expectedBytes(header, []))).toBe(true);
    expectOthersUntouched(raw, length, end);
    expect(await rowsOf(output, TARGET)).toEqual([]);
  });

  it("rebuilds two tables of one pack, each with its own header", async () => {
    const first: Header = { guid: false, version: undefined };
    const second: Header = { guid: true, version: 3 };
    registerSchema("hdr_tables", { ...twoColumnSchema(), version: 0 });
    registerSchema("hdr2_tables", { ...twoColumnSchema(), version: 3 });
    const entries: Entry[] = [
      { name: TARGET, buffer: tableBytes(first) },
      { name: BINARY, buffer: blob() },
      { name: SECOND, buffer: tableBytes(second) },
      { name: NEIGHBOUR, buffer: neighbour() },
      { name: SCRIPT, buffer: script() },
    ];
    const { output, raw, end, length } = await run(entries, [remove(TARGET, "o1"), edit(SECOND, "o3", "77")]);
    expect(raw.get(TARGET)?.equals(expectedBytes(first, ROWS.slice(1)))).toBe(true);
    expect(raw.get(SECOND)?.equals(expectedBytes(second, [ROWS[0], ROWS[1], ["o3", "77"]]))).toBe(true);
    expectOthersUntouched(raw, length, end);
    expect(await rowsOf(output, SECOND)).toEqual([ROWS[0], ROWS[1], ["o3", "77"]]);
  });

  // Decompression needs the native addon.
  it.skipIf(!getNativeBinding())(
    "reads the header from a compressed table and stores the rebuilt one uncompressed",
    async () => {
      const header: Header = { guid: false, version: undefined };
      registerSchema("hdr_tables", { ...twoColumnSchema(), version: 0 });
      const { output, index, raw, end, length } = await run(
        standardEntries(tableBytes(header)),
        [remove(TARGET, "o1")],
        [TARGET],
      );
      expect(raw.get(TARGET)?.equals(expectedBytes(header, ROWS.slice(1)))).toBe(true);
      expect(index.packedFiles.find((file) => file.name === TARGET)?.is_compressed).toBeFalsy();
      expectOthersUntouched(raw, length, end);
      expect(await rowsOf(output, TARGET)).toEqual(ROWS.slice(1));
    },
  );
});

describe("a rebuilt table without a header", () => {
  it("is refused with its reason, before any write", () => {
    registerSchema("hdr_tables", { ...twoColumnSchema(), version: 0 });
    // The reader always stores the header of a table it parses; a table with a schema but none is not rebuildable.
    const pack = { name: "x.pack", path: "C:\\x.pack", packedFiles: [{ name: TARGET, file_size: 9, start_pos: 0 }] };
    const message = findUnreadableOverwriteTarget(pack as any, [remove(TARGET, "o1")]);
    expect(message).toContain(`'${TARGET}'`);
    expect(message).toContain("its header was not read");
  });
});

describe("addFakeUpdate", () => {
  // With the addon on, no write may reach the Node writer.
  let nodeWrites: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  });
  afterEach(() => {
    if (getNativeBinding()) expect(nodeWrites).not.toHaveBeenCalled();
  });

  it("writes the same bytes as before", async () => {
    vi.spyOn(Math, "random").mockReturnValue(0.5);
    environment = await createEnvironment(standardEntries(tableBytes({ guid: false, version: undefined })));
    const output = path.join(environment.directory, "fake.pack");
    await addFakeUpdate(environment.packPath, output);
    expect(sha(await readFile(output))).toBe("1a7955fb71e0f6a3515ce39499ebb2e6675dad3b6244bcfc09978251a9f809d7");
  });

  it("rejects when the output cannot be written", async () => {
    environment = await createEnvironment(standardEntries(tableBytes({ guid: false, version: undefined })));
    const output = path.join(environment.directory, "missing-folder", "fake.pack");
    // The write error itself reaches the caller; no partial output exists.
    await expect(addFakeUpdate(environment.packPath, output)).rejects.toThrow(/ENOENT/);
  });

  it("rejects when the source is not a readable pack", async () => {
    environment = await createEnvironment([]);
    const source = path.join(environment.directory, "broken.pack");
    await writeFile(source, Buffer.from("not a pack"));
    await expect(addFakeUpdate(source, path.join(environment.directory, "fake.pack"))).rejects.toThrow(
      /Fake update failed/,
    );
  });

  it("rejects an output whose data was cut short", async () => {
    environment = await createEnvironment(standardEntries(tableBytes({ guid: false, version: undefined })));
    const source = path.join(environment.directory, "cut.pack");
    await writeTestPack(source, standardEntries(tableBytes({ guid: false, version: undefined })));
    await truncate(source, (await stat(source)).size - 8);
    await expect(addFakeUpdate(source, path.join(environment.directory, "fake.pack"))).rejects.toThrow(
      /Fake update failed/,
    );
  });
});

describe("fakeUpdateModPack", () => {
  // With the addon on, no write may reach the Node writer.
  let nodeWrites: ReturnType<typeof vi.spyOn>;
  beforeEach(() => {
    nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  });
  afterEach(() => {
    if (getNativeBinding()) expect(nodeWrites).not.toHaveBeenCalled();
  });

  const modFolder = async (entries: Entry[] | undefined, brokenBytes?: Buffer) => {
    environment = await createEnvironment([]);
    const folder = path.join(environment.directory, "mods");
    await mkdir(folder, { recursive: true });
    const modPath = path.join(folder, "mod.pack");
    if (brokenBytes) await writeFile(modPath, brokenBytes);
    else await writeTestPack(modPath, entries!);
    return { folder, modPath };
  };

  it("replaces the mod with a pack that has the extra file and keeps a backup", async () => {
    const entries = standardEntries(tableBytes({ guid: false, version: undefined }));
    const { folder, modPath } = await modFolder(entries);
    const original = await readFile(modPath);
    await fakeUpdateModPack({ name: "mod.pack", path: modPath });
    const pack = await readPack(modPath, { skipParsingTables: true });
    expect(pack.packedFiles.map((file) => file.name)).toContain("whmm_update.txt");
    expect(pack.packedFiles).toHaveLength(entries.length + 1);
    const backups = await readdir(path.join(folder, "whmm_backups"));
    expect(backups).toHaveLength(1);
    expect(await readFile(path.join(folder, "whmm_backups", backups[0]))).toEqual(original);
  });

  it("leaves the mod untouched when the source is not a readable pack", async () => {
    const broken = Buffer.from("definitely not a pack file");
    const { folder, modPath } = await modFolder(undefined, broken);
    await expect(fakeUpdateModPack({ name: "mod.pack", path: modPath })).rejects.toThrow(/Fake update failed/);
    expect(await readFile(modPath)).toEqual(broken);
    const backups = await readdir(path.join(folder, "whmm_backups"));
    expect(backups.some((name) => name.includes("-NEW-"))).toBe(false);
    expect(backups).toHaveLength(1);
  });

  it("leaves the mod untouched when its data is cut short", async () => {
    const { folder, modPath } = await modFolder(standardEntries(tableBytes({ guid: false, version: undefined })));
    await truncate(modPath, (await stat(modPath)).size - 8);
    const original = await readFile(modPath);
    await expect(fakeUpdateModPack({ name: "mod.pack", path: modPath })).rejects.toThrow(/Fake update failed/);
    expect(await readFile(modPath)).toEqual(original);
    expect((await readdir(path.join(folder, "whmm_backups"))).some((name) => name.includes("-NEW-"))).toBe(false);
  });
});
