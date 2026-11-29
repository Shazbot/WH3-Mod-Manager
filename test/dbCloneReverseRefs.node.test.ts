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
const fixtureTable = "db_clone_links_tables";
const sourceColumn = "parent";
const linkValue = "old\ud800|key";
const isNative = !!getNativeBinding();
const env = process.env;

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

const full: DBVersion = {
  version: 0,
  fields: [field(sourceColumn, "StringU16"), field("key", "StringU8"), field("numeric", "I64")],
};
const reduced: DBVersion = { version: 1, fields: [full.fields[0]] };
const text = (val: string): Field[] => [{ type: "String", val }];
const key = (val: string): Field[] => [{ type: "Int16", val: Buffer.byteLength(val) }, ...text(val)];
const row = (keyValue: string, numeric: string, parent = linkValue): Field[][] => [
  text(parent),
  key(keyValue),
  [{ type: "I64", val: numeric }],
];
const packed = (name: string, rows: Field[][][], version = full) => ({
  name: `db\\${fixtureTable}\\${name}`,
  buffer: serializeDbTable(version, rows, { version: version.version === 0 ? undefined : version.version }),
});
const metadata = {
  game,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
  dependencies: [],
} as const;

const withBackend = async (run: (dir: string, commands: ReturnType<typeof createBackendCommands>) => Promise<void>) => {
  const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-refs-"));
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

// The former TypeScript index, with the same ordered scan, fallback and pair deduplication.
const indexLegacyRefs = async (
  packPaths: string[],
  tableName: string,
  reverseRefColumn: string,
  targetColumns: string[],
) => {
  const prefix = `db\\${tableName}\\`;
  const index = new Map<string, Map<string, { targetColumn: string; value: string }>>();
  for (const packPath of packPaths) {
    const pack = await readPack(packPath, { tablesToRead: [prefix], skipVanillaIndexCache: true });
    getPacksTableData([pack], [prefix]);
    for (const file of pack.packedFiles) {
      if (!file.name.startsWith(prefix) || !file.schemaFields || !file.tableSchema) continue;
      const columns = file.tableSchema.fields.map(({ name }) => name);
      if (!columns.includes(reverseRefColumn)) continue;
      const resolvedColumns = targetColumns.filter((column) => columns.includes(column));
      if (resolvedColumns.length === 0) resolvedColumns.push(reverseRefColumn);
      const rows = chunkSchemaIntoRows(file.schemaFields, file.tableSchema) as AmendedSchemaField[][];
      for (const cells of rows) {
        const matched = cells[columns.indexOf(reverseRefColumn)];
        if (!matched) continue;
        let targets = index.get(matched.resolvedKeyValue);
        if (!targets) index.set(matched.resolvedKeyValue, (targets = new Map()));
        for (const targetColumn of resolvedColumns) {
          const cell = cells[columns.indexOf(targetColumn)];
          if (!cell) continue;
          const value = cell.resolvedKeyValue;
          targets.set(JSON.stringify([targetColumn, value]), { targetColumn, value });
        }
      }
    }
  }
  return index;
};

it.skipIf(!isNative)("matches the former DB Clone reverse index and refreshes it after a pack replacement", () =>
  withBackend(async (dir, commands) => {
    const schemaPath = path.join(dir, "clone-schema.json.zst");
    const mod = path.join(dir, "mod.pack");
    const vanilla = path.join(dir, "base.pack");
    const missing = path.join(dir, "missing.pack");
    await fs.writeFile(
      schemaPath,
      await compress(Buffer.from(JSON.stringify({ definitions: { [fixtureTable]: [reduced, full] } }))),
    );
    await writeRawPack(
      mod,
      [
        packed("z_second", [row("pipe|value", "7")]),
        packed("a_first", [row("first é", "9007199254740993"), row("not returned", "6", "other")]),
        packed("zz_fallback", [[text(linkValue)]], reduced),
      ],
      metadata,
    );
    await writeRawPack(
      vanilla,
      [
        packed("a_duplicate", [row("pipe|value", "7"), row("last", "8")]),
        packed("x_other_file", [row("last other file", "9")]),
        {
          name: `unusedtables\\${fixtureTable}\\spare`,
          buffer: packed("spare", [row("omit this spare table", "55")]).buffer,
        },
      ],
      metadata,
    );
    const prior = DBNameToDBVersions.wh3[fixtureTable];
    DBNameToDBVersions.wh3[fixtureTable] = [reduced, full];
    try {
      const targetColumns = ["missing", "key", "numeric"];
      const packPaths = [mod, missing, vanilla];
      const args = {
        game,
        schemaPath,
        packPaths,
        tableName: fixtureTable,
        reverseRefColumn: sourceColumn,
        targetColumns,
      };
      const legacy = await indexLegacyRefs([mod, vanilla], fixtureTable, sourceColumn, targetColumns);
      const expected = [...legacy.get(linkValue)!.values()];
      expect(expected.map(({ targetColumn }) => targetColumn)).toEqual([
        "key",
        "numeric",
        "key",
        "numeric",
        "parent",
        "key",
        "numeric",
        "key",
        "numeric",
      ]);
      expect(expected[4].value).toBe(linkValue);
      expect(await commands.dbCloneReverseRefs({ ...args, value: linkValue })).toEqual(expected);
      expect(await commands.dbCloneReverseRefs({ ...args, value: "no match" })).toEqual([]);
      expect(await commands.dbCloneReverseRefs({ ...args, packPaths: [missing, vanilla], value: linkValue })).toEqual(
        [],
      );

      await commands.packStage({
        path: mod,
        game,
        operations: [{ kind: "delete", name: `db\\${fixtureTable}\\a_first` }],
      });
      expect(await commands.dbCloneReverseRefs({ ...args, value: linkValue })).toEqual(expected);
      await commands.packDiscard({ path: mod });

      await writeRawPack(mod, [packed("new", [row("replacement", "21")])], metadata);
      const after = await indexLegacyRefs([mod, vanilla], fixtureTable, sourceColumn, targetColumns);
      const refreshed = await commands.dbCloneReverseRefs({ ...args, value: linkValue });
      expect(refreshed).toEqual([...after.get(linkValue)!.values()]);
      expect(refreshed[0]).toEqual({ targetColumn: "key", value: "replacement" });

      const renamedColumn = "renamed_parent_column";
      const revisedSchema = { ...full, fields: [field(renamedColumn, "StringU16"), ...full.fields.slice(1)] };
      await fs.writeFile(
        schemaPath,
        await compress(Buffer.from(JSON.stringify({ definitions: { [fixtureTable]: [reduced, revisedSchema] } }))),
      );
      const modArgs = { ...args, packPaths: [mod], value: linkValue };
      expect(await commands.dbCloneReverseRefs(modArgs)).toEqual([]);
      expect(await commands.dbCloneReverseRefs({ ...modArgs, reverseRefColumn: renamedColumn })).toEqual(
        refreshed.slice(0, 2),
      );

      const partial = packed("partial", [row("complete", "41"), row("truncated", "42")]);
      await writeRawPack(mod, [{ ...partial, buffer: partial.buffer.subarray(0, -3) }], metadata);
      expect(await commands.dbCloneReverseRefs({ ...modArgs, reverseRefColumn: renamedColumn })).toEqual([
        { targetColumn: "key", value: "complete" },
        { targetColumn: "numeric", value: "41" },
      ]);
    } finally {
      if (prior) DBNameToDBVersions.wh3[fixtureTable] = prior;
      else delete DBNameToDBVersions.wh3[fixtureTable];
    }
  }),
);

it.skipIf(!isNative || env.WHMM_FIDELITY !== "1")(
  "matches installed WH3 reverse links and measures cold and repeated queries",
  { timeout: 90_000 },
  () =>
    withBackend(async (_dir, commands) => {
      await getSchemaForGame(game);
      const packPaths = [path.join(GAME_DIR, "data", "db.pack")];
      const tableName = "main_units_tables";
      const reverseRefColumn = "land_unit";
      const targetColumns = ["unit"];
      const schemaPath = getSchemaFilePath(game);
      const started = performance.now();
      const legacy = await indexLegacyRefs(packPaths, tableName, reverseRefColumn, targetColumns);
      const legacyCold = performance.now() - started;
      expect(legacy.size).toBeGreaterThan(100);
      const values = [...legacy.keys()].filter((_value, i) => i % Math.ceil(legacy.size / 16) === 0);
      const args = { game, schemaPath, packPaths, tableName, reverseRefColumn, targetColumns };
      const samples: number[] = [];
      for (const value of values) {
        const queryStarted = performance.now();
        const targets = await commands.dbCloneReverseRefs({ ...args, value });
        samples.push(performance.now() - queryStarted);
        expect(targets).toEqual([...legacy.get(value)!.values()]);
      }
      const warm = samples.slice(1).sort((a, b) => a - b);
      console.info(
        `WH3 ${tableName}: ${values.length} queries exact; ` +
          `TS cold build ${legacyCold.toFixed(2)} ms, native first query ${samples[0].toFixed(2)} ms, ` +
          `native warm median ${warm[Math.floor(warm.length / 2)].toFixed(2)} ms.`,
      );
    }),
);
