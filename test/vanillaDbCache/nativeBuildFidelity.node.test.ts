import * as fs from "node:fs";
import * as path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding } from "../../src/native/loader";
import { readPackIndex } from "../../src/packCore";
import { getSchemaFilePath } from "../../src/schema";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../../src/vanillaDbCache/exactBuild";
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
} from "../../src/vanillaDbCache/format";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import { indexExactVanillaLocPackSet } from "../../src/vanillaLocCache/exactSource";
import { buildVanillaLocCacheBytesNative } from "../../src/vanillaLocCache/nativeBuild";
import { createMemorySource as createLocMemorySource, openVanillaLocCache } from "../../src/vanillaLocCache/read";

// Not `process.env.X`: vitest inlines that form at transform time.
const env = process.env;
const dataDir = env.WHMM_GAME_DATA ?? "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data";
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && !!binding;

const MB = (bytes: number) => `${(bytes / 1048576).toFixed(2)} MB`;

// Opt-in: WHMM_FIDELITY=1. Reads the game read-only; both caches are built in memory with the native
// builders and validated with the TypeScript readers. Nothing is written.
describe.skipIf(!enabled)("native vanilla cache builders on the real game data", () => {
  it("builds a vanilla DB cache the reader accepts", { timeout: 600_000 }, async () => {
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

    const start = performance.now();
    const native = await buildVanillaDbCacheExactNative(binding!, {
      game: "wh3",
      dbPackPath,
      pack,
      entries,
      identity,
      nativeSchema: binding!.NativeSchema.load(getSchemaFilePath("wh3")),
    });
    const nativeMs = performance.now() - start;

    const rows = native.meta.tables.reduce((total, table) => total + table.rowCount, 0);
    console.log(
      `WDBC: native=${MB(native.bytes.length)} entries=${entries.length} tables=${native.meta.tables.length}` +
        ` rows=${rows} pool=${native.meta.pool.count} skipped=${native.skipped.length} nativeMs=${nativeMs.toFixed(0)}`,
    );
    expect(native.meta.tables.length).toBeGreaterThan(0);

    const reader = openVanillaDbCache(createMemorySource(native.bytes), identity);
    expect(reader).toBeDefined();
    expect(reader!.listTablePaths().length).toBe(native.meta.tables.length);
    reader!.close();
  });

  it("builds a vanilla LOC cache the reader accepts", { timeout: 600_000 }, async () => {
    const packPaths = fs
      .readdirSync(dataDir)
      .filter((name) => /^local_en.*\.pack$/.test(name))
      .sort()
      .map((name) => path.join(dataDir, name));
    expect(packPaths.length).toBeGreaterThan(0);
    const packSet = indexExactVanillaLocPackSet(packPaths, "wh3", "gui");

    const start = performance.now();
    const actual = await buildVanillaLocCacheBytesNative(binding!, packSet);
    const nativeMs = performance.now() - start;

    console.log(
      `WLCC: native=${MB(actual.length)} packs=${packPaths.length}` +
        ` locFiles=${packSet.packs.reduce((n, p) => n + p.locEntries.length, 0)} nativeMs=${nativeMs.toFixed(0)}`,
    );
    const reader = openVanillaLocCache(createLocMemorySource(actual));
    expect(reader).toBeDefined();
    reader!.close();
  });
});
