// S4a: the Rust pack writer and from-scratch DB/LOC encoders against the TypeScript writers (byte parity).
//  - synthetic case: always runs when the addon is available;
//  - fixture case: the 14 profiling mods of test/helpers/compatPacks.ts, skipped (and reported) per missing mod.
// Outputs go to an OS temp dir and are deleted. Nothing under the game or Workshop folders is written.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { createHash } from "node:crypto";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import { getSchemaForGame } from "../src/schema";
import { LocVersion, type DBField, type DBVersion, type Field, type SchemaField } from "../src/packFileTypes";
import { parseTypeBufferExact, readDbTablePreamble, serializePackFileDataToBuffer } from "../src/packCore/dbCodec";
import { openRawPackReadSession, readPackIndex, rewritePackFromIndex, writeRawPack } from "../src/packCore/packFile";
import type { RawPackWriteEntry } from "../src/packCore/types";
import {
  encodeDbTableNative,
  encodeLocTableNative,
  reencodeDbTableGuiNative,
  reencodeLocTableGuiNative,
  rewritePackNative,
  writePackNative,
  type NativePackAdditionInput,
} from "../src/packCore/nativePackWrite";
import { parseDBTablePath, resolveParsedDBVersion } from "../src/utility/packFileHelpers";
import { resolveCompatPackPaths } from "./helpers/compatPacks";

const binding = getNativeBinding();
const GAME = "wh3" as const;

// ---- helpers ----

const gcNow = (() => {
  try {
    v8.setFlagsFromString("--expose-gc");
    return vm.runInNewContext("gc") as () => void;
  } catch {
    return () => undefined;
  }
})();

const prng = (seed: number) => {
  let a = seed >>> 0;
  return () => {
    a = (a + 0x6d2b79f5) >>> 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
};

const randomBytes = (seed: number, length: number) => {
  const next = prng(seed);
  return Buffer.from(Array.from({ length }, () => Math.floor(next() * 256)));
};

const hashFile = async (file: string) => {
  const hash = createHash("sha256");
  for await (const chunk of fs.createReadStream(file)) hash.update(chunk as Buffer);
  return hash.digest("hex");
};

const sameFile = async (a: string, b: string) => {
  if (fs.statSync(a).size !== fs.statSync(b).size) return false;
  return (await hashFile(a)) === (await hashFile(b));
};

type Scenario = {
  name: string;
  additions: (existing: string[]) => RawPackWriteEntry[];
  options: (existing: string[]) => {
    replaceDuplicates?: boolean;
    removedFileNames?: string[];
    dependencyPacks?: string[];
    packType?: "mod" | "movie";
  };
  /** Minimum number of existing entries the scenario needs. */
  needs: number;
};

const scenarios: Scenario[] = [
  { name: "a: no changes", additions: () => [], options: () => ({}), needs: 0 },
  {
    name: "b: replace 2, add 2 (one compressed), remove 1",
    needs: 3,
    additions: (existing) => [
      { name: existing[0], buffer: randomBytes(1, 123), is_compressed: false },
      {
        name: existing[Math.floor(existing.length / 2)].toUpperCase().replaceAll("\\", "/"),
        buffer: randomBytes(2, 77),
      },
      { name: "whmm_s4a\\new_text.txt", buffer: randomBytes(3, 40), is_compressed: false },
      { name: "whmm_s4a\\new_blob.bin", buffer: randomBytes(4, 55), is_compressed: true },
    ],
    options: (existing) => ({ replaceDuplicates: true, removedFileNames: [existing[existing.length - 1]] }),
  },
  {
    name: "c: dependency list change",
    needs: 0,
    additions: () => [],
    options: () => ({ dependencyPacks: ["whmm_dep_a.pack", "whmm_dep_é.pack"] }),
  },
];

const toNativeAdditions = (additions: RawPackWriteEntry[], compressionSupported: boolean): NativePackAdditionInput[] =>
  additions.map((a) => ({
    name: a.name,
    bytes: a.buffer!,
    isCompressed: compressionSupported && a.is_compressed === true,
    ...(a.file_name_hash === undefined ? {} : { fileNameHash: a.file_name_hash }),
  }));

/** Runs one scenario on both writers; returns undefined when identical, otherwise a description. */
const compareRewrite = async (packPath: string, scenario: Scenario, tmp: string): Promise<string | undefined> => {
  const pack = readPackIndex(packPath, { game: GAME });
  const names = pack.entries.map((e) => e.name);
  if (names.length < scenario.needs) return undefined;
  const additions = scenario.additions(names);
  const options = scenario.options(names);
  const tsOut = path.join(tmp, "ts.pack");
  const rustOut = path.join(tmp, "rust.pack");
  let tsError: string | undefined;
  let rustError: string | undefined;
  try {
    await rewritePackFromIndex(tsOut, pack, additions, options);
  } catch (e) {
    tsError = (e as Error).message;
  }
  try {
    rewritePackNative(rustOut, packPath, GAME, toNativeAdditions(additions, true), options);
  } catch (e) {
    rustError = (e as Error).message;
  }
  try {
    if (tsError !== undefined || rustError !== undefined) {
      return tsError === rustError ? undefined : `error differs: ts=${tsError} rust=${rustError}`;
    }
    return (await sameFile(tsOut, rustOut)) ? undefined : "bytes differ";
  } finally {
    fs.rmSync(tsOut, { force: true });
    fs.rmSync(rustOut, { force: true });
  }
};

// ---- the GUI parse + serialize on the TypeScript side (readDBPackedFiles / readLoc + serializePackFileDataToBuffer) ----

const guiFields = (buffer: Buffer, pos: number, type: DBVersion["fields"][number]["field_type"]) => {
  const result = parseTypeBufferExact(buffer, pos, type, undefined, { strict: false, legacyGuiEncoding: true });
  // parseTypeBuffer: the GUI exposes I64 as Numbers.
  const fields: Field[] = result.fields.map((f) =>
    f.type === "I64" && typeof f.val === "string" ? { ...f, val: Number(f.val) } : f,
  );
  return { fields, next: result.nextPosition };
};

const tsGuiDb = (buffer: Buffer, name: string, versions: DBVersion[]): Buffer | "skip" => {
  const preamble = readDbTablePreamble(buffer);
  const dbversion = resolveParsedDBVersion(preamble.version, versions);
  if (!dbversion) return "skip";
  let pos = preamble.dataPosition;
  const schemaFields: SchemaField[] = [];
  for (let i = 0; i < preamble.rowCount; i++) {
    for (const field of dbversion.fields) {
      const r = guiFields(buffer, pos, field.field_type);
      pos = r.next;
      schemaFields.push({ type: field.field_type, fields: r.fields });
    }
  }
  return serializePackFileDataToBuffer({
    name,
    schemaFields,
    tableSchema: dbversion,
    version: preamble.version,
    dbPreamble: preamble.bytes,
  });
};

const tsGuiLoc = (buffer: Buffer, name: string): Buffer => {
  if (buffer.subarray(0, 2).toString("hex") !== "fffe") throw new Error("FF FE marker is wrong!");
  if (buffer.subarray(2, 5).toString("hex") !== "4c4f43") throw new Error("LOC marker is wrong!");
  let pos = 10;
  const entryCount = buffer.readInt32LE(pos);
  pos += 4;
  const schemaFields: SchemaField[] = [];
  for (let i = 0; i < entryCount; i++) {
    for (const field of LocVersion.fields) {
      const r = guiFields(buffer, pos, field.field_type);
      pos = r.next;
      schemaFields.push({ type: field.field_type, fields: r.fields });
    }
  }
  return serializePackFileDataToBuffer({ name, schemaFields, tableSchema: LocVersion });
};

const attempt = <T>(f: () => T): { ok: true; value: T } | { ok: false; message: string } => {
  try {
    return { ok: true, value: f() };
  } catch (e) {
    return { ok: false, message: (e as Error).message };
  }
};

type Buckets = Record<string, { count: number; samples: string[] }>;
const bump = (buckets: Buckets, key: string, sample: string) => {
  const b = (buckets[key] ??= { count: 0, samples: [] });
  b.count++;
  if (b.samples.length < 5) b.samples.push(sample);
};

/** Compares GUI re-serialisation: Rust vs TS vs the original bytes. */
const classifyTable = (
  buckets: Buckets,
  label: string,
  original: Buffer,
  ts: { ok: true; value: Buffer } | { ok: false; message: string },
  rust: { ok: true; value: Buffer } | { ok: false; message: string },
) => {
  if (!ts.ok || !rust.ok) {
    if (!ts.ok && !rust.ok)
      bump(
        buckets,
        "both fail (same outcome, message may differ)",
        `${label}: ts=${ts.message} | rust=${rust.message}`.slice(0, 300),
      );
    else
      bump(
        buckets,
        "OUTCOME DIFFERS (one side fails)",
        `${label}: ts=${ts.ok ? "ok" : ts.message} | rust=${rust.ok ? "ok" : rust.message}`.slice(0, 300),
      );
    return;
  }
  if (!ts.value.equals(rust.value)) {
    bump(buckets, "RUST != TS", `${label}: ts ${ts.value.length} bytes, rust ${rust.value.length} bytes`);
    return;
  }
  if (ts.value.equals(original)) {
    bump(buckets, "equal, and equal to original", label);
  } else if (original.subarray(0, ts.value.length).equals(ts.value)) {
    bump(buckets, "equal (both drop trailing bytes of the original)", label);
  } else if (original.length === ts.value.length) {
    bump(buckets, "equal (both rewrite cells differently from the original, same length)", label);
  } else {
    bump(buckets, "equal (both re-encode cells, e.g. Latin-1 StringU8 to UTF-8)", label);
  }
};

// ---- synthetic fixtures ----

const field = (name: string, field_type: DBVersion["fields"][number]["field_type"], is_key = false): DBField => ({
  name,
  field_type,
  is_key,
  default_value: "",
  is_filename: false,
  is_reference: null,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});

const synthSchema: DBVersion = {
  version: 4,
  fields: [
    field("key", "StringU8", true),
    field("opt", "OptionalStringU8"),
    field("n", "I32"),
    field("big", "I64"),
    field("f", "F32"),
    field("flag", "Boolean"),
    field("wide", "StringU16"),
  ],
};

const u8Fields = (s: string): Field[] => [
  { type: "Int16", val: Buffer.byteLength(s, "utf8") },
  { type: "String", val: s },
];

const synthRows = [
  ["plain", null, 1, "9007199254740993", 1.5, 1, "wide"],
  ["héllo 世界 \u{1f600}", "opté", -7, "-5", -0.25, 0, "世"],
  ["", "", 0, "0", 0, 0, ""],
] as const;

const tsSynthTable = (rows: typeof synthRows, version?: number): Buffer => {
  const schemaFields: SchemaField[] = [];
  for (const [key, opt, n, big, f, flag, wide] of rows) {
    schemaFields.push({ type: "StringU8", fields: u8Fields(key) });
    schemaFields.push({
      type: "OptionalStringU8",
      fields: opt === null ? [{ type: "Int8", val: 0 }] : [{ type: "Int8", val: 1 }, ...u8Fields(opt)],
    });
    schemaFields.push({ type: "I32", fields: [{ type: "I32", val: n }] });
    schemaFields.push({ type: "I64", fields: [{ type: "I64", val: big }] });
    schemaFields.push({ type: "F32", fields: [{ type: "F32", val: f }] });
    schemaFields.push({ type: "Boolean", fields: [{ type: "UInt8", val: flag }] });
    schemaFields.push({ type: "StringU16", fields: [{ type: "String", val: wide }] });
  }
  return serializePackFileDataToBuffer({
    name: "db\\synth_tables\\t",
    schemaFields,
    tableSchema: synthSchema,
    version,
  });
};

describe.skipIf(!binding)("Rust pack writer and DB/LOC encoders: synthetic parity", () => {
  let tmp: string;
  beforeAll(() => {
    tmp = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s4a-synth-"));
  });
  afterAll(() => fs.rmSync(tmp, { recursive: true, force: true }));

  it("encodeDbTable equals serializePackFileDataToBuffer (version marker, no GUID)", () => {
    for (const version of [undefined, 4]) {
      const ts = tsSynthTable(synthRows, version);
      const rust = encodeDbTableNative({
        schema: synthSchema,
        rows: synthRows.map((r) => [...r]),
        ...(version === undefined ? {} : { version }),
      });
      expect(rust!.equals(ts)).toBe(true);
    }
    // Verbatim preamble (a GUID) wins and matches the dbPreamble path.
    const guid = Buffer.from([0xfd, 0xfe, 0xfc, 0xff, 2, 0, 0x41, 0, 0x42, 0]);
    const preamble = Buffer.concat([guid, Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 4, 0, 0, 0, 1])]);
    const tsFields = tsSynthTable(synthRows, 4).subarray(9 + 4);
    const expected = Buffer.concat([preamble, Buffer.from([3, 0, 0, 0]), tsFields]);
    const rust = encodeDbTableNative({ schema: synthSchema, rows: synthRows.map((r) => [...r]), preamble });
    expect(rust!.equals(expected)).toBe(true);
  });

  it("StringU8 length is UTF-8 bytes and over 0xffff is an error with the TS message", () => {
    const schema: DBVersion = { version: 1, fields: [field("s", "StringU8"), field("o", "OptionalStringU8")] };
    const tooLong = "é".repeat(32768);
    const ts = attempt(() =>
      serializePackFileDataToBuffer({
        name: "x",
        tableSchema: schema,
        schemaFields: [
          { type: "StringU8", fields: u8Fields(tooLong) },
          { type: "OptionalStringU8", fields: [{ type: "Int8", val: 0 }] },
        ],
      }),
    );
    const rust = attempt(() => encodeDbTableNative({ schema, rows: [[tooLong, null]] }));
    expect(ts).toEqual({ ok: false, message: "StringU8 value is too long: 65536 bytes" });
    expect(rust).toEqual(ts);
    const okLen = "a".repeat(65535);
    const tsOk = serializePackFileDataToBuffer({
      name: "x",
      tableSchema: schema,
      schemaFields: [
        { type: "StringU8", fields: u8Fields(okLen) },
        { type: "OptionalStringU8", fields: [{ type: "Int8", val: 1 }, ...u8Fields("é")] },
      ],
    });
    expect(encodeDbTableNative({ schema, rows: [[okLen, "é"]] })!.equals(tsOk)).toBe(true);
  });

  it("encodeLocTable equals the TS loc serialisation", () => {
    const rows = [
      ["key_a", "Täxt \u{1f600}", 1],
      ["", "", 0],
    ] as const;
    const schemaFields: SchemaField[] = rows.flatMap(
      ([k, t, b]) =>
        [
          { type: "StringU16", fields: [{ type: "String", val: k }] },
          { type: "StringU16", fields: [{ type: "String", val: t }] },
          { type: "Boolean", fields: [{ type: "UInt8", val: b }] },
        ] as SchemaField[],
    );
    const ts = serializePackFileDataToBuffer({ name: "text\\db\\a.loc", schemaFields, tableSchema: LocVersion });
    expect(encodeLocTableNative(rows.map((r) => [...r]))!.equals(ts)).toBe(true);
    expect(reencodeLocTableGuiNative(ts)!.equals(tsGuiLoc(ts, "a.loc"))).toBe(true);
  });

  it("GUI re-encode: Latin-1 fallback matches TS, untouched UTF-8 tables stay identical", () => {
    // The GUI reads I64 as a JS Number, so values above 2^53 are corrupted by the TS GUI round trip; Rust keeps them.
    const safeRows = synthRows.map((r) => [
      r[0],
      r[1],
      r[2],
      r[0] === "plain" ? "123" : r[3],
      r[4],
      r[5],
      r[6],
    ]) as unknown as typeof synthRows;
    const utf8 = tsSynthTable(safeRows, 4);
    const ts = tsGuiDb(utf8, "db\\synth_tables\\t", [synthSchema]) as Buffer;
    expect(ts.equals(utf8)).toBe(true);
    expect(reencodeDbTableGuiNative(utf8, synthSchema)!.equals(utf8)).toBe(true);
    const bigI64 = tsSynthTable(synthRows, 4);
    expect((tsGuiDb(bigI64, "db\\synth_tables\\t", [synthSchema]) as Buffer).equals(bigI64)).toBe(false);
    expect(reencodeDbTableGuiNative(bigI64, synthSchema)!.equals(bigI64)).toBe(true);
    // A legacy table whose first StringU8 holds Latin-1 bytes ("caf\xe9").
    const schema: DBVersion = { version: 4, fields: [field("s", "StringU8")] };
    const legacy = Buffer.concat([
      Buffer.from([0xfc, 0xfd, 0xfe, 0xff, 4, 0, 0, 0, 1, 1, 0, 0, 0, 4, 0]),
      Buffer.from([0x63, 0x61, 0x66, 0xe9]),
    ]);
    const tsLegacy = tsGuiDb(legacy, "db\\synth_tables\\t", [schema]) as Buffer;
    const rustLegacy = reencodeDbTableGuiNative(legacy, schema)!;
    expect(rustLegacy.equals(tsLegacy)).toBe(true);
    expect(tsLegacy.equals(legacy)).toBe(false);
    expect(tsLegacy.subarray(-7).toString("hex")).toBe("0500636166c3a9");
  });

  it("rewrite scenarios a/b/c on a synthetic pack: byte identical to rewritePackFromIndex", async () => {
    const source = path.join(tmp, "source.pack");
    const dbBytes = tsSynthTable(synthRows, 4);
    const entries: RawPackWriteEntry[] = [
      { name: "db\\synth_tables\\t", buffer: dbBytes, is_compressed: false },
      { name: "text\\a.txt", buffer: randomBytes(10, 300), is_compressed: true },
      { name: "text\\bé.txt", buffer: randomBytes(11, 5), is_compressed: false },
      { name: "ui\\z.png", buffer: randomBytes(12, 2000), is_compressed: false },
    ];
    await writeRawPack(source, entries, {
      game: GAME,
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
      dependencies: ["orig_dep.pack"],
      trailingBytes: Buffer.from([1, 2, 3]),
    });
    // The Rust writer reproduces the TS writer from the same inputs.
    const pack = readPackIndex(source, { game: GAME });
    const rebuilt = path.join(tmp, "rebuilt.pack");
    await rewritePackFromIndex(rebuilt, pack, []);
    expect(await sameFile(rebuilt, source)).toBe(true);
    for (const scenario of scenarios) {
      expect(await compareRewrite(source, scenario, tmp), scenario.name).toBeUndefined();
    }
    // packType movie.
    const tsOut = path.join(tmp, "m-ts.pack");
    const rustOut = path.join(tmp, "m-rust.pack");
    await rewritePackFromIndex(tsOut, pack, [], { packType: "movie" });
    rewritePackNative(rustOut, source, GAME, [], { packType: "movie" });
    expect(await sameFile(tsOut, rustOut)).toBe(true);
    // Same error text for an unsupported compressed entry in a PFH4 game is covered by the Rust tests.
  });

  it("writePackNative: new sorted pack equals writePackSorted semantics; append goes through a temp file", async () => {
    const out = path.join(tmp, "gui-new.pack");
    const adds: NativePackAdditionInput[] = [
      { name: "b\\2", bytes: randomBytes(20, 9), isCompressed: false },
      { name: "a\\1", bytes: randomBytes(21, 4), isCompressed: false },
    ];
    writePackNative(out, GAME, undefined, adds, { dependencyPacks: ["d.pack"] });
    const tsOut = path.join(tmp, "gui-new-ts.pack");
    await writeRawPack(
      tsOut,
      [adds[1], adds[0]].map((a) => ({ name: a.name, buffer: a.bytes, is_compressed: false })),
      {
        game: GAME,
        byteMask: 3,
        refFileCount: 0,
        headerBuffer: Buffer.from([0xff, 0xff, 0xff, 0x7f]),
        dependencies: ["d.pack"],
      },
    );
    expect(await sameFile(out, tsOut)).toBe(true);
    const more: NativePackAdditionInput[] = [{ name: "c\\3", bytes: randomBytes(22, 7), isCompressed: false }];
    writePackNative(out, GAME, out, more, {});
    const tsAppend = path.join(tmp, "gui-append-ts.pack");
    await rewritePackFromIndex(tsAppend, readPackIndex(tsOut, { game: GAME }), [
      { name: "c\\3", buffer: randomBytes(22, 7), is_compressed: false },
    ]);
    expect(await sameFile(out, tsAppend)).toBe(true);
    expect(fs.readdirSync(tmp).filter((n) => n.includes("whmm-tmp"))).toEqual([]);
  });

  it("validation messages equal the TS writer's", async () => {
    const out = path.join(tmp, "v.pack");
    const src = path.join(tmp, "v-src.pack");
    await writeRawPack(src, [{ name: "a", buffer: Buffer.from([1]) }], {
      game: GAME,
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.alloc(4),
      dependencies: [],
    });
    const pack = readPackIndex(src, { game: GAME });
    const cases: { adds: RawPackWriteEntry[]; dependencyPacks?: string[] }[] = [
      { adds: [{ name: "", buffer: Buffer.alloc(0) }] },
      { adds: [{ name: "a\0b", buffer: Buffer.alloc(0) }] },
      { adds: [], dependencyPacks: ["x\0y"] },
    ];
    for (const c of cases) {
      const ts = await rewritePackFromIndex(out, pack, c.adds, { dependencyPacks: c.dependencyPacks }).then(
        () => "ok",
        (e: Error) => e.message,
      );
      const rust = attempt(() =>
        rewritePackNative(out, src, GAME, toNativeAdditions(c.adds, true), { dependencyPacks: c.dependencyPacks }),
      );
      expect(rust.ok ? "ok" : rust.message).toBe(ts);
    }
  });
});

// ---- fixtures: the 14 profiling mods ----

const skipped: string[] = [];
// About 12 minutes on the real mods, so it runs only with WHMM_FIDELITY=1, like the other fidelity goldens.
const fidelity = process.env.WHMM_FIDELITY === "1";
const fixturePaths = binding && fidelity ? resolveCompatPackPaths((line) => skipped.push(line)).modPaths : [];

describe.skipIf(!binding || fixturePaths.length === 0)("Rust pack writer and DB/LOC encoders: profiling mods", () => {
  it(
    "rewrite scenarios and GUI DB/LOC re-encode match TypeScript byte for byte",
    async () => {
      const schemaMap = await getSchemaForGame(GAME);
      const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s4a-mods-"));
      const report: string[] = [...skipped];
      const rewriteResults: Record<string, { same: number; differ: string[]; skipped: number }> = {};
      const buckets: Buckets = {};
      let tables = 0;
      let locs = 0;
      let skippedNoSchema = 0;
      let nonTable = 0;
      try {
        for (const packPath of fixturePaths) {
          const name = path.basename(packPath);
          // (a), (b), (c) rewrites.
          for (const scenario of scenarios) {
            const r = (rewriteResults[scenario.name] ??= { same: 0, differ: [], skipped: 0 });
            const entryCount = readPackIndex(packPath, { game: GAME }).entries.length;
            if (entryCount < scenario.needs) {
              r.skipped++;
              report.push(`SKIPPED ${scenario.name} on ${name}: only ${entryCount} entries`);
              continue;
            }
            const diff = await compareRewrite(packPath, scenario, tmp);
            if (diff) r.differ.push(`${name}: ${diff}`);
            else r.same++;
          }
          // GUI DB/LOC re-serialisation.
          const pack = readPackIndex(packPath, { game: GAME });
          const session = await openRawPackReadSession(pack);
          try {
            for (const entry of pack.entries) {
              const lower = entry.name.toLowerCase();
              const isLoc = lower.endsWith(".loc");
              const parsedPath = isLoc ? undefined : parseDBTablePath(entry.name);
              const dbName = parsedPath && "dbName" in parsedPath ? (parsedPath.dbName as string) : undefined;
              if (!isLoc && (!dbName || !lower.startsWith("db\\"))) {
                nonTable++;
                continue;
              }
              const versions = isLoc ? undefined : schemaMap[dbName!];
              if (!isLoc && !versions) {
                skippedNoSchema++;
                continue;
              }
              const buffer = Buffer.from(await session.readPayload(entry));
              const label = `${name}:${entry.name}`;
              if (isLoc) {
                locs++;
                classifyTable(
                  buckets,
                  `LOC ${label}`,
                  buffer,
                  attempt(() => tsGuiLoc(buffer, entry.name)),
                  attempt(() => reencodeLocTableGuiNative(buffer)!),
                );
                continue;
              }
              const preambleVersion = attempt(() =>
                resolveParsedDBVersion(readDbTablePreamble(buffer).version, versions),
              );
              if (!preambleVersion.ok || !preambleVersion.value) {
                skippedNoSchema++;
                continue;
              }
              tables++;
              const chosen = preambleVersion.value;
              const ts = attempt(() => {
                const result = tsGuiDb(buffer, entry.name, versions!);
                if (result === "skip") throw new Error("skip");
                return result;
              });
              classifyTable(
                buckets,
                `DB ${label}`,
                buffer,
                ts,
                attempt(() => reencodeDbTableGuiNative(buffer, chosen)!),
              );
            }
          } finally {
            await session.close();
          }
          gcNow();
        }
      } finally {
        fs.rmSync(tmp, { recursive: true, force: true });
      }
      const summary = {
        mods: fixturePaths.map((p) => path.basename(p)),
        rewrite: rewriteResults,
        tables,
        locs,
        skippedNoSchema,
        nonTable,
        buckets: Object.fromEntries(
          Object.entries(buckets).map(([k, v]) => [k, { count: v.count, samples: v.samples }]),
        ),
        notes: report,
      };
      console.log(`S4A_PARITY ${JSON.stringify(summary, null, 1)}`);
      for (const r of Object.values(rewriteResults)) expect(r.differ).toEqual([]);
      expect(buckets["RUST != TS"]?.count ?? 0).toBe(0);
      expect(buckets["OUTCOME DIFFERS (one side fails)"]?.count ?? 0).toBe(0);
    },
    30 * 60 * 1000,
  );
});
