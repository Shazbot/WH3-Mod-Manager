import { appendFile, readFile } from "node:fs/promises";
import { zstdCompressSync, zstdDecompressSync } from "node:zlib";
import { subscribeBackendEvents } from "../src/backend/main";
import path from "node:path";
import { describe, expect, it, vi } from "vitest";

import { getNativeBinding, getNativeMode } from "../src/native/loader";
import { RUST_FLOW_NODE_TYPES } from "./helpers/flowParity/coveredNodeTypes";
import { acceptedDifferences } from "./helpers/flowParity/acceptedDifferences";
import { buildAllFixtures } from "./helpers/flowParity/cases";
import { PINNED_NONDETERMINISM } from "./helpers/flowParity/determinism";
import { defaultRustFlowCommands, RustEngineMarkerError, runFlowEngine } from "./helpers/flowParity/engine";
import {
  findMismatch,
  fixtureFiles,
  hashFixtureFolder,
  relaxEngineText,
  listFixtureNames,
  manifestOf,
  readFixtureFromDisk,
  readManifest,
} from "./helpers/flowParity/fixtures";
import { type FlowParityFixture, type RustFlowCommands } from "./helpers/flowParity/types";

vi.mock("../src/native/zstd", () => ({
  compress: vi.fn(async (input: Uint8Array) => Buffer.from(zstdCompressSync(input))),
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
// The global setup mocks packsDataLoader without `getLocsTrie`, which Deep Clone reads the locs of a pack with: the real one
// is used here (the vanilla loc lookup stays the mock's empty one, so the node reads the locale pack itself).
vi.mock("../src/packsDataLoader", async () => ({
  getDefaultTableVersions: vi.fn(() => ({})),
  getVanillaLocLookup: vi.fn(async () => ({})),
  getLocsTrie: (await vi.importActual<typeof import("../src/packsDataLoader")>("../src/packsDataLoader")).getLocsTrie,
}));
vi.mock("../src/vanillaPackIndex/store", async () => ({
  ...(await vi.importActual<typeof import("../src/vanillaPackIndex/store")>("../src/vanillaPackIndex/store")),
  getVanillaPackIndex: async () =>
    (await import("./helpers/flowParity/vanillaIndexMock")).getVanillaPackIndexFromFixture(),
}));
// The vanilla DB cache builds itself from whatever vanilla pack the first fixture has and needs Electron's `app`, which
// the test does not have: the cache route is checked on its own.
vi.mock("../src/vanillaDbCache/store", async () => ({
  ...(await vi.importActual<typeof import("../src/vanillaDbCache/store")>("../src/vanillaDbCache/store")),
  fillVanillaTablesFromCache: async (_pack: unknown, prefixes: string[]) => ({
    servedTablePaths: [],
    unservedPrefixes: [...prefixes],
  }),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

/**
 * Fixtures the Rust engine already covers completely (every node type of the fixture). Empty until the nodes land
 * (S7-1 step 2 on); each part adds a name here as soon as Rust runs that fixture, which takes it off the skip-list below.
 */
const RUST_COVERED_FIXTURES: readonly string[] = [
  "add-column-extras",
  "alias-branches-same-table",
  "alias-later-mod",
  "alias-same-mod-later-flow",
  "custom-tables-and-tsv",
  "deep-clone",
  "deep-clone-core",
  "deep-clone-files",
  "deep-clone-localization",
  "deep-clone-no-prefix",
  "deep-clone-plan",
  "edit-loc-extras",
  "edit-loc-remove-combine",
  "edit-xml-file-node",
  "edit-xml-file-scanner",
  "edit-xml-file-targets",
  "exec-branch-pruning",
  "exec-connection-ids-and-defaults",
  "exec-disabled-nodes",
  "exec-disabled-nodes-live-only",
  "exec-last-edge-wins",
  "exec-node-configs",
  "exec-queue-order-diamond",
  "generate-add-columns-counter",
  "generate-rows-counters",
  "generate-rows-schema",
  "generate-types-and-chains",
  "merge-alias-downstream",
  "native-patch-flow",
  "native-patch-taint",
  "native-patch-templates",
  "numeric-adjustment",
  "onnx-batching",
  "onnx-bundle",
  "onnx-standalone",
  "onnx-standalone-manual",
  "pack-file-operations",
  "pack-file-operations-hazards",
  "pack-file-operations-replacement-saves",
  "prepare-flow-options",
  "reference-lookups",
  "reference-lookups-base-in-sources",
  "save-changed-merge-launch",
  "save-dump-misc",
  "save-manual-ignores-existing",
  "save-merge-two-mods",
  "save-options-and-defaults",
  "save-partial-covered",
  "save-partial-refusal",
  "save-synthetic-tables",
  "save-text-and-changed",
  "save-value-out-of-range",
  "smoke-select-save",
  "sources-base-game",
  "sources-pack-inputs",
  "tableops-combine",
  "tableops-errors",
  "tableops-hazards",
  "tables-columns-groups",
  "tables-filter",
  "tables-lookups",
  "text-files-lossy-and-overlap",
  "text-files-lossy-text",
  "text-files-lua-acceptance",
  "text-files-lua-and-text",
  "text-files-xml-formatter-edges",
  "text-files-xml-positional",
  "text-files-xml-selectors",
  "text-files-xml-serialization",
  "text-nodes",
  "vanilla-index-narrowing-and-targets",
  "vanilla-index-text-targets",
];

const isAddonOn = () => getNativeMode() !== "off" && getNativeBinding() !== undefined;

const fixtureNames = listFixtureNames();

/**
 * The skip-list tracks fixtures that contain a graph node type Rust does not support.
 * A response without `engine: "rust"` fails the fixture so a non-Rust route cannot pass as covered.
 */
const RUST_NOT_YET: ReadonlySet<string> = new Set(fixtureNames.filter((name) => !RUST_COVERED_FIXTURES.includes(name)));

describe("flow parity fixtures", () => {
  it("has frozen fixtures committed", () => {
    expect(fixtureNames.length).toBeGreaterThan(0);
  });

  it("matches the manifest: every file's SHA-256, no file missing and none extra", () => {
    const manifest = readManifest();
    expect(manifest, "test/fixtures/flowParity/manifest.json is missing").toBeDefined();
    expect(hashFixtureFolder()).toEqual(manifest);
  });

  it("is what the case definitions generate (graph.json and input packs)", async () => {
    const disk = hashFixtureFolder();
    const built = await buildAllFixtures();
    expect(built.map((fixture) => fixture.name).sort()).toEqual(fixtureNames);
    for (const fixture of built) {
      const expected = manifestOf(fixtureFiles(fixture));
      for (const [relative, hash] of Object.entries(expected)) {
        expect(disk[relative], `${relative} differs from its case definition; regenerate on purpose`).toBe(hash);
      }
    }
  }, 60_000);

  describe.each(fixtureNames)("%s", (name) => {
    it.skipIf(!isAddonOn())("Rust matches the frozen golden", async () => {
      const { fixture, golden } = readFixtureFromDisk(name);
      if (RUST_NOT_YET.has(name) && !fixture.input.launch) {
        const error = await runFlowEngine("rust", fixture).then(
          () => undefined,
          (thrown: unknown) => thrown as { code?: string; message: string },
        );
        expect(error?.code, `${name} was not refused`).toBe("UNSUPPORTED_NODE_TYPES");
        const types = new Set(fixture.input.runs.flatMap((run) => run.nodes.map((graphNode) => graphNode.type)));
        for (const type of types) {
          const named = new RegExp(`\\b${type}\\b`).test(error?.message ?? "");
          expect(named, `${name}: ${type}`).toBe(!RUST_FLOW_NODE_TYPES.has(type));
        }
        return;
      }
      const observation = await runFlowEngine("rust", fixture);
      const expected = relaxEngineText(golden!.rustObservation ?? golden!.observation, fixture.input.engineText);
      expect(findMismatch(observation, expected)).toBeUndefined();
    });
  });

  it.skipIf(!isAddonOn())("Rust launch reuses its v17 output and rebuilds a changed pack", async () => {
    const { fixture } = readFixtureFromDisk("launch-two-mods-merge");
    await runFlowEngine("rust", fixture, {
      checkLaunchCache: async (request, cold) => {
        expect(cold.launch.cache?.action).toBe("stored");
        const cachePath = path.join(request.cache!.userDataPath, "flow-execution-cache.bin");
        const before = await readFile(cachePath);
        const cache = JSON.parse(zstdDecompressSync(before).toString("utf8"));
        expect(cache).toEqual({ version: 17, byGame: { wh3: cold.launch.cache?.entry } });
        const warm = await defaultRustFlowCommands.flows_run_launch(request);
        expect(warm.launch.cache?.action).toBe("hit");
        // A shared pack can be listed twice on a cold launch. v16 and v17 store one stamp per filename.
        const coldLines = cold.launch.modList!.split("\n");
        const flowPackCount = cold.launch.finalize!.createdFlowPacks.length;
        expect(warm.launch.modList?.split("\n")).toEqual([
          ...coldLines.slice(0, -flowPackCount),
          ...new Set(coldLines.slice(-flowPackCount)),
        ]);
        expect(warm.launch.perMod).toEqual([]);
        expect(await readFile(cachePath)).toEqual(before);
        const output = cold.launch.finalize!.createdFlowPacks[0];
        const expected = await readFile(output);
        await appendFile(output, "external change");
        const rebuilt = await defaultRustFlowCommands.flows_run_launch(request);
        expect(rebuilt.launch.cache?.action).toBe("stored");
        expect(await readFile(output)).toEqual(expected);
        const missingSchema = await defaultRustFlowCommands.flows_run_launch({
          ...request,
          cache: { ...request.cache!, schemaPath: path.join(request.cache!.userDataPath, "missing.json") },
        });
        expect(missingSchema.launch.cache).toBeUndefined();
        expect(missingSchema.launch.modList).toBe(cold.launch.modList);
      },
    });
  });

  it.skipIf(!isAddonOn())("Rust launch emits processing and mod progress", async () => {
    const { fixture } = readFixtureFromDisk("launch-two-mods-merge");
    const events: unknown[] = [];
    const unsubscribe = subscribeBackendEvents((name, payload) => {
      if (name === "flows_launch_progress") events.push(JSON.parse(payload));
    });
    try {
      const observation = await runFlowEngine("rust", fixture);
      const mods = observation.launch!.modsWithFlows;
      await vi.waitFor(() =>
        expect(events).toEqual([
          { requestId: null, modName: null, message: "Processing flows...", completed: 0, total: mods.length },
          ...mods.map((name, index) => ({
            requestId: null,
            modName: name,
            message: null,
            completed: index,
            total: mods.length,
          })),
          { requestId: null, modName: null, message: null, completed: mods.length, total: mods.length },
        ]),
      );
    } finally {
      unsubscribe();
    }
  });

  it.skipIf(!isAddonOn())("a manual Rust run returns the saved files it would open", async () => {
    const { fixture } = readFixtureFromDisk("save-options-and-defaults");
    let opens: unknown[] = [];
    await runFlowEngine("rust", fixture, { captureOpens: (found) => (opens = found) });
    // Only the save that asks to open its file; a launch never opens (the unit test in whmm-flows).
    expect(opens).toEqual([
      { path: expect.stringMatching(/^<GAME>\\whmm_flows\\opened_out\.pack$/), inViewer: true, inWindows: true },
    ]);
  });

});

describe("flow parity harness contract", () => {
  const sample = (): FlowParityFixture => ({
    name: "contract",
    input: {
      description: "contract",
      context: "manual",
      environment: { modPacks: [], schemas: {} },
      runs: [{ nodes: [], connections: [] }],
      coverage: { nodes: [] },
    },
    files: {},
  });

  it("fails a Rust run whose response does not carry engine: rust", async () => {
    const withoutMarker = {
      flows_execute_graph: async () => ({ runs: [] }),
      flows_run_launch: async () => ({ launch: {} }),
    } as unknown as RustFlowCommands;
    await expect(runFlowEngine("rust", sample(), { rustCommands: withoutMarker })).rejects.toBeInstanceOf(
      RustEngineMarkerError,
    );
  });

  it("hands the Rust command the whole environment and the pinned determinism", async () => {
    let seen: Parameters<RustFlowCommands["flows_execute_graph"]>[0] | undefined;
    const commands: RustFlowCommands = {
      flows_execute_graph: async (request) => {
        seen = request;
        return { engine: "rust", runs: [] };
      },
      flows_run_launch: async () => ({ engine: "rust", launch: { modsWithFlows: [], perMod: [] } }),
    };
    await runFlowEngine("rust", sample(), { rustCommands: commands });
    expect(seen?.context).toBe("manual");
    expect(seen?.deterministic).toEqual({ nowIso: "2026-12-04T10:05:33.000Z", randomSeed: 0x5eed, timeZone: "UTC" });
    expect(seen?.appData.currentGame).toBe("wh3");
    expect(seen?.runs).toHaveLength(1);
    expect(seen?.runs[0].freshContext).toBe(true);
  });

  it("matches expected values, with <any> accepting any present value", () => {
    expect(findMismatch({ a: 1, b: ["x", { c: 2 }] }, { a: 1, b: ["x", { c: 2 }] })).toBeUndefined();
    expect(findMismatch({ a: 1, e: "text" }, { a: 1, e: "<any>" })).toBeUndefined();
    expect(findMismatch({ a: 1 }, { a: 1, e: "<any>" })).toBe("$.e");
    expect(findMismatch({ a: 1, b: [1, 2] }, { a: 1, b: [1] })).toBe("$.b");
    expect(findMismatch({ a: 2 }, { a: 1 })).toBe("$.a");
  });

  it("matches engine-worded texts by prefix and non-emptiness (D-ENGINE-TEXT)", () => {
    const observation = {
      runs: [{ nodes: { a: { success: false, error: "Invalid regular expression: /[/" } } }],
      files: [],
    } as any;
    const relaxed = relaxEngineText(observation, [
      { path: "runs/0/nodes/a/error", prefix: "Invalid regular", source: "test" },
    ]);
    const actual = (error: string) => ({ runs: [{ nodes: { a: { success: false, error } } }], files: [] });
    expect(findMismatch(actual("Invalid regular expression: other wording"), relaxed)).toBeUndefined();
    expect(findMismatch(actual("Something else"), relaxed)).toBeDefined();
    const anyText = relaxEngineText(observation, [{ path: "runs/0/nodes/a/error", prefix: "", source: "test" }]);
    expect(findMismatch(actual("whatever"), anyText)).toBeUndefined();
    expect(findMismatch(actual(""), anyText)).toBeDefined();
    expect(() =>
      relaxEngineText(observation, [{ path: "runs/0/nodes/a/success", prefix: "", source: "test" }]),
    ).toThrow();
  });

  it("lists every pinned random or time spot", () => {
    expect(PINNED_NONDETERMINISM.length).toBeGreaterThanOrEqual(8);
  });
});

describe("flow parity coverage", () => {
  it("has a frozen Rust observation for every supported node type", () => {
    const executedTypes = new Set<string>();
    for (const name of fixtureNames) {
      const { fixture, golden } = readFixtureFromDisk(name);
      golden!.observation.runs.forEach((runResult, runIndex) => {
        const typeById = new Map(fixture.input.runs[runIndex].nodes.map((graphNode) => [graphNode.id, graphNode.type]));
        for (const id of Object.keys(runResult.nodes)) executedTypes.add(typeById.get(id) as string);
      });
    }
    expect([...RUST_FLOW_NODE_TYPES].filter((type) => !executedTypes.has(type))).toEqual([]);
  });

  it("declares coverage only for node types its graphs contain", () => {
    for (const name of fixtureNames) {
      const { fixture } = readFixtureFromDisk(name);
      const used = new Set<string>(fixture.input.runs.flatMap((run) => run.nodes.map((graphNode) => graphNode.type)));
      expect(
        fixture.input.coverage.nodes.filter((type) => !used.has(type)),
        name,
      ).toEqual([]);
    }
  });

  it("covers every executor rule E1 to E17 of the audit", () => {
    const declared = new Set<string>();
    for (const name of fixtureNames) {
      for (const rule of readFixtureFromDisk(name).fixture.input.coverage.rules ?? []) declared.add(rule);
    }
    const expected = Array.from({ length: 17 }, (_unused, index) => `E${index + 1}`);
    expect(expected.filter((rule) => !declared.has(rule))).toEqual([]);
  });

  it("registers every accepted difference with the fixtures that list it, and every fixture id exists", () => {
    const byId = new Map<string, string[]>(acceptedDifferences.map((difference) => [difference.id, []]));
    for (const name of fixtureNames) {
      const { fixture } = readFixtureFromDisk(name);
      const ids = new Set([
        ...(fixture.input.acceptedDifferences ?? []),
        ...(fixture.input.rustExpected?.differences ?? []),
      ]);
      for (const id of ids) {
        expect(byId.has(id), `${name} lists unknown difference ${id}`).toBe(true);
        byId.get(id)!.push(name);
      }
    }
    const registered = Object.fromEntries(
      acceptedDifferences.map((difference) => [difference.id, difference.fixtures]),
    );
    const actual = Object.fromEntries([...byId].map(([id, names]) => [id, names.sort()]));
    expect(actual).toEqual(registered);
  });

  it("points every engine text spot at a text in the golden that starts with its prefix", () => {
    let spots = 0;
    for (const name of fixtureNames) {
      const { fixture, golden } = readFixtureFromDisk(name);
      if (!fixture.input.engineText) continue;
      spots += fixture.input.engineText.length;
      expect(() => relaxEngineText(golden!.observation, fixture.input.engineText), name).not.toThrow();
    }
    expect(spots).toBe(22);
  });

  it("covers the launch section decisions L1 and L4 to L9 of the audit (L2 and L3, the signature and the hit decision, live in the startGame closure)", () => {
    const declared = new Set<string>();
    for (const name of fixtureNames) {
      for (const rule of readFixtureFromDisk(name).fixture.input.coverage.rules ?? []) declared.add(rule);
    }
    expect(["L1", "L4", "L5", "L6", "L7", "L8", "L9"].filter((rule) => !declared.has(rule))).toEqual([]);
  });

  it("gives every expect-different fixture a Rust expectation in its golden", () => {
    for (const name of fixtureNames) {
      const { fixture, golden } = readFixtureFromDisk(name);
      if (fixture.input.rustExpected) expect(golden!.rustObservation, name).toBeDefined();
      else expect(golden!.rustObservation, name).toBeUndefined();
    }
  });
});
