import { mkdir, mkdtemp, readdir, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import appData from "../../src/appData";
import { createFlowExecutionContext } from "../../src/flowExecutionSupport";
import { writeRawPack } from "../../src/packCore";
import { DBNameToDBVersions } from "../../src/schema";
import type { DBVersion } from "../../src/packFileTypes";
import { executeNodeGraph } from "../../src/nodeGraphExecutor";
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
/** Two StringU8 columns with no key column. */
export const keylessSchema = (): DBVersion => ({
  version: 0,
  fields: [{ ...field("key"), is_key: false }, field("val")],
});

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

export const node = (id: string, type: string, data: Record<string, unknown> = {}) =>
  ({ id, type, position: { x: 0, y: 0 }, data: { label: id, type, ...data } }) as any;

export const edge = (sourceId: string, targetId: string, sourceHandle?: string, targetHandle?: string) =>
  ({
    id: `${sourceId}:${sourceHandle ?? ""}->${targetId}:${targetHandle ?? ""}`,
    sourceId,
    targetId,
    ...(sourceHandle ? { sourceHandle } : {}),
    ...(targetHandle ? { targetHandle } : {}),
  }) as any;

export type TestEnvironment = {
  directory: string;
  packPath: string;
  /** Every pack by file name. */
  packPaths: Record<string, string>;
  dataDirectory: string;
  cleanup: () => Promise<void>;
};

const originalCurrentGame = appData.currentGame;
const originalGamePath = appData.gamesToGameFolderPaths.wh3.gamePath;
const originalAllMods = appData.allMods;
const originalSchemas = new Map<string, DBVersion[] | undefined>();

export const registerSchema = (tableName: string, schema: DBVersion) => {
  if (!originalSchemas.has(tableName)) originalSchemas.set(tableName, DBNameToDBVersions.wh3[tableName]);
  DBNameToDBVersions.wh3[tableName] = [schema];
};

/** A temp game folder with one source pack named `source.pack`, registered as a mod the graph can name. */
export const createEnvironment = async (
  entries: Array<{ name: string; buffer: Buffer }>,
  extraPacks: Record<string, Array<{ name: string; buffer: Buffer }>> = {},
): Promise<TestEnvironment> => {
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-partial-taint-"));
  writableAppData().currentGame = "wh3";
  appData.gamesToGameFolderPaths.wh3.gamePath = directory;
  // Packs live in their own folder so snapshots of the game folder only show what a flow wrote.
  const packFolder = path.join(directory, "..", `${path.basename(directory)}-packs`);
  await mkdir(packFolder, { recursive: true });
  const packPaths: Record<string, string> = {};
  for (const [name, packEntries] of Object.entries({ "source.pack": entries, ...extraPacks })) {
    packPaths[name] = path.join(packFolder, name);
    await writeTestPack(packPaths[name], packEntries);
  }
  (appData as any).allMods = Object.entries(packPaths).map(([name, packPath]) => ({ name, path: packPath }));
  const packPath = packPaths["source.pack"];
  return {
    directory,
    packPath,
    packPaths,
    dataDirectory: path.join(directory, "data"),
    cleanup: async () => {
      await rm(directory, { recursive: true, force: true });
      await rm(packFolder, { recursive: true, force: true });
    },
  };
};

export const restoreEnvironment = () => {
  writableAppData().currentGame = originalCurrentGame;
  appData.gamesToGameFolderPaths.wh3.gamePath = originalGamePath;
  (appData as any).allMods = originalAllMods;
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

/** Source pack node plus Table Selection of `tables`, ready to extend. */
export const sourceNodes = (tables: string, packs = "source.pack") => [
  node("packs", "packedfiles", { textValue: packs }),
  node("select", "tableselection", { textValue: tables }),
];
export const sourceEdges = () => [edge("packs", "select")];

export const runGraph = async (
  nodes: any[],
  connections: any[],
  context = createFlowExecutionContext(),
  resetCounters = true,
) => {
  const run = await executeNodeGraph({ nodes, connections, executionContext: context, resetCounters });
  return { run, context, result: (id: string) => run.executionResults.get(id) as any };
};

export const saveNode = (id: string, packName: string, extra: Record<string, unknown> = {}) =>
  node(id, "savechanges", { packName, openInWindows: false, ...extra });
