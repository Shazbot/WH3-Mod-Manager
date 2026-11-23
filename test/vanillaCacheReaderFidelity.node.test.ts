import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../src/native/loader";
import { readPackIndex } from "../src/packCore";
import { getSchemaFilePath } from "../src/schema";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../src/vanillaDbCache/exactBuild";
import { VANILLA_DB_CACHE_DECODER_REVISION, VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT } from "../src/vanillaDbCache/format";
import { createFileSource, openVanillaDbCache } from "../src/vanillaDbCache/read";
import { createFileSource as createLocFileSource, openVanillaLocCache } from "../src/vanillaLocCache/read";
import {
  commands,
  dumpRustLoc,
  dumpTsLoc,
  firstDifference,
  rustOutcome,
  tsOutcome,
  wellFormed,
} from "./helpers/vanillaCacheParity";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const binding = getNativeBinding();
const cacheDir = path.join(env.APPDATA ?? "", "wh3mm");
const dbCache = path.join(cacheDir, "vanilla-db-cache-wh3.bin");
const locCaches = fs.existsSync(cacheDir)
  ? fs
      .readdirSync(cacheDir)
      .filter((name) => /^vanilla-loc-cache-wh3-.*\.bin$/.test(name))
      .map((name) => path.join(cacheDir, name))
  : [];
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const dbSource = fs.existsSync(dbCache) ? "user" : fs.existsSync(path.join(dataDir, "db.pack")) ? "built" : undefined;
const enabled = env.WHMM_FIDELITY === "1" && !!binding && (dbSource !== undefined || locCaches.length > 0);

const MB = (bytes: number) => `${(bytes / 1048576).toFixed(0)} MB`;
const ms = (value: number) => `${value.toFixed(0)} ms`;
const peakRss = () => process.resourceUsage().maxRSS * 1024;

// Opt-in: WHMM_FIDELITY=1. Reads the user's real vanilla caches (%APPDATA%\wh3mm) read-only, with the TypeScript
// readers and the Rust ones, and requires identical results for every table and every loc entry.
describe.skipIf(!enabled)("Rust vanilla cache readers on the real caches", () => {
  it.skipIf(dbSource === undefined)(
    "WDBC: every table's typed rows and columns equal the TypeScript reader's",
    { timeout: 1_800_000 },
    async () => {
      const c = commands();
      await c.nativeStatus({}); // start the backend before timing
      // Without a user cache, build one from the game's db.pack with the native builder into the OS temp folder.
      let file = dbCache;
      let temporary: string | undefined;
      if (dbSource === "built") {
        const dbPackPath = path.join(dataDir, "db.pack");
        const stat = fs.statSync(dbPackPath);
        const pack = readPackIndex(dbPackPath, { game: "wh3" });
        const built = await buildVanillaDbCacheExactNative(binding!, {
          game: "wh3",
          dbPackPath,
          pack,
          entries: selectVanillaDbTableEntries(pack),
          identity: {
            game: "wh3",
            dbPackPath,
            dbPackSize: stat.size,
            dbPackMtimeMs: stat.mtimeMs,
            schemaHash: "fidelity",
            sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
            decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
          },
          nativeSchema: binding!.NativeSchema.load(getSchemaFilePath("wh3")),
        });
        temporary = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-fidelity-"));
        file = path.join(temporary, "vanilla-db-cache-wh3.bin");
        fs.writeFileSync(file, built.bytes);
      }
      try {
        await compareRealDb(c, file, dbSource === "user" ? "user cache" : "built from db.pack into temp");
      } finally {
        if (temporary) fs.rmSync(temporary, { recursive: true, force: true });
      }
    },
  );

  for (const file of locCaches) {
    it(
      `WLCC: ${path.basename(file)} entries and lookups equal the TypeScript reader's`,
      { timeout: 600_000 },
      async () => {
        await compareRealLoc(file);
      },
    );
  }
});

const compareRealDb = async (c: ReturnType<typeof commands>, file: string, origin: string) => {
  const size = fs.statSync(file).size;

  // -- timing, Rust first so its peak RSS is not hidden by the TypeScript heap
  const rssBefore = peakRss();
  let t0 = performance.now();
  const opened = await c.vanillaDbCacheOpen({ path: file });
  const rustOpen = performance.now() - t0;
  expect(opened.status).toBe("ready");
  const { paths } = await c.vanillaDbCacheTablePaths({ path: file });
  t0 = performance.now();
  let rustCells = 0;
  for (const table of paths) {
    const result = await rustOutcome(() => c.vanillaDbCacheTypedRows({ path: file, table }));
    if ("ok" in result && result.ok) rustCells += result.ok.rowCount;
  }
  const rustDump = performance.now() - t0;
  const rustPeak = peakRss();
  await c.vanillaCacheClose({ path: file });

  t0 = performance.now();
  const source = createFileSource(file);
  const reader = openVanillaDbCache(source);
  const tsOpen = performance.now() - t0;
  expect(reader).toBeDefined();
  t0 = performance.now();
  let tsRows = 0;
  for (const table of reader!.listTablePaths()) {
    const result = tsOutcome(() => reader!.getTypedTableRows(table));
    if ("ok" in result && result.ok) tsRows += result.ok.length;
  }
  const tsDump = performance.now() - t0;
  const tsPeak = peakRss();
  expect(tsRows).toBe(rustCells);
  reader!.close();

  // -- comparison: every table, typed rows and all three column views
  await c.vanillaDbCacheOpen({ path: file });
  const tsReader = openVanillaDbCache(createFileSource(file))!;
  let tables = 0;
  let columns = 0;
  let typedErrors = 0;
  try {
    for (const table of tsReader.listTablePaths()) {
      const meta = tsReader.getTableMeta(table)!;
      const typedTs = tsOutcome(() => tsReader.getTypedTableRows(table) ?? null);
      const typedRust = await rustOutcome(async () => {
        const rows = await c.vanillaDbCacheTypedRows({ path: file, table });
        return rows ? rows.rows : null;
      });
      expect(firstDifference(typedRust, wellFormed(typedTs)), `typed rows of ${table}`).toBeUndefined();
      if (!("ok" in typedTs)) typedErrors++;
      const info = await c.vanillaDbCacheTableMeta({ path: file, table });
      expect(info?.rowCount).toBe(meta.rowCount);
      const seen = new Set<string>();
      for (const column of meta.columns) {
        if (seen.has(column.name)) continue;
        seen.add(column.name);
        const base = { path: file, table, column: column.name };
        const tsStrings = tsOutcome(() => tsReader.getColumnStrings(table, column.name) ?? null);
        const tsNumbers = tsOutcome(() => {
          const values = tsReader.getColumnNumbers(table, column.name);
          return values ? Array.from(values, (v) => (Number.isFinite(v) ? v : null)) : null;
        });
        const tsI64 = tsOutcome(() => tsReader.getColumnI64Strings(table, column.name) ?? null);
        const rustColumn = async (kind: "strings" | "numbers" | "i64Strings") =>
          rustOutcome(async () => (await c.vanillaDbCacheColumn({ ...base, kind }))?.values ?? null);
        const where = `${table}:${column.name}`;
        expect(firstDifference(await rustColumn("strings"), wellFormed(tsStrings)), `strings ${where}`).toBeUndefined();
        expect(firstDifference(await rustColumn("numbers"), tsNumbers), `numbers ${where}`).toBeUndefined();
        expect(firstDifference(await rustColumn("i64Strings"), tsI64), `i64 ${where}`).toBeUndefined();
        columns++;
      }
      tables++;
    }
  } finally {
    tsReader.close();
    await c.vanillaCacheClose({ path: file });
  }
  console.log(
    `WDBC fidelity (${origin}): ${tables} tables, ${columns} columns identical (${typedErrors} tables with a typed-rows error on both sides), ${MB(size)} file\n` +
      `  open: TS ${ms(tsOpen)}, Rust ${ms(rustOpen)}\n` +
      `  typed rows of every table: TS ${ms(tsDump)}, Rust ${ms(rustDump)} (Rust includes JSON text out and JSON.parse)\n` +
      `  peak RSS of the test process: baseline ${MB(rssBefore)}, after Rust dump ${MB(rustPeak)}, after TS dump ${MB(tsPeak)}`,
  );
  expect(tables).toBeGreaterThan(0);
};

const compareRealLoc = async (file: string) => {
  const c = commands();
  await c.nativeStatus({});
  const size = fs.statSync(file).size;

  // timing: open and a full walk, Rust first
  let t0 = performance.now();
  const opened = await c.vanillaLocCacheOpen({ path: file });
  const rustOpen = performance.now() - t0;
  if (opened.status === "miss") {
    expect(openVanillaLocCache(createLocFileSource(file))).toBeUndefined();
    console.log(`WLCC fidelity: ${path.basename(file)} is a miss on both sides (${opened.reason})`);
    return;
  }
  t0 = performance.now();
  let rustEntries = 0;
  for (let offset = 0; offset < opened.count;) {
    const page = await c.vanillaLocCacheEntries({ path: file, offset, limit: 20000 });
    if (page.entries.length === 0) break;
    rustEntries += page.entries.length;
    offset += page.entries.length;
  }
  const rustWalk = performance.now() - t0;
  const rustPeak = peakRss();
  await c.vanillaCacheClose({ path: file });

  t0 = performance.now();
  const reader = openVanillaLocCache(createLocFileSource(file))!;
  const tsOpen = performance.now() - t0;
  t0 = performance.now();
  let tsEntries = 0;
  reader.forEachEntry(() => void tsEntries++);
  const tsWalk = performance.now() - t0;
  const tsPeak = peakRss();
  reader.close();
  expect(tsEntries).toBe(rustEntries);

  // comparison: every entry (key, value, rank, label, row) and a get for every key plus probes
  const ts = wellFormed(dumpTsLoc(file));
  const rust = await dumpRustLoc(file, { getKeys: Object.keys(ts.gets ?? {}) });
  expect(ts.status).toBe("ready");
  expect(firstDifference(rust, ts)).toBeUndefined();
  console.log(
    `WLCC fidelity: ${path.basename(file)}: ${ts.count} entries identical, complete provenance ${ts.complete}, ${MB(size)}\n` +
      `  open: TS ${ms(tsOpen)}, Rust ${ms(rustOpen)}; full walk: TS ${ms(tsWalk)}, Rust ${ms(rustWalk)}; ` +
      `peak RSS ${MB(rustPeak)} after Rust, ${MB(tsPeak)} after TS`,
  );
};

describe.skipIf(enabled)("Rust vanilla cache reader fidelity (opt-in)", () => {
  it("is skipped unless WHMM_FIDELITY=1 and the real caches exist", () => {
    expect(true).toBe(true);
  });
});
