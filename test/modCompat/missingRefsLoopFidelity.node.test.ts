// Opt-in (WHMM_FIDELITY=1): the hoisted DB reference loop vs the frozen oracle on the 14 profiling mods
// plus vanilla. Read-only against the game and workshop folders.
import * as fs from "node:fs";
import * as util from "node:util";
import { describe, expect, it, vi } from "vitest";
import { emptyAllCompatDataCollections } from "../../src/modCompat/packFileCompatManager";
import { findPackTableReferencesOptimized } from "../../src/modCompat/missingDBTableReferences";
import { packToTablesWithUniqueIds } from "../../src/modCompat/uniqueDBTableIndices";
import { packFileAnalysisErrors } from "../../src/modCompat/fileSyntaxChecks";
import { loadCompatPacks, GAME_DIR } from "../helpers/compatPacks";
import { findPackTableReferencesOptimizedReference } from "../helpers/missingRefsReference";

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1" && fs.existsSync(GAME_DIR);
const say = (line: string) => process.stdout.write(`${line}\n`);

describe.skipIf(!enabled)("DB reference loop on real data", () => {
  it(
    "matches the oracle exactly (return, order, console.log calls, registries)",
    async () => {
      const { packsData, restoreText } = await loadCompatPacks(say);
      const timeLog: unknown[][] = [];
      vi.spyOn(console, "time").mockImplementation(() => undefined);
      vi.spyOn(console, "timeEnd").mockImplementation(() => undefined);
      const runOne = (impl: typeof findPackTableReferencesOptimized) => {
        const logs: string[] = [];
        const spy = vi
          .spyOn(console, "log")
          .mockImplementation((...args: unknown[]) =>
            void logs.push(
              args
                .map((a) => (a instanceof Error ? `${a.name}: ${a.message}` : util.inspect(a, { depth: 8, maxArrayLength: null, maxStringLength: null })))
                .join(" \u0001 "),
            ),
          );
        restoreText();
        emptyAllCompatDataCollections();
        const start = performance.now();
        const result = impl(packsData);
        const ms = performance.now() - start;
        spy.mockRestore();
        return {
          json: JSON.stringify(result),
          logs,
          ms,
          unique: JSON.stringify(packToTablesWithUniqueIds),
          errors: JSON.stringify(packFileAnalysisErrors),
        };
      };
      void timeLog;
      const oracle = runOne(findPackTableReferencesOptimizedReference);
      const actual = runOne(findPackTableReferencesOptimized);
      const oracle2 = runOne(findPackTableReferencesOptimizedReference);
      const actual2 = runOne(findPackTableReferencesOptimized);
      say(`missing refs: ${Object.values(JSON.parse(oracle.json) as unknown[][]).reduce((s, l) => s + l.length, 0)} in ${Object.keys(JSON.parse(oracle.json)).length} packs`);
      say(`console.log calls: oracle ${oracle.logs.length}, new ${actual.logs.length}`);
      say(`json bytes: ${oracle.json.length}; unique registry bytes: ${oracle.unique.length}`);
      say(`oracle ms: ${oracle.ms.toFixed(0)}, ${oracle2.ms.toFixed(0)}; new ms: ${actual.ms.toFixed(0)}, ${actual2.ms.toFixed(0)}`);
      expect(actual.json === oracle.json).toBe(true);
      expect(actual.logs).toEqual(oracle.logs);
      expect(actual.unique === oracle.unique).toBe(true);
      expect(actual.errors === oracle.errors).toBe(true);
      expect(actual2.json === oracle.json).toBe(true);
      expect(actual2.logs).toEqual(oracle.logs);
      vi.restoreAllMocks();
    },
    1_800_000,
  );
});
