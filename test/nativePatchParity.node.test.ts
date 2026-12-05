import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { acceptedDifferenceIds, acceptedDifferences } from "./helpers/nativePatchParity/acceptedDifferences";
import { INDIRECT_FUNCTIONS, NOT_COVERED, REQUIRED_TAGS } from "./helpers/nativePatchParity/coverage";
import { RustEngineMarkerError, runNativePatchDecode, runNativePatchPlanner } from "./helpers/nativePatchParity/engine";
import {
  buildAllFixtures,
  fixtureFiles,
  hashFixtureFolder,
  isWritingGoldens,
  listFixtureNames,
  manifestOf,
  readFixtureFromDisk,
  readManifest,
  writeFixtureFolder,
  type NativePatchGolden,
} from "./helpers/nativePatchParity/fixtures";
import { rustExpectedFor } from "./helpers/nativePatchParity/rustExpected";
import { relaxDecode, relaxPlanner } from "./helpers/nativePatchParity/normalize";
import type { DecodeInput, ParityInput, PlannerInput } from "./helpers/nativePatchParity/types";

const isAddonOn = () => getNativeMode() !== "off" && getNativeBinding() !== undefined;
const repo = (...parts: string[]) => path.join(__dirname, "..", ...parts);
const sha256 = (text: string) => createHash("sha256").update(text).digest("hex");

const run = (input: ParityInput, engine: "ts" | "rust") =>
  input.kind === "planner" ? runNativePatchPlanner(engine, input) : runNativePatchDecode(engine, input);

/**
 * Fixtures the Rust engine does not cover yet (S8-1 shrinks this to nothing). With the addon on, a covered fixture must
 * pass with a result that carries `engine: "rust"`; a listed fixture must fail with the "not available" error, so a
 * fixture that silently ran on TS (or on nothing) cannot pass either way.
 */
const RUST_COVERED_PLANNER_FIXTURES: readonly string[] = [];
const RUST_COVERED_DECODER_FIXTURES: readonly string[] = [];

const fixtureNames = listFixtureNames();

describe.skipIf(!isWritingGoldens())("native patch parity: writing goldens (WHMM_WRITE_NATIVE_PATCH_GOLDENS=1)", () => {
  it("regenerates every fixture file, golden and the manifest", async () => {
    expect(isAddonOn(), "regenerate with the Rust addon on (zstd fixtures need it)").toBe(true);
    const fixtures = buildAllFixtures();
    const files: Record<string, Buffer> = {};
    for (const fixture of fixtures) {
      const observation = await run(fixture, "ts");
      const golden: NativePatchGolden = { engine: "ts", observation };
      const expected = rustExpectedFor(fixture, observation);
      if (expected) golden.rustExpected = expected;
      Object.assign(files, fixtureFiles(fixture, golden));
    }
    writeFixtureFolder(files);
    expect(Object.keys(files).length).toBe(fixtures.length * 2);
  }, 600_000);
});

describe.skipIf(isWritingGoldens())("native patch parity fixtures", () => {
  it("has fixtures committed (run with WHMM_WRITE_NATIVE_PATCH_GOLDENS=1 to create them)", () => {
    expect(fixtureNames.length).toBeGreaterThan(0);
  });

  it("matches the manifest: every file's SHA-256, no file missing and none extra", () => {
    const manifest = readManifest();
    expect(manifest, "test/fixtures/nativePatchParity/manifest.json is missing").toBeDefined();
    expect(hashFixtureFolder()).toEqual(manifest!.files);
  });

  it("is what the generators build (input.json of every fixture)", () => {
    const disk = hashFixtureFolder();
    const built = buildAllFixtures();
    expect(built.map((fixture) => fixture.name).sort()).toEqual(fixtureNames);
    for (const fixture of built) {
      for (const [relative, hash] of Object.entries(manifestOf(fixtureFiles(fixture)))) {
        expect(disk[relative], `${relative} differs from its generator; regenerate on purpose`).toBe(hash);
      }
    }
  }, 60_000);

  describe.each(fixtureNames)("%s", (name) => {
    const { input, golden } = readFixtureFromDisk(name);
    const skipTs = (input.requiresAddon && !isAddonOn()) || (input.windowsOnly && process.platform !== "win32");

    it.skipIf(skipTs)("TS reproduces the golden", async () => {
      expect(golden, `${name}/golden.json is missing`).toBeDefined();
      const observation = await run(input, "ts");
      expect(observation).toEqual(golden!.observation);
    });

    it.skipIf(!isAddonOn())("Rust engine (addon on)", async () => {
      const covered = input.kind === "planner" ? RUST_COVERED_PLANNER_FIXTURES : RUST_COVERED_DECODER_FIXTURES;
      if (!covered.includes(name)) {
        const message =
          input.kind === "planner"
            ? "rust native patch planner not available yet (S8-1)"
            : "rust native patch decoder not available yet (S8-1)";
        await expect(run(input, "rust")).rejects.toThrow(message);
        return;
      }
      const observation = await run(input, "rust");
      expect(observation.engine).toBe("rust");
      const expected = (golden!.rustExpected ?? golden!.observation) as typeof observation;
      const relax = input.kind === "planner" ? relaxPlanner : relaxDecode;
      expect(relax({ ...observation, engine: "ts" } as never)).toEqual(relax({ ...expected, engine: "ts" } as never));
    });
  });

  it("pins the startGame indexing code the TS harness replicates (ipcMainListeners.ts)", () => {
    const source = readFileSync(repo("src", "ipcMainListeners.ts"), "utf8");
    const block = (from: string, to: string) => {
      const start = source.indexOf(from);
      return source.slice(start, source.indexOf(to, start)).replace(/\s+/g, " ").trim();
    };
    // indexNativePatchPack (memo by lower-cased path, missing-pack text, readPack options, header and range checks)
    expect(sha256(block("const indexNativePatchPack = async", "const enabledPacks: NativePatchPack[] = [];"))).toBe(
      "4261e58059affa80a5ac9f0b597485dfa47b4aaa2e6d9cbc1b5365f2a808ada1",
    );
    // the effective content packs: vanilla first with negative priorities, then every enabled pack
    expect(sha256(block("effectiveContentPacks: async () => {", "if (!nativePlan) {"))).toBe(
      "715700b839fd0fa9d17762b33a3213d4e3adb9703c7d46133b84b9c500a2d937",
    );
  });

  it("refuses a Rust result that does not carry engine: rust", async () => {
    const fixture = buildAllFixtures().find((item): item is DecodeInput => item.kind === "decoder")!;
    await expect(
      runNativePatchDecode("rust", fixture, {
        rustCommands: {
          native_patches_plan: async () => ({}),
          native_patches_decode: async () => ({ observation: { outcome: "ok" } }),
        },
      }),
    ).rejects.toThrow(RustEngineMarkerError);
    expect(sha256("x")).toBeTruthy();
  });

  it("lists accepted differences whose fixtures exist", () => {
    const names = new Set(fixtureNames);
    for (const difference of acceptedDifferences) {
      for (const fixture of difference.fixtures.filter((item) => !item.startsWith("("))) {
        expect(names.has(fixture), `${difference.id} lists ${fixture}`).toBe(true);
      }
    }
    for (const name of fixtureNames) {
      const { input } = readFixtureFromDisk(name);
      for (const id of input.acceptedDifferences ?? []) expect(acceptedDifferenceIds).toContain(id);
    }
  });

  it("covers every audit statement, every difference and every exported function", () => {
    const covered = new Set<string>();
    for (const name of fixtureNames) for (const tag of readFixtureFromDisk(name).input.covers) covered.add(tag);
    for (const tag of Object.keys(REQUIRED_TAGS)) {
      expect(covered.has(tag) || tag in NOT_COVERED, `${tag}: ${REQUIRED_TAGS[tag]}`).toBe(true);
    }
    for (const [tag, reason] of Object.entries(NOT_COVERED)) {
      expect(reason.length, tag).toBeGreaterThan(10);
      expect(covered.has(tag), `${tag} is listed as not covered but a fixture covers it`).toBe(false);
    }
    const exported: string[] = [];
    for (const file of ["planner.ts", "failurePolicy.ts", "messages.ts"]) {
      const source = readFileSync(repo("src", "nativePatches", file), "utf8");
      for (const match of source.matchAll(/^export (?:const|class|function|async function) (\w+)/gm))
        exported.push(match[1]);
    }
    expect(exported.length).toBeGreaterThan(4);
    for (const symbol of exported) {
      expect(covered.has(`fn:${symbol}`) || symbol in INDIRECT_FUNCTIONS, `exported ${symbol} has no fixture`).toBe(
        true,
      );
    }
    for (const [symbol, reason] of Object.entries(INDIRECT_FUNCTIONS)) {
      expect(exported, symbol).toContain(symbol);
      expect(reason.length, symbol).toBeGreaterThan(10);
    }
  });
});
