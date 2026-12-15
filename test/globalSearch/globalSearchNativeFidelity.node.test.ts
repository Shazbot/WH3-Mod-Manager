// Opt-in (WHMM_FIDELITY=1): the Rust `global_search` command (the app's global search) on the real game and the real
// profiling mods, read-only. The vanilla pack index and loc cache are the app's own files in %APPDATA%\wh3mm (the DB
// cache is built into a temp folder, the app does not keep one). There is no oracle any more (the TypeScript engine
// was retired in S2b); what is checked is that every scenario succeeds with all three vanilla sources available, that
// the streamed batches add up to the response, that a repeat run gives the identical response, that a case sensitive
// literal never finds more than the case insensitive one, and that an absent query finds nothing. Prints the timings.
import * as fs from "node:fs";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import { decodeVanillaPackIndex } from "../../src/vanillaPackIndex/format";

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
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
} from "../../src/vanillaDbCache/format";
import type { GlobalSearchRequest } from "../../src/globalSearch/types";
import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";
import { flatten, runRust, wire, type SearchWorld } from "../helpers/globalSearchNative";
import { writableAppData } from "../helpers/writableAppData";

const env = process.env;
const appDataDir = env.WHMM_APPDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const dataDir = path.join(GAME_DIR, "data");
const binding = getNativeBinding();
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(dataDir) && fs.existsSync(appDataDir) && !!binding;

const root = mkdtempSync(path.join(os.tmpdir(), "whmm-search-fidelity-"));
afterAll(() => rmSync(root, { recursive: true, force: true }));

const QUERIES = [
  "faction",
  "wh3_main",
  "SetCampaignAI",
  "xml",
  "\u017f",
  "\u212a",
  "\u4e2d\u6587",
  "zzqqxx_absent_query",
];
const REGEXES = ["wh3_main_\\w+_hu\\w*", "^faction", "campaign$", "(?:a|b)ttle_\\d+", "\\bunit_\\w+\\b"];

describe.skipIf(!enabled)("Rust global_search on the real game", () => {
  it("succeeds on every scenario, is repeatable and reports the timings", { timeout: 3 * 60 * 60 * 1000 }, async () => {
    const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(console.warn);
    const vanillaPackPaths = allVanillaPackNames
      .map((name) => path.join(dataDir, name))
      .filter((p) => fs.existsSync(p));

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

    writableAppData().currentGame = "wh3";
    await initializeSchemaForGame("wh3");

    const indexBytes = Buffer.from(await decompress(fs.readFileSync(indexFile)));
    const index = decodeVanillaPackIndex(indexBytes);
    if (!index) throw new Error("Cannot decode the vanilla pack index");
    const world: SearchWorld = {
      root,
      schemaPath: getSchemaFilePath("wh3"),
      vanillaPackPaths,
      wdbc: { path: wdbcPath, bytes: built.bytes },
      wlcc: { path: locFile, bytes: fs.readFileSync(locFile) },
      wvpi: { path: indexFile, bytes: indexBytes, identity: index.identity },
      mods: modPaths,
    };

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
      ...QUERIES.flatMap((query) =>
        [false, true].map((caseSensitive) => ({
          label: `${query} cs=${caseSensitive}`,
          req: request({ query, caseSensitive }),
        })),
      ),
      ...REGEXES.flatMap((query) =>
        [false, true].map((caseSensitive) => ({
          label: `/${query}/ cs=${caseSensitive}`,
          req: request({ query, regex: true, caseSensitive }),
        })),
      ),
      { label: "faction (no limits)", req: request({ query: "faction", ...high }) },
      {
        label: "wh3_main_\\w+ (no limits, regex)",
        req: request({ query: "wh3_main_\\w+", regex: true, caseSensitive: true, ...high }),
      },
      {
        label: "rigid models: wh3_main cs",
        req: request({
          query: "wh3_main",
          caseSensitive: true,
          kinds: { db: false, loc: false, text: false, rigidModel: true },
          sources: [{ kind: "vanilla" }],
        }),
      },
    ];

    const rows: string[] = [];
    const counts = new Map<string, number>();
    let rustTotal = 0;
    for (const { label, req } of scenarios) {
      if (env.WHMM_FIDELITY_ONLY && !label.includes(env.WHMM_FIDELITY_ONLY)) continue;
      const rustStart = performance.now();
      const rust = await runRust(world, req);
      const rustMs = performance.now() - rustStart;
      rustTotal += rustMs;
      const rustWire = wire(rust.response);
      counts.set(label, rustWire.results.length);
      rows.push(
        `| ${label} | ${rustWire.results.length} | ${rustMs.toFixed(0)} | ${rustWire.truncated ? "truncated" : ""} |`,
      );
      expect(rustWire.success, `${label}: ${rustWire.error}`).toBe(true);
      expect(rustWire.canceled, `${label} canceled`).toBe(false);
      // the three vanilla sources are all there, so none of the "unavailable" warnings may appear
      expect(
        rustWire.warnings.filter((w) => /unavailable/.test(w)),
        `${label} warnings`,
      ).toEqual([]);
      expect(flatten(rust.batches), `${label} batches`).toEqual(rustWire.results);
      // an identical second run (the cheap ones; the no-limit runs have hundreds of thousands of results)
      if (rustWire.results.length <= 5000) {
        expect(wire((await runRust(world, req)).response), `${label} repeat`).toEqual(rustWire);
      }
    }
    for (const query of QUERIES) {
      const insensitive = counts.get(`${query} cs=false`);
      const sensitive = counts.get(`${query} cs=true`);
      if (insensitive !== undefined && sensitive !== undefined)
        expect(sensitive, `${query}: case sensitive <= insensitive`).toBeLessThanOrEqual(insensitive);
    }
    if (counts.has("zzqqxx_absent_query cs=false")) expect(counts.get("zzqqxx_absent_query cs=false")).toBe(0);
    console.info(
      `[global search fidelity] ${modPaths.length} mods, ${vanillaPackPaths.length} vanilla packs\n| scenario | results | Rust ms | |\n|---|---|---|---|\n${rows.join("\n")}\n| total | | ${rustTotal.toFixed(0)} | |`,
    );
  });
});
