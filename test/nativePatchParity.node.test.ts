import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { protocolHooks } from "./helpers/nativePatchParity/protocolHooks";
import { runNativePatchHelperProtocol } from "./helpers/nativePatchParity/protocol";
import { runNativePatchTemplatesList } from "./helpers/nativePatchParity/templatesIpc";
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
  writeFixtureFiles,
  writeFixtureFolder,
  type NativePatchGolden,
} from "./helpers/nativePatchParity/fixtures";
import { rustExpectedFor } from "./helpers/nativePatchParity/rustExpected";
import { relaxDecode, relaxHelper, relaxPlanner } from "./helpers/nativePatchParity/normalize";
import type {
  DecodeInput,
  HelperObservation,
  ParityInput,
  PlannerObservation,
} from "./helpers/nativePatchParity/types";

// The seams of the helper protocol harness: child_process.spawn/execFileSync and the PATH finder stay pass-through
// unless a protocol scenario installs a hook (see helpers/nativePatchParity/protocolHooks.ts).
vi.mock("child_process", async (importOriginal) => {
  const actual = await importOriginal<typeof import("child_process")>();
  const { protocolHooks: hooks } = await import("./helpers/nativePatchParity/protocolHooks");
  hooks.realSpawn = actual.spawn as never;
  return {
    ...actual,
    default: actual,
    spawn: (...args: unknown[]) =>
      hooks.spawn
        ? hooks.spawn(...(args as [string, string[], never]))
        : (actual.spawn as (...a: unknown[]) => unknown)(...args),
    execFileSync: (...args: unknown[]) =>
      hooks.execFileSync
        ? hooks.execFileSync(...(args as [string, string[], unknown]))
        : (actual.execFileSync as (...a: unknown[]) => unknown)(...args),
  };
});
vi.mock("../src/utility/gameLaunch", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../src/utility/gameLaunch")>();
  const { protocolHooks: hooks } = await import("./helpers/nativePatchParity/protocolHooks");
  return {
    ...actual,
    findExecutableOnPath: (command: string, searchPath?: string) =>
      hooks.findExecutable ? hooks.findExecutable(command) : actual.findExecutableOnPath(command, searchPath),
  };
});
void protocolHooks;

const isAddonOn = () => getNativeMode() !== "off" && getNativeBinding() !== undefined;
const repo = (...parts: string[]) => path.join(__dirname, "..", ...parts);
const sha256 = (text: string) => createHash("sha256").update(text).digest("hex");

const run = (input: ParityInput, engine: "ts" | "rust") =>
  input.kind === "planner"
    ? runNativePatchPlanner(engine, input)
    : input.kind === "decoder"
      ? runNativePatchDecode(engine, input)
      : input.kind === "templates-ipc"
        ? runNativePatchTemplatesList(engine, input)
        : runNativePatchHelperProtocol(engine, input);

/**
 * Fixtures the Rust engine does not cover yet (S8-1 shrinks this to nothing). With the addon on, a covered fixture must
 * pass with a result that carries `engine: "rust"`; a listed fixture must fail with the "not available" error, so a
 * fixture that silently ran on TS (or on nothing) cannot pass either way.
 */
const fixtureNames = listFixtureNames();
/** S8-1 step 3: every planner fixture runs on Rust. */
const RUST_COVERED_PLANNER_FIXTURES: readonly string[] = fixtureNames;
/** S8-1 step 2: every decoder fixture runs on Rust. */
const RUST_COVERED_DECODER_FIXTURES: readonly string[] = fixtureNames;
/** S8-2 step 1: every helper protocol fixture runs on Rust. */
const RUST_COVERED_HELPER_FIXTURES: readonly string[] = fixtureNames;
const RUST_COVERED_TEMPLATE_FIXTURES = fixtureNames.filter((name) => name.startsWith("templates-"));

describe.skipIf(!isWritingGoldens())("native patch parity: writing goldens (WHMM_WRITE_NATIVE_PATCH_GOLDENS=1)", () => {
  it("regenerates every fixture file, golden and the manifest", async () => {
    expect(isAddonOn(), "regenerate with the Rust addon on (zstd fixtures need it)").toBe(true);
    // WHMM_WRITE_NATIVE_PATCH_GOLDENS_ONLY=<name>[,<name>]: only these fixtures are written, everything else stays.
    const only = process.env.WHMM_WRITE_NATIVE_PATCH_GOLDENS_ONLY?.split(",").filter(Boolean);
    const fixtures = buildAllFixtures().filter((fixture) => !only || only.includes(fixture.name));
    if (only) expect(fixtures.map((fixture) => fixture.name).sort()).toEqual([...only].sort());
    const files: Record<string, Buffer> = {};
    for (const fixture of fixtures) {
      const observation = await run(fixture, "ts");
      const golden: NativePatchGolden = { engine: "ts", observation };
      const expected = rustExpectedFor(fixture, observation);
      if (expected) golden.rustExpected = expected;
      Object.assign(files, fixtureFiles(fixture, golden));
    }
    if (only) writeFixtureFiles(files);
    else writeFixtureFolder(files);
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

    it.skipIf(skipTs)(
      "TS reproduces the golden",
      async () => {
        expect(golden, `${name}/golden.json is missing`).toBeDefined();
        const observation = await run(input, "ts");
        expect(observation).toEqual(golden!.observation);
      },
      60_000,
    );

    it.skipIf(!isAddonOn())(
      "Rust engine (addon on)",
      async () => {
        const covered =
          input.kind === "planner"
            ? RUST_COVERED_PLANNER_FIXTURES
            : input.kind === "decoder"
              ? RUST_COVERED_DECODER_FIXTURES
              : input.kind === "templates-ipc"
                ? RUST_COVERED_TEMPLATE_FIXTURES
                : RUST_COVERED_HELPER_FIXTURES;
        if (!covered.includes(name)) {
          const message =
            input.kind === "planner"
              ? "rust native patch planner not available yet (S8-1)"
              : input.kind === "decoder"
                ? "rust native patch decoder not available yet (S8-1)"
                : input.kind === "templates-ipc"
                  ? "rust native patch template listing not available yet (S8-3)"
                  : "rust native patch helper protocol not available yet (S8-2)";
          await expect(run(input, "rust")).rejects.toThrow(message);
          return;
        }
        const observation = await run(input, "rust");
        expect(observation.engine).toBe("rust");
        const rustExpected = golden!.rustExpected as { difference?: string; expect?: unknown } | undefined;
        if (input.kind === "planner" && rustExpected?.difference === "D-NP-INDEX-ERROR") {
          // D-NP-INDEX-ERROR: a plain pack error at the index stage, no package identities; the text is set in S8-3.
          const planner = observation as PlannerObservation;
          const ts = golden!.observation as PlannerObservation;
          expect(planner.outcome).toBe("error");
          expect(planner.error?.class).toBe("Error");
          expect(planner.error?.stage).toBe("index");
          expect(planner.error?.packageIds).toBeUndefined();
          expect(planner.error?.packages).toBeUndefined();
          expect(planner.error?.message.length).toBeGreaterThan(0);
          expect(planner.skipped).toEqual(ts.skipped);
          expect(planner.packsRead).toEqual(ts.packsRead);
          expect(planner.effectiveContentCalls).toEqual(ts.effectiveContentCalls);
          return;
        }
        if (input.kind === "helper-plan-files" && input.corruptBlock) {
          // D-NP-ORPHAN: the run folder this call created is removed when writing its files fails; the error is TS's.
          const rustResult = (observation as HelperObservation).result as Record<string, unknown>;
          const tsResult = (golden!.observation as HelperObservation).result as Record<string, unknown>;
          expect(rustResult).toEqual({ error: tsResult.error, modes: {}, runFolderExists: false });
          return;
        }
        if (input.kind === "helper-lifecycle" && rustExpected?.difference) {
          // The accepted differences of the helper protocol (S8-0 registry): the golden keeps TS, Rust is checked against
          // what the registry says it does instead.
          const rustResult = (observation as HelperObservation).result as Record<string, any>;
          const tsResult = (golden!.observation as HelperObservation).result as Record<string, any>;
          const outcome = rustResult.result;
          if (rustExpected.difference === "D-NP-ORPHAN") {
            // The folder created before the failure is removed; everything else is as in TS.
            expect(relaxHelper({ engine: "ts", result: rustResult })).toEqual(
              relaxHelper({ engine: "ts", result: { ...tsResult, runFolders: {} } }),
            );
          } else if (rustExpected.difference === "D-NP-CANCEL-RELEASED") {
            // `released` while waiting for the cancellation acknowledgement is a start.
            expect(outcome.started).toBe(true);
            expect(outcome.status).toMatchObject({ protocol: 1, state: "released" });
            expect({ ...rustResult, result: undefined }).toEqual({ ...tsResult, result: undefined });
          } else {
            // D-NP-LINUX-EXIT: failed with the cancellation acknowledged, after the grace and not the activation timeout.
            expect(outcome.cancellationAcknowledged).toBe(true);
            expect(outcome.started === true || outcome.kind === "started" || outcome.kind === "unpatched").toBe(false);
            expect(outcome.message).toMatch(
              /^Native patch helper exited before reporting any state \(helper exited with code \d+\)\.$/,
            );
            expect(rustResult.spawns).toEqual(tsResult.spawns);
          }
          return;
        }
        const expected = (
          input.kind === "planner" && rustExpected?.expect ? rustExpected.expect : (rustExpected ?? golden!.observation)
        ) as typeof observation;
        const relax = input.kind === "planner" ? relaxPlanner : input.kind === "decoder" ? relaxDecode : relaxHelper;
        expect(relax({ ...observation, engine: "ts" } as never)).toEqual(relax({ ...expected, engine: "ts" } as never));
      },
      60_000,
    );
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

  it("pins reportNativePatchSkip, whose text the helper messages fixture replicates", () => {
    const source = readFileSync(repo("src", "ipcMainListeners.ts"), "utf8");
    const start = source.indexOf("const reportNativePatchSkip = (notice");
    const block = source.slice(start, source.indexOf("let workshopStagingResult", start)).replace(/\s+/g, " ").trim();
    expect(sha256(block)).toBe("7c2865ff173f06b28652bfa6395280853bb4702f3367363312c110e8a55c364c");
  });

  it("pins the listNativePatchFlowTemplates handler the templates harness replicates", () => {
    const source = readFileSync(repo("src", "ipcMainListeners.ts"), "utf8");
    const start = source.indexOf('ipcMain.handle("listNativePatchFlowTemplates"');
    const block = source
      .slice(start, source.indexOf('ipcMain.handle("readFileFromPack"', start))
      .replace(
        /const native = await listNativePatchFlowTemplatesNatively\(packPath, appData.currentGame\);\s*if \(native\) return native.result;/,
        "",
      )
      .replace(/\s+/g, " ")
      .trim();
    expect(source).toContain("if (native) return native.result;");
    expect(sha256(block)).toBe("e44ae06e406548590ff3671bf629ffacbb487b022c12151fdd3e304c3dd537d5");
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
    for (const file of ["planner.ts", "failurePolicy.ts", "messages.ts", "launch.ts"]) {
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
