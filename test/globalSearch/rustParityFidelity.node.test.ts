// Opt-in (WHMM_FIDELITY=1): the Rust `global_search` command against `runGlobalSearch` on the real game and the real
// profiling mods, read-only. The vanilla pack index and loc cache are the app's own files in %APPDATA%\wh3mm (the DB
// cache is built into a temp folder, the app does not keep one). Prints the whole-run timings of both engines.
import * as fs from "node:fs";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";

vi.mock("electron", () => ({
  app: { getPath: () => os.tmpdir(), getVersion: () => "0", isPackaged: false },
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: {},
  dialog: {},
  shell: {},
}));
vi.mock("electron-is-dev", () => ({ default: false }));

import { getNativeBinding } from "../../src/native/loader";
import { decompress } from "../../src/native/zstd";
import { readPackIndex } from "../../src/packCore";
import { getSchemaFilePath, initializeSchemaForGame } from "../../src/schema";
import appData from "../../src/appData";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../../src/vanillaDbCache/exactBuild";
import { VANILLA_DB_CACHE_DECODER_REVISION, VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT } from "../../src/vanillaDbCache/format";
import { decodeVanillaPackIndex } from "../../src/vanillaPackIndex/format";
import type { GlobalSearchRequest } from "../../src/globalSearch/types";
import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import { firstDifference } from "../helpers/vanillaCacheParity";
import { flatten, runRust, runTs, wire, type SearchWorld } from "../helpers/globalSearchRustCompare";

const env = process.env;
const appDataDir = env.WHMM_APPDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const dataDir = path.join(GAME_DIR, "data");
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && fs.existsSync(appDataDir) && !!binding;

const root = mkdtempSync(path.join(os.tmpdir(), "whmm-search-fidelity-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const QUERIES = ["faction", "wh3_main", "SetCampaignAI", "xml", "\u017f", "\u212a", "\u4e2d\u6587", "zzqqxx_absent_query"];
const REGEXES = ["wh3_main_\\w+_hu\\w*", "^faction", "campaign$", "(?:a|b)ttle_\\d+", "\\bunit_\\w+\\b"];

describe.skipIf(!enabled)("Rust global_search against runGlobalSearch on the real game", () => {
  it("returns identical responses and reports the timings", { timeout: 3 * 60 * 60 * 1000 }, async () => {
    const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(console.warn);
    const vanillaPackPaths = allVanillaPackNames.map((name) => path.join(dataDir, name)).filter((p) => fs.existsSync(p));

    // the app's vanilla files
    const indexFile = path.join(appDataDir, "vanilla-pack-index-wh3.bin");
    const locFile = fs
      .readdirSync(appDataDir)
      .filter((n) => /^vanilla-loc-cache-wh3-.*\.bin$/.test(n))
      .map((n) => path.join(appDataDir, n))
      .toSorted((a, b) => fs.statSync(b).mtimeMs - fs.statSync(a).mtimeMs)[0];
    expect(fs.existsSync(indexFile), "vanilla pack index").toBe(true);
    expect(locFile, "vanilla loc cache").toBeDefined();

    // a DB cache built into temp, like the earlier fidelity tests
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
    const built = await buildVanillaDbCacheExactNative(binding!, {
      game: "wh3",
      dbPackPath,
      pack,
      entries: selectVanillaDbTableEntries(pack),
      identity,
      nativeSchema: binding!.NativeSchema.load(getSchemaFilePath("wh3")),
    });
    const wdbcPath = path.join(root, "vanilla-db-cache-wh3.bin");
    writeFileSync(wdbcPath, built.bytes);

    appData.currentGame = "wh3";
    await initializeSchemaForGame("wh3");

    const world: SearchWorld = {
      root,
      schemaPath: getSchemaFilePath("wh3"),
      vanillaPackPaths,
      wdbc: { path: wdbcPath, bytes: built.bytes },
      wlcc: { path: locFile, bytes: fs.readFileSync(locFile) },
      wvpi: { path: indexFile, bytes: Buffer.from(await decompress(fs.readFileSync(indexFile))) as Buffer },
      mods: modPaths,
    };
    expect(decodeVanillaPackIndex(world.wvpi!.bytes), "index decodes").toBeDefined();

    const request = (overrides: Partial<GlobalSearchRequest>): GlobalSearchRequest => ({
      searchId: "fidelity",
      query: "faction",
      caseSensitive: false,
      regex: false,
      kinds: { db: true, loc: true, text: true, rigidModel: false },
      sources: [{ kind: "vanilla" }, ...modPaths.map((p) => ({ kind: "pack" as const, path: p }))],
      ...overrides,
    });
    const high = { maxResults: 1_000_000, maxResultsPerTarget: 1_000_000, maxResultsPerFile: 1_000_000 };
    const scenarios: Array<{ label: string; req: GlobalSearchRequest }> = [
      ...QUERIES.flatMap((query) => [false, true].map((caseSensitive) => ({ label: `${query} cs=${caseSensitive}`, req: request({ query, caseSensitive }) }))),
      ...REGEXES.flatMap((query) => [false, true].map((caseSensitive) => ({ label: `/${query}/ cs=${caseSensitive}`, req: request({ query, regex: true, caseSensitive }) }))),
      { label: "faction (no limits)", req: request({ query: "faction", ...high }) },
      { label: "wh3_main_\\w+ (no limits, regex)", req: request({ query: "wh3_main_\\w+", regex: true, caseSensitive: true, ...high }) },
      { label: "rigid models: wh3_main cs", req: request({ query: "wh3_main", caseSensitive: true, kinds: { db: false, loc: false, text: false, rigidModel: true }, sources: [{ kind: "vanilla" }] }) },
    ];

    const rows: string[] = [];
    let tsTotal = 0;
    let rustTotal = 0;
    for (const { label, req } of scenarios) {
      if (env.WHMM_FIDELITY_ONLY && !label.includes(env.WHMM_FIDELITY_ONLY)) continue;
      const tsStart = performance.now();
      const ts = await runTs(world, req);
      const tsMs = performance.now() - tsStart;
      const rustStart = performance.now();
      const rust = await runRust(world, req);
      const rustMs = performance.now() - rustStart;
      tsTotal += tsMs;
      rustTotal += rustMs;
      const tsWire = wire(ts.response);
      const rustWire = wire(rust.response);
      rows.push(
        `| ${label} | ${tsWire.results.length} | ${tsMs.toFixed(0)} | ${rustMs.toFixed(0)} | ${(tsMs / Math.max(rustMs, 1)).toFixed(1)}x | ${tsWire.truncated ? "truncated" : ""} |`,
      );
      expect(rustWire.results.length, `${label} count`).toBe(tsWire.results.length);
      const strict = firstDifference(rustWire, tsWire);
      if (strict !== undefined) {
        // Real mods hold non-ASCII StringU8 values (an en dash in a text). The legacy parser decodes them as ascii,
        // Rust as UTF-8 (intentional difference 2), so mod DB results differ in value and offsets. Everything else
        // must still be identical, and only meaningful when no limit cuts the lists.
        const dbPack = path.join(dataDir, "db.pack").toLowerCase();
        const rest = (r: typeof tsWire) => ({
          results: r.results.filter((x) => x.kind !== "db" || x.packPath.toLowerCase() === dbPack),
          warnings: r.warnings,
          skippedFiles: r.skippedFiles,
          counts: { ...r.counts, db: 0 },
        });
        expect(label, `${label} differs (${strict}) but is not a no-limit run`).toContain("no limits");
        expect(firstDifference(rest(rustWire), rest(tsWire)), `${label} outside the ascii-decoding difference`).toBeUndefined();
        const modDb = (r: typeof tsWire) => r.results.filter((x) => x.kind === "db" && x.packPath.toLowerCase() !== dbPack).length;
        rows.push(`| (${label}: mod DB results differ only by ascii decoding: TS ${modDb(tsWire)}, Rust ${modDb(rustWire)}) | | | | | |`);
      }
      expect(flatten(rust.batches), `${label} batches`).toEqual(rustWire.results);
    }
    console.info(
      `[global search fidelity] ${modPaths.length} mods, ${vanillaPackPaths.length} vanilla packs\n| scenario | results | TS ms | Rust ms | speed-up | |\n|---|---|---|---|---|---|\n${rows.join("\n")}\n| total | | ${tsTotal.toFixed(0)} | ${rustTotal.toFixed(0)} | ${(tsTotal / Math.max(rustTotal, 1)).toFixed(1)}x | |`,
    );
  });
});
