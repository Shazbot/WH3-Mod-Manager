import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { decoderFixtures } from "./generators/decoder";
import { plannerFixtures } from "./generators/planner";
import { protocolFixtures } from "./generators/protocol";
import { templateFixtures } from "./generators/templates";
import type { DecodeObservation, HelperObservation, ParityInput, PlannerObservation } from "./types";

export const FIXTURE_ROOT = path.resolve(
  path.dirname(fileURLToPath(import.meta.url)),
  "../../fixtures/nativePatchParity",
);
const MANIFEST_PATH = path.join(FIXTURE_ROOT, "manifest.json");

export const isWritingGoldens = (): boolean => process.env.WHMM_WRITE_NATIVE_PATCH_GOLDENS === "1";

export interface NativePatchGolden {
  /** Always today's TS result. */
  engine: "ts";
  observation: PlannerObservation | DecodeObservation | HelperObservation;
  /** What Rust is expected to produce for fixtures that record an accepted difference (`expect-different`). */
  rustExpected?: Record<string, unknown>;
}

const sha256 = (data: Uint8Array | string) => createHash("sha256").update(data).digest("hex");
const json = (value: unknown) => `${JSON.stringify(value, null, 2)}\n`;

export const buildAllFixtures = (): ParityInput[] => {
  const fixtures: ParityInput[] = [
    ...plannerFixtures(),
    ...decoderFixtures(),
    ...protocolFixtures(),
    ...templateFixtures(),
  ];
  const names = new Set<string>();
  for (const fixture of fixtures) {
    if (names.has(fixture.name)) throw new Error(`duplicate fixture name ${fixture.name}`);
    names.add(fixture.name);
  }
  return fixtures;
};

export const fixtureFiles = (fixture: ParityInput, golden?: NativePatchGolden): Record<string, Buffer> => {
  const files: Record<string, Buffer> = { [`${fixture.name}/input.json`]: Buffer.from(json(fixture)) };
  if (golden) files[`${fixture.name}/golden.json`] = Buffer.from(json(golden));
  return files;
};

export const manifestOf = (files: Record<string, Buffer>): Record<string, string> =>
  Object.fromEntries(
    Object.keys(files)
      .sort()
      .map((key) => [key, sha256(files[key])]),
  );

/** Replaces the fixture folder with `files` plus the manifest. Only used with `WHMM_WRITE_NATIVE_PATCH_GOLDENS=1`. */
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

/** Adds or replaces only these files and recomputes the manifest from the folder (`WHMM_WRITE_NATIVE_PATCH_GOLDENS_ONLY`). */
export const writeFixtureFiles = (files: Record<string, Buffer>): void => {
  for (const [relative, buffer] of Object.entries(files)) {
    const target = path.join(FIXTURE_ROOT, ...relative.split("/"));
    mkdirSync(path.dirname(target), { recursive: true });
    writeFileSync(target, buffer);
  }
  const hashes = hashFixtureFolder();
  const sorted = Object.fromEntries(
    Object.keys(hashes)
      .sort()
      .map((key) => [key, hashes[key]]),
  );
  writeFileSync(MANIFEST_PATH, json({ algorithm: "sha256", files: sorted }));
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

export const readManifest = (): { algorithm: string; files: Record<string, string> } | undefined => {
  try {
    return JSON.parse(readFileSync(MANIFEST_PATH, "utf8"));
  } catch {
    return undefined;
  }
};

/** SHA-256 of every file under the fixture folder (except the manifest). */
export const hashFixtureFolder = (): Record<string, string> => {
  const hashes: Record<string, string> = {};
  for (const name of listFixtureNames()) {
    for (const file of readdirSync(path.join(FIXTURE_ROOT, name)).sort()) {
      hashes[`${name}/${file}`] = sha256(readFileSync(path.join(FIXTURE_ROOT, name, file)));
    }
  }
  return hashes;
};

export const readFixtureFromDisk = (name: string): { input: ParityInput; golden?: NativePatchGolden } => {
  const read = (file: string) => {
    try {
      return JSON.parse(readFileSync(path.join(FIXTURE_ROOT, name, file), "utf8"));
    } catch {
      return undefined;
    }
  };
  return { input: read("input.json"), golden: read("golden.json") };
};
