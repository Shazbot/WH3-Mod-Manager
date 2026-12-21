import { vi } from "vitest";

import { seededRandom } from "../codecGoldens";
import type { FlowDeterminism } from "./types";

export const DEFAULT_DETERMINISM: FlowDeterminism = {
  nowIso: "2026-12-04T10:05:33.000Z",
  randomSeed: 0x5eed,
  timeZone: "UTC",
};

/**
 * Every random or time spot the TS flow code reads, found by grep over the flow files (S7-0, HEAD 0af0d861). All of
 * them are pinned from the test with `installDeterminism`; none needs a `src/` change. Rust must be given the same
 * values (`RustExecuteGraphRequest.deterministic`) and draw from the same stream in the same order.
 */
export const PINNED_NONDETERMINISM = [
  {
    where: "nodeExecutor.ts:4595",
    what: "Math.random().toString(36).substring(2, 8): DB output file suffix (Save Changes, TableSelection)",
  },
  {
    where: "nodeExecutor.ts:4708",
    what: "Math.random().toString(36).substring(2, 8): DB output file suffix (Save Changes, ChangedColumnSelection)",
  },
  { where: "flowDeepClone.ts:369", what: "Math.floor(Math.random() * maxValue): Deep Clone numeric id candidates" },
  { where: "nodeExecutor.ts:4361", what: "format(new Date(), 'ddMMyy_HHmmss'): textflow_ pack name (local time)" },
  {
    where: "nodeExecutor.ts:4584",
    what: "format(new Date(), 'yyyy-MM-dd_HH-mm-ss'): node_graph_output_ fallback name (local time)",
  },
  { where: "nodeExecutor.ts:4742", what: "format(new Date(), 'ddMMyy_HHmmss'): dbflow_ pack name (local time)" },
  { where: "nodeExecutor.ts:7785/7841", what: "new Date().toISOString(): Dump to TSV default file names (UTC)" },
  {
    where: "graphSerialization.ts:246",
    what: "flowExecutionId from toISOString: renderer side; the harness fixes flowExecutionId in the graph instead",
  },
  {
    where: "performance.now() in nodeGraphExecutor and Rust flow preparation",
    what: "timing in logs only; never reaches a result, not pinned",
  },
] as const;

/** Pins `Date`, `Math.random` and the process timezone. Returns the function that puts everything back. */
export const installDeterminism = (determinism: FlowDeterminism = DEFAULT_DETERMINISM): (() => void) => {
  const previousTimeZone = process.env.TZ;
  process.env.TZ = determinism.timeZone;
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(determinism.nowIso));
  const randomStream = seededRandom(determinism.randomSeed);
  const randomSpy = vi.spyOn(Math, "random").mockImplementation(() => randomStream());
  return () => {
    randomSpy.mockRestore();
    vi.useRealTimers();
    if (previousTimeZone === undefined) delete process.env.TZ;
    else process.env.TZ = previousTimeZone;
  };
};
