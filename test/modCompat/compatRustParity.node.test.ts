// Opt-in parity between the TypeScript getCompatData and the Rust `compat_check` command (S1b-1), on the 14
// profiling mods + vanilla, exactly as the profiling harness loads them. WHMM_FIDELITY=1, read-only against the game
// and workshop folders. WHMM_COMPAT_VANILLA_SCRIPTS=1 additionally analyses the vanilla scripts (very slow in TS).
//
// Normalisation (explicit and minimal) lives in test/helpers/compatRustCompare.ts.
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { describe, expect, it } from "vitest";
import appData from "../../src/appData";
import { getNativeBinding } from "../../src/native/loader";
import { createHeadlessCommands, onHeadlessBackendEvent } from "../../src/backend/headless";
import { emptyAllCompatDataCollections, getCompatData } from "../../src/modCompat/packFileCompatManager";
import type { PackCollisions } from "../../src/packFileTypes";
import { mergeCompatTextIntoPack } from "../../src/modCompat/compatPackReuse";
import { readPack } from "../../src/packFileSerializer";
import { readPackIndex } from "../../src/packCore";
import { getSchemaFilePath } from "../../src/schema";
import { buildVanillaDbCacheExactNative, selectVanillaDbTableEntries } from "../../src/vanillaDbCache/exactBuild";
import {
  VANILLA_DB_CACHE_DECODER_REVISION,
  VANILLA_DB_CACHE_EXACT_SOURCE_FORMAT,
} from "../../src/vanillaDbCache/format";
import { GAME_DIR, loadCompatPacks } from "../helpers/compatPacks";
import { compareCompat } from "../helpers/compatRustCompare";

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(GAME_DIR) && !!getNativeBinding();
const say = (line: string) => process.stdout.write(`${line}\n`);

describe.skipIf(!enabled)("Rust compat_check parity with getCompatData", () => {
  it(
    "matches on the profiling mods",
    async () => {
      const withVanillaScripts = env.WHMM_COMPAT_VANILLA_SCRIPTS === "1";
      appData.isCompatCheckingVanillaPacks = withVanillaScripts;
      const schemaPath = path.resolve("schema", "schema_wh3.json.zst");
      const events: string[] = [];
      const off = onHeadlessBackendEvent((name, payload) => {
        if (name === "compat_progress") events.push(payload);
      });

      // --- TypeScript: cold (first load in this process) and warm
      const timings: Record<string, number> = {};
      let tsResult: PackCollisions | undefined;
      let modPaths: string[] = [];
      let vanillaPaths: string[] = [];
      for (const label of ["cold", "warm"]) {
        let t = performance.now();
        const loaded = await loadCompatPacks();
        timings[`ts load ${label}`] = performance.now() - t;
        modPaths = loaded.modPaths;
        vanillaPaths = loaded.vanillaPacks.map((p) => p.path);
        t = performance.now();
        if (withVanillaScripts) {
          // What prepareVanillaPacksForCompat does with the option on: scripts and XML of the vanilla packs.
          for (const vanilla of loaded.vanillaPacks) {
            const withText = await readPack(vanilla.path, { skipParsingTables: true, readScripts: true });
            mergeCompatTextIntoPack(vanilla, withText);
          }
        }
        if (withVanillaScripts) timings[`ts vanilla text ${label}`] = performance.now() - t;
        const packs = [...loaded.modPacks, ...loaded.vanillaPacks];
        t = performance.now();
        const result = getCompatData(packs);
        timings[`ts checks ${label}`] = performance.now() - t;
        tsResult = JSON.parse(JSON.stringify(result)) as PackCollisions;
        emptyAllCompatDataCollections();
      }
      say(`mods: ${modPaths.length}, vanilla packs: ${vanillaPaths.length}`);

      // --- Rust: cold and warm
      const commands = createHeadlessCommands();
      const args = {
        modPackPaths: modPaths,
        vanillaPackPaths: vanillaPaths,
        game: "wh3",
        schemaPath,
        options: {
          isCompatCheckingVanillaPacks: withVanillaScripts,
          allVanillaPackNames: [...appData.allVanillaPackNames],
        },
      };
      let rustResult: Awaited<ReturnType<typeof commands.compatCheck>> | undefined;
      let rustJson = "";
      for (const label of ["cold", "warm"]) {
        const t = performance.now();
        rustResult = await commands.compatCheck(args, `parity-${label}`);
        timings[`rust total ${label}`] = performance.now() - t;
      }
      off();
      rustJson = JSON.stringify(rustResult);
      const ts = tsResult as PackCollisions;
      const rust = rustResult as unknown as PackCollisions & {
        xmlFallbackFiles: unknown[];
        loadWarnings: string[];
      };

      for (const [k, v] of Object.entries(timings)) say(`  ${k}: ${v.toFixed(0)} ms`);
      say(`  rust result json: ${(rustJson.length / 1048576).toFixed(1)} MB, progress events: ${events.length}`);
      say(`  xmlFallbackFiles: ${rust.xmlFallbackFiles.length}, loadWarnings: ${JSON.stringify(rust.loadWarnings)}`);
      expect(rust.missingTableReferences).toEqual({});

      const { summary, differences } = compareCompat(
        ts as unknown as Record<string, unknown>,
        rust as unknown as Record<string, unknown>,
      );
      for (const line of [...summary, ...differences]) say(line);
      const failures = differences;
      expect(failures).toEqual([]);
    },
    30 * 60 * 1000,
  );
  it(
    "serving the vanilla tables from the WDBC cache gives the same result as parsing db.pack",
    async () => {
      appData.isCompatCheckingVanillaPacks = false;
      const loaded = await loadCompatPacks();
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
          vanillaPackPaths: loaded.vanillaPacks.map((p) => p.path),
          game: "wh3",
          schemaPath: path.resolve("schema", "schema_wh3.json.zst"),
          options: { allVanillaPackNames: [...appData.allVanillaPackNames] },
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
