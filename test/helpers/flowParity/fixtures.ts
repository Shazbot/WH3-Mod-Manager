import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import {
  ANY_VALUE,
  type FlowEngineName,
  type FlowParityFixture,
  type FlowParityInput,
  type EngineTextSpot,
  type FlowParityObservation,
  type ObservationEdit,
} from "./types";

export const FIXTURE_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../fixtures/flowParity");
const MANIFEST_PATH = path.join(FIXTURE_ROOT, "manifest.json");

export const isWritingGoldens = (): boolean => process.env.WHMM_WRITE_FLOW_GOLDENS === "1";

export interface FlowGolden {
  /** The engine the observation came from: always today's TS engine. */
  engine: FlowEngineName;
  observation: FlowParityObservation;
  /** What Rust is expected to produce, for fixtures with `rustExpected` (accepted differences that differ). */
  rustObservation?: FlowParityObservation;
}

const sha256 = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex");
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;

/** The files one fixture consists of, by path relative to `FIXTURE_ROOT`. */
export const fixtureFiles = (fixture: FlowParityFixture, golden?: FlowGolden): Record<string, Buffer> => {
  const files: Record<string, Buffer> = {
    [`${fixture.name}/graph.json`]: Buffer.from(json(fixture.input)),
  };
  for (const [relative, buffer] of Object.entries(fixture.files)) files[`${fixture.name}/${relative}`] = buffer;
  if (golden) files[`${fixture.name}/golden.json`] = Buffer.from(json(golden));
  return files;
};

export const manifestOf = (files: Record<string, Buffer>): Record<string, string> =>
  Object.fromEntries(
    Object.keys(files)
      .sort()
      .map((key) => [key, sha256(files[key])]),
  );

/** Replaces the fixture folder with `files` plus the manifest. Only used with `WHMM_WRITE_FLOW_GOLDENS=1`. */
export const writeFixtureFolder = (files: Record<string, Buffer>): void => {
  rmSync(FIXTURE_ROOT, { recursive: true, force: true });
  mkdirSync(FIXTURE_ROOT, { recursive: true });
  for (const [relative, buffer] of Object.entries(files)) {
    const target = path.join(FIXTURE_ROOT, ...relative.split("/"));
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, buffer);
  }
  writeFileSync(MANIFEST_PATH, json({ algorithm: "sha256", files: manifestOf(files) }));
};

const listFilesRecursive = (directory: string, prefix = ""): string[] =>
  readdirSync(directory, { withFileTypes: true }).flatMap((entry) =>
    entry.isDirectory()
      ? listFilesRecursive(path.join(directory, entry.name), `${prefix}${entry.name}/`)
      : [`${prefix}${entry.name}`],
  );

export const readManifest = (): Record<string, string> | undefined => {
  try {
    return (JSON.parse(readFileSync(MANIFEST_PATH, "utf8")) as { files: Record<string, string> }).files;
  } catch {
    return undefined;
  }
};

/** Hashes of every file on disk under the fixture folder (the manifest itself excluded). */
export const hashFixtureFolder = (): Record<string, string> => {
  const hashes: Record<string, string> = {};
  try {
    for (const relative of listFilesRecursive(FIXTURE_ROOT).sort()) {
      if (relative === "manifest.json") continue;
      hashes[relative] = sha256(readFileSync(path.join(FIXTURE_ROOT, ...relative.split("/"))));
    }
  } catch {
    // No folder yet.
  }
  return hashes;
};

export interface DiskFixture {
  fixture: FlowParityFixture;
  golden: FlowGolden | undefined;
}

/** Loads a fixture the way the parity test runs it: graph JSON, input packs and golden, all from disk. */
export const readFixtureFromDisk = (name: string): DiskFixture => {
  const directory = path.join(FIXTURE_ROOT, name);
  const input = JSON.parse(readFileSync(path.join(directory, "graph.json"), "utf8")) as FlowParityInput;
  const files: Record<string, Buffer> = {};
  for (const relative of listFilesRecursive(directory)) {
    if (relative === "graph.json" || relative === "golden.json") continue;
    files[relative] = readFileSync(path.join(directory, ...relative.split("/")));
  }
  let golden: FlowGolden | undefined;
  try {
    golden = JSON.parse(readFileSync(path.join(directory, "golden.json"), "utf8")) as FlowGolden;
  } catch {
    golden = undefined;
  }
  return { fixture: { name, input, files }, golden };
};

export const listFixtureNames = (): string[] => {
  try {
    return readdirSync(FIXTURE_ROOT, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name)
      .sort();
  } catch {
    return [];
  }
};

const applyEdit = (root: any, edit: ObservationEdit): void => {
  const keys = edit.path.split("/");
  let target = root;
  for (const key of keys.slice(0, edit.op === "deleteWhere" ? keys.length : -1)) {
    if (target === undefined) throw new Error(`rustExpected edit path ${edit.path} does not exist`);
    target = target[key];
  }
  if (edit.op === "set") {
    target[keys[keys.length - 1]] = structuredClone(edit.value);
  } else if (edit.op === "delete") {
    delete target[keys[keys.length - 1]];
  } else {
    const entries = target as Array<Record<string, unknown>>;
    for (let index = entries.length - 1; index >= 0; index--) {
      if (Object.entries(edit.where).every(([key, value]) => entries[index][key] === value)) entries.splice(index, 1);
    }
  }
};

/**
 * The observation a Rust run is expected to produce for a fixture with `rustExpected`: the TS observation of the
 * equivalent fixture (or its own), with the edits applied. Computed when the goldens are written.
 */
export const buildRustObservation = (
  fixture: FlowParityFixture,
  observations: ReadonlyMap<string, FlowParityObservation>,
): FlowParityObservation | undefined => {
  const expectation = fixture.input.rustExpected;
  if (!expectation) return undefined;
  const start = observations.get(expectation.equivalentFixture ?? fixture.name);
  if (!start) throw new Error(`No observation for ${expectation.equivalentFixture ?? fixture.name}`);
  const copy = structuredClone(start);
  for (const edit of expectation.edits ?? []) applyEdit(copy, edit);
  return copy;
};

/** Matcher string for an engine text spot: starts with `prefix`, and is non-empty. */
export const engineTextMatcher = (prefix: string): string => `<text-prefix:${prefix}>`;

/** Replaces the engine-worded texts of an expected observation by matchers (D-ENGINE-TEXT). */
export const relaxEngineText = (
  observation: FlowParityObservation,
  spots: readonly EngineTextSpot[] | undefined,
): FlowParityObservation => {
  const copy = structuredClone(observation) as any;
  for (const spot of spots ?? []) {
    const keys = spot.path.split("/");
    let target = copy;
    for (const key of keys.slice(0, -1)) target = target?.[key];
    const last = keys[keys.length - 1];
    if (target === undefined || typeof target[last] !== "string") {
      throw new Error(`engineText spot ${spot.path} does not point at a text`);
    }
    if (!target[last].startsWith(spot.prefix))
      throw new Error(`engineText spot ${spot.path} does not start with its prefix`);
    target[last] = engineTextMatcher(spot.prefix);
  }
  return copy;
};

/** Deep equality where an expected `"<any>"` accepts any value that is present. Returns the first mismatch path. */
export const findMismatch = (actual: unknown, expected: unknown, at = "$"): string | undefined => {
  if (expected === ANY_VALUE) return actual === undefined ? at : undefined;
  if (typeof expected === "string" && expected.startsWith("<text-prefix:") && expected.endsWith(">")) {
    const prefix = expected.slice("<text-prefix:".length, -1);
    return typeof actual === "string" && actual.length > 0 && actual.startsWith(prefix) ? undefined : at;
  }
  if (Array.isArray(expected)) {
    if (!Array.isArray(actual) || actual.length !== expected.length) return at;
    for (let index = 0; index < expected.length; index++) {
      const mismatch = findMismatch(actual[index], expected[index], `${at}[${index}]`);
      if (mismatch) return mismatch;
    }
    return undefined;
  }
  if (expected && typeof expected === "object") {
    if (!actual || typeof actual !== "object" || Array.isArray(actual)) return at;
    const keys = new Set([...Object.keys(expected), ...Object.keys(actual)]);
    for (const key of keys) {
      const mismatch = findMismatch(
        (actual as Record<string, unknown>)[key],
        (expected as Record<string, unknown>)[key],
        `${at}.${key}`,
      );
      if (mismatch) return mismatch;
    }
    return undefined;
  }
  return Object.is(actual, expected) ? undefined : at;
};
