import { afterEach, beforeEach, describe, expect, it } from "vitest";
import * as crypto from "crypto";
import * as fs from "fs";
import * as nodePath from "path";
import * as os from "os";

import { getNativeBinding, resetNativeBindingForTests } from "../../src/native/loader";
import { buildVanillaDbCacheExact, buildVanillaDbCacheExactNative } from "../../src/vanillaDbCache/exactBuild";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import { dbTable, opt, s16, s8, schemaJson } from "../helpers/vanillaCacheSynthetic";
import {
  buildDbTables,
  dbDefinitions as definitions,
  dbIdentity as identity,
  prepareDbInput,
} from "../helpers/vanillaDbCacheFixtures";
import goldens from "../fixtures/vanillaCacheGoldens.json";

const binding = getNativeBinding();
const sha256 = (bytes: Uint8Array) => crypto.createHash("sha256").update(bytes).digest("hex");

let directory: string;
beforeEach(() => {
  directory = fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-native-dbcache-"));
});
afterEach(() => fs.rmSync(directory, { recursive: true, force: true }));

const prepare = (entries = buildDbTables()) => prepareDbInput(directory, entries);
const nativeBuild = async (input: Awaited<ReturnType<typeof prepare>>) =>
  buildVanillaDbCacheExactNative(binding!, {
    ...input,
    nativeSchema: binding!.NativeSchema.fromJson(schemaJson(definitions)),
  });

const readerRows = (bytes: Uint8Array) => {
  const reader = openVanillaDbCache(createMemorySource(bytes), identity);
  if (!reader) throw new Error("expected the cache to open");
  try {
    return reader.listTablePaths().map((path) => ({
      path,
      meta: reader.getTableMeta(path),
      rows: reader.getTableRows(path),
      // The typed view rejects non-finite numbers, which the numeric tables hold on purpose.
      typed: (() => {
        try {
          return reader.getTypedTableRows(path);
        } catch (error) {
          return (error as Error).message;
        }
      })(),
    }));
  } finally {
    reader.close();
  }
};

describe.skipIf(!binding)("native vanilla DB cache build", () => {
  // The goldens in test/fixtures/vanillaCacheGoldens.json are the output of the former TypeScript builder
  // (`buildVanillaDbCacheFromTables`) on these synthetic inputs, frozen before it was removed.
  it("is byte-identical to the frozen TypeScript golden, with the same skipped list", async () => {
    const input = await prepare();
    const native = await nativeBuild(input);
    const golden = goldens.db.synthetic;
    expect(native.bytes.length).toBe(golden.length);
    expect(sha256(native.bytes)).toBe(golden.sha256);
    expect(native.meta.payloadBytes).toBe(golden.payloadBytes);
    expect(native.skipped).toEqual(golden.skipped);
    expect(native.meta.tables.map((table) => table.packedFilePath).sort()).toEqual([...golden.tables].sort());

    const reasons = Object.fromEntries(native.skipped.map((s) => [s.packedFilePath, s.reason]));
    expect(reasons["db\\missing_tables\\data__"]).toBe("no matching schema");
    expect(reasons["db\\unused_tables\\data__"]).toBe("no matching schema");
    expect(reasons["db\\versioned_tables\\v9__"]).toBe("no matching schema");
    expect(reasons["db\\unsupported_tables\\data__"]).toBe("unsupported field type OptionalI32");
    expect(reasons["db\\surrogate_tables\\bad__"]).toBe("string contains an unpaired UTF-16 surrogate");
    expect(reasons["db\\strict_tables\\truncated__"]).toMatch(/^parse failed: /);
    expect(reasons["db\\strict_tables\\badpreamble__"]).toMatch(/^parse failed: /);
    expect(reasons["db\\strict_tables\\trailing__"]).toBeUndefined();
    expect(reasons["db\\versioned_tables\\vneg__"]).toMatch(/^parse failed: DB table declares version -1/);
    // Parse skips come first, then builder skips.
    expect(native.skipped[native.skipped.length - 1].packedFilePath).toBe("db\\surrogate_tables\\bad__");
    // Tables with GUID and version preambles, and empty ones, are stored.
    expect(native.meta.tables.map((table) => table.packedFilePath)).toEqual(
      expect.arrayContaining([
        "db\\guid_tables\\data__",
        "db\\guid_tables\\guidonly__",
        "db\\empty_tables\\data__",
        "db\\versioned_tables\\v3__",
      ]),
    );
  });

  it("opens in the TypeScript reader with the expected rows", async () => {
    const native = await nativeBuild(await prepare());
    const nativeRows = readerRows(native.bytes);
    expect(nativeRows.length).toBeGreaterThan(8);
    const every = nativeRows.find((table) => table.path === "db\\every_type_tables\\data__")!;
    const pool = nativeRows.find((table) => table.path === "db\\pool_tables\\data__")!;
    expect(Array.isArray(pool.typed)).toBe(true);
    expect(every.typed).toMatch(/Non-finite numeric value NaN/);
    expect(every.meta?.rowCount).toBe(4);
    expect(every.rows.length).toBe(4);
    expect(pool.rows.length).toBe(403);
    const numeric = nativeRows.find((table) => table.path === "db\\numeric_tables\\data__")!;
    expect(numeric.rows.length).toBe(300);
  });

  it("selects every numeric encoding and keeps NaN, infinities and -0", async () => {
    const native = await nativeBuild(await prepare());
    const table = native.meta.tables.find((t) => t.packedFilePath === "db\\numeric_tables\\data__")!;
    const payload = Buffer.from(native.bytes);
    const base = payload.length - native.meta.payloadBytes;
    const encodings = table.columns.map((column) => {
      const bytes = payload.subarray(base + column.offset, base + column.offset + column.length);
      let position = 0;
      while (bytes[position] & 0x80) position++;
      return bytes[position + 1];
    });
    // 0 bit-packed, 1 float32, 2 float64
    expect(new Set(encodings)).toEqual(new Set([0, 1, 2]));
    // NaN payloads, infinities and -0 survive (the whole file is also pinned by the golden hash above).
    const rows = openVanillaDbCache(createMemorySource(native.bytes), identity)!.getTableRows(
      "db\\numeric_tables\\data__",
    );
    expect(rows.length).toBe(300);
  });

  it("buildVanillaDbCacheExact builds natively, reports parsing and honours cancellation", async () => {
    const input = await prepare();
    let parsed = 0;
    const runtime = {
      isCurrent: () => true,
      isSourceStillCurrent: () => true,
      onParsed: () => void parsed++,
      loadSchema: (b: NonNullable<typeof binding>) => b.NativeSchema.fromJson(schemaJson(definitions)),
    };
    const built = await buildVanillaDbCacheExact(input, runtime);
    expect(sha256(built!.bytes)).toBe(goldens.db.synthetic.sha256);
    expect(parsed).toBe(1);

    // A schema that cannot load is a failure, not a silent fallback.
    await expect(
      buildVanillaDbCacheExact(input, {
        ...runtime,
        loadSchema: (b: NonNullable<typeof binding>) =>
          b.NativeSchema.load(nodePath.join(directory, "missing.json.zst")),
      }),
    ).rejects.toThrow();

    expect(await buildVanillaDbCacheExact(input, { ...runtime, isCurrent: () => false })).toBeUndefined();
  });

  it("reports a cancelled build and a duplicate table path", async () => {
    const input = await prepare();
    const nativeSchema = binding!.NativeSchema.fromJson(schemaJson(definitions));
    const token = new binding!.CancelToken();
    token.cancel();
    await expect(buildVanillaDbCacheExactNative(binding!, { ...input, nativeSchema }, token)).rejects.toThrow(
      /canceled/,
    );

    const duplicates = await prepare([
      { name: "db\\pool_tables\\Same__", buffer: dbTable({ rows: [[s16("a"), s8("b"), opt(null)]] }) },
      { name: "db\\pool_tables\\same__", buffer: dbTable({ rows: [[s16("a"), s8("b"), opt(null)]] }) },
    ]);
    const nativeError = await buildVanillaDbCacheExactNative(binding!, { ...duplicates, nativeSchema }).catch(
      (error: Error) => error,
    );
    expect(nativeError).toBeInstanceOf(Error);
    expect((nativeError as Error).message).toBe(goldens.db.duplicateError);
  });
});

describe("native vanilla DB cache build without the addon", () => {
  const env = process.env;
  afterEach(() => {
    delete env.WHMM_NATIVE;
    resetNativeBindingForTests();
  });

  it("throws the clear requireNativeBinding error under WHMM_NATIVE=off", async () => {
    env.WHMM_NATIVE = "off";
    resetNativeBindingForTests();
    const input = await prepare();
    await expect(
      buildVanillaDbCacheExact(input, {
        isCurrent: () => true,
        isSourceStillCurrent: () => true,
        loadSchema: () => {
          throw new Error("unreachable");
        },
      }),
    ).rejects.toThrow(/The vanilla DB cache build needs the WHMM native addon/);
  });
});

describe("exact build entry selection", () => {
  it("orders entries with the collator and skips non-table files", async () => {
    const input = await prepare();
    const names = input.entries.map((entry) => entry.name);
    expect(names).not.toContain("scripts\\not_a_table.lua");
    expect(names).toContain("text\\db\\a.loc");
  });
});
