import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { expect, it } from "vitest";
import { createBackendCommands } from "../src/backend/client";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { compress } from "../src/native/zstd";
import { serializeDbTable, writeRawPack } from "../src/packCore";
import { chunkSchemaIntoRows, getPacksTableData, readPack } from "../src/packFileSerializer";
import type { AmendedSchemaField, DBField, DBVersion, Field } from "../src/packFileTypes";
import { DBNameToDBVersions, getSchemaFilePath, getSchemaForGame } from "../src/schema";
import { GAME_DIR } from "./helpers/compatPacks";

const game = "wh3";
const tableName = "clone_forward_tables";
const prefix = `db\\${tableName}\\`;
const env = process.env;
const isNative = !!getNativeBinding();

const field = (name: string, field_type: DBField["field_type"], is_reference: string[] | null = null): DBField => ({
  name,
  field_type,
  is_reference,
  is_key: name === "key",
  default_value: "",
  is_filename: false,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
const version: DBVersion = {
  version: 0,
  fields: [field("key", "StringU8"), field("label", "StringU16"), field("parent", "StringU8", ["clone_parent", "id"])],
};
const narrow = (value: string): Field[] => [
  { type: "Int16", val: Buffer.byteLength(value) },
  { type: "String", val: value },
];
const entry = (subname: string, rows: [string, string, string][]) => ({
  name: prefix + subname,
  buffer: serializeDbTable(
    version,
    rows.map(([key, label, parent]) => [narrow(key), [{ type: "String", val: label }], narrow(parent)]),
  ),
});
const metadata = {
  game,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
} as const;

const withBackend = async (run: (dir: string, commands: ReturnType<typeof createBackendCommands>) => Promise<void>) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-forward-"));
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

const readLegacy = async (packPath: string, dbName: string) => {
  const tablePrefix = `db\\${dbName}\\`;
  const pack = await readPack(packPath, { tablesToRead: [tablePrefix], skipVanillaIndexCache: true });
  getPacksTableData([pack], [tablePrefix]);
  return pack.packedFiles.flatMap((file) => {
    if (!file.name.startsWith(tablePrefix) || !file.schemaFields || !file.tableSchema) return [];
    const { fields } = file.tableSchema;
    const rows = chunkSchemaIntoRows(file.schemaFields, file.tableSchema) as AmendedSchemaField[][];
    return [{ packPath, fileName: file.name, fields, rows }];
  });
};

const compactLegacyRow = (row: AmendedSchemaField[], fields: DBField[]) =>
  row.map(({ name: columnName, resolvedKeyValue: value }, index) => {
    const reference = fields[index].is_reference;
    return { columnName, value, ...(reference && reference.length >= 2 ? { reference: reference.slice(0, 2) } : {}) };
  });

type LegacyPack = Awaited<ReturnType<typeof readLegacy>>;
const matchLegacy = (pack: LegacyPack, columns: string[], value: string) => {
  for (const file of pack) {
    const rows = file.rows.flatMap((row) => {
      const matchColumnIndex = row.findIndex((cell) => columns.includes(cell.name) && cell.resolvedKeyValue === value);
      return matchColumnIndex >= 0 ? [{ cells: compactLegacyRow(row, file.fields), matchColumnIndex }] : [];
    });
    if (rows.length > 0) return { packPath: file.packPath, fileName: file.fileName, rows };
  }
  return null;
};

it.skipIf(!isNative)("matches selected DB rows and forward keys from the first physical file", () =>
  withBackend(async (dir, commands) => {
    const mod = path.join(dir, "source.pack");
    const vanilla = path.join(dir, "vanilla.pack");
    const missing = path.join(dir, "absent.pack");
    const schemaPath = path.join(dir, "schema_wh3.json.zst");
    const lone = "wide\ud800label";
    await fs.writeFile(
      schemaPath,
      await compress(Buffer.from(JSON.stringify({ definitions: { [tableName]: [version] } }))),
    );
    await writeRawPack(
      mod,
      [
        entry("z_duplicate", [["same", "shadowed", "p_hidden"]]),
        entry("a_first", [
          ["same", lone, "same"],
          ["same", "another row", "p_mod"],
        ]),
      ],
      metadata,
    );
    await writeRawPack(
      vanilla,
      [
        entry("a_first", [
          ["same", "vanilla shadowed", "p_shadow"],
          ["fallback", "fallback", "p_base"],
        ]),
      ],
      metadata,
    );
    const prior = DBNameToDBVersions.wh3[tableName];
    DBNameToDBVersions.wh3[tableName] = [
      {
        ...version,
        fields: [version.fields[0], version.fields[1], field("parent", "StringU8", ["clone_parent_tables", "id"])],
      },
    ];
    try {
      const modLegacy = await readLegacy(mod, tableName);
      const vanillaLegacy = await readLegacy(vanilla, tableName);
      const args = { game, schemaPath, tableName, packPaths: [mod, missing, vanilla], subname: null, fileName: null };
      const selected = await commands.dbCloneForwardRows({
        ...args,
        subname: "",
        query: { kind: "row", row: 0, column: 1 },
      });
      expect(selected).toEqual({
        packPath: mod,
        fileName: modLegacy[0].fileName,
        rows: [{ cells: compactLegacyRow(modLegacy[0].rows[0], modLegacy[0].fields), matchColumnIndex: 1 }],
      });
      expect(selected?.rows[0].cells[1].value).toBe(lone);
      expect(
        await commands.dbCloneForwardRows({ ...args, subname: "a_first", query: { kind: "row", row: 99, column: 0 } }),
      ).toBeNull();
      const keyQuery = { kind: "key" as const, columns: ["parent", "key"], value: "same" };
      const modMatches = matchLegacy(modLegacy, keyQuery.columns, keyQuery.value)!;
      expect(modMatches.rows).toHaveLength(2);
      expect(await commands.dbCloneForwardRows({ ...args, query: keyQuery })).toEqual(modMatches);
      expect(
        await commands.dbCloneForwardRows({ ...args, subname: "", query: { ...keyQuery, firstRowOnly: true } }),
      ).toEqual({ packPath: mod, fileName: modMatches.fileName, rows: modMatches.rows.slice(0, 1) });
      const fallback = { kind: "key" as const, columns: ["key"], value: "fallback" };
      const vanillaMatch = await commands.dbCloneForwardRows({ ...args, query: fallback });
      expect(vanillaMatch).toEqual(matchLegacy(vanillaLegacy, ["key"], "fallback"));
      expect(vanillaMatch).toMatchObject({ packPath: vanilla, fileName: modMatches.fileName });
      expect(await commands.dbCloneForwardRows({ ...args, packPaths: [missing, vanilla], query: fallback })).toBeNull();
      expect(
        await commands.dbCloneForwardRows({ ...args, subname: "", query: { ...fallback, firstRowOnly: true } }),
      ).toBeNull();
      expect(
        await commands.dbCloneForwardRows({
          ...args,
          fileName: `${prefix}z_duplicate`,
          query: { kind: "key", columns: ["key"], value: "same", firstRowOnly: true },
        }),
      ).toEqual(
        matchLegacy(
          modLegacy.filter(({ fileName }) => fileName.endsWith("z_duplicate")),
          ["key"],
          "same",
        ),
      );
      expect(
        await commands.dbCloneForwardRows({ ...args, query: { kind: "key", columns: ["label"], value: lone } }),
      ).toEqual(matchLegacy(modLegacy, ["label"], lone));
    } finally {
      if (prior) DBNameToDBVersions.wh3[tableName] = prior;
      else delete DBNameToDBVersions.wh3[tableName];
    }
  }),
);

it.skipIf(!isNative || env.WHMM_FIDELITY !== "1")("matches installed WH3 forward row probes", { timeout: 90_000 }, () =>
  withBackend(async (_dir, commands) => {
    await getSchemaForGame(game);
    const db = path.join(GAME_DIR, "data", "db.pack");
    const tableName = "main_units_tables";
    const columns = ["unit"];
    const schemaPath = getSchemaFilePath(game);
    const start = performance.now();
    const legacy = await readLegacy(db, tableName);
    const values = legacy[0].rows.flatMap((row) => row.find(({ name }) => name === "unit")?.resolvedKeyValue ?? []);
    expect(values.length).toBeGreaterThan(100);
    const samples = values.filter((_value, index) => index % Math.ceil(values.length / 16) === 0);
    const expected = samples.map((value) => matchLegacy(legacy, columns, value));
    const legacyMs = performance.now() - start;
    const nativeTimes: number[] = [];
    for (const [index, value] of samples.entries()) {
      const started = performance.now();
      const found = await commands.dbCloneForwardRows({
        game,
        schemaPath,
        packPaths: [db],
        tableName,
        subname: null,
        fileName: null,
        query: { kind: "key", columns, value },
      });
      nativeTimes.push(performance.now() - started);
      expect(found).toEqual(expected[index]);
    }
    const warm = nativeTimes.slice(1).sort((a, b) => a - b);
    const nativeMs = nativeTimes.reduce((sum, time) => sum + time, 0);
    console.info(
      `WH3 ${tableName}: ${samples.length} forward row probes matched. TS ${legacyMs.toFixed(2)} ms, native ${nativeMs.toFixed(2)} ms total. Native ${nativeTimes[0].toFixed(2)} ms first and ${warm[Math.floor(warm.length / 2)].toFixed(2)} ms warm median.`,
    );
  }),
);
