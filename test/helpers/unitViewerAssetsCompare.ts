// The comparer of the S18 real-data parity runs. S18-0 dumps today's TypeScript behaviour of the `whmm://unit-asset`
// protocol, the details icons and the prewarm (the oracle); S18-3 dumps the Rust path with the same harness and compares
// the two with `compareAssetDumps`. A dump is a list of JSON records (`id`, `kind`, ...); the harnesses that wrote them
// were removed with the TypeScript backend. The decisions that change an answer (plan 14):
//   D-PRIORITY        the first sorted mod wins. TypeScript already does, so the oracle matches the rule; the harness
//                     recomputes the winner of every path from the pack list (`uvWinner`, stored as `model` with the
//                     payload hash), and a record whose served bytes differ from `model.sha256` is a violation, never
//                     "expected".
//   D-UNREADABLE      a pack with a damaged index is skipped. An oracle record that failed (status 500, or
//                     `success:false`) with an error naming one of `options.unreadable` may differ.
//   D-RESOLVED-ORDER  a prewarm's `resolved` is compared as a set (`resolvedSorted`).
//   D-PNG             the bytes of a PNG made from a DDS are not compared, the decoded RGBA (`rgbaSha256`, `width`,
//                     `height`) is.
import { normalizePackFilePath, normalizePackFilePathKey } from "../../src/utility/packFilePathUtils";

/** The spellings the lookup tries, in order (the retired TypeScript `getUnitViewerAssetCandidates`, now in Rust). */
const getUnitViewerAssetCandidates = (normalizedPath: string) => {
  const withoutExtension = normalizedPath.replace(/\.(png|webp|jpe?g)$/i, "");
  return Array.from(
    new Set([normalizedPath, `${withoutExtension}.png`, `${withoutExtension}.webp`, `${withoutExtension}.jpg`]),
  );
};

/** One pack of a session, highest priority first when passed to `uvWinner`. */
export interface ModelPack {
  packPath: string;
  isMod: boolean;
  /** The file name as stored, for an exact or case-insensitive match. */
  find: (target: string) => string | undefined;
}

export interface Resolution {
  packPath: string;
  fileName: string;
}

/** What the session's lookup resolves a requested path to: the first pack holding any candidate, the first candidate in it. */
export const uvWinner = (order: readonly ModelPack[], requested: string): Resolution | undefined => {
  const normalized = normalizePackFilePath(requested).toLowerCase();
  const candidates = getUnitViewerAssetCandidates(normalized);
  for (const pack of order)
    for (const candidate of candidates) {
      const fileName = pack.find(candidate);
      if (fileName !== undefined) return { packPath: pack.packPath, fileName };
    }
  return undefined;
};

/** A `find` over stored names: the exact spelling first, else the first name equal case-insensitively. */
export const makeFind = (names: readonly string[]) => {
  const exact = new Set(names);
  const byKey = new Map<string, string>();
  for (const name of names) {
    const key = normalizePackFilePathKey(name);
    if (!byKey.has(key)) byKey.set(key, name);
  }
  return (target: string) => (exact.has(target) ? target : byKey.get(normalizePackFilePathKey(target)));
};

export type DumpRecord = { id: string; kind: string } & Record<string, any>;

export interface CompareOptions {
  /** Pack files (names or paths) whose index is damaged; an oracle error naming one is a D-UNREADABLE difference. */
  unreadable?: string[];
  /** The session's pack list, highest priority first: when given, every `model` is recomputed and must agree. */
  packs?: readonly ModelPack[];
}

export interface Difference {
  id: string;
  decision: string;
  detail?: string;
}

export interface CompareResult {
  ok: boolean;
  compared: number;
  identical: number;
  /** Differences the decisions allow, and the information-only ones (D-PNG, D-RESOLVED-ORDER). */
  expected: Difference[];
  /** Same id, different answer, no decision covers it (includes D-PRIORITY violations). */
  unexpected: Array<{ id: string; oracle: unknown; actual: unknown; reason?: string }>;
  missing: string[];
  extra: string[];
}

const INFORMATION_ONLY = ["sha256", "info", "logged", "pngSha256", "pngBytes", "timings", "resolvedOrderSha"];
const comparable = (record: DumpRecord): Record<string, unknown> => {
  const out: Record<string, unknown> = { ...record };
  for (const key of INFORMATION_ONLY) delete out[key];
  if (record.kind === "prewarm") delete out.resolved;
  return out;
};
const same = (first: unknown, second: unknown) => JSON.stringify(sortKeys(first)) === JSON.stringify(sortKeys(second));
const sortKeys = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(sortKeys);
  if (value && typeof value === "object")
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .filter(([, item]) => item !== undefined)
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([key, item]) => [key, sortKeys(item)]),
    );
  return value;
};

const failed = (record: DumpRecord) => record.status === 500 || record.success === false;
const errorText = (record: DumpRecord) => `${record.error ?? ""} ${record.logged ?? ""}`;

/** `undefined` when the record follows D-PRIORITY (or has no model), else why it does not. */
const priorityViolation = (record: DumpRecord, packs?: readonly ModelPack[]): string | undefined => {
  const model = record.model as { pack?: string; file?: string; sha256?: string } | undefined;
  if (packs && typeof record.path === "string") {
    const winner = uvWinner(packs, record.path);
    const basename = winner ? winner.packPath.split(/[\\/]/).pop() : undefined;
    if (winner ? model?.pack !== basename || model?.file !== winner.fileName : model != null)
      return `model ${JSON.stringify(model)} differs from the winner ${JSON.stringify(winner)} recomputed from the pack list`;
  }
  if (!model?.sha256 || record.status !== 200 || record.rawSha256 === undefined) return undefined;
  return record.rawSha256 === model.sha256
    ? undefined
    : `served ${record.rawSha256} but the first sorted mod's file hashes to ${model.sha256}`;
};

export const compareAssetDumps = (
  oracle: readonly DumpRecord[],
  actual: readonly DumpRecord[],
  options: CompareOptions = {},
): CompareResult => {
  const oracleById = new Map(oracle.map((record) => [record.id, record]));
  const actualById = new Map(actual.map((record) => [record.id, record]));
  const result: CompareResult = {
    ok: false,
    compared: 0,
    identical: 0,
    expected: [],
    unexpected: [],
    missing: [],
    extra: [],
  };
  for (const [id, expectedRecord] of oracleById) {
    const got = actualById.get(id);
    if (!got) {
      result.missing.push(id);
      continue;
    }
    result.compared += 1;
    const violation = priorityViolation(got, options.packs);
    if (violation) {
      result.unexpected.push({
        id,
        oracle: comparable(expectedRecord),
        actual: comparable(got),
        reason: `D-PRIORITY: ${violation}`,
      });
      continue;
    }
    const a = comparable(expectedRecord);
    const b = comparable(got);
    if (same(a, b)) {
      result.identical += 1;
      if (expectedRecord.kind === "prewarm" && !same(expectedRecord.resolved, got.resolved))
        result.expected.push({ id, decision: "D-RESOLVED-ORDER" });
      else if (expectedRecord.pngSha256 !== got.pngSha256 && expectedRecord.rgbaSha256 !== undefined)
        result.expected.push({ id, decision: "D-PNG", detail: "PNG bytes differ, decoded RGBA equal" });
      continue;
    }
    const unreadable = options.unreadable ?? [];
    if (failed(expectedRecord) && unreadable.some((name) => errorText(expectedRecord).includes(name)) && !failed(got)) {
      result.expected.push({ id, decision: "D-UNREADABLE" });
      continue;
    }
    result.unexpected.push({ id, oracle: a, actual: b });
  }
  for (const id of actualById.keys()) if (!oracleById.has(id)) result.extra.push(id);
  result.ok = result.unexpected.length === 0 && result.missing.length === 0 && result.extra.length === 0;
  return result;
};
