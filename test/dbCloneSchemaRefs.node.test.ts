import * as fs from "node:fs";
import * as path from "node:path";
import { expect, it } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import {
  getDBFieldsReferencedByForGame,
  getDBFieldsThatReferenceForGame,
  getReferencesForGame,
  getSchemaFileName,
  getSchemaFilePath,
  getSchemaForGame,
} from "../src/schema";
import type { DBVersion } from "../src/packFileTypes";
import { supportedGames } from "../src/supportedGames";

/*
 * Golden for the ordered schema reference graph that the Rust DB Clone port rebuilds
 * (native/crates/whmm-backend/src/db_clone/refs.rs). The Rust test `bundled_schema_graph_matches_typescript_golden`
 * reads the same file, so both sides must agree on the key order of the three maps in src/schema.ts.
 *
 * Canonical text of one map: one line per leaf, in `Object.entries` order (outer keys, then inner keys, then list
 * items), fields separated by a tab, each line ended by a newline, all as UTF-8:
 *   references       <referencedTable> TAB <referencedField>
 *   thatReference    <table> TAB <field> TAB <referencedTable> TAB <referencedField>
 *   referencedBy     <referencedTable> TAB <referencedField> TAB <table> TAB <field>
 * Digest: FNV-1a 64 over those bytes (offset 0xcbf29ce484222325, prime 0x100000001b3), as 16 lower-case hex digits.
 * `outer` is the number of outer keys and `entries` the number of lines.
 * Counts of the schema itself (`tables`, `versions`, `fields`) show a version that the Rust parse dropped.
 * `schemaFileExists` is false when `getSchemaFileName(game)` names no bundled file: rome2 maps to schema_rome2.json.zst
 * but the bundled file is schema_rom2.json.zst, so TypeScript loads an empty schema for rome2 and the golden records
 * empty maps. The Rust test then requires the file to stay missing, so fixing the name forces a golden update.
 * `WHMM_UPDATE_GOLDEN=1` rewrites the golden from the TypeScript maps.
 *
 * `localised` is the same kind of digest over the localisation data of every version, which DB Clone needs to name
 * the generated loc keys. One line per `localised_fields[].name` (kind `field`) and per `localised_key_order` entry
 * (kind `key`), in `Object.entries` order of the tables and the position of the version in its table's list:
 *   <table> TAB <version> TAB <position> TAB <kind> TAB <index> TAB <value>
 * `outer` is the number of versions that have any localisation data. `unparsedVersions` lists the versions the Rust
 * schema parser drops (a field whose `field_type` is an object, `SequenceU32`) with their localisation counts, so
 * the Rust test can require that nothing is lost with them and can rebuild the TypeScript positions.
 */
const env = process.env;
const goldenPath = path.join(__dirname, "fixtures", "dbCloneSchemaRefsGolden.json");

const MASK = 0xffffffffffffffffn;
const fnv1a64Hex = (text: string): string => {
  let hash = 0xcbf29ce484222325n;
  for (const byte of Buffer.from(text, "utf8")) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & MASK;
  }
  return hash.toString(16).padStart(16, "0");
};

const checked = (value: unknown): string => {
  if (typeof value !== "string" || /[\t\n]/.test(value)) {
    throw new Error(`Cannot canonicalise ${JSON.stringify(value)}`);
  }
  return value;
};

type Digest = { digest: string; outer: number; entries: number };

const digestOf = (outer: number, lines: string[][]): Digest => ({
  digest: fnv1a64Hex(lines.map((line) => `${line.map(checked).join("\t")}\n`).join("")),
  outer,
  entries: lines.length,
});

const referencesDigest = (map: Record<string, string[]>): Digest => {
  const lines: string[][] = [];
  for (const [table, fields] of Object.entries(map)) for (const field of fields) lines.push([table, field]);
  return digestOf(Object.keys(map).length, lines);
};

const thatReferenceDigest = (map: Record<string, Record<string, string[]>>): Digest => {
  const lines: string[][] = [];
  for (const [table, fields] of Object.entries(map)) {
    for (const [field, reference] of Object.entries(fields)) lines.push([table, field, reference[0], reference[1]]);
  }
  return digestOf(Object.keys(map).length, lines);
};

const referencedByDigest = (map: Record<string, Record<string, string[][]>>): Digest => {
  const lines: string[][] = [];
  for (const [referencedTable, fields] of Object.entries(map)) {
    for (const [referencedField, pairs] of Object.entries(fields)) {
      for (const pair of pairs) lines.push([referencedTable, referencedField, pair[0], pair[1]]);
    }
  }
  return digestOf(Object.keys(map).length, lines);
};

const localisedDigest = (schema: Record<string, DBVersion[]>) => {
  const lines: string[][] = [];
  let outer = 0;
  const unparsedVersions: { table: string; version: number; position: number; fields: number; keys: number }[] = [];
  for (const [table, versions] of Object.entries(schema)) {
    versions.forEach((version, position) => {
      const fields = version.localised_fields ?? [];
      const keys = version.localised_key_order ?? [];
      if (fields.length > 0 || keys.length > 0) outer += 1;
      const where = [table, String(version.version), String(position)];
      fields.forEach((field, index) => lines.push([...where, "field", String(index), field.name]));
      keys.forEach((key, index) => lines.push([...where, "key", String(index), String(key)]));
      if (version.fields.some((field) => typeof field.field_type !== "string")) {
        unparsedVersions.push({ table, version: version.version, position, fields: fields.length, keys: keys.length });
      }
    });
  }
  return { localised: digestOf(outer, lines), unparsedVersions };
};

const computeGame = async (game: (typeof supportedGames)[number]) => {
  const schema = await getSchemaForGame(game);
  let versions = 0;
  let fields = 0;
  for (const tableVersions of Object.values(schema)) {
    versions += tableVersions.length;
    for (const version of tableVersions) fields += version.fields.length;
  }
  return {
    schemaFile: getSchemaFileName(game),
    schemaFileExists: fs.existsSync(getSchemaFilePath(game)),
    tables: Object.keys(schema).length,
    versions,
    fields,
    ...localisedDigest(schema),
    references: referencesDigest(await getReferencesForGame(game)),
    thatReference: thatReferenceDigest(await getDBFieldsThatReferenceForGame(game)),
    referencedBy: referencedByDigest(await getDBFieldsReferencedByForGame(game)),
  };
};

it.skipIf(!getNativeBinding())("matches the ordered schema reference graph golden", { timeout: 300_000 }, async () => {
  const games: Record<string, Awaited<ReturnType<typeof computeGame>>> = {};
  for (const game of supportedGames) games[game] = await computeGame(game);

  if (env.WHMM_UPDATE_GOLDEN === "1") {
    fs.writeFileSync(goldenPath, `${JSON.stringify({ games }, null, 2)}\n`);
  }
  const golden = JSON.parse(fs.readFileSync(goldenPath, "utf8")) as { games: typeof games };
  expect(games).toEqual(golden.games);
  for (const game of supportedGames) {
    if (games[game].schemaFileExists) expect(games[game].references.entries).toBeGreaterThan(0);
    expect(games[game].referencedBy.entries).toBe(games[game].thatReference.entries);
  }
});
