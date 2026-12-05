import { sha256Hex } from "./bytes";
import type { DecodeObservation, HelperObservation, ParityError, ParityPlan, PlannerObservation } from "./types";

const escapeRegExp = (value: string) => value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Replaces the temp root (any spelling, any case) with `<TMP>`, and the separator that follows it with `/`. */
export const createPathNormalizer = (variants: string[]) => {
  const patterns = variants
    .flatMap((variant) => [variant, variant.replace(/\\/g, "/")])
    .sort((a, b) => b.length - a.length)
    .map((variant) => new RegExp(`${escapeRegExp(variant)}(?:[\\\\/])?`, "gi"));
  const text = (value: string): string =>
    patterns.reduce((current, pattern) => current.replace(pattern, "<TMP>/"), value);
  const deep = <T>(value: T): T => {
    if (typeof value === "string") return text(value) as T;
    if (Array.isArray(value)) return value.map(deep) as T;
    if (value && typeof value === "object") {
      return Object.fromEntries(
        Object.entries(value as Record<string, unknown>).map(([key, item]) => [key, deep(item)]),
      ) as T;
    }
    return value;
  };
  return { text, deep };
};

/**
 * D-NP-ENGINE-TEXT, the only normalization of codec text: inside `failed to decode packed payload <path>:<name> within
 * <max> bytes: <up to 6 messages joined "; ">` every message that does not come from `planner.ts` itself (a Node zlib
 * inflate error, a zstd library error, a Node `RangeError` text) becomes `<engine-text>`. Patterns kept exactly:
 */
export const STRUCTURAL_DECODE_MESSAGES: RegExp[] = [
  /^declared size \d+ exceeds \d+$/,
  /^decoded size \d+ disagrees with declared size \d+$/,
  /^Zstandard frame omits its content size; refusing an unbounded decode$/,
  /^truncated Zstandard frame header$/,
  /^truncated Zstandard frame content-size field$/,
  /^Zstandard frame content size exceeds the safe integer range$/,
  /^truncated LZ4 frame header$/,
  /^unsupported or invalid LZ4 frame descriptor$/,
  /^invalid LZ4 maximum block size$/,
  /^truncated LZ4 content size$/,
  /^LZ4 content size exceeds the decoded output limit$/,
  /^truncated LZ4 dictionary ID$/,
  /^LZ4 dictionary frames are not supported$/,
  /^truncated LZ4 header checksum$/,
  /^LZ4 header checksum mismatch$/,
  /^LZ4 frame exceeds the \d+-byte output limit$/,
  /^truncated LZ4 block header$/,
  /^invalid or truncated LZ4 block$/,
  /^truncated LZ4 block checksum$/,
  /^LZ4 block checksum mismatch$/,
  /^truncated LZ4 content checksum$/,
  /^LZ4 content checksum mismatch$/,
  /^LZ4 decoded \d+ bytes, expected \d+$/,
  /^truncated LZ4 literal length$/,
  /^LZ4 literals exceed the encoded input or output limit$/,
  /^truncated LZ4 match offset$/,
  /^invalid LZ4 match offset$/,
  /^truncated LZ4 match length$/,
  /^LZ4 match exceeds the decoded output limit$/,
  /^LZ4 block has trailing bytes$/,
  /^decoded size exceeds \d+$/,
];

/**
 * D-NP-ENGINE-TEXT, OS errors: a Node fs error text (`ENOENT: no such file or directory, open '<path>'`) is compared as
 * its error code plus the path(s): `ENOENT <path>`, `EBUSY <from> -> <to>`. An error without a path (`EISDIR: illegal
 * operation on a directory, read`) is compared as the code alone. Both the golden and the Rust result go through this.
 */
export const OS_ERROR_PATTERN = /\b(E[A-Z0-9]{3,}): [^,\n']*, [a-z]+(?: '([^']*)')?(?: -> '([^']*)')?/g;
export const normalizeOsErrorText = (message: string): string =>
  message.replace(
    OS_ERROR_PATTERN,
    (_whole, code: string, first?: string, second?: string) =>
      `${code}${first ? ` ${first}` : ""}${second ? ` -> ${second}` : ""}`,
  );

export const ENGINE_TEXT = "<engine-text>";
const DECODE_FAILURE = /(failed to decode packed payload .*? within \d+ bytes: )([\s\S]*)$/;

export const normalizeEngineText = (message: string): string =>
  normalizeOsErrorText(message).replace(DECODE_FAILURE, (_whole, prefix: string, tail: string) => {
    const protectedTail = tail.replace("content size; refusing", "content size;\u0000refusing");
    const segments = protectedTail === "" ? [] : protectedTail.split("; ");
    const mapped = segments.map((segment) => {
      const restored = segment.replace("\u0000", " ");
      return STRUCTURAL_DECODE_MESSAGES.some((pattern) => pattern.test(restored)) ? restored : ENGINE_TEXT;
    });
    return `${prefix}${mapped.join("; ")}`;
  });

export const normalizeError = (error: ParityError): ParityError => ({
  ...error,
  message: normalizeEngineText(error.message),
});

/** The comparison form of an observation: engine text normalized (both sides go through this when Rust is compared). */
export const relaxPlanner = (observation: PlannerObservation): PlannerObservation => ({
  ...observation,
  error: observation.error ? normalizeError(observation.error) : undefined,
});

export const relaxDecode = (observation: DecodeObservation): DecodeObservation => ({
  ...observation,
  error: observation.error
    ? { ...observation.error, message: normalizeEngineText(observation.error.message) }
    : undefined,
});

export const blockBytesSummary = (bytesBase64: string) => {
  const bytes = Buffer.from(bytesBase64, "base64");
  return { size: bytes.length, sha256: sha256Hex(bytes) };
};

export const planKey = (plan: ParityPlan | undefined) => JSON.stringify(plan);

const relaxDeep = (value: unknown): unknown => {
  if (typeof value === "string") return normalizeEngineText(value);
  if (Array.isArray(value)) return value.map(relaxDeep);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>).map(([key, item]) => [key, relaxDeep(item)]),
    );
  }
  return value;
};
export const relaxHelper = (observation: HelperObservation): HelperObservation => ({
  ...observation,
  result: relaxDeep(observation.result),
});
