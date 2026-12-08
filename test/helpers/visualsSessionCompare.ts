// The comparer of the S17 real-data parity runs. S17-0 dumps today's TypeScript behaviour (the oracle); S17-3 dumps the
// Rust path with the same harness and compares the two with `compareDumps`.
//
// One behaviour is meant to change (user decision D-PRIORITY, 2026-12-09): TypeScript lets the LAST sorted mod win a
// Visuals resolve, Rust lets the FIRST sorted mod win (then `data.pack` and `variants*.pack` in today's relative
// order, `preferredPackPath` still first). A difference caused by that rule must show up as "expected", not as
// "accepted": for every resolve record the dump carries all candidate packs of the session, and this module recomputes
// the winner of both rules from the pack list. Records of other kinds (catalogs, closures, extract trees) carry the
// lower-cased paths whose winner differs between the rules (`contested`); a difference is expected only where that
// list is not empty.
import { normalizePackFilePath, normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";
import { toVariantMeshDefinitionPath } from "../../src/visuals/paths";

/** One pack of a session in the session's own list order (low to high priority: vanilla, `data.pack`, sorted mods). */
export interface ModelPack {
  packPath: string;
  isMod: boolean;
  /** File names in index order, as stored. */
  names: readonly string[];
  /** A faster `findName` over the same names (real packs have hundreds of thousands of entries). */
  find?: (target: string) => string | undefined;
}

const findIn = (pack: ModelPack, target: string) => (pack.find ? pack.find(target) : findName(pack.names, target));

export interface Resolution {
  packPath: string;
  fileName: string;
}

export interface ResolveOptions {
  variantMeshDefinitionFallback?: boolean;
  preferredPackPath?: string;
}

/** `resolveVisualsFileInSession`'s request rewriting: normalise, then optionally complete to a variant mesh path. */
export const completeRequest = (fileName: string, options?: ResolveOptions): string => {
  let requested = normalizePackFilePath(fileName);
  if (!requested) return "";
  if (options?.variantMeshDefinitionFallback) {
    const lower = requested.toLowerCase();
    const hasOtherExtension = /\.[a-z0-9_]+$/i.test(lower) && !lower.endsWith(".variantmeshdefinition");
    if (!hasOtherExtension) requested = toVariantMeshDefinitionPath(requested);
  }
  return requested;
};

/** `findPackedFileCaseInsensitive`: the exact spelling first, else the first name that equals it case-insensitively. */
export const findName = (names: readonly string[], target: string): string | undefined => {
  if (names.includes(target)) return target;
  const key = normalizePackFilePathKey(target);
  return names.find((name) => normalizePackFilePathKey(name) === key);
};

/** Today's search order: the list reversed (last sorted mod, then `data.pack`, then `variants*` backwards). */
export const tsOrder = (lowToHigh: readonly ModelPack[], preferredPackPath?: string): ModelPack[] =>
  prefer([...lowToHigh].reverse(), preferredPackPath);

/** D-PRIORITY: the mods first in sorted order, then everything else in today's relative order. */
export const rustOrder = (lowToHigh: readonly ModelPack[], preferredPackPath?: string): ModelPack[] => {
  const mods = lowToHigh.filter((pack) => pack.isMod);
  const vanilla = [...lowToHigh.filter((pack) => !pack.isMod)].reverse();
  return prefer([...mods, ...vanilla], preferredPackPath);
};

const prefer = (order: ModelPack[], preferredPackPath?: string): ModelPack[] => {
  const preferred = preferredPackPath ? order.find((pack) => pack.packPath === preferredPackPath) : undefined;
  return preferred ? [preferred, ...order.filter((pack) => pack !== preferred)] : order;
};

export const resolveIn = (
  order: readonly ModelPack[],
  fileName: string,
  options?: ResolveOptions,
): Resolution | undefined => {
  const requested = completeRequest(fileName, options);
  if (!requested) return undefined;
  for (const pack of order) {
    const found = findIn(pack, requested);
    if (found) return { packPath: pack.packPath, fileName: found };
  }
  return undefined;
};

/** Every pack that holds the file, in the order of `lowToHigh`. */
export const candidatesOf = (
  lowToHigh: readonly ModelPack[],
  fileName: string,
  options?: ResolveOptions,
): Resolution[] => {
  const requested = completeRequest(fileName, options);
  if (!requested) return [];
  const out: Resolution[] = [];
  for (const pack of lowToHigh) {
    const found = findIn(pack, requested);
    if (found) out.push({ packPath: pack.packPath, fileName: found });
  }
  return out;
};

/** True when the two rules pick different winners for this request (so a Rust difference is expected). */
export const isContested = (lowToHigh: readonly ModelPack[], fileName: string, options?: ResolveOptions): boolean => {
  const ts = resolveIn(tsOrder(lowToHigh, options?.preferredPackPath), fileName, options);
  const rust = resolveIn(rustOrder(lowToHigh, options?.preferredPackPath), fileName, options);
  return ts?.packPath !== rust?.packPath || ts?.fileName !== rust?.fileName;
};

/** A candidate list as the dump stores it: enough to recompute both winners without the packs. */
export interface ResolveRecord extends DumpRecord {
  id: string;
  kind: "resolve";
  input: string;
  options: ResolveOptions;
  /** The request after normalising and the optional variant mesh completion (`completeRequest`). */
  requested: string;
  /** What the TypeScript path answered (undefined: not found). */
  result?: Resolution;
  /** All packs holding the file, low to high priority, with the pack's own spelling. */
  candidates: Resolution[];
  /** sha256 of the decoded text of each candidate (pack path to sha), where it is small enough to read. */
  candidateTextSha256?: Record<string, string>;
  /** sha256 of the text the answer returned. */
  textSha256?: string;
  /** Which of the candidates' packs are mods. */
  modPackPaths: string[];
  /** The pack list of the session (low to high), used to place `preferredPackPath`. */
  sessionPackPaths: string[];
}

/** The winner each rule gives for a resolve record, recomputed from its candidates only. */
export const recomputeWinners = (record: ResolveRecord): { ts?: Resolution; rust?: Resolution } => {
  const model: ModelPack[] = record.sessionPackPaths.map((packPath) => ({
    packPath,
    isMod: record.modPackPaths.includes(packPath),
    names: record.candidates
      .filter((candidate) => candidate.packPath === packPath)
      .map((candidate) => candidate.fileName),
  }));
  const options = { ...record.options, variantMeshDefinitionFallback: false };
  return {
    ts: resolveIn(tsOrder(model, record.options.preferredPackPath), record.requested, options),
    rust: resolveIn(rustOrder(model, record.options.preferredPackPath), record.requested, options),
  };
};

// ---- dump comparison ----------------------------------------------------------------------------------------------
/** One line of a dump. Everything but `id`, `kind` and `sha256` is optional evidence. */
export interface DumpRecord {
  id: string;
  kind: string;
  /** sha256 of the canonical JSON of the record's data. */
  sha256: string;
  /** Lower-cased paths of the record whose winner differs between the two priority rules. */
  contested?: string[];
  [key: string]: unknown;
}

export type Verdict = "equal" | "expected-D-PRIORITY" | "unexpected" | "missing-in-rust" | "extra-in-rust";

export interface Comparison {
  id: string;
  verdict: Verdict;
  detail?: string;
}

const sameResolution = (first?: Resolution, second?: Resolution) =>
  first?.packPath === second?.packPath && first?.fileName === second?.fileName;

const closeEnough = (first: number, second: number) =>
  first === second || Math.abs(first - second) <= 1e-12 * Math.max(Math.abs(first), Math.abs(second), 1);

/** Skeleton records carry exact names and parents plus per-component float sums, compared at 1e-12 relative. */
const sameSkeleton = (ts: DumpRecord, rust: DumpRecord): boolean => {
  const first = ts.floatSums as number[] | undefined;
  const second = rust.floatSums as number[] | undefined;
  return (
    !!first &&
    !!second &&
    ts.structureSha256 === rust.structureSha256 &&
    ts.boneCount === rust.boneCount &&
    first.length === second.length &&
    first.every((value, index) => closeEnough(value, second[index]))
  );
};

/** Compares one record of the oracle with the same record of a Rust dump. */
export const compareRecord = (ts: DumpRecord, rust: DumpRecord | undefined): Comparison => {
  if (!rust) return { id: ts.id, verdict: "missing-in-rust" };
  if (ts.kind === "resolve") {
    const record = ts as unknown as ResolveRecord;
    const rustRecord = rust as unknown as ResolveRecord;
    const winners = recomputeWinners(record);
    // The oracle must agree with its own recomputation, else the candidate list is not trustworthy.
    if (!sameResolution(winners.ts, record.result)) {
      return { id: ts.id, verdict: "unexpected", detail: "the oracle's winner does not follow today's rule" };
    }
    if (sameResolution(rustRecord.result, winners.rust)) {
      const expectedText = winners.rust ? record.candidateTextSha256?.[winners.rust.packPath] : undefined;
      if (expectedText !== undefined && rustRecord.textSha256 !== expectedText) {
        return { id: ts.id, verdict: "unexpected", detail: "the right pack was chosen but its text differs" };
      }
      return { id: ts.id, verdict: sameResolution(winners.ts, winners.rust) ? "equal" : "expected-D-PRIORITY" };
    }
    return {
      id: ts.id,
      verdict: "unexpected",
      detail: `Rust answered ${rustRecord.result?.packPath ?? "nothing"}, the rule gives ${winners.rust?.packPath ?? "nothing"}`,
    };
  }
  if (ts.sha256 === rust.sha256) return { id: ts.id, verdict: "equal" };
  if (ts.kind === "skeleton" && sameSkeleton(ts, rust)) return { id: ts.id, verdict: "equal", detail: "within 1e-12" };
  if (ts.contested && ts.contested.length > 0) {
    return { id: ts.id, verdict: "expected-D-PRIORITY", detail: `${ts.contested.length} contested file(s)` };
  }
  return { id: ts.id, verdict: "unexpected", detail: "sha256 differs and nothing in the record is contested" };
};

export interface DumpComparison {
  counts: Record<Verdict, number>;
  comparisons: Comparison[];
  /** Everything that is not `equal` and not `expected-D-PRIORITY`. */
  failures: Comparison[];
}

export const compareDumps = (tsRecords: readonly DumpRecord[], rustRecords: readonly DumpRecord[]): DumpComparison => {
  const rustById = new Map(rustRecords.map((record) => [record.id, record]));
  const tsIds = new Set(tsRecords.map((record) => record.id));
  const comparisons = tsRecords.map((record) => compareRecord(record, rustById.get(record.id)));
  for (const record of rustRecords) {
    if (!tsIds.has(record.id)) comparisons.push({ id: record.id, verdict: "extra-in-rust" });
  }
  const counts: Record<Verdict, number> = {
    equal: 0,
    "expected-D-PRIORITY": 0,
    unexpected: 0,
    "missing-in-rust": 0,
    "extra-in-rust": 0,
  };
  for (const comparison of comparisons) counts[comparison.verdict] += 1;
  const failures = comparisons.filter(
    (comparison) => comparison.verdict !== "equal" && comparison.verdict !== "expected-D-PRIORITY",
  );
  return { counts, comparisons, failures };
};

/** Parses a dump file (JSON lines). */
export const parseJsonLines = (content: string): DumpRecord[] =>
  content
    .split("\n")
    .filter((line) => line.trim().length > 0)
    .map((line) => JSON.parse(line) as DumpRecord);
