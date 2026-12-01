// Frozen results of the retired TypeScript compat check (S1b-3b): helpers shared by the golden tests. The goldens
// live in test/fixtures/compatNativeGolden.json and test/fixtures/xmlCheckNativeGolden.json.
import * as crypto from "node:crypto";

export const COMPAT_SECTIONS = [
  "packFileCollisions",
  "packTableCollisions",
  "uniqueIdsCollisions",
  "scriptListenerCollisions",
  "packFileAnalysisErrors",
  "missingFileRefs",
  "missingTableReferences",
] as const;

/** Number of leaf list items of a section (arrays count their length, records sum their values). */
export const countItems = (value: unknown): number => {
  if (Array.isArray(value)) return value.length;
  if (value && typeof value === "object") {
    return Object.values(value).reduce((sum: number, v) => sum + countItems(v), 0);
  }
  return 0;
};

export const sha256 = (text: string) => crypto.createHash("sha256").update(text).digest("hex");

/** Per-section item counts and sha256 of the section's JSON text (key order and array order included). */
export const digestCompat = (result: object) => {
  const sections = result as Record<string, unknown>;
  const counts: Record<string, number> = {};
  const hashes: Record<string, string> = {};
  for (const name of COMPAT_SECTIONS) {
    counts[name] = countItems(sections[name]);
    hashes[name] = sha256(JSON.stringify(sections[name]));
  }
  return { counts, hashes };
};

/** sha256 (first 16 hex digits) of every block of `size` results, so a mismatch names the block it is in. */
export const blockHashes = (results: unknown[], size: number): string[] => {
  const out: string[] = [];
  for (let i = 0; i < results.length; i += size)
    out.push(sha256(JSON.stringify(results.slice(i, i + size))).slice(0, 16));
  return out;
};

/** Counts of the three verdicts of an XML check result list. */
export const verdictCounts = (results: { values?: unknown; error?: unknown }[]) => ({
  values: results.filter((r) => r.values).length,
  error: results.filter((r) => r.error).length,
  none: results.filter((r) => !r.values && !r.error).length,
});
