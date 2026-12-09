import { createHash } from "node:crypto";
import * as nodePath from "node:path";

export const FEATURE_MOD_SEGMENTS_STORE_VERSION = 1;

export interface FeatureModSegmentIdentity {
  size: number;
  mtimeMs: number;
}

export interface FeatureModSegmentIndexEntry extends FeatureModSegmentIdentity {
  /** Original pack spelling for consumers that must map paths across platforms. */
  sourcePackPath: string;
  /** Normalized lower-case absolute path used as the lookup key and payload filename input. */
  packPath: string;
  lastUsedMs: number;
}

export interface FeatureModSegmentsIndex {
  version: typeof FEATURE_MOD_SEGMENTS_STORE_VERSION;
  dataVersion: number;
  entries: Record<string, FeatureModSegmentIndexEntry>;
}

export interface FeatureModSegmentPayload<T = unknown> extends FeatureModSegmentIdentity {
  version: typeof FEATURE_MOD_SEGMENTS_STORE_VERSION;
  dataVersion: number;
  packPath: string;
  sourcePackPath: string;
  segment: T;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  value !== null && typeof value === "object" && !Array.isArray(value);

const isFiniteNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

/** Normalized pack keys are absolute and lower-cased on every platform. */
export const normalizeFeatureModSegmentPackPath = (packPath: string): string =>
  nodePath.resolve(packPath).toLowerCase();

const isNormalizedAbsolutePath = (value: unknown): value is string =>
  typeof value === "string" &&
  value.length > 0 &&
  value === value.toLowerCase() &&
  (nodePath.isAbsolute(value) || nodePath.win32.isAbsolute(value));

const hashPackKey = (normalizedPackPath: string): string =>
  createHash("sha256").update(normalizedPackPath).digest("hex");

export const getFeatureModSegmentsDirectory = (userDataPath: string, feature: string): string =>
  nodePath.join(nodePath.resolve(userDataPath), feature, "mods");

export const getFeatureModSegmentsIndexPath = (userDataPath: string, feature: string): string =>
  nodePath.join(getFeatureModSegmentsDirectory(userDataPath, feature), "index.bin");

/** Computes a payload path from the stored normalized key without resolving it on this host. */
export const getFeatureModSegmentPayloadPathForKey = (
  userDataPath: string,
  feature: string,
  normalizedPackPath: string,
): string =>
  nodePath.join(getFeatureModSegmentsDirectory(userDataPath, feature), `${hashPackKey(normalizedPackPath)}.bin`);

export const getFeatureModSegmentPayloadPath = (userDataPath: string, feature: string, packPath: string): string =>
  getFeatureModSegmentPayloadPathForKey(userDataPath, feature, normalizeFeatureModSegmentPackPath(packPath));

/** Parses the small metadata index and drops malformed rows independently. */
export const parseFeatureModSegmentsIndex = (
  value: unknown,
  dataVersion: number,
): FeatureModSegmentsIndex | undefined => {
  if (
    !isRecord(value) ||
    value.version !== FEATURE_MOD_SEGMENTS_STORE_VERSION ||
    value.dataVersion !== dataVersion ||
    !isRecord(value.entries)
  ) {
    return undefined;
  }

  const entries: Record<string, FeatureModSegmentIndexEntry> = {};
  for (const [key, candidate] of Object.entries(value.entries)) {
    if (
      !isNormalizedAbsolutePath(key) ||
      !isRecord(candidate) ||
      candidate.packPath !== key ||
      (candidate.sourcePackPath !== undefined && typeof candidate.sourcePackPath !== "string") ||
      !isFiniteNumber(candidate.size) ||
      !isFiniteNumber(candidate.mtimeMs) ||
      !isFiniteNumber(candidate.lastUsedMs)
    ) {
      continue;
    }
    entries[key] = {
      packPath: key,
      sourcePackPath: (candidate.sourcePackPath as string | undefined) ?? key,
      size: candidate.size,
      mtimeMs: candidate.mtimeMs,
      lastUsedMs: candidate.lastUsedMs,
    };
  }
  return { version: FEATURE_MOD_SEGMENTS_STORE_VERSION, dataVersion, entries };
};

export const isFeatureModSegmentPayload = (
  value: unknown,
  indexEntry: FeatureModSegmentIndexEntry,
  dataVersion: number,
): value is FeatureModSegmentPayload =>
  isRecord(value) &&
  value.version === FEATURE_MOD_SEGMENTS_STORE_VERSION &&
  value.dataVersion === dataVersion &&
  value.packPath === indexEntry.packPath &&
  value.sourcePackPath === indexEntry.sourcePackPath &&
  value.size === indexEntry.size &&
  value.mtimeMs === indexEntry.mtimeMs &&
  isRecord(value.segment);
