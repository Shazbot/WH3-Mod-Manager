// S4b-1: the Rust open-pack commands (`pack_open`, `pack_view`, `pack_files_list`, `pack_read_file`,
// `pack_rows_for_save`) against the TypeScript `readPack` + `getPackViewData` and the `getPackRowsForSave` logic.
//  - synthetic part (always runs when the addon is available): a pack that exercises every cell type, a partial
//    table, a table of an unknown version, spare tables, odd and damaged loc files;
//  - fixture part (WHMM_FIDELITY=1): every DB table and the locs of the 14 profiling mods, plus large vanilla `db.pack`
//    tables served through the vanilla DB cache. Read-only against the game and Workshop folders.
// The TypeScript side is normalised with JSON.stringify (`Buffer`s become number arrays, `undefined` keys and NaN
// vanish like they do on the wire); the Rust JSON is parsed and re-stringified the same way, so number formatting
// cannot differ. Differences are bucketed by the kind of path they occur at.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { createNativeBackend } from "../src/backend/native";
import { getNativeBinding } from "../src/native/loader";
import { compress } from "../src/native/zstd";
import { readDbTablePreamble, serializeDbTable, writeRawPack } from "../src/packCore";
import {
  chunkSchemaIntoRows,
  getDBVersion,
  getPackViewData,
  readDBPackedFilesFromIndex,
  readPack,
  resolveKeyValue,
} from "../src/packFileSerializer";
import { clonePackIndexForTable } from "../src/components/viewer/viewerPackIndex";
import { LocVersion, type DBVersion, type Field, type PackedFile, type SCHEMA_FIELD_TYPE } from "../src/packFileTypes";
import { DBNameToDBVersions, getSchemaFilePath, getSchemaForGame } from "../src/schema";
import { isLocPackedFilePath, parseDBTablePath, parseLiveDBTablePath } from "../src/utility/packFileHelpers";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../src/vanillaDbCache/exactBuild";
import { VANILLA_DB_CACHE_DECODER_REVISION, VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT } from "../src/vanillaDbCache/format";
import { createMemorySource, openVanillaDbCache } from "../src/vanillaDbCache/read";
import { readPackIndex } from "../src/packCore";
import { GAME_DIR, resolveCompatPackPaths } from "./helpers/compatPacks";

const binding = getNativeBinding();
const fidelity = process.env.WHMM_FIDELITY === "1";

const gcNow = (() => {
  try {
    v8.setFlagsFromString("--expose-gc");
    return vm.runInNewContext("gc") as () => void;
  } catch {
    return () => undefined;
  }
})();

// ---- Rust side ----

type Backend = ReturnType<typeof createNativeBackend>;
const newBackend = (): Backend =>
  createNativeBackend(
    () => undefined,
    () => undefined,
  );
const rust = (backend: Backend, name: string, args: object): Promise<string> =>
  backend.command(name, JSON.stringify(args), null);

// ---- normalisation and diffing ----

const wireJson = (value: unknown): string =>
  JSON.stringify(value, (_key, v) =>
    v &&
    typeof v === "object" &&
    (v as { type?: unknown }).type === "Buffer" &&
    Array.isArray((v as { data?: unknown }).data)
      ? (v as { data: unknown }).data
      : v,
  ) ?? "null";

interface Diff {
  path: string;
  ts: unknown;
  rust: unknown;
}

const firstDiff = (a: unknown, b: unknown, at = ""): Diff | undefined => {
  if (a === b) return undefined;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return { path: `${at}.length`, ts: a.length, rust: b.length };
    for (let i = 0; i < a.length; i++) {
      const d = firstDiff(a[i], b[i], `${at}[${i}]`);
      if (d) return d;
    }
    return undefined;
  }
  if (a && b && typeof a === "object" && typeof b === "object" && !Array.isArray(a) && !Array.isArray(b)) {
    const ka = Object.keys(a);
    const kb = Object.keys(b);
    if (ka.join("\u0000") !== kb.join("\u0000"))
      return { path: `${at}{keys}`, ts: ka.slice(0, 12), rust: kb.slice(0, 12) };
    for (const key of ka) {
      const d = firstDiff((a as Record<string, unknown>)[key], (b as Record<string, unknown>)[key], `${at}.${key}`);
      if (d) return d;
    }
    return undefined;
  }
  return { path: at, ts: a, rust: b };
};

/** A bucket label: the path with indexes and file names generalised. */
const bucketOf = (d: Diff) =>
  d.path.replace(/\[\d+\]/g, "[*]").replace(/packedFiles\.[^.]*(\.|$)/, "packedFiles.<file>$1");

interface Report {
  exact: number;
  differ: number;
  buckets: Map<string, { count: number; sample: string }>;
  /** Rust-only `parseError` / `readOnly` on a table that failed part way: not a difference, listed. */
  partial: Array<{ label: string; name: string; parseError: string; readOnly: boolean; rowCount: number }>;
}
const newReport = (): Report => ({ exact: 0, differ: 0, buckets: new Map(), partial: [] });

/** Removes the two new fields from the Rust side, recording them. */
const stripPartial = (view: unknown, label: string, report: Report, record = true) => {
  const files = (view as { packedFiles?: Record<string, Record<string, unknown>> } | null)?.packedFiles;
  for (const [name, file] of Object.entries(files ?? {})) {
    if ("parseError" in file || "readOnly" in file) {
      expect(file.readOnly, `${label} ${name}: parseError comes with readOnly`).toBe(true);
      expect(typeof file.parseError, `${label} ${name}: parseError is present`).toBe("string");
      const schemaFieldCount = (file.tableSchema as { fields?: unknown[] } | undefined)?.fields?.length ?? 0;
      if (record) {
        report.partial.push({
          label,
          name,
          parseError: file.parseError as string,
          readOnly: file.readOnly as boolean,
          rowCount:
            Array.isArray(file.schemaFields) && schemaFieldCount > 0
              ? Math.floor(file.schemaFields.length / schemaFieldCount)
              : 0,
        });
      }
      delete file.parseError;
      delete file.readOnly;
    }
  }
};

const compareView = (label: string, tsView: unknown, rustText: string, report: Report) => {
  const rustView = JSON.parse(rustText) as unknown;
  stripPartial(rustView, label, report);
  const tsNorm = JSON.parse(wireJson(tsView)) as unknown;
  stripPartial(tsNorm, label, report, false);
  const rustNorm = JSON.parse(JSON.stringify(rustView)) as unknown;
  if (JSON.stringify(tsNorm) === JSON.stringify(rustNorm)) {
    report.exact++;
    return;
  }
  const d = firstDiff(tsNorm, rustNorm) ?? { path: "?", ts: "?", rust: "?" };
  report.differ++;
  const bucket = bucketOf(d);
  const entry = report.buckets.get(bucket) ?? {
    count: 0,
    sample: `${label} ${d.path}: ts=${JSON.stringify(d.ts)?.slice(0, 160)} rust=${JSON.stringify(d.rust)?.slice(0, 160)}`,
  };
  entry.count++;
  report.buckets.set(bucket, entry);
};

const printReport = (title: string, report: Report) => {
  const lines = [
    `${title}: ${report.exact} exact, ${report.differ} differ, ${report.partial.length} partial tables (Rust parseError)`,
  ];
  for (const [bucket, { count, sample }] of report.buckets) lines.push(`  bucket ${bucket} x${count}: ${sample}`);
  for (const p of report.partial.slice(0, 20))
    lines.push(
      `  partial: ${p.label} ${p.name}: ${p.parseError.slice(0, 180)} (${p.rowCount} complete rows, readOnly=${p.readOnly})`,
    );
  console.info(lines.join("\n"));
};

const quiet = async <T>(fn: () => Promise<T>): Promise<T> => {
  const log = console.log;
  console.log = () => undefined;
  try {
    return await fn();
  } finally {
    console.log = log;
  }
};

// ---- TypeScript references (the logic of getPackData / getPackFilesList / getPackRowsForSave) ----

interface TableSel {
  dbName: string;
  dbSubname: string;
  dbFolder?: string;
}
const selPath = (t: TableSel) => `${t.dbFolder ?? "db"}\\${t.dbName}\\${t.dbSubname}`;

const tsTableView = (packPath: string, table: TableSel, getLocs = false) =>
  quiet(async () => {
    const pack = await readPack(packPath, {
      tablesToRead: [selPath(table)],
      readLocs: getLocs,
      skipVanillaIndexCache: true,
    });
    return getPackViewData(pack, table as never, getLocs);
  });

const tsLocsView = (packPath: string) =>
  quiet(async () => {
    const pack = await readPack(packPath, { skipParsingTables: true, readLocs: true, skipVanillaIndexCache: true });
    return getPackViewData(pack, undefined, true);
  });

const tsFilesList = async (packPath: string) =>
  (await quiet(() => readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true }))).packedFiles.map(
    (f) => f.name,
  );

const LOC_TABLE = "__loc__";
const tsRowsForSave = (packPath: string, tableNames: string[], includeLocs: boolean) =>
  quiet(async () => {
    const requestedTables = new Set(tableNames);
    const tablesToRead = tableNames.map((tableName) => `db\\${tableName}\\`);
    const pack = await readPack(packPath, { tablesToRead, readLocs: includeLocs, skipVanillaIndexCache: true });
    const filesByName = new Map<string, PackedFile>();
    for (const packedFile of pack.packedFiles) filesByName.set(packedFile.name.toLowerCase(), packedFile);
    const rowsByTable: Record<string, Array<Record<string, string>>> = {};
    const collectRows = (packedFile: PackedFile) => {
      let tableName: string | undefined;
      let tableSchema: DBVersion | undefined;
      if (isLocPackedFilePath(packedFile.name)) {
        if (!includeLocs) return;
        tableName = LOC_TABLE;
        tableSchema = LocVersion;
      } else {
        const parsed = parseLiveDBTablePath(packedFile.name);
        if (!parsed || !requestedTables.has(parsed.dbName)) return;
        tableName = parsed.dbName;
        tableSchema = packedFile.tableSchema ?? getDBVersion(packedFile);
      }
      if (!tableName || !tableSchema || !packedFile.schemaFields) return;
      for (const schemaRow of chunkSchemaIntoRows(packedFile.schemaFields, tableSchema)) {
        if (schemaRow.length !== tableSchema.fields.length) continue;
        const row: Record<string, string> = {};
        let complete = true;
        tableSchema.fields.forEach((field, index) => {
          const schemaField = schemaRow[index];
          if (!schemaField?.fields?.length) {
            complete = false;
            return;
          }
          row[field.name] = resolveKeyValue(field.field_type, schemaField.fields);
        });
        if (complete) (rowsByTable[tableName!] ||= []).push(row);
      }
    };
    for (const packedFile of filesByName.values()) collectRows(packedFile);
    return { fileNames: [...filesByName.values()].map((packedFile) => packedFile.name), rowsByTable };
  });

/** Everything the Rust side can be asked about one pack, compared with the TypeScript results. */
const compareWholePack = async (
  backend: Backend,
  packPath: string,
  schemaPath: string,
  report: Report,
  rowsReport: Report,
  limitTables = Infinity,
) => {
  const label = path.basename(packPath);
  const opened = JSON.parse(await rust(backend, "pack_open", { path: packPath, game: "wh3" })) as {
    tables: string[];
    packName: string;
  };
  const files = await tsFilesList(packPath);
  expect(opened.tables, `${label}: pack_open names`).toEqual(files);
  expect(
    JSON.parse(await rust(backend, "pack_files_list", { path: packPath, game: "wh3" })),
    `${label}: pack_files_list`,
  ).toEqual(files);

  const tableFiles = files.filter((name) => !isLocPackedFilePath(name) && parseDBTablePath(name) !== undefined);
  for (const name of tableFiles.slice(0, limitTables)) {
    const parsed = parseDBTablePath(name)!;
    const table: TableSel = {
      dbName: parsed.dbName,
      dbSubname: parsed.dbSubname,
      ...(parsed.dbFolder === "db" ? {} : { dbFolder: parsed.dbFolder }),
    };
    const ts = await tsTableView(packPath, table);
    const text = await rust(backend, "pack_view", {
      path: packPath,
      game: "wh3",
      schemaPath,
      selector: { kind: "table", ...table },
    });
    compareView(`${label}:${name}`, ts, text, report);
  }
  // all locs
  if (files.some((n) => n.endsWith(".loc"))) {
    const ts = await tsLocsView(packPath);
    const text = await rust(backend, "pack_view", { path: packPath, game: "wh3", schemaPath, getLocs: true });
    compareView(`${label}:locs`, ts, text, report);
  }
  // rows for save: a handful of tables, with and without locs
  const names = [...new Set(tableFiles.map((n) => parseLiveDBTablePath(n)?.dbName).filter((n): n is string => !!n))];
  for (const [tables, includeLocs] of [
    [names.slice(0, 6), true],
    [names.slice(-3), false],
  ] as const) {
    if (tables.length === 0) continue;
    const ts = await tsRowsForSave(packPath, [...tables], includeLocs);
    const text = await rust(backend, "pack_rows_for_save", {
      path: packPath,
      game: "wh3",
      schemaPath,
      tables,
      includeLocs,
    });
    compareView(`${label}:rowsForSave(${tables.join(",")},${includeLocs})`, ts, text, rowsReport);
  }
};

// ---- the synthetic pack ----

const GAME = "wh3" as const;
const S = (type: SCHEMA_FIELD_TYPE, name: string, key = false) => ({
  name,
  field_type: type,
  is_key: key,
  default_value: "",
  is_filename: false,
  is_reference: name === "ref" ? ["target", "key"] : [],
  description: "d",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: name === "key" ? { "10": "ten", "2": "two", z: "last", "01": "lead" } : {},
});
const synFields = [
  S("StringU8", "key", true),
  S("Boolean", "flag"),
  S("I16", "short"),
  S("I32", "int"),
  S("I64", "big"),
  S("F32", "single"),
  S("F64", "double"),
  S("ColourRGB", "colour"),
  S("StringU16", "wide"),
  S("OptionalStringU8", "opt"),
  S("StringU8", "ref"),
];
const synDefinitions = {
  syn_tables: [
    { version: 0, fields: synFields.slice(0, 3) },
    { version: 2, fields: synFields },
    { version: 1, fields: synFields.slice(0, 5) },
  ],
  flag_tables: [{ version: 0, fields: [synFields[9], synFields[2]] }],
};

const strField = (value: string): Field[] => [
  { type: "Int16", val: Buffer.byteLength(value) },
  { type: "String", val: value },
];
const optField = (value: string | null): Field[] =>
  value === null ? [{ type: "Int8", val: 0 }] : [{ type: "Int8", val: 1 }, ...strField(value)];
const synRow = (key: string, n: number, big: string, wide: string, opt: string | null, single = 1.5): Field[][] => [
  strField(key),
  [{ type: "UInt8", val: n % 2 }],
  [{ type: "I16", val: -n }],
  [{ type: "I32", val: n * 1000 }],
  [{ type: "I64", val: big }],
  [{ type: "F32", val: single }],
  [{ type: "F64", val: n + 0.001 }],
  [{ type: "I32", val: 0x336699 }],
  [{ type: "String", val: wide }],
  optField(opt),
  strField(`ref_${key}`),
];

const buildSyntheticPack = async (dir: string) => {
  const v2 = synDefinitions.syn_tables[1] as unknown as DBVersion;
  const v1 = synDefinitions.syn_tables[2] as unknown as DBVersion;
  const rows = [
    synRow("a", 1, "9007199254740993", "wide a", "x"),
    synRow("caf_X", 2, "-9223372036854775808", "lone \ud800 half", ""),
    synRow("c", 3, "5", "ünï \u{1f600}", null, Number.NaN),
    synRow("d", 4, "123", "", "ö", Number.POSITIVE_INFINITY),
  ];
  const full = serializeDbTable(v2, rows, { version: 2 });
  // an invalid UTF-8 byte inside the second key: the GUI reads it as Latin-1 (the length stays the byte count)
  const at = full.indexOf(Buffer.from("caf_X"));
  full[at + 4] = 0xe9;
  // an OptionalStringU8 flag of 2 inside the last row
  const guidPreamble = Buffer.concat([
    Buffer.from([0xfd, 0xfe, 0xfc, 0xff, 2, 0]),
    Buffer.from("abcd"),
    Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 2, 0, 0, 0, 1]),
  ]);
  const withGuid = serializeDbTable(v2, rows.slice(0, 2), { preamble: guidPreamble });
  const partial = serializeDbTable(v2, rows, { version: 2 });
  const partialBoundary = serializeDbTable(v2, [synRow("boundary", 8, "8", "", null)], { version: 2 });
  const partialBoundaryPreamble = readDbTablePreamble(partialBoundary);
  partialBoundary.writeInt32LE(2, partialBoundaryPreamble.dataPosition - 4);
  const old = serializeDbTable(v1, [synRow("o", 1, "7", "", null).slice(0, 5)], { version: 1 });
  const newer = serializeDbTable(v2, rows.slice(0, 1), { version: 9 });
  const unversioned = serializeDbTable({ version: 0, fields: synFields.slice(0, 3) } as DBVersion, [
    synRow("u", 1, "0", "", null).slice(0, 3),
  ]);
  const flagTwo = Buffer.from(
    serializeDbTable(
      synDefinitions.flag_tables[0] as unknown as DBVersion,
      [[optField("zz"), [{ type: "I16", val: 7 }]]],
      { version: 0 },
    ),
  );
  const flagAt = flagTwo.indexOf(Buffer.from([1, 2, 0, 0x7a, 0x7a]));
  flagTwo[flagAt] = 2;
  const loc = (rows2: Array<[string, string]>, cut = 0) => {
    const units = (s: string) => Buffer.from(s, "utf16le");
    const parts = [Buffer.from([0xff, 0xfe, 0x4c, 0x4f, 0x43, 0, 1, 0, 0, 0]), Buffer.alloc(4)];
    parts[1].writeInt32LE(rows2.length);
    for (const [k, t] of rows2) {
      for (const s of [k, t]) {
        const len = Buffer.alloc(2);
        len.writeUInt16LE(s.length);
        parts.push(len, units(s));
      }
      parts.push(Buffer.from([0]));
    }
    const all = Buffer.concat(parts);
    return cut ? all.subarray(0, all.length - cut) : all;
  };
  const badMarker = loc([["k", "v"]]);
  badMarker[2] = 0x58;
  const file = path.join(dir, "synthetic.pack");
  await writeRawPack(
    file,
    [
      { name: "db\\syn_tables\\data__", buffer: full },
      { name: "db\\syn_tables\\data__2", buffer: withGuid },
      {
        name: "db\\syn_tables\\cache",
        buffer: serializeDbTable(
          v2,
          [synRow("cache_a", 31, "31", "cached", "yes"), synRow("cache_b", 32, "32", "cached", null)],
          { version: 2 },
        ),
      },
      {
        name: "db\\syn_tables\\cache2",
        buffer: serializeDbTable(v2, [synRow("sibling", 33, "33", "index only", null)], { version: 2 }),
      },
      { name: "db\\syn_tables\\partial", buffer: partial.subarray(0, partial.length - 5) },
      { name: "db\\syn_tables\\partial_boundary", buffer: partialBoundary },
      { name: "db\\syn_tables\\old", buffer: old },
      { name: "db\\syn_tables\\newer", buffer: newer },
      { name: "db\\syn_tables\\unversioned", buffer: unversioned },
      { name: "db\\flag_tables\\data__", buffer: flagTwo },
      { name: "db\\syn_tables\\empty", buffer: serializeDbTable(v2, [], { version: 2 }) },
      { name: "db\\no_schema_tables\\data__", buffer: Buffer.from([1, 0, 0, 0, 0]) },
      { name: "unusedtables\\syn_tables\\spare", buffer: serializeDbTable(v2, rows.slice(2), { version: 2 }) },
      {
        name: "text\\db\\mod.loc",
        buffer: loc([
          ["k1", "one"],
          ["k2", "two \ud800 \u{1f600}"],
          ["k3", "ü"],
        ]),
      },
      {
        name: "text\\db\\cut.loc",
        buffer: loc(
          [
            ["k1", "one"],
            ["k2", "two"],
            ["k3", "three"],
          ],
          5,
        ),
      },
      { name: "text\\db\\bad.loc", buffer: badMarker },
      { name: "script\\x.lua", buffer: Buffer.from("print('hi')\n") },
      { name: "ui\\text.txt", buffer: Buffer.concat([Buffer.from([0xff, 0xfe]), Buffer.from("wide text", "utf16le")]) },
      { name: "ui\\surrogate.txt", buffer: Buffer.from([0xff, 0xfe, 0x61, 0x00, 0x00, 0xd8, 0x62, 0x00, 0x43]) },
    ],
    { game: GAME, byteMask: 3, refFileCount: 0, headerBuffer: Buffer.from([255, 255, 255, 127]), dependencies: [] },
  );
  return file;
};

const syntheticSchema = async (dir: string) => {
  const schemaPath = path.join(dir, "schema_wh3.json.zst");
  fs.writeFileSync(
    schemaPath,
    Buffer.from(await compress(Buffer.from(JSON.stringify({ definitions: synDefinitions })))),
  );
  // what `processSchemaForGame` does to the loaded schema
  const processed = JSON.parse(JSON.stringify(synDefinitions)) as Record<string, DBVersion[]>;
  for (const versions of Object.values(processed)) {
    versions.sort((a, b) => b.version - a.version);
    for (const version of versions)
      for (const field of version.fields)
        if (field.is_reference && field.is_reference.length > 0)
          field.is_reference[0] = `${field.is_reference[0]}_tables`;
  }
  DBNameToDBVersions.wh3 = { ...DBNameToDBVersions.wh3, ...processed };
  return schemaPath;
};

describe.skipIf(!binding)("Rust pack view on a synthetic pack", () => {
  let dir: string;
  let originalSchema: typeof DBNameToDBVersions.wh3;
  beforeAll(() => {
    dir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s4b1-"));
    originalSchema = DBNameToDBVersions.wh3;
  });
  afterAll(() => {
    // The game's schema loader only runs when this map is empty.
    DBNameToDBVersions.wh3 = originalSchema;
    fs.rmSync(dir, { recursive: true, force: true });
  });

  it("pack_view, pack_files_list and pack_rows_for_save match the TypeScript", async () => {
    const schemaPath = await syntheticSchema(dir);
    const packPath = await buildSyntheticPack(dir);
    const partialTablePath = "db\\syn_tables\\partial";
    const partialBoundaryPath = "db\\syn_tables\\partial_boundary";
    const partialPack = await quiet(() =>
      readPack(packPath, { tablesToRead: [partialTablePath], skipVanillaIndexCache: true }),
    );
    const parsedPartial = partialPack.packedFiles.find((file) => file.name === partialTablePath)!;
    expect(parsedPartial).toMatchObject({ readOnly: true, parseError: expect.stringContaining("Truncated") });
    expect(parsedPartial.schemaFields?.length).toBeGreaterThan(0);
    const indexedPack = await quiet(() => readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true }));
    const indexedPartial = indexedPack.packedFiles.find((file) => file.name === partialTablePath)!;
    const directPartial = (await readDBPackedFilesFromIndex(packPath, [indexedPartial]))[0];
    expect(directPartial).toMatchObject({ readOnly: true, parseError: expect.stringContaining("Truncated") });
    const boundaryFile = indexedPack.packedFiles.find((file) => file.name === partialBoundaryPath)!;
    const boundaryRead = await quiet(() =>
      readPack(packPath, { tablesToRead: [partialBoundaryPath], skipVanillaIndexCache: true }),
    );
    const boundaryPartial = boundaryRead.packedFiles.find((file) => file.name === partialBoundaryPath)!;
    expect(boundaryPartial).toMatchObject({ readOnly: true, parseError: expect.stringContaining("Truncated") });
    expect(boundaryPartial.schemaFields).toHaveLength((synDefinitions.syn_tables[1] as DBVersion).fields.length);
    const directBoundary = (await readDBPackedFilesFromIndex(packPath, [boundaryFile]))[0];
    expect(directBoundary).toMatchObject({ readOnly: true, parseError: expect.stringContaining("Truncated") });
    const locPack = await quiet(() =>
      readPack(packPath, { skipParsingTables: true, readLocs: true, skipVanillaIndexCache: true }),
    );
    expect(locPack.packedFiles.find((file) => file.name === "text\\db\\cut.loc")).toMatchObject({
      readOnly: true,
      parseError: expect.any(String),
    });
    const backend = newBackend();
    const report = newReport();
    const rowsReport = newReport();
    await compareWholePack(backend, packPath, schemaPath, report, rowsReport);
    // a file selector, a prefix selector over both data__ files, a selector that finds nothing
    for (const selector of [
      { kind: "file", fileName: "db\\syn_tables\\data__2" },
      { kind: "table", dbName: "syn_tables", dbSubname: "data__" },
      { kind: "table", dbName: "syn_tables", dbSubname: "nothing" },
      { kind: "table", dbName: "syn_tables", dbSubname: "spare", dbFolder: "unusedtables" },
      { kind: "file", fileName: "script\\x.lua" },
      { kind: "table", dbName: "no_schema_tables", dbSubname: "data__" },
      { kind: "table", dbName: "syn_tables", dbSubname: "newer" },
    ] as const) {
      const sel = selector;
      const ts = await quiet(async () => {
        const pack = await readPack(packPath, {
          tablesToRead: [sel.kind === "file" ? sel.fileName : selPath(sel as TableSel)],
          skipVanillaIndexCache: true,
        });
        return getPackViewData(pack, sel.kind === "file" ? sel.fileName : (sel as never), false);
      });
      compareView(
        `selector ${JSON.stringify(sel)}`,
        ts,
        await rust(backend, "pack_view", { path: packPath, game: "wh3", schemaPath, selector: sel }),
        report,
      );
    }
    // a table with the locs
    for (const sel of [{ dbName: "syn_tables", dbSubname: "partial" }]) {
      const ts = await tsTableView(packPath, sel, true);
      compareView(
        "table+locs",
        ts,
        await rust(backend, "pack_view", {
          path: packPath,
          game: "wh3",
          schemaPath,
          getLocs: true,
          selector: { kind: "table", ...sel },
        }),
        report,
      );
    }
    printReport("synthetic pack_view", report);
    printReport("synthetic pack_rows_for_save", rowsReport);
    // every synthetic difference is explained here: none expected
    expect([...report.buckets.keys()]).toEqual([]);
    expect([...rowsReport.buckets.keys()]).toEqual([]);
    expect(report.partial).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          name: "db\\syn_tables\\partial",
          parseError: expect.stringContaining("Truncated"),
          readOnly: true,
          rowCount: 3,
        }),
        expect.objectContaining({
          name: "text\\db\\cut.loc",
          parseError: expect.any(String),
          readOnly: true,
          rowCount: 2,
        }),
        expect.objectContaining({
          name: "text\\db\\bad.loc",
          parseError: expect.any(String),
          readOnly: true,
          rowCount: 0,
        }),
      ]),
    );

    // a read of a file inside the pack, found case and slash insensitively, text decoded like decodePackedTextBuffer
    const read = JSON.parse(
      await rust(backend, "pack_read_file", {
        path: packPath,
        game: "wh3",
        fileName: "UI/Text.txt",
        wantText: true,
        wantBytes: true,
      }),
    ) as Record<string, unknown>;
    expect(read).toMatchObject({ found: true, name: "ui\\text.txt", text: "wide text" });
    expect(Buffer.from(read.bytesBase64 as string, "base64").length).toBe(2 + "wide text".length * 2);
    const surrogate = JSON.parse(
      await rust(backend, "pack_read_file", {
        path: packPath,
        game: "wh3",
        fileName: "ui\\surrogate.txt",
        wantText: true,
      }),
    ) as { text: string };
    expect(surrogate.text).toBe("a\ud800b");
    expect(
      JSON.parse(await rust(backend, "pack_read_file", { path: packPath, game: "wh3", fileName: "nope.txt" })),
    ).toEqual({ found: false });

    // The GUI cache path fills one exact descriptor. A prefix sibling stays index-only in the TypeScript viewer.
    const stat = fs.statSync(packPath, { bigint: true });
    const indexed = readPackIndex(packPath, { game: GAME });
    const cache = await buildVanillaDbCacheExactNative(binding!, {
      game: GAME,
      dbPackPath: packPath,
      pack: indexed,
      entries: selectVanillaDbTableEntries(indexed),
      identity: {
        game: GAME,
        dbPackPath: packPath,
        dbPackSize: Number(stat.size),
        dbPackMtimeMs: Number(stat.mtimeNs) / 1_000_000,
        dbPackMtimeNs: stat.mtimeNs.toString(),
        schemaHash: "synthetic-s4b1",
        sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
        decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
      },
      nativeSchema: binding!.NativeSchema.load(schemaPath),
    });
    const cachePath = path.join(dir, "synthetic-cache.bin");
    fs.writeFileSync(cachePath, cache.bytes);
    const tsReader = openVanillaDbCache(createMemorySource(cache.bytes));
    expect(tsReader).toBeDefined();
    const indexOnlyPack = await quiet(() =>
      readPack(packPath, { skipParsingTables: true, skipVanillaIndexCache: true }),
    );
    const cachedClone = clonePackIndexForTable(indexOnlyPack, "db\\syn_tables\\cache");
    expect(cachedClone).toBeDefined();
    const cachedMeta = tsReader!.getTableMeta("db\\syn_tables\\cache");
    const cachedRows = tsReader!.getTableRows("db\\syn_tables\\cache");
    expect(cachedMeta).toBeDefined();
    expect(cachedRows).toBeDefined();
    cachedClone!.packedFile.version = cachedMeta!.packedFileVersion;
    expect(getDBVersion(cachedClone!.packedFile)?.version).toBe(cachedMeta!.schemaVersion);
    cachedClone!.packedFile.schemaFields = cachedRows!.flat();
    const tsCached = getPackViewData(cachedClone!.pack, { dbName: "syn_tables", dbSubname: "cache" } as never, false);
    const cacheReport = newReport();
    const cachedText = await rust(backend, "pack_view", {
      path: packPath,
      game: GAME,
      schemaPath,
      selector: { kind: "table", dbName: "syn_tables", dbSubname: "cache" },
      vanillaDbCachePath: cachePath,
    });
    compareView("synthetic WDBC cache", tsCached, cachedText, cacheReport);
    expect(
      cacheReport.differ,
      "WDBC output matches cache-fed TypeScript, including its header-only prefix sibling",
    ).toBe(0);
    const cachedFiles = (JSON.parse(cachedText) as { packedFiles: Record<string, { schemaFields: unknown[] }> })
      .packedFiles;
    expect(cachedFiles["db\\syn_tables\\cache"].schemaFields).toHaveLength(cachedRows!.flat().length);
    expect(cachedFiles["db\\syn_tables\\cache2"].schemaFields).toHaveLength(0);

    const cacheSelector = { kind: "table", dbName: "syn_tables", dbSubname: "cache" };
    const directCacheTable = async (sourcePackPath: string, schema = schemaPath) =>
      rust(backend, "pack_view", { path: sourcePackPath, game: GAME, schemaPath: schema, selector: cacheSelector });
    // A cache from another source pack, a truncated/corrupt cache, and a schema with a changed key layout all fall back.
    const otherPackPath = path.join(dir, "other-source.pack");
    fs.copyFileSync(packPath, otherPackPath);
    const staleCacheResult = await rust(backend, "pack_view", {
      path: otherPackPath,
      game: GAME,
      schemaPath,
      selector: cacheSelector,
      vanillaDbCachePath: cachePath,
    });
    expect(JSON.parse(staleCacheResult)).toEqual(JSON.parse(await directCacheTable(otherPackPath)));

    const corruptCachePath = path.join(dir, "corrupt-cache.bin");
    fs.writeFileSync(corruptCachePath, cache.bytes.subarray(0, cache.bytes.length - 1));
    const corruptCacheResult = await rust(backend, "pack_view", {
      path: packPath,
      game: GAME,
      schemaPath,
      selector: cacheSelector,
      vanillaDbCachePath: corruptCachePath,
    });
    expect(JSON.parse(corruptCacheResult)).toEqual(JSON.parse(await directCacheTable(packPath)));

    const changedDefinitions = JSON.parse(JSON.stringify(synDefinitions)) as typeof synDefinitions;
    changedDefinitions.syn_tables[1].fields[0].is_key = false;
    const mismatchedSchemaPath = path.join(dir, "schema_mismatch.json.zst");
    fs.writeFileSync(
      mismatchedSchemaPath,
      Buffer.from(await compress(Buffer.from(JSON.stringify({ definitions: changedDefinitions })))),
    );
    const schemaMismatchResult = await rust(backend, "pack_view", {
      path: packPath,
      game: GAME,
      schemaPath: mismatchedSchemaPath,
      selector: cacheSelector,
      vanillaDbCachePath: cachePath,
    });
    expect(JSON.parse(schemaMismatchResult)).toEqual(
      JSON.parse(await directCacheTable(packPath, mismatchedSchemaPath)),
    );

    const staleMtime = Number(stat.mtimeNs) / 1_000_000 + 5000;
    fs.utimesSync(packPath, Date.now() / 1000, staleMtime / 1000);
    const staleStampResult = await rust(backend, "pack_view", {
      path: packPath,
      game: GAME,
      schemaPath,
      selector: cacheSelector,
      vanillaDbCachePath: cachePath,
    });
    expect(JSON.parse(staleStampResult)).toEqual(JSON.parse(await directCacheTable(packPath)));
    tsReader!.close();
    backend.releaseMemory?.();
  });

  it("a changed file is read again, an unchanged one is not", async () => {
    const schemaPath = await syntheticSchema(dir);
    const file = path.join(dir, "changing.pack");
    const meta = {
      game: GAME,
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [] as string[],
    };
    const v2 = synDefinitions.syn_tables[1] as unknown as DBVersion;
    await writeRawPack(
      file,
      [{ name: "db\\syn_tables\\t", buffer: serializeDbTable(v2, [synRow("one", 1, "1", "w", null)], { version: 2 }) }],
      meta,
    );
    const backend = newBackend();
    const view = async () =>
      (
        JSON.parse(
          await rust(backend, "pack_view", {
            path: file,
            game: "wh3",
            schemaPath,
            selector: { kind: "file", fileName: "db\\syn_tables\\t" },
          }),
        ) as {
          packedFiles: Record<string, { schemaFields: unknown[] }>;
        }
      ).packedFiles["db\\syn_tables\\t"].schemaFields.length;
    expect(await view()).toBe(11);
    await writeRawPack(
      file,
      [
        {
          name: "db\\syn_tables\\t",
          buffer: serializeDbTable(v2, [synRow("one", 1, "1", "w", null), synRow("two", 2, "2", "w", "t")], {
            version: 2,
          }),
        },
      ],
      meta,
    );
    expect(await view()).toBe(22);
    expect(JSON.parse(await rust(backend, "pack_close", { path: file }))).toEqual({ closed: true });
    expect(await view()).toBe(22);
    expect(JSON.parse(await rust(backend, "pack_invalidate", { path: file }))).toEqual({ closed: true });
    expect(await view()).toBe(22);
    backend.releaseMemory?.();
  });
});

// ---- fixtures ----

const skipped: string[] = [];
const fixturePaths = binding && fidelity ? resolveCompatPackPaths((line) => skipped.push(line)).modPaths : [];
const CHUNK = 2;

describe.skipIf(!binding || fixturePaths.length === 0)("Rust pack view on the profiling mods", () => {
  it(
    "every DB table, the locs, the file list and the rows for save match the TypeScript",
    { timeout: 3_600_000 },
    async () => {
      await getSchemaForGame(GAME);
      const schemaPath = getSchemaFilePath(GAME);
      const report = newReport();
      const rowsReport = newReport();
      const started = Date.now();
      for (let start = 0; start < fixturePaths.length; start += CHUNK) {
        for (const packPath of fixturePaths.slice(start, start + CHUNK)) {
          const backend = newBackend();
          const t0 = Date.now();
          await compareWholePack(backend, packPath, schemaPath, report, rowsReport);
          console.info(`${path.basename(packPath)}: done in ${((Date.now() - t0) / 1000).toFixed(1)}s`);
          backend.releaseMemory?.();
        }
        gcNow();
      }
      printReport("mods pack_view", report);
      printReport("mods pack_rows_for_save", rowsReport);
      console.info(`${skipped.join("\n")}\nelapsed ${((Date.now() - started) / 1000).toFixed(0)}s`);
      expect([...report.buckets.keys()], "unexplained differences in pack_view").toEqual([]);
      expect([...rowsReport.buckets.keys()], "unexplained differences in pack_rows_for_save").toEqual([]);
    },
  );
});

const dbPackPath = path.join(GAME_DIR, "data", "db.pack");
const haveVanilla = !!binding && fidelity && fs.existsSync(dbPackPath);

describe.skipIf(!haveVanilla)("Rust pack view of db.pack through the vanilla DB cache", () => {
  it("the largest tables served from the cache equal the pack parse", { timeout: 1_800_000 }, async () => {
    await getSchemaForGame(GAME);
    const schemaPath = getSchemaFilePath(GAME);
    // the user's cache, else one built from db.pack into the temp folder
    const userCache = path.join(process.env.APPDATA ?? "", "wh3mm", "vanilla-db-cache-wh3.bin");
    let cachePath = userCache;
    let temporary: string | undefined;
    const stat = fs.statSync(dbPackPath, { bigint: true });
    const pack = readPackIndex(dbPackPath, { game: GAME });
    const built = await buildVanillaDbCacheExactNative(binding!, {
      game: GAME,
      dbPackPath,
      pack,
      entries: selectVanillaDbTableEntries(pack),
      identity: {
        game: GAME,
        dbPackPath,
        dbPackSize: Number(stat.size),
        dbPackMtimeMs: Number(stat.mtimeNs) / 1_000_000,
        dbPackMtimeNs: stat.mtimeNs.toString(),
        schemaHash: "s4b1",
        sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
        decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
      },
      nativeSchema: binding!.NativeSchema.load(getSchemaFilePath(GAME)),
    });
    temporary = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s4b1-cache-"));
    cachePath = path.join(temporary, "vanilla-db-cache-wh3.bin");
    fs.writeFileSync(cachePath, built.bytes);
    void userCache;
    const backend = newBackend();
    try {
      const paths = (
        JSON.parse(await rust(backend, "vanilla_db_cache_table_paths", { path: cachePath })) as { paths: string[] }
      ).paths;
      const sized: Array<{ name: string; rows: number }> = [];
      for (const name of paths) {
        const meta = JSON.parse(
          await rust(backend, "vanilla_db_cache_table_meta", { path: cachePath, table: name }),
        ) as { rowCount: number } | null;
        if (meta && parseDBTablePath(name)) sized.push({ name, rows: meta.rowCount });
      }
      sized.sort((a, b) => b.rows - a.rows);
      const largest = sized.slice(0, 5);
      console.info(`largest vanilla tables: ${largest.map((t) => `${t.name} (${t.rows})`).join(", ")}`);
      const cacheReport = newReport();
      const parseReport = newReport();
      const tsReader = openVanillaDbCache(createMemorySource(built.bytes));
      expect(tsReader, "the generated WDBC opens in the TypeScript reader").toBeDefined();
      const indexedPack = await quiet(() =>
        readPack(dbPackPath, { skipParsingTables: true, skipVanillaIndexCache: true }),
      );
      for (const { name } of largest) {
        const parsed = parseDBTablePath(name)!;
        const table: TableSel = { dbName: parsed.dbName, dbSubname: parsed.dbSubname };
        const cloned = clonePackIndexForTable(indexedPack, name);
        expect(cloned, `indexed pack contains ${name}`).toBeDefined();
        const tsMeta = tsReader!.getTableMeta(name);
        const tsRows = tsReader!.getTableRows(name);
        expect(tsMeta, `WDBC contains ${name}`).toBeDefined();
        expect(tsRows, `WDBC decodes ${name}`).toBeDefined();
        cloned!.packedFile.version = tsMeta!.packedFileVersion;
        const viewerSchema = getDBVersion(cloned!.packedFile);
        expect(viewerSchema?.version, `${name}: cache schema version matches viewer`).toBe(tsMeta!.schemaVersion);
        expect(
          viewerSchema?.fields.map((field) => [field.name, field.field_type]),
          `${name}: cache layout matches viewer`,
        ).toEqual(tsMeta!.columns.map((column) => [column.name, column.fieldType]));
        cloned!.packedFile.schemaFields = tsRows!.flat();
        if (tsMeta!.guid != undefined) cloned!.packedFile.guid = tsMeta!.guid;
        const tsCached = getPackViewData(cloned!.pack, table as never, false);
        const tsDirect = await tsTableView(dbPackPath, table);
        const viaCache = await rust(backend, "pack_view", {
          path: dbPackPath,
          game: "wh3",
          schemaPath,
          selector: { kind: "table", ...table },
          vanillaDbCachePath: cachePath,
        });
        const viaPack = await rust(backend, "pack_view", {
          path: dbPackPath,
          game: "wh3",
          schemaPath,
          selector: { kind: "table", ...table },
        });
        compareView(`vanilla cache ${name}`, tsCached, viaCache, cacheReport);
        compareView(`vanilla parse ${name}`, tsDirect, viaPack, parseReport);
      }
      tsReader!.close();
      printReport("vanilla through the cache", cacheReport);
      printReport("vanilla parsed from db.pack", parseReport);
      expect([...parseReport.buckets.keys()]).toEqual([]);
      expect(cacheReport.exact, "Rust WDBC path matches cache-fed TypeScript viewer output").toBe(largest.length);
      expect(cacheReport.differ, "Rust WDBC path has no unexplained cache-fed differences").toBe(0);
    } finally {
      backend.releaseMemory?.();
      if (temporary) fs.rmSync(temporary, { recursive: true, force: true });
    }
  });
});

// ---- bench (WHMM_BENCH=1) ----

describe.skipIf(!binding || fixturePaths.length === 0 || process.env.WHMM_BENCH !== "1")("pack view bench", () => {
  it("cold and warm open + view of the largest table of the largest mod", { timeout: 600_000 }, async () => {
    await getSchemaForGame(GAME);
    const schemaPath = getSchemaFilePath(GAME);
    const largestMod = [...fixturePaths].sort((a, b) => fs.statSync(b).size - fs.statSync(a).size)[0];
    const index = readPackIndex(largestMod, { game: GAME });
    const tables = index.entries
      .filter(
        (e) =>
          !isLocPackedFilePath(e.name) &&
          parseDBTablePath(e.name) &&
          DBNameToDBVersions.wh3[parseDBTablePath(e.name)!.dbName],
      )
      .sort((a, b) => b.file_size - a.file_size);
    const entry = tables[0];
    const parsed = parseDBTablePath(entry.name)!;
    const table: TableSel = {
      dbName: parsed.dbName,
      dbSubname: parsed.dbSubname,
      ...(parsed.dbFolder === "db" ? {} : { dbFolder: parsed.dbFolder }),
    };
    const ms = async <T>(fn: () => Promise<T>): Promise<[number, T]> => {
      const t0 = performance.now();
      const value = await fn();
      return [performance.now() - t0, value];
    };
    const lines = [
      `largest mod ${path.basename(largestMod)} (${(fs.statSync(largestMod).size / 1048576).toFixed(1)} MB, ${index.entries.length} files), largest table ${entry.name} (${entry.file_size} bytes stored)`,
    ];
    for (const round of ["cold", "warm"]) {
      const [tsMs, view] = await ms(() => tsTableView(largestMod, table));
      const [tsWire] = await ms(async () => wireJson(view));
      lines.push(`${round} TS readPack + getPackViewData: ${tsMs.toFixed(0)} ms (+ ${tsWire.toFixed(0)} ms to JSON)`);
    }
    const backend = newBackend();
    let jsonBytes = 0;
    for (const round of ["cold", "warm", "warm"]) {
      const [openMs] = await ms(() => rust(backend, "pack_open", { path: largestMod, game: "wh3" }));
      const [viewMs, text] = await ms(() =>
        rust(backend, "pack_view", {
          path: largestMod,
          game: "wh3",
          schemaPath,
          selector: { kind: "table", ...table },
        }),
      );
      const [parseMs] = await ms(async () => JSON.parse(text));
      jsonBytes = text.length;
      lines.push(
        `${round} Rust pack_open ${openMs.toFixed(0)} ms + pack_view ${viewMs.toFixed(0)} ms (+ ${parseMs.toFixed(0)} ms JSON.parse of ${(jsonBytes / 1048576).toFixed(1)} MB)`,
      );
    }
    backend.releaseMemory?.();
    console.info(lines.join("\n"));
  });
});
