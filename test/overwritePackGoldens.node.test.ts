import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appData from "../src/appData";
import { writeRawPack } from "../src/packCore";
import type { PackGame } from "../src/packCore";
import { getNativeBinding } from "../src/native/loader";
import { copyPackNative, createOverwritePack, readPack, writeCopyPack } from "../src/packFileSerializer";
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
 * Byte goldens of the fixed TypeScript `createOverwritePack`, `writeCopyPack` and the fake update copy (the launch's data
 * overwrite packs and the fake-update copy). The Rust port must produce these bytes. Inputs are synthetic.
 * Regenerate only on purpose: WHMM_WRITE_OVERWRITE_PACK_GOLDENS=1.
 */
const FIXTURE_DIR = path.join(__dirname, "fixtures", "overwritePack");
const MANIFEST_PATH = path.join(FIXTURE_DIR, "manifest.json");
const sha = (bytes: Buffer) => createHash("sha256").update(bytes).digest("hex");

type TableSpec = {
  kind: "table";
  name: string;
  rows: Array<[string, string]>;
  /** Marker bytes before the flag byte; the table's schema version is `version` (0 without a marker). */
  guid?: boolean;
  version?: number;
  versionFirst?: boolean;
};
type RawSpec = { kind: "raw"; name: string; hex: string; compressed?: boolean };
type EntrySpec = (TableSpec | RawSpec) & { hash?: number };
type OverwriteSpec = { table: string; operation: "REMOVE" | "EDIT"; key: string; value?: string };
type TextSpec = { name: string; text: string; hash?: number };
type CaseInput = {
  id: string;
  mode: "overwrite" | "copy" | "fakeUpdate";
  game: PackGame;
  /** 3, or 0x43 for a source whose index entries carry a filename hash. */
  byteMask: number;
  dependencies?: string[];
  entries: EntrySpec[];
  overwrites?: OverwriteSpec[];
  replaced?: TextSpec[];
  added?: TextSpec[];
  /** The output file is expected not to exist (every targeted table is gone). */
  expectNoFile?: boolean;
};

const T1 = "db\\hdr_tables\\target";
const T2 = "db\\hdr2_tables\\second";
const NEIGHBOUR = "db\\neighbour_tables\\data";
const BLOB = "text\\blob.bin";
const SCRIPT = "script\\after.lua";
const GONE = "db\\hdr_tables\\renamed_away";
const ROWS: Array<[string, string]> = [
  ["o1", "10"],
  ["o2", "20"],
  ["o3", "30"],
];
const table = (name: string, extra: Partial<TableSpec> = {}): TableSpec => ({
  kind: "table",
  name,
  rows: ROWS,
  ...extra,
});
const raw = (name: string, hex: string, compressed = false): RawSpec => ({ kind: "raw", name, hex, compressed });
const BLOB_HEX = "00ff01fefcfdfeff09000007";
const SCRIPT_HEX = Buffer.from("print('after')\n").toString("hex");
const standard = (target: TableSpec = table(T1)): EntrySpec[] => [
  target,
  table(NEIGHBOUR, { rows: [["n1", "1"]] }),
  raw(BLOB, BLOB_HEX),
  raw(SCRIPT, SCRIPT_HEX),
];
const hashed = (entries: EntrySpec[]): EntrySpec[] =>
  entries.map((entry, index) => ({ ...entry, hash: 0xa0b0c0d0 + index * 0x01010101 }));
const remove = (tableName: string, key: string): OverwriteSpec => ({ table: tableName, operation: "REMOVE", key });
const edit = (tableName: string, key: string, value: string): OverwriteSpec => ({
  table: tableName,
  operation: "EDIT",
  key,
  value,
});
const TWO_TABLES: EntrySpec[] = [
  table(T1),
  raw(BLOB, BLOB_HEX),
  table(T2, { guid: true, version: 3 }),
  table(NEIGHBOUR, { rows: [["n1", "1"]] }),
  raw(SCRIPT, SCRIPT_HEX),
];

export const CASES: CaseInput[] = [
  {
    id: "pfh5-remove",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    overwrites: [remove(T1, "o1")],
  },
  {
    id: "pfh5-edit",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    overwrites: [edit(T1, "o2", "99")],
  },
  {
    id: "pfh5-several-operations-one-table",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    overwrites: [edit(T1, "o1", "11"), remove(T1, "o2"), edit(T1, "o3", "33")],
  },
  {
    id: "pfh5-two-tables",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: TWO_TABLES,
    overwrites: [remove(T1, "o1"), edit(T2, "o3", "77")],
  },
  {
    id: "pfh5-compressed-entries",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: [
      table(T1),
      raw(BLOB, BLOB_HEX, true),
      raw(SCRIPT, SCRIPT_HEX, true),
      table(NEIGHBOUR, { rows: [["n1", "1"]] }),
    ],
    overwrites: [remove(T1, "o3")],
  },
  {
    id: "pfh5-guid-and-version-markers",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(table(T1, { guid: true, version: 3, versionFirst: true })),
    overwrites: [remove(T1, "o1")],
  },
  {
    id: "pfh5-empty-table-result",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(table(T1, { version: 0 })),
    overwrites: [remove(T1, "o1"), remove(T1, "o2"), remove(T1, "o3")],
  },
  {
    id: "pfh5-dependency-packs",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    dependencies: ["data.pack", "local_en.pack"],
    entries: standard(),
    overwrites: [remove(T1, "o2")],
  },
  {
    id: "pfh5-filename-hashes",
    mode: "overwrite",
    game: "wh3",
    byteMask: 0x43,
    entries: hashed(standard()),
    overwrites: [remove(T1, "o1")],
  },
  {
    id: "pfh5-partly-missing-table",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    overwrites: [remove(T1, "o1"), remove(GONE, "o1")],
  },
  {
    id: "pfh5-all-tables-missing",
    mode: "overwrite",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    overwrites: [remove(GONE, "o1")],
    expectNoFile: true,
  },
  {
    id: "pfh4-remove",
    mode: "overwrite",
    game: "attila",
    byteMask: 3,
    entries: standard(),
    overwrites: [remove(T1, "o1"), edit(T1, "o3", "33")],
  },
  {
    id: "pfh5-replaced-and-added",
    mode: "copy",
    game: "wh3",
    byteMask: 3,
    entries: standard(),
    replaced: [{ name: SCRIPT, text: "print('replaced')\n" }],
    added: [{ name: "script\\added.lua", text: "print('added')\n" }],
  },
  {
    id: "pfh5-filename-hashes-replaced-and-added",
    mode: "copy",
    game: "wh3",
    byteMask: 0x43,
    entries: hashed(standard()),
    replaced: [{ name: SCRIPT, text: "print('replaced')\n" }],
    added: [{ name: "script\\added.lua", text: "print('added')\n", hash: 0x11223344 }],
  },
  {
    id: "pfh4-replaced-and-added",
    mode: "copy",
    game: "attila",
    byteMask: 3,
    entries: standard(),
    replaced: [{ name: SCRIPT, text: "print('replaced')\n" }],
    added: [{ name: "script\\added.lua", text: "print('added')\n" }],
  },
  {
    id: "pfh4-filename-hashes-replaced-and-added",
    mode: "copy",
    game: "attila",
    byteMask: 0x43,
    entries: hashed(standard()),
    replaced: [{ name: SCRIPT, text: "print('replaced')\n" }],
    added: [{ name: "script\\added.lua", text: "print('added')\n", hash: 0x11223344 }],
  },
  {
    id: "pfh3-replaced-and-added",
    mode: "copy",
    game: "shogun2",
    byteMask: 3,
    entries: standard(),
    replaced: [{ name: SCRIPT, text: "print('replaced')\n" }],
    added: [{ name: "script\\added.lua", text: "print('added')\n" }],
  },
  { id: "pfh5-fake-update", mode: "fakeUpdate", game: "wh3", byteMask: 3, entries: standard() },
  {
    id: "pfh5-fake-update-compressed-dependencies",
    mode: "fakeUpdate",
    game: "wh3",
    byteMask: 3,
    dependencies: ["data.pack"],
    entries: [table(T1), raw(BLOB, BLOB_HEX, true), raw(SCRIPT, SCRIPT_HEX)],
  },
  { id: "pfh4-fake-update", mode: "fakeUpdate", game: "attila", byteMask: 3, entries: standard() },
];

const i32 = (value: number) => {
  const out = Buffer.alloc(4);
  out.writeInt32LE(value);
  return out;
};
const GUID = "0123456789abcdef0123456789abcdef0123";
const tableBytes = (spec: TableSpec) => {
  const markers = [
    ...(spec.guid
      ? [Buffer.concat([Buffer.from([0xfd, 0xfe, 0xfc, 0xff]), Buffer.from([GUID.length / 2, 0]), Buffer.from(GUID)])]
      : []),
    ...(spec.version === undefined ? [] : [Buffer.concat([Buffer.from([0xfc, 0xfd, 0xfe, 0xff]), i32(spec.version)])]),
  ];
  if (spec.versionFirst) markers.reverse();
  const text = (value: string) => {
    const length = Buffer.alloc(2);
    length.writeUInt16LE(Buffer.byteLength(value));
    return Buffer.concat([length, Buffer.from(value)]);
  };
  return Buffer.concat([
    ...markers,
    Buffer.from([1]),
    i32(spec.rows.length),
    ...spec.rows.flatMap(([key, val]) => [text(key), text(val)]),
  ]);
};
const entryBytes = (entry: EntrySpec) => (entry.kind === "table" ? tableBytes(entry) : Buffer.from(entry.hex, "hex"));
const schemaTables = (entries: EntrySpec[]) => entries.flatMap((entry) => (entry.kind === "table" ? [entry] : []));

const originalGame = appData.currentGame;
/** Calls of the native copy command; with the addon on every written case must go through it, with it off none. */
let nativeCopyCalls = 0;
let nativeDurable: boolean[] = [];
/** Calls of the Node writer: never with the addon on, once per written case with it off. */
let nodeWrites: ReturnType<typeof vi.spyOn>;
beforeEach(() => {
  nodeWrites = vi.spyOn(copyPackNative, "writeNode");
  nativeCopyCalls = 0;
  nativeDurable = [];
  const original = copyPackNative.commands.bind(copyPackNative);
  vi.spyOn(copyPackNative, "commands").mockImplementation(() => {
    const commands = original();
    return (
      commands && {
        launchWriteCopyPack: (args, requestId) => {
          nativeCopyCalls += 1;
          nativeDurable.push(args.durable);
          return commands.launchWriteCopyPack(args, requestId);
        },
      }
    );
  });
});
const registered: Array<{ game: PackGame; name: string; original: unknown }> = [];
afterEach(() => {
  vi.restoreAllMocks();
  writableAppData().currentGame = originalGame;
  for (const { game, name, original } of registered.splice(0)) {
    if (original) DBNameToDBVersions[game][name] = original as never;
    else delete DBNameToDBVersions[game][name];
  }
});

const readBack = async (packPath: string, game: PackGame) => {
  const pack = await readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true, game });
  const bytes = await readFile(packPath);
  return {
    dependencies: pack.dependencyPacks,
    byteMask: pack.packHeader.byteMask,
    files: new Map(
      pack.packedFiles.map((file) => [
        file.name,
        {
          hash: file.file_name_hash,
          compressed: !!file.is_compressed,
          bytes: bytes.subarray(file.start_pos, file.start_pos + file.file_size),
        },
      ]),
    ),
    end: Math.max(...pack.packedFiles.map((file) => file.start_pos + file.file_size)),
    length: bytes.length,
  };
};

const textEntry = (spec: TextSpec) => ({
  name: spec.name,
  file_size: spec.text.length,
  start_pos: 0,
  ...(spec.hash === undefined ? {} : { file_name_hash: spec.hash }),
  schemaFields: [{ type: "Buffer", fields: [{ type: "Buffer", val: Buffer.from(spec.text) }] }],
});

/** Runs one case and returns the output pack's bytes, or undefined when none is written. */
const render = async (input: CaseInput): Promise<Buffer | undefined> => {
  writableAppData().currentGame = input.game;
  for (const spec of schemaTables(input.entries)) {
    const tableName = spec.name.split("\\")[1];
    registered.push({ game: input.game, name: tableName, original: DBNameToDBVersions[input.game][tableName] });
    DBNameToDBVersions[input.game][tableName] = [
      { version: spec.version ?? 0, fields: [field("key"), field("val")] } as never,
    ];
  }
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-overwrite-golden-"));
  try {
    const source = path.join(directory, "source.pack");
    await writeRawPack(
      source,
      input.entries.map((entry) => ({
        name: entry.name,
        buffer: entryBytes(entry),
        is_compressed: entry.kind === "raw" && !!entry.compressed,
        ...(entry.hash === undefined ? {} : { file_name_hash: entry.hash }),
      })),
      {
        game: input.game,
        byteMask: input.byteMask,
        refFileCount: 0,
        headerBuffer: Buffer.from([255, 255, 255, 127]),
        dependencies: input.dependencies ?? [],
      },
    );
    // The Rust tests of the launch read these sources (`app/launch_overwrite_tests.rs`).
    if (process.env.WHMM_WRITE_OVERWRITE_PACK_GOLDENS === "1" && input.mode === "overwrite")
      await writeFile(path.join(FIXTURE_DIR, `${input.id}.source.pack`), await readFile(source));
    const output = path.join(directory, "out.pack");
    if (input.mode === "overwrite") {
      const result = await createOverwritePack(
        source,
        output,
        (input.overwrites ?? []).map((spec) => ({
          packFilePath: spec.table,
          columnsId: "key",
          columnIndices: [0],
          columnValues: [spec.key],
          operation: spec.operation,
          ...(spec.operation === "EDIT" ? { overwriteIndex: 1, overwriteData: spec.value } : {}),
        })),
      );
      expect(result.written).toBe(existsSync(output));
    } else if (input.mode === "copy") {
      const sourceMod = await readPack(source, { skipParsingTables: true, skipVanillaIndexCache: true });
      await writeCopyPack(
        source,
        output,
        [...(input.replaced ?? []), ...(input.added ?? [])].map(textEntry) as never,
        sourceMod,
      );
    } else {
      // The copy a fake update makes (`app/mod_actions.rs`): the pack plus a 100 byte marker.
      const marker = textEntry({ name: "whmm_update.txt", text: "8".repeat(100) });
      await writeCopyPack(source, output, [marker] as never);
    }
    if (!existsSync(output)) return undefined;
    // Every golden reads back: same names, hashes and dependencies, and every entry the case leaves alone is unchanged.
    const before = await readBack(source, input.game);
    const after = await readBack(output, input.game);
    expect(after.dependencies).toEqual(before.dependencies);
    expect(after.byteMask).toBe(before.byteMask);
    expect(after.end).toBe(after.length);
    const changed = new Set([
      ...(input.overwrites ?? []).map((spec) => spec.table),
      ...(input.replaced ?? []).map((spec) => spec.name),
    ]);
    const addedNames = [
      ...(input.added ?? []).map((spec) => spec.name),
      ...(input.mode === "fakeUpdate" ? ["whmm_update.txt"] : []),
    ];
    expect([...after.files.keys()].sort()).toEqual([...before.files.keys(), ...addedNames].sort());
    for (const [name, file] of before.files) {
      const copied = after.files.get(name)!;
      if (input.byteMask & 0x40) expect(copied.hash).toBeDefined();
      if (changed.has(name)) {
        expect(copied.hash).toBe(file.hash);
        // The rebuilt table or the replacement really differs from the source.
        expect(copied.bytes.equals(file.bytes)).toBe(false);
        continue;
      }
      expect(copied.bytes.equals(file.bytes)).toBe(true);
      expect(copied.hash).toBe(file.hash);
      expect(copied.compressed).toBe(file.compressed);
    }
    for (const spec of input.added ?? []) {
      expect(after.files.get(spec.name)?.bytes.toString()).toBe(spec.text);
      expect(after.files.get(spec.name)?.hash).toBe(spec.hash);
    }
    for (const spec of input.replaced ?? []) expect(after.files.get(spec.name)?.bytes.toString()).toBe(spec.text);
    return await readFile(output);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
};

describe("overwrite and fake-update pack byte goldens", () => {
  if (process.env.WHMM_WRITE_OVERWRITE_PACK_GOLDENS === "1") {
    it("writes the goldens", async () => {
      const manifest: unknown[] = [];
      for (const input of CASES) {
        const bytes = await render(input);
        if (bytes) await writeFile(path.join(FIXTURE_DIR, `${input.id}.pack`), bytes);
        manifest.push({
          ...input,
          file: bytes ? `${input.id}.pack` : null,
          sha256: bytes ? sha(bytes) : null,
          size: bytes?.length ?? null,
        });
      }
      await writeFile(MANIFEST_PATH, JSON.stringify(manifest, null, 2) + "\n");
    });
    return;
  }

  it("lists every case in the manifest, with unchanged inputs", async () => {
    const manifest = JSON.parse(await readFile(MANIFEST_PATH, "utf8")) as Array<CaseInput & { file: unknown }>;
    expect(manifest.map(({ file: _file, sha256: _sha, size: _size, ...input }: any) => input)).toEqual(CASES);
  });

  it.skipIf(!getNativeBinding())(
    "syncs the fake update and plain copies but not the launch overwrite packs",
    async () => {
      const byId = (id: string) => CASES.find((input) => input.id === id)!;
      await render(byId("pfh5-remove"));
      expect(nativeDurable).toEqual([false]);
      nativeDurable = [];
      await render(byId("pfh5-fake-update"));
      expect(nativeDurable).toEqual([true]);
      nativeDurable = [];
      await render(byId("pfh5-replaced-and-added"));
      expect(nativeDurable).toEqual([true]);
    },
  );

  for (const input of CASES) {
    it(`writes ${input.id} byte for byte`, async () => {
      const manifest = JSON.parse(await readFile(MANIFEST_PATH, "utf8")) as Array<{
        id: string;
        file: string | null;
        sha256: string | null;
      }>;
      const entry = manifest.find((item) => item.id === input.id)!;
      const bytes = await render(input);
      if (input.expectNoFile) {
        expect(bytes).toBeUndefined();
        expect(entry.file).toBeNull();
        return;
      }
      const golden = await readFile(path.join(FIXTURE_DIR, `${input.id}.pack`));
      expect(entry.sha256).toBe(sha(golden));
      expect(bytes).toBeDefined();
      expect(sha(bytes!)).toBe(sha(golden));
      expect(bytes!.equals(golden)).toBe(true);
      expect(nativeCopyCalls).toBe(getNativeBinding() ? 1 : 0);
      expect(nodeWrites).toHaveBeenCalledTimes(getNativeBinding() ? 0 : 1);
    });
  }
});
