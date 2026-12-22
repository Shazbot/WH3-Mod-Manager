/**
 * Synthetic packs and schemas for the launch overwrite tests. The name is kept from the flow taint fixtures this file
 * was cut from; the flow executor those served is Rust now.
 */
import { mkdir, mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import appData from "../../src/appData";
import { writeRawPack } from "../../src/packCore";
import { DBNameToDBVersions } from "../../src/schema";
import type { DBVersion } from "../../src/packFileTypes";
import { writableAppData } from "./writableAppData";

export const field = (name: string) => ({
  name,
  field_type: "StringU8" as const,
  is_key: name === "key",
  default_value: "",
  is_filename: false,
  is_reference: [],
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

/** Two StringU8 columns, `key` (a key column) and `val`. */
export const twoColumnSchema = (): DBVersion => ({ version: 0, fields: [field("key"), field("val")] });

const u16 = (value: number) => {
  const buffer = Buffer.alloc(2);
  buffer.writeUInt16LE(value);
  return buffer;
};
const text = (value: string) => Buffer.concat([u16(Buffer.byteLength(value)), Buffer.from(value)]);

/**
 * A DB file in the legacy layout with a (key, val) schema. `declaredRows` larger than the rows given
 * makes the reader stop partway: the complete rows are kept and the file is marked read-only.
 */
export const dbBytes = (rows: Array<[string, string]>, declaredRows = rows.length): Buffer => {
  const count = Buffer.alloc(4);
  count.writeInt32LE(declaredRows);
  return Buffer.concat([Buffer.from([0]), count, ...rows.flatMap(([key, val]) => [text(key), text(val)])]);
};

export const writeTestPack = (filePath: string, entries: Array<{ name: string; buffer: Buffer }>): Promise<unknown> =>
  writeRawPack(filePath, entries, {
    game: "wh3",
    byteMask: 3,
    refFileCount: 0,
    headerBuffer: Buffer.from([255, 255, 255, 127]),
    dependencies: [],
  });

export type TestEnvironment = {
  directory: string;
  packPath: string;
  cleanup: () => Promise<void>;
};

const originalCurrentGame = appData.currentGame;
const originalGamePath = appData.gamesToGameFolderPaths.wh3.gamePath;
const originalSchemas = new Map<string, DBVersion[] | undefined>();

export const registerSchema = (tableName: string, schema: DBVersion) => {
  if (!originalSchemas.has(tableName)) originalSchemas.set(tableName, DBNameToDBVersions.wh3[tableName]);
  DBNameToDBVersions.wh3[tableName] = [schema];
};

/** A temp game folder, and a `source.pack` of `entries` in a folder of its own. */
export const createEnvironment = async (entries: Array<{ name: string; buffer: Buffer }>): Promise<TestEnvironment> => {
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-partial-taint-"));
  writableAppData().currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3.gamePath = directory;
  // Packs live in their own folder so snapshots of the game folder only show what was written there.
  const packFolder = path.join(directory, "..", `${path.basename(directory)}-packs`);
  await mkdir(packFolder, { recursive: true });
  const packPath = path.join(packFolder, "source.pack");
  await writeTestPack(packPath, entries);
  return {
    directory,
    packPath,
    cleanup: async () => {
      await rm(directory, { recursive: true, force: true });
      await rm(packFolder, { recursive: true, force: true });
    },
  };
};

export const restoreEnvironment = () => {
  writableAppData().currentGame = originalCurrentGame;
  appData.gamesToGameFolderPaths.wh3.gamePath = originalGamePath;
  for (const [tableName, schema] of originalSchemas) {
    if (schema) DBNameToDBVersions.wh3[tableName] = schema;
    else delete DBNameToDBVersions.wh3[tableName];
  }
  originalSchemas.clear();
};

/** Every file under `directory` with its bytes, so a refused save can be shown to change nothing. */
export const snapshotDirectory = async (directory: string): Promise<Record<string, string>> => {
  const snapshot: Record<string, string> = {};
  const walk = async (current: string) => {
    let names: string[];
    try {
      names = await readdir(current);
    } catch {
      return;
    }
    for (const name of names.sort()) {
      const full = path.join(current, name);
      try {
        snapshot[path.relative(directory, full)] = (await readFile(full)).toString("base64");
      } catch {
        await walk(full);
      }
    }
    if (names.length === 0) snapshot[`${path.relative(directory, current)}/`] = "";
  };
  await walk(directory);
  return snapshot;
};
