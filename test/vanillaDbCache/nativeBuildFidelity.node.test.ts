import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../../src/native/loader";
import { readPackIndex } from "../../src/packCore";
import { getSchemaFilePath, getSchemaForGame } from "../../src/schema";
import {
  buildVanillaDbCacheExactNative,
  buildVanillaDbCacheExactTs,
  describeByteDifference,
  selectVanillaDbTableEntries,
} from "../../src/vanillaDbCache/exactBuild";
import { VANILLA_DB_CACHE_DECODER_REVISION, VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT } from "../../src/vanillaDbCache/format";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import { buildVanillaLocCacheBytes } from "../../src/vanillaLocCache/build";
import { indexExactVanillaLocPackSet, readExactVanillaLocEntries } from "../../src/vanillaLocCache/exactSource";
import { buildVanillaLocCacheBytesNative } from "../../src/vanillaLocCache/nativeBuild";
import { createMemorySource as createLocMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!binding;

const MB = (bytes: number) => `${(bytes / 1048576).toFixed(2)} MB`;

// Opt-in: WHMM_FIDELITY=1. Reads the game read-only; both caches are built in memory and nothing is written.
describe.skipIf(!enabled)("native vanilla cache builders on the real game data", () => {
  it("builds a byte-identical vanilla DB cache", { timeout: 600_000 }, async () => {
    const dbPackPath = path.join(dataDir, "db.pack");
    const stat = fs.statSync(dbPackPath);
    const identity = {
      game: "wh3",
      dbPackPath,
      dbPackSize: stat.size,
      dbPackMtimeMs: stat.mtimeMs,
      schemaHash: "fidelity",
      sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
      decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
    };
    const pack = readPackIndex(dbPackPath, { game: "wh3" });
    const entries = selectVanillaDbTableEntries(pack);
    const input = { game: "wh3" as const, dbPackPath, pack, entries, identity };

    const tsStart = performance.now();
    const ts = await buildVanillaDbCacheExactTs({ ...input, dbVersionsForGame: await getSchemaForGame("wh3") });
    const tsMs = performance.now() - tsStart;
    const nativeStart = performance.now();
    const native = await buildVanillaDbCacheExactNative(binding!, {
      ...input,
      nativeSchema: binding!.NativeSchema.load(getSchemaFilePath("wh3")),
    });
    const nativeMs = performance.now() - nativeStart;

    const difference = describeByteDifference(ts!.bytes, native.bytes);
    const rows = ts!.meta.tables.reduce((total, table) => total + table.rowCount, 0);
    console.log(
      `WDBC: identical=${difference === undefined} ts=${MB(ts!.bytes.length)} native=${MB(native.bytes.length)}` +
        ` entries=${entries.length} tables=${ts!.meta.tables.length} rows=${rows} pool=${ts!.meta.pool.count}` +
        ` skipped=${ts!.skipped.length}/${native.skipped.length} tsMs=${tsMs.toFixed(0)} nativeMs=${nativeMs.toFixed(0)}` +
        (difference ? ` difference=${JSON.stringify(difference)}` : ""),
    );
    expect(difference).toBeUndefined();
    expect(native.skipped).toEqual(ts!.skipped);

    const reader = openVanillaDbCache(createMemorySource(native.bytes), identity);
    expect(reader).toBeDefined();
    expect(reader!.listTablePaths().length).toBe(ts!.meta.tables.length);
    reader!.close();
  });

  it("builds a byte-identical vanilla LOC cache", { timeout: 600_000 }, async () => {
    const packPaths = fs
      .readdirSync(dataDir)
      .filter((name) => /^local_en.*\.pack$/.test(name))
      .sort()
      .map((name) => path.join(dataDir, name));
    expect(packPaths.length).toBeGreaterThan(0);
    const packSet = indexExactVanillaLocPackSet(packPaths, "wh3", "gui");

    const tsStart = performance.now();
    const entries = await readExactVanillaLocEntries(packSet);
    const expected = buildVanillaLocCacheBytes(entries);
    const tsMs = performance.now() - tsStart;
    const nativeStart = performance.now();
    const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
    const nativeMs = performance.now() - nativeStart;

    const difference = describeByteDifference(expected, actual);
    console.log(
      `WLCC: identical=${difference === undefined} ts=${MB(expected.length)} native=${MB(actual.length)}` +
        ` packs=${packPaths.length} sourceEntries=${entries.length} tsMs=${tsMs.toFixed(0)} nativeMs=${nativeMs.toFixed(0)}` +
        (difference ? ` difference=${JSON.stringify(difference)}` : ""),
    );
    expect(difference).toBeUndefined();
    const reader = openVanillaLocCache(createLocMemorySource(actual));
    expect(reader).toBeDefined();
    reader!.close();
  });
});
