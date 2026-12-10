import { describe, expect, it } from "vitest";

import { runCacheScenario } from "./helpers/workshopOptimizer/cacheScript";
import { cacheOpsScenarios, housekeepScenarios } from "./helpers/workshopOptimizer/cacheScenarios";
import { runDecisionScenario } from "./helpers/workshopOptimizer/decisionRunner";
import { decisionScenarios } from "./helpers/workshopOptimizer/decisionScenarios";
import { readFixture, updateGoldens, writeFixture } from "./helpers/workshopOptimizer/goldenIo";
import { generateHostLines } from "./helpers/workshopOptimizer/hostLinesGolden";
import { generateInspection } from "./helpers/workshopOptimizer/inspectionGolden";
import { generateKeyCases } from "./helpers/workshopOptimizer/keyGolden";
import { legacyModules, productionModules, type OptimizerModules } from "./helpers/workshopOptimizer/modules";
import { generateRequestCases } from "./helpers/workshopOptimizer/requestGolden";
import {
  generateVisualCheck,
  visualCheckAddonOff,
} from "./helpers/workshopOptimizer/visualCheckGolden";

/**
 * Goldens of the Workshop optimizer's TS behaviour at 8c182c1a: keys, cache operations, housekeeping, host lines,
 * request JSON, prepare/plan/produce decisions and the visual check. `WHMM_UPDATE_GOLDENS=1` rewrites the fixtures
 * in `test/fixtures/workshopOptimizer/` from the production code; the plain run compares the production code and the
 * frozen copies in `test/helpers/legacyOptimizer/` (the oracle that outlives the production files) against them.
 * The Rust tests read the same files.
 */

const plain = (value: unknown): unknown => JSON.parse(JSON.stringify(value));

const generators: Record<string, (modules: OptimizerModules) => Promise<unknown>> = {
  "keyCases.json": async (modules) => generateKeyCases(modules),
  "cacheOps.json": async (modules) => ({
    description:
      "Cache operation scripts. $ROOT = cache root, $SRC = a second temp folder for sources. Every step sets the clock (`at`, sticky), runs the op and then files written during the step get the clock as mtime; `setMtime` steps apply the table. `results` has one entry per step, `files` is the final tree of $ROOT.",
    clockStart: 1_700_000_000_000,
    scenarios: await Promise.all(
      cacheOpsScenarios.map(async (scenario) => ({ ...scenario, expect: await runCacheScenario(modules, scenario) })),
    ),
  }),
  "housekeepCases.json": async (modules) => ({
    description:
      "The housekeeping tests as scripts (same format as cacheOps.json) plus the log line formatter rows. `housekeep` without `missing` uses the default source check (file exists, or the drive root is gone).",
    clockStart: 1_700_000_000_000,
    scenarios: await Promise.all(
      housekeepScenarios.map(async (scenario) => ({ ...scenario, expect: await runCacheScenario(modules, scenario) })),
    ),
    format: formatRows(modules),
  }),
  "inspectionCases.json": async (modules) => generateInspection(modules),
  "hostLines.json": async (modules) => generateHostLines(modules),
  "decisionCases.json": async (modules) => ({
    description:
      "Prepare/plan/produce against the scripted host (see test/helpers/workshopOptimizer/scriptedHost.ts for the response and auto-line model, decisionRunner.ts for setup and step semantics). Placeholders: $CACHE (cache root), $HOST (host folder), $REQUEST, <uuid>. Mods default to path C:\\ws\\<name>, size 1000+7*index, mtimeMs 1700000000000+1000*index+0.25. Time is frozen at setup.clock; advanceMs moves it.",
    scenarios: await runDecisions(modules),
  }),
  "requestCases.json": async (modules) => generateRequestCases(await runDecisions(modules), await generateVisualCheck(modules)),
  "visualCheckCases.json": async (modules) => ({ ...(await generateVisualCheck(modules) as object), addonOff: visualCheckAddonOff }),
};

function formatRows(modules: OptimizerModules) {
  const zero = { count: 0, bytes: 0 };
  const rows = [
    {},
    { "missing source": { count: 1, bytes: 400 * 1024 * 1024 }, expired: { count: 2, bytes: 900 * 1024 * 1024 }, "orphan files": { count: 3, bytes: 4096 } },
    { "over budget": { count: 1, bytes: 1 } },
    { "per-source cap": { count: 1, bytes: 1024 * 1024 - 1 } },
    { "per-source cap": { count: 1, bytes: 1024 * 1024 } },
    { expired: { count: 1, bytes: 1024 ** 3 - 1 } },
    { expired: { count: 1, bytes: 1024 ** 3 } },
    { expired: { count: 2, bytes: 1536 * 1024 } },
    { expired: { count: 1, bytes: 0 } },
    { "missing source": { count: 1, bytes: 512 }, expired: { count: 1, bytes: 512 }, "over budget": { count: 1, bytes: 512 }, "per-source cap": { count: 1, bytes: 512 }, "orphan files": { count: 1, bytes: 512 } },
  ];
  return rows.flatMap((removed, index) =>
    [0, 3].map((skipped) => {
      const result = {
        removed: {
          "missing source": zero,
          expired: zero,
          "over budget": zero,
          "per-source cap": zero,
          "orphan files": zero,
          ...removed,
        },
        skipped: index === 0 && skipped === 3 ? 3 : skipped,
      };
      return { result, expect: modules.cache.formatHousekeepingLine(result) ?? null };
    }),
  );
}

const decisionMemo = new WeakMap<OptimizerModules, Promise<unknown[]>>();
const runDecisions = (modules: OptimizerModules) => {
  let promise = decisionMemo.get(modules);
  if (!promise) {
    promise = (async () => {
      const results: unknown[] = [];
      for (const scenario of decisionScenarios) results.push(await runDecisionScenario(modules, scenario));
      return results;
    })();
    decisionMemo.set(modules, promise);
  }
  return promise;
};

const targets = updateGoldens() ? [productionModules] : [productionModules, legacyModules];

if (updateGoldens()) {
  describe("workshop optimizer goldens: update", () => {
    it("rewrites the fixtures from the production code", async () => {
      for (const [name, generate] of Object.entries(generators)) {
        writeFixture(name, plain(await generate(productionModules)));
      }
    }, 120_000);
  });
}

describe.each(targets)("workshop optimizer goldens ($name)", (modules) => {
  for (const name of Object.keys(generators)) {
    it(`matches ${name}`, async () => {
      expect(plain(await generators[name](modules))).toEqual(readFixture(name));
    }, 120_000);
  }

  it("covers every decision the audit lists", async () => {
    const names = decisionScenarios.map((scenario) => scenario.name);
    expect(new Set(names).size).toBe(names.length);
    const tagged = decisionScenarios.flatMap((scenario) => scenario.changesIn ?? []).map((row) => row.decision);
    expect([...new Set(tagged)].sort()).toEqual(["D-FAILMARK", "D-PRODUCE-FAILED", "D-SKIP-JOIN"]);
  });
});
