import { withoutLaunchCache } from "./helpers/flowParity/types";
import { existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import {
  CORPUS_CASES,
  CORPUS_GOLDEN_ROOT,
  checkVanillaCacheAgainstParse,
  compareCorpusFlowsLive,
  DATA_FOLDER,
  findChangedInput,
  listWatchedFolders,
  readCorpusInputs,
  runCorpusCase,
  type CorpusInputs,
} from "./helpers/flowParity/corpus";
import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { findMismatch, isWritingGoldens } from "./helpers/flowParity/fixtures";
import type { FlowParityObservation } from "./helpers/flowParity/types";

const userData = vi.hoisted(() => {
  // A temp userData folder: the vanilla caches and the default table version cache are written here, never to %APPDATA%.
  const fs = require("node:fs") as typeof import("node:fs");
  const os = require("node:os") as typeof import("node:os");
  const nodePath = require("node:path") as typeof import("node:path");
  return fs.mkdtempSync(nodePath.join(os.tmpdir(), "whmm-flowcorpus-userdata-"));
});

vi.mock("electron", () => ({
  app: { getPath: () => userData, getVersion: () => "0.0.0-flow-corpus", isPackaged: false },
}));
vi.mock("../src/backend/shellOpen", () => ({
  openExternalNative: vi.fn(async () => undefined),
  openPathNative: vi.fn(async () => ""),
  showItemInFolderNative: vi.fn(),
}));
vi.mock("electron-is-dev", () => ({ default: false }));
// The live node-data comparison (`compareCorpusFlowsLive`) reads vanilla packs on both engines; the cache route is not
// compared there, so it sets this flag while it runs.
vi.mock("../src/vanillaDbCache/store", async () => {
  const actual = await vi.importActual<typeof import("../src/vanillaDbCache/store")>("../src/vanillaDbCache/store");
  return {
    ...actual,
    fillVanillaTablesFromCache: (...args: Parameters<typeof actual.fillVanillaTablesFromCache>) =>
      (globalThis as { __whmmFlowLiveNoCache?: boolean }).__whmmFlowLiveNoCache
        ? Promise.resolve({ servedTablePaths: [], unservedPrefixes: [...args[1]] })
        : actual.fillVanillaTablesFromCache(...args),
  };
});
// The global test setup stubs this module; the corpus needs the real default table versions.
vi.mock("../src/packsDataLoader", async () => await vi.importActual("../src/packsDataLoader"));

interface CorpusGolden {
  description: string;
  inputs: CorpusInputs;
  observation: FlowParityObservation;
}

// The real vanilla packs are compressed and the TS fallback has no codecs (the npm LZ4 and zstd packages are gone), so the
// real corpus needs the native addon: with WHMM_NATIVE=off it is skipped, not failed.
const addonOn = getNativeMode() !== "off" && getNativeBinding() !== undefined;
const requested = process.env.WHMM_FLOW_CORPUS === "1";
const enabled = requested && addonOn;

afterAll(() => rmSync(userData, { recursive: true, force: true }));

describe.skipIf(!enabled)("flow parity: real corpus (read only)", () => {
  it("has the real game folder", () => {
    expect(existsSync(DATA_FOLDER), `${DATA_FOLDER} not found: set WHMM_FLOW_CORPUS_GAME`).toBe(true);
  });

  describe.each(CORPUS_CASES)("$name", (corpusCase) => {
    it("TS engine reproduces the golden, and the real folders stay untouched", async (context) => {
      const goldenFile = path.join(CORPUS_GOLDEN_ROOT, `${corpusCase.name}.json`);
      const inputs = await readCorpusInputs(corpusCase);
      let golden: CorpusGolden | undefined;
      if (!isWritingGoldens()) {
        if (!existsSync(goldenFile))
          return context.skip(`${corpusCase.name}: no golden yet (run with WHMM_WRITE_FLOW_GOLDENS=1)`);
        golden = JSON.parse(readFileSync(goldenFile, "utf8")) as CorpusGolden;
        const changed = findChangedInput(golden.inputs, inputs);
        if (changed)
          return context.skip(`${corpusCase.name}: ${changed}; regenerate on purpose with WHMM_WRITE_FLOW_GOLDENS=1`);
      }

      const listingsBefore = listWatchedFolders(corpusCase);
      const observation = await runCorpusCase(corpusCase);
      const listingsAfter = listWatchedFolders(corpusCase);
      expect(listingsAfter, "a real folder changed during a read-only run").toEqual(listingsBefore);

      if (isWritingGoldens()) {
        mkdirSync(CORPUS_GOLDEN_ROOT, { recursive: true });
        const written: CorpusGolden = { description: corpusCase.description, inputs, observation };
        writeFileSync(goldenFile, `${JSON.stringify(written, null, 2)}\n`);
        return;
      }
      expect(observation).toEqual(golden!.observation);
    }, 1_800_000);
    it.skipIf(isWritingGoldens())(
      "Rust launch matches the cache-free baseline and leaves real folders untouched",
      async () => {
        const goldenFile = path.join(CORPUS_GOLDEN_ROOT, `${corpusCase.name}.json`);
        const golden = existsSync(goldenFile)
          ? (JSON.parse(readFileSync(goldenFile, "utf8")) as CorpusGolden)
          : undefined;
        const mismatch = golden
          ? findChangedInput(golden.inputs, await readCorpusInputs(corpusCase))
          : "no checked-in golden";
        const before = listWatchedFolders(corpusCase);
        if (mismatch)
          process.stderr.write(`${corpusCase.name}: comparing to TypeScript live (${mismatch})
`);
        const expected = golden && !mismatch ? golden.observation : await runCorpusCase(corpusCase);
        const observation = await runCorpusCase(corpusCase, "rust");
        expect(listWatchedFolders(corpusCase), "a real folder changed during a read-only run").toEqual(before);
        expect(observation).toEqual(withoutLaunchCache(expected));
      },
      1_800_000,
    );
  });
});

describe.skipIf(!enabled)("flow parity: real corpus, live node data (read only)", () => {
  it.each(CORPUS_CASES)(
    "$name: TS and Rust agree on every covered node of every flow",
    async (corpusCase) => {
      const listingsBefore = listWatchedFolders(corpusCase);
      const flows = await compareCorpusFlowsLive(corpusCase);
      expect(listWatchedFolders(corpusCase), "a real folder changed during a read-only run").toEqual(listingsBefore);
      expect(flows.length, "the case has flows").toBeGreaterThan(0);
      for (const flow of flows) {
        if (flow.mismatch) process.stderr.write(`${flow.mismatch.detail}\n`);
        expect(flow.mismatch?.forward, `${flow.mod} ${flow.flow}`).toBeUndefined();
        expect(flow.mismatch?.reverse, `${flow.mod} ${flow.flow} (reverse)`).toBeUndefined();
        // What the flows saved: the same files, byte for byte (the packs' sizes and digests) and the same decoded rows.
        const filesMismatch =
          findMismatch(flow.files.rust, flow.files.ts) ?? findMismatch(flow.files.ts, flow.files.rust);
        if (filesMismatch) {
          process.stderr.write(
            `FILES ${flow.mod} ${flow.flow} ${filesMismatch}\n RUST ${JSON.stringify(flow.files.rust).slice(0, 1500)}\n TS ${JSON.stringify(flow.files.ts).slice(0, 1500)}\n`,
          );
        }
        expect(flow.files.rust, `${flow.mod} ${flow.flow} (output files)`).toEqual(flow.files.ts);
      }
      const fullyCovered = flows.filter((flow) => flow.fullyCovered).map((flow) => `${flow.mod} ${flow.flow}`);
      process.stderr.write(`FULLY COVERED ${corpusCase.name}: ${JSON.stringify(fullyCovered)}\n`);
      const saves = flows.flatMap((flow) =>
        flow.pruned.nodes.filter((node) => node.type === "savechanges").map(() => flow.flow),
      );
      process.stderr.write(
        `SAVES ${corpusCase.name}: ${saves.length} Save Changes node(s) ran in ${new Set(saves).size} flow(s), ${flows.reduce((total, flow) => total + flow.files.rust.length, 0)} output file(s) compared\n`,
      );
    },
    1_800_000,
  );
});

describe.skipIf(!enabled)("flow parity: real corpus, live node data with the real vanilla DB cache (read only)", () => {
  // TS builds the cache in the temp userData and both engines read it; Rust reads the same file TS ensured.
  it.each(CORPUS_CASES)(
    "$name: TS and Rust agree with the cache on both engines",
    async (corpusCase) => {
      const listingsBefore = listWatchedFolders(corpusCase);
      const flows = await compareCorpusFlowsLive(corpusCase, { cache: true });
      expect(listWatchedFolders(corpusCase), "a real folder changed during a read-only run").toEqual(listingsBefore);
      expect(flows.length, "the case has flows").toBeGreaterThan(0);
      for (const flow of flows) {
        if (flow.mismatch) process.stderr.write(`${flow.mismatch.detail}\n`);
        expect(flow.mismatch?.forward, `${flow.mod} ${flow.flow}`).toBeUndefined();
        expect(flow.mismatch?.reverse, `${flow.mod} ${flow.flow} (reverse)`).toBeUndefined();
        expect(flow.files.rust, `${flow.mod} ${flow.flow} (output files)`).toEqual(flow.files.ts);
      }
    },
    1_800_000,
  );
});

describe.skipIf(!enabled)("flow parity: vanilla DB cache against a full parse (check d, read only)", () => {
  it("serves the same rows as a parse of the real db.pack, and a corrupt block falls back and is reported", async () => {
    const tables = [
      "land_units_tables",
      "main_units_tables",
      "unit_categories_tables",
      "battle_entities_tables",
      "building_levels_tables",
      "character_skills_tables",
      "campaign_effects_tables",
      "effects_tables",
      "ancillaries_tables",
      "technologies_tables",
      "factions_tables",
      "agent_subtypes_tables",
    ];
    const check = await checkVanillaCacheAgainstParse(tables);
    expect(check.fromCache.length).toBeGreaterThan(0);
    expect(check.fromCache.map((table) => table.fileName)).toEqual(check.fromParse.map((table) => table.fileName));
    for (const [index, cached] of check.fromCache.entries()) {
      const parsed = check.fromParse[index];
      expect(findMismatch(cached.schemaFields, parsed.schemaFields), cached.fileName).toBeUndefined();
      expect(findMismatch(parsed.schemaFields, cached.schemaFields), `${cached.fileName} (reverse)`).toBeUndefined();
    }
    expect(check.corrupted.flagged, "a flipped byte must be reported").toBe(true);
    expect(check.corrupted.reason).toMatch(/checksum/);
    expect(check.corrupted.fromParse, "after a corrupt block the tables come from the pack").toBe(true);
  }, 1_800_000);
});

describe.skipIf(enabled)("flow parity: real corpus (opt-in)", () => {
  it.skipIf(!requested || addonOn)(
    "skipped: the real corpus needs the native addon (WHMM_NATIVE is off or the addon is missing)",
    () => {},
  );
  it.skip("skipped: set WHMM_FLOW_CORPUS=1 to run the real-corpus goldens (read only; needs the installed mods and game)", () => {});
});

it.skipIf(!enabled || process.env.WHMM_FLOW_BENCH !== "1")(
  "S7-6 benchmark through the launch adapter",
  async () => {
    const { benchmarkLaunchFlows } = await import("./helpers/flowParity/benchmark");
    const results = await benchmarkLaunchFlows(userData, process.env.WHMM_FLOW_BENCH_CASE || undefined);
    process.stdout.write(`WHMM_FLOW_BENCH ${JSON.stringify(results)}\n`);
  },
  1_800_000,
);
