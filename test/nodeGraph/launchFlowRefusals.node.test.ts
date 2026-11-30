import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { executeFlowsForPack } from "../../src/launchFlows";
import { getFailedReplacementSave } from "../../src/nodeGraph/failedReplacementSave";
import { getRetainedExecutionResults } from "../../src/nodeGraphExecutor";
import {
  applyFlowReplacements,
  finalizeFlowLaunchOutputs,
  type FlowOutcome,
  type SetAsideOps,
} from "../../src/launchFlowOutputs";
import {
  createEnvironment,
  dbBytes,
  edge,
  node,
  registerSchema,
  restoreEnvironment,
  runGraph,
  twoColumnSchema,
  type TestEnvironment,
} from "../helpers/partialFlowFixtures";

vi.mock("../../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
// Throws from outside any single node's handling, at the one place a graph-level error can come from.
vi.mock("../../src/flowExecutionSupport", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/flowExecutionSupport")>();
  return {
    ...actual,
    flowExecutionDebugLog: (context: any, ...args: any[]) => {
      if (typeof args[0] === "string" && args[0].includes("Skipping disabled node explode")) {
        throw new Error("injected graph-level failure");
      }
      return actual.flowExecutionDebugLog(context, ...args);
    },
  };
});
// A write that fails on the chosen call for one output file, optionally after writing some bytes into it.
const writePlan = vi.hoisted(() => ({
  current: null as null | { file: string; onCall: number; bytes?: Buffer; calls: number },
}));
vi.mock("../../src/packFileSerializer", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../src/packFileSerializer")>();
  return {
    ...actual,
    writePack: async (...args: Parameters<typeof actual.writePack>) => {
      const plan = writePlan.current;
      if (plan && path.basename(args[1]).toLowerCase() === plan.file && ++plan.calls === plan.onCall) {
        mkdirSync(path.dirname(args[1]), { recursive: true });
        if (plan.bytes) writeFileSync(args[1], plan.bytes);
        throw new Error("disk full");
      }
      return actual.writePack(...args);
    },
  };
});
vi.mock("electron-is-dev", () => ({
  default: false,
}));

let environment: TestEnvironment | undefined;
afterEach(async () => {
  await environment?.cleanup();
  environment = undefined;
  writePlan.current = null;
  restoreEnvironment();
});

const PARTIAL = "db\\main_units_tables\\b_partial";
const OTHER = "db\\other_tables\\complete";
const FLOW_A = "whmmflows\\flow_a.json";
const FLOW_B = "whmmflows\\flow_b.json";

type Graph = { nodes: any[]; connections: any[] };
const flowEntry = (name: string, graph: Graph) => ({
  name,
  buffer: Buffer.from(
    JSON.stringify({
      version: "1",
      timestamp: 0,
      nodes: graph.nodes,
      connections: graph.connections,
      options: [],
      metadata: { nodeCount: graph.nodes.length, connectionCount: graph.connections.length },
      isGraphEnabled: false,
      graphStartsEnabled: false,
    }),
  ),
});

const save = (id: string, packName: string) => node(id, "savechanges", { packName, openInWindows: false });
/** packs -> select(table) -> save(packName). */
const saveBranch = (id: string, tables: string, packName: string) => ({
  nodes: [node(`select_${id}`, "tableselection", { textValue: tables }), save(`save_${id}`, packName)],
  connections: [edge("packs", `select_${id}`), edge(`select_${id}`, `save_${id}`)],
});
/** packs -> copy a file inside source.pack -> save: a replacement of source.pack, output named source.pack. */
const replacementBranch = (id: string) => ({
  nodes: [
    node(`ops_${id}`, "packfileoperations", {
      fileOperations: [
        { id: "r", operation: "copy", targetMatch: "path", target: "text\\a.txt", destination: `text\\${id}.txt` },
      ],
    }),
    save(`save_${id}`, "ignored_name"),
  ],
  connections: [edge("packs", `ops_${id}`), edge(`ops_${id}`, `save_${id}`)],
});
const graphOf = (branches: Graph[], extra: Graph = { nodes: [], connections: [] }): Graph => ({
  nodes: [
    node("packs", "packedfiles", { textValue: "source.pack" }),
    ...branches.flatMap((b) => b.nodes),
    ...extra.nodes,
  ],
  connections: [...branches.flatMap((b) => b.connections), ...extra.connections],
});

const setup = async (flows: Record<string, Array<{ name: string; buffer: Buffer }>>) => {
  registerSchema("main_units_tables", twoColumnSchema());
  registerSchema("other_tables", twoColumnSchema());
  environment = await createEnvironment(
    [
      {
        name: PARTIAL,
        buffer: dbBytes(
          [
            ["p1", "10"],
            ["p2", "20"],
          ],
          3,
        ),
      },
      { name: OTHER, buffer: dbBytes([["o1", "30"]]) },
      { name: "text\\a.txt", buffer: Buffer.from("hello") },
    ],
    flows,
  );
  return environment;
};
const run = (ownerName: string, packName = ownerName) =>
  executeFlowsForPack(environment!.packPaths[ownerName], "", {}, packName);
const flowsDir = () => path.join(environment!.directory, "whmm_flows");
const out = (name: string) => path.join(flowsDir(), name);
const sameSet = (actual: string[], expected: string[]) =>
  expect(actual.map((p) => p.toLowerCase()).sort()).toEqual(expected.map((p) => p.toLowerCase()).sort());

describe("flow saves after a refused partial save", () => {
  it.each([
    ["refused first", ["refused", "clean"]],
    ["clean first", ["clean", "refused"]],
  ])("collects the clean pack and reports the refusal (%s)", async (_label, order) => {
    const branches = order.map((kind) =>
      kind === "refused"
        ? saveBranch("r", "main_units_tables", "refused_out")
        : saveBranch("c", "other_tables", "clean_out"),
    );
    await setup({ "owner.pack": [flowEntry(FLOW_A, graphOf(branches))] });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    sameSet(result.createdPackPaths, [out("clean_out.pack")]);
    expect(existsSync(out("clean_out.pack"))).toBe(true);
    expect(existsSync(out("refused_out.pack"))).toBe(false);
    expect(result.nativePatchFlowError).toBeUndefined();
    expect(result.notices).toHaveLength(1);
    expect(result.notices[0]).toContain("owner.pack");
    expect(result.notices[0]).toContain(FLOW_A);
    expect(result.notices[0]).toContain(PARTIAL);
    expect(result.flowOutcomes).toHaveLength(1);
    expect(result.flowOutcomes[0].status).toBe("refused");
  });

  it("loads nothing when a genuine failure sits beside the refusal", async () => {
    // A column selection with no input fails for a reason that is not a partial refusal.
    const graph = graphOf(
      [saveBranch("r", "main_units_tables", "refused_out"), saveBranch("c", "other_tables", "clean_out")],
      {
        nodes: [node("bad", "columnselection", { textValue: "val" })],
        connections: [],
      },
    );
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    expect(result.replacedPackPaths).toEqual([]);
    // The flow is recorded as failed: its saves are known (for withholding) but none of them loads.
    expect(result.flowOutcomes.map((outcome) => outcome.status)).toEqual(["failed"]);
    expect(result.notices).toEqual([]);
  });

  it("collects nothing when every save is refused", async () => {
    const graph = graphOf([
      saveBranch("r1", "main_units_tables", "refused_one"),
      saveBranch("r2", "main_units_tables", "refused_two"),
    ]);
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    expect(result.notices).toHaveLength(2);
    expect(existsSync(flowsDir()) ? existsSync(out("refused_one.pack")) : false).toBe(false);
  });

  it("does not count nodes skipped behind a refused save as failures", async () => {
    const graph = graphOf(
      [saveBranch("r", "main_units_tables", "refused_out"), saveBranch("c", "other_tables", "clean_out")],
      {
        nodes: [save("after_refused", "never_written")],
        connections: [edge("save_r", "after_refused")],
      },
    );
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    sameSet(result.createdPackPaths, [out("clean_out.pack")]);
    expect(existsSync(out("never_written.pack"))).toBe(false);
  });

  it("still runs a later flow of the same pack", async () => {
    await setup({
      "owner.pack": [
        flowEntry(FLOW_A, graphOf([saveBranch("r", "main_units_tables", "refused_out")])),
        flowEntry(FLOW_B, graphOf([saveBranch("c", "other_tables", "later_out")])),
      ],
    });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    sameSet(result.createdPackPaths, [out("later_out.pack")]);
    expect(result.flowOutcomes.map((outcome) => outcome.status).sort()).toEqual(["ok", "refused"]);
  });

  it("is unchanged when nothing is refused", async () => {
    await setup({
      "owner.pack": [
        flowEntry(FLOW_A, graphOf([saveBranch("c", "other_tables", "clean_one")])),
        flowEntry(FLOW_B, graphOf([saveBranch("d", "other_tables", "clean_two")])),
      ],
    });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(false);
    sameSet(result.createdPackPaths, [out("clean_one.pack"), out("clean_two.pack")]);
    expect(result.replacedPackPaths).toEqual([]);
    expect(result.notices).toEqual([]);
    expect(result.flowOutcomes.every((outcome) => outcome.status === "ok")).toBe(true);
  });
});

describe("Native Patch flows after a refused save", () => {
  it("aborts with the flow error and collects nothing when an active Native Patch node is involved", async () => {
    const graph = graphOf(
      [saveBranch("r", "main_units_tables", "refused_out"), saveBranch("c", "other_tables", "clean_out")],
      {
        nodes: [node("patch", "nativepatch", {})],
        connections: [edge("save_r", "patch")],
      },
    );
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    expect(result.nativePatchFlowError).toContain("owner.pack");
    expect(result.nativePatchFlowError).toContain(FLOW_A);
    expect(result.nativePatchFlowError).toContain("node patch");
    expect(result.hadErrors).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    expect(result.flowOutcomes).toEqual([]);
    expect(result.nativePatchContributions).toEqual([]);
  });

  it("does not abort for a disabled Native Patch node", async () => {
    const graph = graphOf(
      [saveBranch("r", "main_units_tables", "refused_out"), saveBranch("c", "other_tables", "clean_out")],
      {
        nodes: [node("patch", "nativepatch", { isDisabled: true })],
        connections: [edge("save_r", "patch")],
      },
    );
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    expect(result.nativePatchFlowError).toBeUndefined();
    expect(result.hadErrors).toBe(true);
    sameSet(result.createdPackPaths, [out("clean_out.pack")]);
  });
});

describe("replacements after a refused save", () => {
  const refusedReplacementFlow = () =>
    flowEntry(
      FLOW_A,
      graphOf([
        saveBranch("r", "main_units_tables", "refused_out"),
        replacementBranch("one"),
        saveBranch("c", "other_tables", "sibling_out"),
      ]),
    );

  it("withholds the replacement and keeps the original while a sibling save still loads", async () => {
    await setup({ "owner.pack": [refusedReplacementFlow()] });
    const result = await run("owner.pack");
    const source = environment!.packPaths["source.pack"];
    // The flow really produced a replacement of source.pack.
    expect(result.flowOutcomes[0].saves.some((s) => s.replacedPackPaths.includes(source))).toBe(true);
    sameSet(result.createdPackPaths, [out("sibling_out.pack")]);
    expect(result.replacedPackPaths).toEqual([]);

    const launch = finalizeFlowLaunchOutputs(result.createdPackPaths, result.flowOutcomes, result.notices);
    sameSet(launch.createdFlowPacks, [out("sibling_out.pack")]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(launch.notices.join("\n")).toContain("The original pack is loaded instead");
    expect(launch.notices.join("\n")).toContain("owner.pack");
    expect(launch.notices.join("\n")).toContain(FLOW_A);
    // The withheld file is moved aside, not deleted.
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(true);
    expect(existsSync(out("sibling_out.pack"))).toBe(true);
  });

  it("keeps the overwrite copy of a withheld replacement's source in the mod list", async () => {
    await setup({ "owner.pack": [refusedReplacementFlow()] });
    const result = await run("owner.pack");
    const source = environment!.packPaths["source.pack"];
    const launch = finalizeFlowLaunchOutputs(result.createdPackPaths, result.flowOutcomes, result.notices);
    const after = applyFlowReplacements(
      [
        { path: source, name: "source.pack" },
        { path: "other.pack", name: "other.pack" },
      ],
      [{ sourcePath: source, name: "source.pack" }],
      launch.replacedPackPaths,
    );
    expect(after.mods.map((mod) => mod.name)).toEqual(["source.pack", "other.pack"]);
    expect(after.overwriteEntries.map((entry) => entry.name)).toEqual(["source.pack"]);
  });

  it("still replaces the original for a fully successful replacement", async () => {
    await setup({ "owner.pack": [flowEntry(FLOW_A, graphOf([replacementBranch("one")]))] });
    const result = await run("owner.pack");
    const source = environment!.packPaths["source.pack"];
    expect(result.hadErrors).toBe(false);
    expect(result.replacedPackPaths).toEqual([source]);
    const launch = finalizeFlowLaunchOutputs(result.createdPackPaths, result.flowOutcomes, result.notices);
    sameSet(launch.createdFlowPacks, [out("source.pack")]);
    expect([...launch.replacedPackPaths]).toEqual([source]);
    const after = applyFlowReplacements(
      [{ path: source, name: "source.pack" }],
      [{ sourcePath: source, name: "source.pack" }],
      launch.replacedPackPaths,
    );
    expect(after.mods).toEqual([]);
    expect(after.overwriteEntries).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(true);
  });

  it.each([
    ["refused mod first", ["refused.pack", "clean.pack"]],
    ["refused mod last", ["clean.pack", "refused.pack"]],
  ])("withholds a clean mod's replacement that shares the output (%s)", async (_label, order) => {
    await setup({
      "refused.pack": [refusedReplacementFlow()],
      "clean.pack": [flowEntry(FLOW_B, graphOf([replacementBranch("two")]))],
    });
    const outcomes: FlowOutcome[] = [];
    const created: string[] = [];
    const notices: string[] = [];
    for (const owner of order) {
      const result = await run(owner);
      outcomes.push(...result.flowOutcomes);
      created.push(...result.createdPackPaths);
      notices.push(...result.notices);
    }
    const launch = finalizeFlowLaunchOutputs(created, outcomes, notices);
    // Both replacements wrote whmm_flows\source.pack, which may hold the refused flow's partial copy.
    expect(launch.createdFlowPacks.map((p) => path.basename(p))).toEqual(["sibling_out.pack"]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
  });
});

// A genuine node error: a column selection nobody feeds.
const failingNode = (id = "bad") => node(id, "columnselection", { textValue: "val" });
const failingBefore = (graph: Graph): Graph => ({
  nodes: [failingNode(), ...graph.nodes],
  connections: graph.connections,
});
/** The failing node runs after, and is fed by, the replacement save. */
const failingAfter = (graph: Graph): Graph => ({
  nodes: [...graph.nodes, failingNode()],
  connections: [...graph.connections, edge("save_one", "bad")],
});

describe("replacements after any failure of the flow", () => {
  const source = () => environment!.packPaths["source.pack"];
  const launchOf = (results: Array<Awaited<ReturnType<typeof run>>>, ops?: SetAsideOps) =>
    finalizeFlowLaunchOutputs(
      results.flatMap((result) => result.createdPackPaths),
      results.flatMap((result) => result.flowOutcomes),
      results.flatMap((result) => result.notices),
      ops,
    );

  it.each([
    ["a genuine failure before the save", "alone", failingBefore],
    ["a genuine failure after the save", "alone", failingAfter],
    ["a genuine failure before the save", "with a refusal", failingBefore],
    ["a genuine failure after the save", "with a refusal", failingAfter],
  ] as const)("withholds the replacement and loads nothing of the flow: %s, %s", async (_label, mix, place) => {
    const branches = [replacementBranch("one"), saveBranch("c", "other_tables", "sibling_out")];
    if (mix === "with a refusal") branches.push(saveBranch("r", "main_units_tables", "refused_out"));
    await setup({ "owner.pack": [flowEntry(FLOW_A, place(graphOf(branches)))] });
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    expect(result.flowOutcomes.map((outcome) => outcome.status)).toEqual(["failed"]);
    // The replacement was really saved, whatever side of the failure it was on.
    expect(result.flowOutcomes[0].saves.some((s) => s.replacedPackPaths.includes(source()))).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    expect(result.replacedPackPaths).toEqual([]);
    expect(result.notices).toEqual([]);

    const launch = launchOf([result]);
    expect(launch.error).toBeUndefined();
    expect(launch.createdFlowPacks).toEqual([]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(launch.notices).toHaveLength(1);
    expect(launch.notices[0]).toContain("because this flow failed");
    expect(launch.notices[0]).not.toMatch(/refused/);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(true);
    const after = applyFlowReplacements([{ path: source() }], [{ sourcePath: source() }], launch.replacedPackPaths);
    expect(after.mods).toEqual([{ path: source() }]);
    expect(after.overwriteEntries).toEqual([{ sourcePath: source() }]);
  });

  it("shows no notice for a failed flow that replaced nothing", async () => {
    await setup({
      "owner.pack": [flowEntry(FLOW_A, failingBefore(graphOf([saveBranch("c", "other_tables", "sibling_out")])))],
    });
    const result = await run("owner.pack");
    const launch = launchOf([result]);
    expect(launch.notices).toEqual([]);
    expect(launch.createdFlowPacks).toEqual([]);
    expect(launch.withheldOutputPaths).toEqual([]);
  });

  it.each([
    ["failed mod first", ["failed.pack", "clean.pack"]],
    ["failed mod last", ["clean.pack", "failed.pack"]],
  ])("withholds a clean mod's replacement of the same pack (%s)", async (_label, order) => {
    await setup({
      "failed.pack": [flowEntry(FLOW_A, failingAfter(graphOf([replacementBranch("one")])))],
      "clean.pack": [flowEntry(FLOW_B, graphOf([replacementBranch("two")]))],
    });
    const results = [];
    for (const owner of order) results.push(await run(owner));
    const launch = launchOf(results);
    expect(launch.createdFlowPacks).toEqual([]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(true);
    expect(launch.notices).toHaveLength(2);
    expect(launch.notices.filter((notice) => notice.includes("because this flow failed"))).toHaveLength(1);
    expect(launch.notices.filter((notice) => notice.includes("another withheld replacement"))).toHaveLength(1);
    const after = applyFlowReplacements([{ path: source() }], [{ sourcePath: source() }], launch.replacedPackPaths);
    expect(after.mods).toHaveLength(1);
  });

  it.each([
    ["failed mod first", ["failed.pack", "clean.pack"]],
    ["failed mod last", ["clean.pack", "failed.pack"]],
  ])("withholds a clean mod's plain output sharing the file of a failed replacement (%s)", async (_label, order) => {
    await setup({
      "failed.pack": [flowEntry(FLOW_A, failingAfter(graphOf([replacementBranch("one")])))],
      "clean.pack": [flowEntry(FLOW_B, graphOf([saveBranch("c", "other_tables", "source")]))],
    });
    const results = [];
    for (const owner of order) results.push(await run(owner));
    const launch = launchOf(results);
    expect(launch.createdFlowPacks).toEqual([]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(readFileSync(out("source.pack.withheld")).length).toBeGreaterThan(0);
  });

  it.each([
    ["failed mod first", ["failed.pack", "clean.pack"]],
    ["failed mod last", ["clean.pack", "failed.pack"]],
  ])("still loads a failed flow's plain output that a clean flow also wrote (%s)", async (_label, order) => {
    await setup({
      "failed.pack": [flowEntry(FLOW_A, failingBefore(graphOf([saveBranch("c", "other_tables", "shared_out")])))],
      "clean.pack": [flowEntry(FLOW_B, graphOf([saveBranch("d", "other_tables", "shared_out")]))],
    });
    const results = [];
    for (const owner of order) results.push(await run(owner));
    const launch = launchOf(results);
    sameSet(launch.createdFlowPacks, [out("shared_out.pack")]);
    expect(launch.notices).toEqual([]);
    expect(existsSync(out("shared_out.pack"))).toBe(true);
  });

  it("stops the launch when the withheld file cannot be moved and another pack loads", async () => {
    await setup({
      "failed.pack": [flowEntry(FLOW_A, failingAfter(graphOf([replacementBranch("one")])))],
      "clean.pack": [flowEntry(FLOW_B, graphOf([saveBranch("c", "other_tables", "clean_out")]))],
    });
    const results = [await run("failed.pack"), await run("clean.pack")];
    const failingRename: SetAsideOps = {
      exists: () => false,
      rename: () => {
        throw Object.assign(new Error("in use by another process"), { code: "EBUSY" });
      },
    };
    const launch = launchOf(results, failingRename);
    expect(launch.error).toContain(out("source.pack"));
    expect(launch.error).toContain("in use by another process");
    expect(existsSync(out("source.pack"))).toBe(true);
    expect(existsSync(out("source.pack.withheld"))).toBe(false);
  });

  it("only warns when the withheld file cannot be moved and nothing else loads", async () => {
    await setup({ "owner.pack": [flowEntry(FLOW_A, failingAfter(graphOf([replacementBranch("one")])))] });
    const result = await run("owner.pack");
    const failingRename: SetAsideOps = {
      exists: () => false,
      rename: () => {
        throw Object.assign(new Error("in use by another process"), { code: "EBUSY" });
      },
    };
    const launch = launchOf([result], failingRename);
    expect(launch.error).toBeUndefined();
    expect(launch.createdFlowPacks).toEqual([]);
    expect(launch.notices.join("\n")).toContain("in use by another process");
  });
});

describe("a graph-level error partway through a flow", () => {
  // The disabled node after the replacement save makes the (mocked) debug log throw outside any node.
  const brokenAfterSave = (): Graph => {
    const graph = graphOf([replacementBranch("one"), saveBranch("c", "other_tables", "sibling_out")]);
    graph.nodes.push(node("explode", "savechanges", { isDisabled: true }));
    graph.connections.push(edge("save_one", "explode"));
    return graph;
  };

  it("keeps the earlier saves for the launch and fails the flow", async () => {
    await setup({ "owner.pack": [flowEntry(FLOW_A, brokenAfterSave())] });
    const result = await run("owner.pack");
    const source = environment!.packPaths["source.pack"];
    expect(result.hadErrors).toBe(true);
    expect(result.flowOutcomes.map((outcome) => outcome.status)).toEqual(["failed"]);
    expect(result.flowOutcomes[0].saves.some((s) => s.replacedPackPaths.includes(source))).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    const launch = finalizeFlowLaunchOutputs(result.createdPackPaths, result.flowOutcomes, result.notices);
    expect(launch.notices.join("\n")).toContain("because this flow failed");
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(true);
  });

  it("leaves the returned result as it was: the same keys and empty results", async () => {
    await setup({ "owner.pack": [flowEntry(FLOW_A, brokenAfterSave())] });
    const graph = brokenAfterSave();
    const { run: graphRun } = await runGraph(graph.nodes, graph.connections);
    expect(Object.keys(graphRun).sort()).toEqual(
      ["error", "executionResults", "failureCount", "success", "successCount", "totalExecuted"].sort(),
    );
    expect(graphRun.success).toBe(false);
    expect(graphRun.executionResults.size).toBe(0);
    expect(graphRun.totalExecuted).toBe(0);
    expect(graphRun.error).toBe("injected graph-level failure");
    // The saves made before the error stay available to the launch, but not on the returned object.
    expect(getRetainedExecutionResults(graphRun)?.get("save_one")?.success).toBe(true);
  });
});

describe("Native Patch flows after any failure", () => {
  it("aborts for a genuine failure too", async () => {
    const graph = graphOf([replacementBranch("one")], {
      nodes: [failingNode(), node("patch", "nativepatch", {})],
      connections: [edge("bad", "patch")],
    });
    await setup({ "owner.pack": [flowEntry(FLOW_A, graph)] });
    const result = await run("owner.pack");
    expect(result.nativePatchFlowError).toContain("node patch");
    expect(result.hadErrors).toBe(true);
    expect(result.createdPackPaths).toEqual([]);
    expect(result.flowOutcomes).toEqual([]);
  });
});

describe("replacement saves whose write fails", () => {
  const failWrite = (file: string, onCall: number, bytes?: Buffer) => {
    writePlan.current = { file, onCall, bytes, calls: 0 };
  };
  const PARTIAL_BYTES = Buffer.from("TRUNCATED-PACK");
  const launchOf = (results: Array<Awaited<ReturnType<typeof run>>>) =>
    finalizeFlowLaunchOutputs(
      results.flatMap((result) => result.createdPackPaths),
      results.flatMap((result) => result.flowOutcomes),
      results.flatMap((result) => result.notices),
    );

  it("withholds a truncated replacement and loads the other mod's pack", async () => {
    await setup({
      "failed.pack": [flowEntry(FLOW_A, graphOf([replacementBranch("one")]))],
      "clean.pack": [flowEntry(FLOW_B, graphOf([saveBranch("c", "other_tables", "clean_out")]))],
    });
    failWrite("source.pack", 1, PARTIAL_BYTES);
    const results = [await run("failed.pack"), await run("clean.pack")];
    const launch = launchOf(results);
    expect(results[0].flowOutcomes.map((outcome) => outcome.status)).toEqual(["failed"]);
    expect(launch.error).toBeUndefined();
    sameSet(launch.createdFlowPacks, [out("clean_out.pack")]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(readFileSync(out("source.pack.withheld"))).toEqual(PARTIAL_BYTES);
    expect(launch.notices).toHaveLength(1);
    expect(launch.notices[0]).toContain("because this flow failed");
    expect(launch.notices[0]).not.toMatch(/refused/);
  });

  it("withholds an earlier good replacement of the same output by another mod", async () => {
    await setup({
      "clean.pack": [flowEntry(FLOW_B, graphOf([replacementBranch("two")]))],
      "failed.pack": [flowEntry(FLOW_A, graphOf([replacementBranch("one")]))],
    });
    failWrite("source.pack", 2, PARTIAL_BYTES);
    const results = [await run("clean.pack"), await run("failed.pack")];
    expect(results[0].flowOutcomes.map((outcome) => outcome.status)).toEqual(["ok"]);
    const launch = launchOf(results);
    expect(launch.createdFlowPacks).toEqual([]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(readFileSync(out("source.pack.withheld"))).toEqual(PARTIAL_BYTES);
  });

  it("withholds a good save to the same output that follows the failed write in one mod", async () => {
    await setup({
      "owner.pack": [
        flowEntry(FLOW_A, graphOf([replacementBranch("one")])),
        flowEntry(FLOW_B, graphOf([replacementBranch("two")])),
      ],
    });
    failWrite("source.pack", 1, PARTIAL_BYTES);
    const result = await run("owner.pack");
    expect(result.flowOutcomes.map((outcome) => outcome.status)).toEqual(["failed", "ok"]);
    const launch = launchOf([result]);
    expect(launch.createdFlowPacks).toEqual([]);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(true);
  });

  it("withholds nothing for a failed ordinary write", async () => {
    await setup({
      "owner.pack": [flowEntry(FLOW_A, graphOf([saveBranch("c", "other_tables", "ordinary_out")]))],
    });
    failWrite("ordinary_out.pack", 1, PARTIAL_BYTES);
    const result = await run("owner.pack");
    expect(result.hadErrors).toBe(true);
    expect(result.flowOutcomes[0].saves).toEqual([]);
    const launch = launchOf([result]);
    expect(launch.withheldOutputPaths).toEqual([]);
    expect(launch.notices).toEqual([]);
    expect(existsSync(out("ordinary_out.pack.withheld"))).toBe(false);
  });

  it("is quiet when the write failed before creating any file", async () => {
    await setup({ "owner.pack": [flowEntry(FLOW_A, graphOf([replacementBranch("one")]))] });
    failWrite("source.pack", 1);
    const result = await run("owner.pack");
    const launch = launchOf([result]);
    expect(launch.error).toBeUndefined();
    expect(launch.withheldOutputPaths).toEqual([out("source.pack")]);
    expect(existsSync(out("source.pack"))).toBe(false);
    expect(existsSync(out("source.pack.withheld"))).toBe(false);
    expect([...launch.replacedPackPaths]).toEqual([]);
    expect(launch.notices).toHaveLength(1);
  });

  it("leaves the failed node result exactly as it was", async () => {
    await setup({});
    failWrite("source.pack", 1, PARTIAL_BYTES);
    const graph = graphOf([replacementBranch("one")]);
    const { run: graphRun } = await runGraph(graph.nodes, graph.connections);
    const result = graphRun.executionResults.get("save_one") as any;
    expect(Object.keys(result).sort()).toEqual(["error", "success"]);
    expect(result).toEqual({ success: false, error: "Failed to save pack file: disk full" });
    // The same object the renderer would get is the one the launch can look up.
    expect(getFailedReplacementSave(result)?.replacedPackPaths).toEqual([environment!.packPaths["source.pack"]]);
  });
});
