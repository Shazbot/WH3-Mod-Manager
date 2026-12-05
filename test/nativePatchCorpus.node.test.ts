import { createHash } from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";

import {
  APP_DATA_FOLDER,
  CORPUS_PACKS,
  GAME_DATA_FOLDER,
  corpusEnabled,
  corpusResults,
  fingerprintOf,
  listTree,
} from "./helpers/nativePatchParity/corpus";

const FIXTURE_DIR = path.join(__dirname, "fixtures", "nativePatchCorpus");
const GOLDEN = path.join(FIXTURE_DIR, "golden.json");
const MANIFEST = path.join(FIXTURE_DIR, "manifest.json");
const sha256 = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex");
const writing = () => process.env.WHMM_WRITE_NATIVE_PATCH_GOLDENS === "1";

describe("native patch corpus golden file", () => {
  it.skipIf(writing())("matches its manifest hash", () => {
    const manifest = JSON.parse(fs.readFileSync(MANIFEST, "utf8")) as { files: Record<string, string> };
    expect(manifest.files["golden.json"]).toBe(sha256(fs.readFileSync(GOLDEN)));
  });
});

describe.skipIf(!corpusEnabled())(
  "native patch corpus (opt-in: WHMM_NATIVE_PATCH_CORPUS=1; reads the game data folder in place, read only)",
  () => {
    it("TS reproduces the corpus golden and leaves the game data folder and %APPDATA%\\wh3mm untouched", async (context) => {
      if (getNativeMode() === "off" || getNativeBinding() === undefined)
        context.skip("the corpus run needs the Rust addon (zstd manifests)");
      const missing = CORPUS_PACKS.filter((name) => !fs.existsSync(path.join(GAME_DATA_FOLDER, name)));
      if (missing.length) context.skip(`corpus input missing: ${missing.join(", ")}`);
      const golden = writing()
        ? undefined
        : (JSON.parse(fs.readFileSync(GOLDEN, "utf8")) as {
            inputs: ReturnType<typeof fingerprintOf>[];
            results: unknown;
          });
      const inputs = CORPUS_PACKS.map((name) => fingerprintOf(name));
      if (golden) {
        for (const [index, expected] of golden.inputs.entries()) {
          const found = inputs[index];
          if (found.sha256 !== expected.sha256 || found.size !== expected.size || found.mtime !== expected.mtime) {
            context.skip(
              `corpus input ${expected.name} changed (golden: ${expected.size} bytes ${expected.sha256.slice(0, 8)} ${expected.mtime}; found: ${found.size} bytes ${found.sha256.slice(0, 8)} ${found.mtime}); regenerate on purpose`,
            );
          }
        }
      }
      const dataBefore = listTree(GAME_DATA_FOLDER);
      const appBefore = listTree(APP_DATA_FOLDER());
      const results = JSON.parse(JSON.stringify(await corpusResults()));
      const dataAfter = listTree(GAME_DATA_FOLDER);
      const appAfter = listTree(APP_DATA_FOLDER());
      console.log(
        `corpus listing before/after: game data ${JSON.stringify(dataBefore)} -> ${JSON.stringify(dataAfter)}; wh3mm ${JSON.stringify(appBefore)} -> ${JSON.stringify(appAfter)}`,
      );
      if (process.env.WHMM_NATIVE_PATCH_CORPUS_LISTING) {
        fs.writeFileSync(
          process.env.WHMM_NATIVE_PATCH_CORPUS_LISTING,
          JSON.stringify({ dataBefore, dataAfter, appBefore, appAfter }, null, 2),
        );
      }
      expect(dataAfter).toEqual(dataBefore);
      expect(appAfter).toEqual(appBefore);
      if (writing()) {
        fs.mkdirSync(FIXTURE_DIR, { recursive: true });
        const text = `${JSON.stringify({ inputs, results }, null, 2)}\n`;
        fs.writeFileSync(GOLDEN, text);
        fs.writeFileSync(
          MANIFEST,
          `${JSON.stringify({ algorithm: "sha256", files: { "golden.json": sha256(text) } }, null, 2)}\n`,
        );
        return;
      }
      expect(results).toEqual(golden!.results);
    }, 120_000);
  },
);

describe.skipIf(corpusEnabled())("native patch corpus (skipped)", () => {
  it.skip("the real corpus run is opt-in: set WHMM_NATIVE_PATCH_CORPUS=1 to read pj_wizard_regiments, target_test_flow and target_unit_sets_mapping from the game data folder", () => {});
});
