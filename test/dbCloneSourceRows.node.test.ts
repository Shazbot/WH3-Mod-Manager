import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { expect, it } from "vitest";
import { createBackendCommands } from "../src/backend/client";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { compress } from "../src/native/zstd";
import { serializeSchemaFieldToBuffer, writeRawPack } from "../src/packCore";
import { chunkSchemaIntoRows, getPacksTableData, readPack, typeToBuffer } from "../src/packFileSerializer";
import type { AmendedSchemaField, DBField, DBVersion } from "../src/packFileTypes";
import { getSchemaFilePath, getSchemaForGame } from "../src/schema";
import { GAME_DIR } from "./helpers/compatPacks";

const game = "wh3";
const fixtureTable = "clone_execution_tables";
const prefix = `db\\${fixtureTable}\\`;
const env = process.env;
const isNative = !!getNativeBinding();
const field = (name: string, field_type: DBField["field_type"]): DBField => ({
  name,
  field_type,
  is_key: name === "key",
  default_value: "",
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
const schema: DBVersion = {
  version: 0,
  fields: [field("key", "StringU8"), field("wide", "StringU16"), field("exact", "I64"), field("number", "F64")],
};
const stringCell = (text: string, encoding: "utf8" | "utf16le") => {
  const bytes = Buffer.from(text, encoding);
  const size = Buffer.alloc(2);
  size.writeUInt16LE(encoding === "utf8" ? bytes.length : text.length);
  return Buffer.concat([size, bytes]);
};
const makeRow = (key: string, wide: string, number: bigint, floatBits = 0x8000000000000000n) => {
  const exact = Buffer.alloc(8);
  exact.writeBigInt64LE(number);
  const float = Buffer.alloc(8);
  float.writeBigUInt64LE(floatBits);
  return [stringCell(key, "utf8"), stringCell(wide, "utf16le"), exact, float];
};
const entry = (name: string, rows: Buffer[][], cut = 0) => {
  const header = Buffer.alloc(5);
  header[0] = 1;
  header.writeUInt32LE(rows.length, 1);
  const bytes = Buffer.concat([header, ...rows.flat()]);
  return { name: prefix + name, buffer: bytes.subarray(0, bytes.length - cut) };
};
const metadata = {
  game,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
} as const;

const withBackend = async (run: (dir: string, commands: ReturnType<typeof createBackendCommands>) => Promise<void>) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-source-"));
  const backend = createNativeBackend(
    () => undefined,
    () => undefined,
  );
  const commands = createBackendCommands((name, args, id) => backend.command(name, args, id ?? null));
  try {
    await run(dir, commands);
  } finally {
    backend.releaseMemory?.();
    await fs.rm(dir, { recursive: true, force: true });
  }
};

it.skipIf(!isNative)("groups clone batches in encounter order using the first emitted schema", () =>
  withBackend(async (_dir, commands) => {
    const batches = [
      { name: "a", version: null, columnCount: 1, cellCount: 0, cellBytes: 0 },
      { name: "b", version: null, columnCount: 2, cellCount: 2, cellBytes: 11 },
      { name: "a", version: 7, columnCount: 3, cellCount: 3, cellBytes: 16 },
      { name: "b", version: 10, columnCount: 1, cellCount: 3, cellBytes: 16 },
      { name: "a", version: null, columnCount: 3, cellCount: 6, cellBytes: 36 },
    ];
    expect(await commands.dbCloneGroupOutput({ batches })).toEqual([
      { batchIndexes: [1, 3], rowCount: 2, fileSize: 32 },
      { batchIndexes: [2, 4], rowCount: 3, fileSize: 65 },
    ]);
  }),
);

it.skipIf(!isNative)("encodes empty localization files and rejects oversized cells", () =>
  withBackend(async (_dir, commands) => {
    const encoded = await commands.dbCloneEncodeLocalization({ rows: [], includeCellOffsets: true });
    expect(Buffer.from(encoded.bytesBase64, "base64")).toEqual(
      Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0, 0, 0, 0, 0]),
    );
    expect(encoded.rowCellOffsets).toEqual([]);
    await expect(
      commands.dbCloneEncodeLocalization({ rows: [["key", "x".repeat(65536)]], includeCellOffsets: false }),
    ).rejects.toMatchObject({ code: "INVALID_ARGS" });
  }),
);

it.skipIf(!isNative)("plans composite localization keys and preserves duplicate outputs", () =>
  withBackend(async (_dir, commands) => {
    const files = [
      {
        tableName: "clone_tables",
        fields: ["label", "tooltip"],
        keyColumnRewrites: [
          [
            ["first\ud800", "renamed\ud800"],
            ["second", "renamed\ud800"],
          ] as [string, string][],
          null,
        ],
        rows: [
          ["renamed\ud800", "suffix"],
          ["unmapped", "suffix"],
        ],
      },
      {
        tableName: "clone_tables",
        fields: ["label"],
        keyColumnRewrites: [[["later", "renamed\ud800"]] as [string, string][], null],
        rows: [["renamed\ud800", "suffix"]],
      },
    ];
    expect(await commands.dbCloneLocalizationKeys({ files })).toEqual([
      { output: "clone_label_renamed\ud800suffix", source: "clone_label_latersuffix" },
      { output: "clone_label_unmappedsuffix", source: "clone_label_suffix" },
      { output: "clone_tooltip_renamed\ud800suffix", source: "clone_tooltip_first\ud800suffix" },
      { output: "clone_tooltip_unmappedsuffix", source: "clone_tooltip_suffix" },
      { output: "clone_label_renamed\ud800suffix", source: "clone_label_latersuffix" },
    ]);
  }),
);

it.skipIf(!isNative)("allocates distinct encoded IDs across schema versions and clone passes", () =>
  withBackend(async (_dir, commands) => {
    const read = {
      I16: (bytes: Buffer) => bytes.readInt16LE(),
      I32: (bytes: Buffer) => bytes.readInt32LE(),
      I64: (bytes: Buffer) => bytes.readBigInt64LE(),
      F32: (bytes: Buffer) => bytes.readFloatLE(),
      F64: (bytes: Buffer) => bytes.readDoubleLE(),
    };
    const types = Object.keys(read) as (keyof typeof read)[];
    const fieldTypes = Array.from({ length: 12 }, () => types).flat();
    const args = { tableName: fixtureTable, columnName: "number", fieldTypes, occupied: ["0.000", "1"] };
    const first = await commands.dbCloneAllocateIds(args);
    const second = await commands.dbCloneAllocateIds({
      ...args,
      occupied: [...args.occupied, ...first.map(({ collisionKey }) => collisionKey)],
    });
    const all = [...first, ...second];
    expect(all).toHaveLength(2 * fieldTypes.length);
    expect(new Set(["0", "1", ...all.map(({ collisionKey }) => collisionKey)]).size).toBe(all.length + 2);

    const encoded = await commands.dbCloneEncodeCells({
      cells: all.map(({ value }, index) => ({ fieldType: fieldTypes[index % fieldTypes.length], value })),
    });
    encoded.forEach((bytes, index) => {
      const buffer = Buffer.from(bytes, "base64");
      const fieldType = fieldTypes[index % fieldTypes.length];
      const decoded = read[fieldType](buffer);
      expect(Number(decoded).toFixed(0)).toBe(all[index].collisionKey);
      expect(decoded.toString(10)).toBe(fieldType === "I64" ? all[index].value : Number(all[index].value).toString(10));
    });

    await expect(
      commands.dbCloneAllocateIds({
        ...args,
        fieldTypes: ["Boolean"],
        occupied: Array.from({ length: 256 }, (_, value) => `${value}.000`),
      }),
    ).rejects.toMatchObject({
      code: "PACK_DB_CLONE_ID_EXHAUSTED",
      message: `Could not generate unique numeric id for ${fixtureTable}.number`,
    });
  }),
);

it.skipIf(!isNative)("plans reference changes before direct renames against the original cells", () =>
  withBackend(async (_dir, commands) => {
    const original = "old\ud800";
    const file = {
      columns: ["key", "parent"],
      references: [null, ["target_tables", "key"] as [string, string]],
      identityColumns: ["key"],
      rows: [
        ["unchanged", "unchanged"],
        [original, original],
      ],
    };
    const args = {
      tableName: "source_tables",
      files: [file, { ...file, rows: [[original, "vanilla value"]] }],
      seenIdentities: [],
      renames: [
        { tableName: "target_tables", columnName: "key", original, replacement: "propagated" },
        { tableName: "source_tables", columnName: "key", original, replacement: "renamed" },
        { tableName: "source_tables", columnName: "parent", original, replacement: "direct\ud800" },
        { tableName: "source_tables", columnName: "parent", original: "propagated", replacement: "wrong" },
      ],
    };
    expect(await commands.dbCloneRewriteRows(args)).toEqual([
      [
        {
          rowIndex: 1,
          sourceIdentity: JSON.stringify([["key", original]]),
          changes: [
            { columnIndex: 1, value: "propagated", propagated: true },
            { columnIndex: 0, value: "renamed", propagated: false },
            { columnIndex: 1, value: "direct\ud800", propagated: false },
          ],
        },
      ],
      [
        {
          rowIndex: 0,
          sourceIdentity: null,
          changes: [{ columnIndex: 0, value: "renamed", propagated: false }],
        },
      ],
    ]);
    const [[repeated]] = await commands.dbCloneRewriteRows({
      ...args,
      files: [file],
      seenIdentities: [JSON.stringify([["key", original]])],
    });
    expect(repeated.sourceIdentity).toBeNull();
    expect(repeated.changes[0]).toMatchObject({ propagated: true, value: "propagated" });

    const [, [keyless]] = await commands.dbCloneRewriteRows({
      ...args,
      files: args.files.map((source) => ({ ...source, identityColumns: ["absent"] })),
    });
    expect(keyless.sourceIdentity).toBe(
      JSON.stringify([
        ["key", original],
        ["parent", "vanilla value"],
      ]),
    );
    await expect(
      commands.dbCloneRewriteRows({ ...args, files: [{ ...file, rows: [[original]] }] }),
    ).rejects.toMatchObject({
      code: "INVALID_ARGS",
    });
  }),
);

it.skipIf(!isNative)("encodes clone edits with the existing DB and LOC byte layouts", () =>
  withBackend(async (_dir, commands) => {
    const inputs = [
      ["Boolean", "true", "1"],
      ["I16", "65535", "-1"],
      ["I32", "4294967295", "-1"],
      ["I64", "9007199254740993", "9007199254740993"],
      ["ColourRGB", "16909060", "16909060"],
      ["F32", "-0", "-0"],
      ["F64", "Infinity", "Infinity"],
      ["F64", "invalid", "NaN"],
      ["StringU8", "é\ud800", "é\ud800"],
      ["OptionalStringU8", "", ""],
      ["OptionalStringU8", "é", "é"],
      ["StringU16", "é\ud800", "é\ud800"],
    ] as const;
    const expected = await Promise.all(
      inputs.map(async ([type, input]) => (await typeToBuffer(type, input)).toString("base64")),
    );
    expect(
      await commands.dbCloneEncodeCells({ cells: inputs.map(([fieldType, , value]) => ({ fieldType, value })) }),
    ).toEqual(expected);
    await expect(
      commands.dbCloneEncodeCells({ cells: [{ fieldType: "StringU16", value: "a".repeat(65536) }] }),
    ).rejects.toMatchObject({ code: "INVALID_ARGS" });
  }),
);

it.skipIf(!isNative)("selects committed source rows in pack order and preserves the exact bytes of each cell", () =>
  withBackend(async (dir, commands) => {
    const mod = path.join(dir, "source.pack");
    const base = path.join(dir, "vanilla.pack");
    const schemaPath = path.join(dir, "schema_wh3.json.zst");
    await fs.writeFile(
      schemaPath,
      await compress(Buffer.from(JSON.stringify({ definitions: { [fixtureTable]: [schema] } }))),
    );
    const lone = "wide\ud800";
    const replacement = "wide\ufffd";
    const high = makeRow("hit", lone, 9007199254740993n);
    const modOtherMatch = makeRow("second", replacement, -1n, 0x7ff8000000000001n);
    const baseMatch = makeRow("hit", "base", 12n);
    await writeRawPack(
      mod,
      [
        entry("z_partial", [modOtherMatch, makeRow("discard", "partial", 3n)], 3),
        entry("a_first", [high, makeRow("miss", "unchanged", 4n)]),
      ],
      metadata,
    );
    await writeRawPack(base, [entry("base", [baseMatch, makeRow("skip", lone, 14n)])], metadata);
    const args = { game, schemaPath, tableName: fixtureTable, packPaths: [mod, path.join(dir, "absent.pack"), base] };
    const selection = [
      { columnName: "key", value: "hit" },
      { columnName: "wide", value: lone },
      { columnName: "key", value: "second" },
    ];
    const found = await commands.dbCloneSourceRows({ ...args, selection });
    expect(found.map(({ fileName, rows }) => [fileName, rows.length])).toEqual([
      [prefix + "a_first", 1],
      [prefix + "z_partial", 1],
      [prefix + "base", 2],
    ]);
    expect(JSON.parse(found[0].tableSchema)).toEqual(schema);
    expect(found[0].rows[0].map(({ value }) => value)).toEqual(["hit", lone, "9007199254740992", "0.000"]);
    expect(found[0].rows[0].map(({ bytesBase64 }) => bytesBase64)).toEqual(high.map((cell) => cell.toString("base64")));
    expect(found[1].rows[0][3]).toMatchObject({ value: "NaN", bytesBase64: modOtherMatch[3].toString("base64") });
    expect(await commands.dbCloneColumnValues({ ...args, columnName: "wide" })).toEqual({
      values: [lone, "unchanged", replacement, "base"],
    });
    expect(await commands.dbCloneColumnValues({ ...args, columnName: "missing" })).toEqual({ values: [] });
    expect(await commands.dbCloneSourceRows({ ...args, selection: [{ columnName: "missing", value: "hit" }] })).toEqual(
      [],
    );

    await commands.packStage({ path: mod, game, operations: [{ kind: "delete", name: prefix + "a_first" }] });
    expect(await commands.dbCloneSourceRows({ ...args, selection })).toEqual(found);
  }),
);

it.skipIf(!isNative || env.WHMM_FIDELITY !== "1")(
  "matches installed WH3 collision values and selected source rows",
  { timeout: 90_000 },
  () =>
    withBackend(async (_dir, commands) => {
      await getSchemaForGame(game);
      const db = path.join(GAME_DIR, "data", "db.pack");
      const tableName = "main_units_tables";
      const tablePrefix = `db\\${tableName}\\`;
      const columnName = "unit";
      const schemaPath = getSchemaFilePath(game);
      const legacyStart = performance.now();
      const pack = await readPack(db, { tablesToRead: [tablePrefix], skipVanillaIndexCache: true });
      getPacksTableData([pack], [tablePrefix]);
      const files = pack.packedFiles.flatMap((file) => {
        if (!file.name.startsWith(tablePrefix) || !file.schemaFields || !file.tableSchema) return [];
        return [{ file, rows: chunkSchemaIntoRows(file.schemaFields, file.tableSchema) as AmendedSchemaField[][] }];
      });
      const values = [
        ...new Set(
          files.flatMap(({ rows }) =>
            rows.flatMap((row) => row.find(({ name }) => name === columnName)?.resolvedKeyValue ?? []),
          ),
        ),
      ];
      expect(values.length).toBeGreaterThan(100);
      const samples = values.filter((_value, index) => index % Math.ceil(values.length / 16) === 0);
      const chosen = new Set(samples);
      const expected = files.flatMap(({ file, rows }) => {
        const selected = rows.filter((row) =>
          row.some((cell) => cell.name === columnName && chosen.has(cell.resolvedKeyValue)),
        );
        if (!selected.length) return [];
        return [
          {
            fileName: file.name,
            version: file.version ?? null,
            rows: selected.map((row) =>
              row.map((cell) => ({
                columnName: cell.name,
                value: cell.resolvedKeyValue,
                bytesBase64: serializeSchemaFieldToBuffer(cell).toString("base64"),
              })),
            ),
          },
        ];
      });
      const legacyMs = performance.now() - legacyStart;

      const args = { game, schemaPath, tableName, packPaths: [db] };
      const nativeStart = performance.now();
      const { values: occupiedValues } = await commands.dbCloneColumnValues({ ...args, columnName });
      const fromDisk = await commands.dbCloneSourceRows({
        ...args,
        selection: samples.map((value) => ({ columnName, value })),
      });
      const nativeMs = performance.now() - nativeStart;
      expect(occupiedValues).toEqual(values);
      expect(fromDisk.map(({ fileName, version, rows }) => ({ fileName, version: version ?? null, rows }))).toEqual(
        expected,
      );
      console.info(
        `WH3 ${tableName}: ${values.length} occupied keys and ${samples.length} selected keys matched. TS ${legacyMs.toFixed(2)} ms, native ${nativeMs.toFixed(2)} ms.`,
      );
    }),
);
