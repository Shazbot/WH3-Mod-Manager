import { mkdtemp, readFile, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import path from "node:path";

import type { DBField, DBVersion, SCHEMA_FIELD_TYPE } from "../../../../src/packFileTypes";
import type { SerializedConnection, SerializedNode } from "../../../../src/nodeGraph/types";
import { writeRawPack } from "../../../../src/packCore";
import type {
  FlowParityEnvironment,
  FlowParityFixture,
  FlowParityInput,
  FlowParityRun,
  FlowRunContext,
  RustExpectation,
  EngineTextSpot,
  FlowLaunchSpec,
} from "../types";

/** One column of a synthetic table. */
export interface Col {
  name: string;
  type: SCHEMA_FIELD_TYPE;
  key?: boolean;
  /** [table, column] the column refers to. */
  ref?: [string, string];
  filename?: boolean;
}

export const col = (name: string, type: SCHEMA_FIELD_TYPE, extra: Partial<Col> = {}): Col => ({ name, type, ...extra });

export const schemaOf = (cols: Col[], version = 1): DBVersion => ({
  version,
  fields: cols.map((column, index): DBField => ({
    name: column.name,
    field_type: column.type,
    is_key: column.key === true,
    default_value: "",
    is_filename: column.filename === true,
    is_reference: column.ref ? [...column.ref] : null,
    description: "",
    ca_order: index,
    is_bitwise: 0,
    enum_values: {},
  })),
});

const u16Text = (value: string) => {
  const bytes = Buffer.from(value, "utf8");
  const head = Buffer.alloc(2);
  head.writeUInt16LE(bytes.length);
  return Buffer.concat([head, bytes]);
};

const encodeValue = (type: SCHEMA_FIELD_TYPE, value: unknown): Buffer => {
  switch (type) {
    case "Boolean":
      return Buffer.from([value ? 1 : 0]);
    case "StringU8":
      return u16Text(String(value));
    case "StringU16": {
      const text = Buffer.from(String(value), "utf16le");
      const head = Buffer.alloc(2);
      head.writeUInt16LE(String(value).length);
      return Buffer.concat([head, text]);
    }
    case "I16": {
      const buffer = Buffer.alloc(2);
      buffer.writeInt16LE(Number(value));
      return buffer;
    }
    case "I32":
    case "ColourRGB": {
      const buffer = Buffer.alloc(4);
      buffer.writeInt32LE(Number(value));
      return buffer;
    }
    case "I64": {
      const buffer = Buffer.alloc(8);
      buffer.writeBigInt64LE(BigInt(value as number));
      return buffer;
    }
    case "F32": {
      const buffer = Buffer.alloc(4);
      buffer.writeFloatLE(Number(value));
      return buffer;
    }
    case "F64": {
      const buffer = Buffer.alloc(8);
      buffer.writeDoubleLE(Number(value));
      return buffer;
    }
    default:
      throw new Error(`parity fixture builder does not encode ${type}`);
  }
};

const VERSION_MARKER = Buffer.from([0xfc, 0xfd, 0xfe, 0xff]);

/**
 * A DB table file with the version marker, a flag byte of 1 and the rows encoded per `schema`.
 * `declaredRows` larger than the rows given makes the file stop partway (a partial table).
 */
export const dbTableBytes = (schema: DBVersion, rows: unknown[][], declaredRows = rows.length): Buffer => {
  const version = Buffer.alloc(4);
  version.writeInt32LE(schema.version);
  const count = Buffer.alloc(4);
  count.writeInt32LE(declaredRows);
  return Buffer.concat([
    VERSION_MARKER,
    version,
    Buffer.from([1]),
    count,
    ...rows.flatMap((row) => row.map((value, index) => encodeValue(schema.fields[index].field_type, value))),
  ]);
};

/** A LOC file with `key`, `text`, `tooltip` rows. */
export const locBytes = (rows: Array<[string, string]>): Buffer => {
  const header = Buffer.alloc(14);
  Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0x00]).copy(header, 0);
  header.writeInt32LE(1, 6);
  header.writeInt32LE(rows.length, 10);
  return Buffer.concat([
    header,
    ...rows.flatMap(([key, text]) => [encodeValue("StringU16", key), encodeValue("StringU16", text), Buffer.from([0])]),
  ]);
};

export interface PackEntry {
  name: string;
  buffer: Buffer;
}

/** `db\<table>\<file>` entry. */
export const dbEntry = (
  schema: DBVersion,
  table: string,
  fileName: string,
  rows: unknown[][],
  declaredRows?: number,
): PackEntry => ({
  name: `db\\${table}\\${fileName}`,
  buffer: dbTableBytes(schema, rows, declaredRows),
});

export const textEntry = (name: string, text: string | Buffer): PackEntry => ({
  name,
  buffer: Buffer.isBuffer(text) ? text : Buffer.from(text, "utf8"),
});

/** The bytes of a PFH5 pack holding `entries`, written the way the app writes raw packs. */
export const packBytes = async (entries: PackEntry[]): Promise<Buffer> => {
  const directory = await mkdtemp(path.join(tmpdir(), "whmm-flowparity-pack-"));
  try {
    const file = path.join(directory, "x.pack");
    await writeRawPack(file, entries, {
      game: "wh3",
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    });
    return await readFile(file);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
};

export const node = (id: string, type: string, data: Record<string, unknown> = {}): SerializedNode =>
  ({ id, type, position: { x: 0, y: 0 }, data: { label: id, type, ...data } }) as unknown as SerializedNode;

export const edge = (
  sourceId: string,
  targetId: string,
  sourceHandle?: string,
  targetHandle?: string,
): SerializedConnection =>
  ({
    id: `${sourceId}:${sourceHandle ?? ""}->${targetId}:${targetHandle ?? ""}`,
    sourceId,
    targetId,
    ...(sourceHandle ? { sourceHandle } : {}),
    ...(targetHandle ? { targetHandle } : {}),
  }) as SerializedConnection;

export interface FixtureSpec {
  name: string;
  description: string;
  context?: FlowRunContext;
  /** Pack bytes by file name; they become `packs/<name>`. */
  packs?: Record<string, PackEntry[]>;
  /** Pack bytes copied to `<GAME>\data\` (vanilla stand-ins, not mods). */
  dataPacks?: Record<string, PackEntry[]>;
  /** Mods that live in `<GAME>\data\`. */
  dataModPacks?: Record<string, PackEntry[]>;
  environment?: Partial<Omit<FlowParityEnvironment, "modPacks" | "dataPacks" | "schemas">> & {
    schemas?: Record<string, DBVersion[]>;
  };
  runs: FlowParityRun[];
  nodes: string[];
  rules?: string[];
  bugs?: string[];
  acceptedDifferences?: string[];
  /** Packs placed in the game folder before the run, by game-relative path (for example `whmm_flows/earlier.pack`). */
  seedPacks?: Record<string, PackEntry[]>;
  /** Extra binary files by fixture-relative path. */
  extraFiles?: Record<string, Buffer>;
  rustExpected?: RustExpectation;
  engineText?: EngineTextSpot[];
  launch?: FlowLaunchSpec;
}

/**
 * D-SLIM applies to every fixture (the compared result is slim by construction) and D-ATOMIC to every fixture that
 * has a Save Changes node (output packs are compared by bytes and decoded rows, never by how they were written).
 */
const withImplicitDifferences = (spec: FixtureSpec): string[] => {
  const ids = new Set(spec.acceptedDifferences ?? []);
  if (spec.engineText?.length) ids.add("D-ENGINE-TEXT");
  ids.add("D-SLIM");
  if (spec.runs.some((flow) => flow.nodes.some((graphNode) => graphNode.type === "savechanges"))) ids.add("D-ATOMIC");
  return [...ids].sort();
};

export const buildFixture = async (spec: FixtureSpec): Promise<FlowParityFixture> => {
  const files: Record<string, Buffer> = { ...(spec.extraFiles ?? {}) };
  for (const [name, entries] of Object.entries(spec.packs ?? {})) files[`packs/${name}`] = await packBytes(entries);
  for (const [name, entries] of Object.entries(spec.dataPacks ?? {})) files[`data/${name}`] = await packBytes(entries);
  for (const [name, entries] of Object.entries(spec.dataModPacks ?? {}))
    files[`data/${name}`] = await packBytes(entries);
  const seedFiles: Record<string, string> = {};
  for (const [gamePath, entries] of Object.entries(spec.seedPacks ?? {})) {
    seedFiles[gamePath] = `seed/${gamePath}`;
    files[`seed/${gamePath}`] = await packBytes(entries);
  }
  const input: FlowParityInput = {
    description: spec.description,
    context: spec.context ?? "manual",
    environment: {
      modPacks: Object.keys(spec.packs ?? {}),
      dataPacks: spec.dataPacks ? Object.keys(spec.dataPacks) : undefined,
      dataModPacks: spec.dataModPacks ? Object.keys(spec.dataModPacks) : undefined,
      schemas: {},
      ...(Object.keys(seedFiles).length ? { seedFiles } : {}),
      ...spec.environment,
    } as FlowParityEnvironment,
    runs: spec.runs,
    coverage: { nodes: spec.nodes, rules: spec.rules, bugs: spec.bugs },
    acceptedDifferences: withImplicitDifferences(spec),
    ...(spec.engineText ? { engineText: spec.engineText } : {}),
    ...(spec.launch ? { launch: spec.launch } : {}),
    ...(spec.rustExpected ? { rustExpected: spec.rustExpected } : {}),
  };
  if (input.environment.dataPacks === undefined) delete input.environment.dataPacks;
  if (input.environment.dataModPacks === undefined) delete input.environment.dataModPacks;
  return { name: spec.name, input, files };
};

/** Save Changes to `<GAME>\\whmm_flows\\<packName>.pack` (a flow execution id is set, as a launch or a prepared graph sets it). */
export const saveNode = (id: string, packName: string, extra: Record<string, unknown> = {}) =>
  node(id, "savechanges", { packName, flowExecutionId: "parity", openInWindows: false, ...extra });

/** Dump to TSV into `<GAME>\\<filename>.tsv`; a plain-text view of any table output. */
export const dumpNode = (id: string, filename: string, extra: Record<string, unknown> = {}) =>
  node(id, "dumptotsv", { filename, openInWindows: false, openInViewer: false, ...extra });

/** A packed flow file (`whmmflows\\<name>`), the way the editor writes it. */
export const flowEntry = (
  name: string,
  nodes: SerializedNode[],
  connections: SerializedConnection[],
  options: unknown[] = [],
  extra: Record<string, unknown> = {},
): PackEntry =>
  textEntry(
    `whmmflows\\${name}`,
    JSON.stringify({ version: "1.0.0", timestamp: 0, nodes, connections, options, ...extra }),
  );
