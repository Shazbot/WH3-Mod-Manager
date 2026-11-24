// Opt-in Rust-only fidelity run of the `compat_check` command (S1b-3b; it was a TypeScript-vs-Rust parity test until
// the TypeScript check was retired) on the 14 profiling mods + vanilla. WHMM_FIDELITY=1, read-only against the game
// and workshop folders. WHMM_COMPAT_VANILLA_SCRIPTS=1 additionally analyses the vanilla scripts and XML.
//
// What it checks: a cold run (fresh analysis cache file) and a warm run (served from it) give byte-identical JSON,
// and serving the vanilla tables from the WDBC cache gives the same result as parsing db.pack. It logs the item count
// of every section, the load warnings, the progress event count and the timings. The reference numbers (corpus counts
// that the TypeScript check agreed on when it was retired) are in docs/NATIVE.md.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import { getNativeBinding } from "../../src/native/loader";
import { createHeadlessCommands, onHeadlessBackendEvent } from "../../src/backend/headless";
import { readPackIndex } from "../../src/packCore";
import { getSchemaFilePath } from "../../src/schema";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../../src/vanillaDbCache/exactBuild";
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
} from "../../src/vanillaDbCache/format";
import { COMPAT_SECTIONS, countItems } from "../helpers/compatGolden";
import { GAME_DIR, resolveCompatPackPaths } from "../helpers/compatPacks";

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(GAME_DIR) && !!getNativeBinding();
const say = (line: string) => process.stdout.write(`${line}\n`);

describe.skipIf(!enabled)("Rust compat_check on the profiling mods", () => {
  it(
    "gives the same result cold and warm",
    async () => {
      const withVanillaScripts = env.WHMM_COMPAT_VANILLA_SCRIPTS === "1";
      const schemaPath = path.resolve("schema", "schema_wh3.json.zst");
      const events: string[] = [];
      const off = onHeadlessBackendEvent((name, payload) => {
        if (name === "compat_progress") events.push(payload);
      });
      const { modPaths, vanillaPackPaths, allVanillaPackNames } = resolveCompatPackPaths(say);
      say(`mods: ${modPaths.length}, vanilla packs: ${vanillaPackPaths.length}`);

      // Cold (fresh analysis cache file) and warm (served from it)
      const commands = createHeadlessCommands();
      const cacheDir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-compat-analysis-"));
      const analysisCachePath = path.join(cacheDir, "compat-analysis-cache-wh3.bin");
      const args = {
        modPackPaths: modPaths,
        vanillaPackPaths,
        game: "wh3",
        schemaPath,
        options: { isCompatCheckingVanillaPacks: withVanillaScripts, allVanillaPackNames },
        analysisCachePath,
        appVersion: "fidelity-test",
      };
      const results: Record<string, Awaited<ReturnType<typeof commands.compatCheck>>> = {};
      const jsons: Record<string, string> = {};
      const timings: Record<string, number> = {};
      try {
        for (const label of ["cold", "warm"]) {
          const t = performance.now();
          results[label] = await commands.compatCheck(args, `fidelity-${label}`);
          timings[`rust total ${label}`] = performance.now() - t;
          jsons[label] = JSON.stringify(results[label]);
        }
        say(`  analysis cache file: ${(fs.statSync(analysisCachePath).size / 1024).toFixed(0)} KB`);
      } finally {
        off();
        fs.rmSync(cacheDir, { recursive: true, force: true });
      }
      const warm = results.warm as unknown as Record<string, unknown> & { loadWarnings: string[] };
      for (const [k, v] of Object.entries(timings)) say(`  ${k}: ${v.toFixed(0)} ms`);
      say(`  rust result json: ${(jsons.warm.length / 1048576).toFixed(1)} MB, progress events: ${events.length}`);
      say(`  loadWarnings: ${JSON.stringify(warm.loadWarnings)}`);
      for (const section of COMPAT_SECTIONS) say(`  ${section}: ${countItems(warm[section])}`);

      // The warm run (served from the analysis cache) must be byte-identical to the cold one.
      expect(jsons.warm === jsons.cold).toBe(true);
      expect(events.length).toBeGreaterThan(0);
    },
    30 * 60 * 1000,
  );
  it(
    "serving the vanilla tables from the WDBC cache gives the same result as parsing db.pack",
    async () => {
      const loaded = resolveCompatPackPaths(say);
      const dbPackPath = path.join(GAME_DIR, "data", "db.pack");
      const binding = getNativeBinding()!;
      const stat = fs.statSync(dbPackPath);
      const pack = readPackIndex(dbPackPath, { game: "wh3" });
      const built = await buildVanillaDbCacheExactNative(binding, {
        game: "wh3",
        dbPackPath,
        pack,
        entries: selectVanillaDbTableEntries(pack),
        identity: {
          game: "wh3",
          dbPackPath,
          dbPackSize: stat.size,
          dbPackMtimeMs: stat.mtimeMs,
          schemaHash: "parity",
          sourceFormat: VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
          decoderRevision: VANILLA_DB_CACHE_DECODER_REVISION,
        },
        nativeSchema: binding.NativeSchema.load(getSchemaFilePath("wh3")),
      });
      const dir = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-compat-cache-"));
      try {
        const cachePath = path.join(dir, "vanilla-db-cache-wh3.bin");
        fs.writeFileSync(cachePath, built.bytes);
        const args = {
          modPackPaths: loaded.modPaths,
          vanillaPackPaths: loaded.vanillaPackPaths,
          game: "wh3",
          schemaPath: path.resolve("schema", "schema_wh3.json.zst"),
          options: { allVanillaPackNames: loaded.allVanillaPackNames },
        };
        const commands = createHeadlessCommands();
        let t = performance.now();
        const parsed = await commands.compatCheck(args);
        const parseMs = performance.now() - t;
        t = performance.now();
        const cached = await commands.compatCheck({ ...args, vanillaDbCachePath: cachePath });
        say(
          `  vanilla tables parsed from db.pack: ${parseMs.toFixed(0)} ms, from the cache: ${(performance.now() - t).toFixed(0)} ms`,
        );
        expect(cached).toEqual(parsed);
      } finally {
        fs.rmSync(dir, { recursive: true, force: true });
      }
    },
    30 * 60 * 1000,
  );
});
