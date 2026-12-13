// S22-0 goldens of the Mixer startpos orchestration: removal set (UTF-16 order), override check, cache key bytes,
// prune, toast and log order. Frozen from the TypeScript path (`src/mixerStartpos`, forks replaced by the in-process napi
// call) in test/fixtures/s22MixerStartposGolden.json; S22-1 points the `rust` driver at the `mixer_startpos_trim`
// command and S22-2 deletes the TS drivers. Regenerate only on purpose: WHMM_WRITE_S22_GOLDENS=1.
import { createHash } from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import { beforeAll, describe, expect, it, vi } from "vitest";

import { getNativeBinding } from "../../src/native/loader";
import * as live from "../../src/mixerStartpos";
import {
  getTrimmedMixerStartpos as frozenTrim,
  legacyCacheKey,
  legacyNativeWorker,
} from "../helpers/legacyEsf/mixerStartpos";
import { rustMixerTrim } from "../helpers/rustEsf";
import {
  buildMixerWorld,
  MIXER_SCENARIOS,
  mixerStat,
  withFabricatedFactionsSchema,
  type MixerScenario,
  type MixerWorld,
} from "../helpers/mixerStartposWorld";

// The live module forks `mixerStartposWorker.js` (a webpack entry); here the "child" runs the same napi call in-process.
vi.mock("child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("child_process")>();
  const { EventEmitter } = await import("node:events");
  const { legacyNativeWorker: worker } = await import("../helpers/legacyEsf/mixerStartpos");
  return {
    ...actual,
    fork: () => {
      type Child = import("node:events").EventEmitter & {
        kill: () => boolean;
        send: (request: { inputPath: string; outputPath: string; keys: string[] }) => void;
      };
      const child = new EventEmitter() as Child;
      child.kill = () => true;
      child.send = (request) => {
        worker(request).then(
          (result) => child.emit("message", { ok: true, ...result }),
          (error) => child.emit("message", { ok: false, error: error instanceof Error ? error.message : String(error) }),
        );
      };
      return child;
    },
  };
});

const GOLDEN_PATH = path.join(__dirname, "..", "fixtures", "s22MixerStartposGolden.json");
const WRITE = process.env.WHMM_WRITE_S22_GOLDENS === "1";
const binding = getNativeBinding();
const sha = (bytes: Buffer | string) => createHash("sha256").update(bytes).digest("hex");

interface RunRecord {
  events: string[];
  sha256: string | null;
  size: number | null;
}
interface ScenarioRecord {
  /** The first call reached the build (the "Removing N unused Mixer factions" toast). */
  built: boolean;
  /** `<ROOT>` is the temp dir, `<MTIME_MS>` the Mixer pack's stat mtime when `lastChangedLocal` is nullish. */
  keyTemplate: unknown[] | null;
  runs: RunRecord[];
  cacheDirAfter: string[];
}
interface KeyCase {
  id: string;
  input: { path: string; size: number; lastChangedLocal: number | null | undefined; mtimeMs: number; keys: string[] };
  json?: string;
  sha256?: string;
}
interface Golden {
  keyCases: KeyCase[];
  scenarios: Record<string, ScenarioRecord>;
}

// ---- cache key goldens (pure) ----
const REAL_PATH = "K:\\SteamLibrary\\steamapps\\common\\Total War WARHAMMER III\\data\\!b_mixer.pack";
const base = { path: REAL_PATH, size: 27618367, lastChangedLocal: 1794248028522.7976, mtimeMs: 1794248028522.7976 };
const keyCaseInputs: KeyCase[] = [
  { id: "realistic-fractional", input: { ...base, keys: ["mixer_abys_kingdom_of_abyssants", "mixer_zzz"] } },
  { id: "integer-lcl", input: { ...base, lastChangedLocal: 1700000000000, keys: ["a", "b"] } },
  { id: "unset-uses-fractional-mtime", input: { ...base, lastChangedLocal: undefined, mtimeMs: 1700000000123.4568, keys: ["a"] } },
  { id: "null-uses-integer-mtime", input: { ...base, lastChangedLocal: null, mtimeMs: 1700000000123, keys: ["a"] } },
  { id: "zero-lcl-is-not-nullish", input: { ...base, lastChangedLocal: 0, mtimeMs: 5, keys: ["a"] } },
  { id: "negative-zero-lcl", input: { ...base, lastChangedLocal: -0, keys: ["a"] } },
  { id: "exponent-1e21", input: { ...base, lastChangedLocal: 1e21, keys: ["a"] } },
  { id: "exponent-1e-7", input: { ...base, lastChangedLocal: 1e-7, keys: ["a"] } },
  { id: "plain-1e-6", input: { ...base, lastChangedLocal: 0.000001, keys: ["a"] } },
  { id: "exponent-1.5e-7", input: { ...base, lastChangedLocal: 1.5e-7, keys: ["a"] } },
  { id: "large-integer-1.2345678901234568e20", input: { ...base, lastChangedLocal: 123456789012345680000, keys: ["a"] } },
  { id: "size-zero", input: { ...base, size: 0, keys: ["a"] } },
  {
    id: "path-escapes",
    input: { ...base, path: 'C:\\Mods\\é"q\u2028\t\u0001\u007f\\\u00fc.pack', keys: ["a"] },
  },
  {
    id: "keys-non-ascii-utf16-order",
    input: { ...base, keys: ["Ab", "Zed", "_x", "faction_04", "zed", "\u00df", "\u00c9", "\u00e9", "\u{1D49C}x", "\uFF5Ez", 'q"b\\c'] },
  },
];

const fillKeyCases = (): KeyCase[] =>
  keyCaseInputs.map((c) => {
    const { json, sha256 } = legacyCacheKey(c.input);
    return { ...c, json, sha256 };
  });

// ---- scenario drivers ----
type Call = (world: MixerWorld, push: (event: string) => void) => Promise<Buffer | undefined>;

const errorText = (args: unknown[]) =>
  args.map((a) => (a instanceof Error ? a.message : String(a))).filter(Boolean).join(" ");

const callFrozen: Call = (world, push) =>
  frozenTrim({
    sortedMods: world.sortedMods,
    vanillaMods: world.vanillaMods,
    packsData: world.packsData,
    userDataPath: world.userData,
    notify: (message, type) => push(`toast:${type ?? "info"}:${message}`),
    log: (message) => push(`log:${message}`),
    logError: (message, error) => push(`error:${errorText([message, error])}`),
    runWorker: legacyNativeWorker,
  });

const callLive: Call = async (world, push) => {
  const log = vi.spyOn(console, "log").mockImplementation((...args) => void push(`log:${errorText(args)}`));
  const error = vi.spyOn(console, "error").mockImplementation((...args) => void push(`error:${errorText(args)}`));
  try {
    return await live.getTrimmedMixerStartpos({
      sortedMods: world.sortedMods,
      vanillaMods: world.vanillaMods,
      packsData: world.packsData,
      userDataPath: world.userData,
      notify: (message, type) => push(`toast:${type ?? "info"}:${message}`),
    });
  } finally {
    log.mockRestore();
    error.mockRestore();
  }
};

const scrub = (text: string, world: MixerWorld) => text.split(world.root).join("<ROOT>");

const runScenario = async (call: Call, scenario: MixerScenario): Promise<{ record: ScenarioRecord; world: MixerWorld }> => {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "whmm-s22-0-mixer-"));
  try {
    const world = await buildMixerWorld(root, scenario);
    return await withFabricatedFactionsSchema(async () => {
      const runs: RunRecord[] = [];
      const calls = scenario.runs === "concurrent" ? 2 : (scenario.runs ?? 1);
      const once = (events: string[]) => call(world, (event) => events.push(event));
      if (scenario.runs === "concurrent") {
        const events: string[] = [];
        const buffers = await Promise.all([once(events), once(events)]);
        runs.push({
          events: events.map((e) => scrub(e, world)).sort(),
          sha256: buffers[0] ? sha(buffers[0]) : null,
          size: buffers[0]?.length ?? null,
        });
        expect(buffers[1]?.toString("hex")).toBe(buffers[0]?.toString("hex"));
      } else {
        for (let i = 0; i < calls; i += 1) {
          const events: string[] = [];
          const buffer = await once(events);
          runs.push({ events: events.map((e) => scrub(e, world)), sha256: buffer ? sha(buffer) : null, size: buffer?.length ?? null });
        }
      }
      const built = runs[0].events.some((e) => e.startsWith("toast:info:Removing "));
      const stat = scenario.expectedRemoval ? mixerStat(world) : undefined;
      const mixerSpec = scenario.mods.find((m) => m.name.toLowerCase() === "!b_mixer.pack");
      let keyTemplate: unknown[] | null = null;
      let keyHash: string | undefined;
      if (stat && scenario.expectedRemoval) {
        const lcl = mixerSpec?.lastChangedLocal;
        keyTemplate = [
          1,
          1,
          `<ROOT>${world.mixerPath.slice(root.length)}`,
          stat.size,
          lcl ?? "<MTIME_MS>",
          "wh3_main_combi",
          scenario.expectedRemoval,
        ];
        keyHash = legacyCacheKey({
          path: world.mixerPath,
          size: stat.size,
          lastChangedLocal: lcl,
          mtimeMs: stat.mtimeMs,
          keys: scenario.expectedRemoval,
        }).sha256;
      }
      const names = fs.existsSync(world.cacheDir) ? fs.readdirSync(world.cacheDir).sort() : [];
      const cacheDirAfter = names.map((name) => (keyHash && name === `${keyHash}.esf` ? "<KEY>.esf" : name)).sort();
      return { record: { built, keyTemplate, runs, cacheDirAfter }, world };
    });
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
};

const callRust: Call = (world, push) => rustMixerTrim(world, push);

// ---- the tests ----
const golden: Golden | undefined = fs.existsSync(GOLDEN_PATH)
  ? (JSON.parse(fs.readFileSync(GOLDEN_PATH, "utf8")) as Golden)
  : undefined;

// The driver seam: `rust` drives the `mixer_startpos_trim` command through a real backend (S22-1).
const drivers: Array<{ name: string; call: Call | undefined; note?: string }> = [
  { name: "typescript (live src/mixerStartpos)", call: callLive },
  { name: "frozen oracle (test/helpers/legacyEsf)", call: callFrozen },
  { name: "rust command (mixer_startpos_trim)", call: callRust },
];

describe("S22 Mixer startpos goldens", () => {
  if (WRITE) {
    it("writes the goldens", async () => {
      const scenarios: Record<string, ScenarioRecord> = {};
      for (const scenario of MIXER_SCENARIOS) scenarios[scenario.id] = (await runScenario(callFrozen, scenario)).record;
      fs.writeFileSync(GOLDEN_PATH, JSON.stringify({ keyCases: fillKeyCases(), scenarios }, null, 2) + "\n");
    });
    return;
  }

  beforeAll(() => {
    expect(golden, "run once with WHMM_WRITE_S22_GOLDENS=1").toBeDefined();
  });

  it("lists every scenario and key case, with unchanged inputs", () => {
    expect(Object.keys(golden!.scenarios).sort()).toEqual(MIXER_SCENARIOS.map((s) => s.id).sort());
    expect(golden!.keyCases.map((c) => c.id)).toEqual(keyCaseInputs.map((c) => c.id));
  });

  it("pins the cache key text and sha256 (JSON.stringify number formatting included)", () => {
    for (const expected of golden!.keyCases) {
      const input = keyCaseInputs.find((c) => c.id === expected.id)!.input;
      const actual = legacyCacheKey(input);
      expect(actual.json, expected.id).toBe(expected.json);
      expect(actual.sha256, expected.id).toBe(expected.sha256);
      expect(sha(actual.json), expected.id).toBe(expected.sha256);
    }
    const byId = (id: string) => golden!.keyCases.find((c) => c.id === id)!;
    expect(byId("realistic-fractional").json).toContain(",27618367,1794248028522.7976,");
    expect(byId("negative-zero-lcl").json).toContain(",27618367,0,");
    expect(byId("exponent-1e21").json).toContain(",1e+21,");
    expect(byId("exponent-1e-7").json).toContain(",1e-7,");
    expect(byId("plain-1e-6").json).toContain(",0.000001,");
    expect(byId("zero-lcl-is-not-nullish").json).toContain(",0,");
    expect(byId("unset-uses-fractional-mtime").json).toContain(",1700000000123.4568,");
  });

  for (const driver of drivers) {
    // The synthetic packs need the bundled schema, which is zstd (addon): without the addon only the pure parts run.
    describe.skipIf(!binding && !!driver.call)(driver.name, () => {
      if (!driver.call) {
        it.skip(`runs every scenario (${driver.note})`, () => undefined);
        return;
      }
      for (const scenario of MIXER_SCENARIOS) {
        it(`${scenario.id}`, async () => {
          const expected = golden!.scenarios[scenario.id];
          const { record } = await runScenario(driver.call!, scenario);
          expect(record, scenario.id).toEqual(expected);
          if (record.keyTemplate) {
            // The cache file name is the sha256 of the key array built from the real stat: `<KEY>.esf` was matched above.
            expect(record.keyTemplate[6]).toEqual(scenario.expectedRemoval);
          }
        });
      }
    });
  }

  it.skipIf(!!binding)("without the addon the in-process worker throws the addon error (the launch warns and continues)", async () => {
    await expect(legacyNativeWorker({ inputPath: "a", outputPath: "b", keys: ["k"] })).rejects.toThrow(
      "Removing factions from the startpos needs the WHMM native addon, which is unavailable",
    );
  });

  it("expectedRemoval equals UTF-16 sorted unique removal keys", () => {
    for (const scenario of MIXER_SCENARIOS.filter((s) => s.expectedRemoval)) {
      const sorted = [...scenario.expectedRemoval!].sort();
      expect(scenario.expectedRemoval, scenario.id).toEqual(sorted);
    }
  });
});
