import { readFile } from "node:fs/promises";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

import { createFlowExecutionContext } from "../../src/flowExecutionSupport";
import { executeNodeAction, resolveEffectiveTableRows, resetCounterTracking } from "../../src/nodeExecutor";
import type { EffectiveRowProvenance } from "../../src/nodeExecutor";
import {
  CLEAN,
  UNTRUSTED_INPUT,
  createTaintScope,
  dataWhole,
  finalizeResultTaint,
  getResultTaint,
  isPartialSaveRefusal,
  recordPartialFile,
  runInTaintScope,
  setNarrowedOutput,
  type DataTaint,
} from "../../src/nodeGraph/partialFlowTaint";
import { readPack } from "../../src/packFileSerializer";
import type { PackedFile } from "../../src/packFileTypes";
import {
  createEnvironment,
  dbBytes,
  edge,
  node,
  registerSchema,
  restoreEnvironment,
  runGraph,
  saveNode,
  snapshotDirectory,
  sourceEdges,
  sourceNodes,
  twoColumnSchema,
  type TestEnvironment,
} from "../helpers/partialFlowFixtures";

vi.mock("../../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));

let environment: TestEnvironment | undefined;
afterEach(async () => {
  await environment?.cleanup();
  environment = undefined;
  restoreEnvironment();
});

const PARTIAL = "db\\main_units_tables\\b_partial";
const ZERO_ROW_PARTIAL = "db\\main_units_tables\\b_zero";
const BEATEN_BY_PARTIAL = "db\\main_units_tables\\c_complete";
const ALWAYS_BEATS_PARTIAL = "db\\main_units_tables\\a_first";
const OTHER = "db\\other_tables\\complete";

/** Two complete rows, then the file stops partway through a third. */
const partialBytes = () =>
  dbBytes(
    [
      ["p1", "x"],
      ["p2", "y"],
    ],
    3,
  );
/** The file stops before its first row. */
const zeroRowBytes = () => dbBytes([], 1);
const completeBytes = (key: string, val = "z") => dbBytes([[key, val]]);

const setup = async (
  entries: Array<{ name: string; buffer: Buffer }>,
  extraPacks: Record<string, Array<{ name: string; buffer: Buffer }>> = {},
) => {
  registerSchema("main_units_tables", twoColumnSchema());
  registerSchema("other_tables", twoColumnSchema());
  environment = await createEnvironment(entries, extraPacks);
  return environment;
};

const packNames = async (packPath: string) =>
  (await readPack(packPath, { skipParsingTables: true })).packedFiles.map((file) => file.name).sort();
const packContains = async (packPath: string, text: string) => (await readFile(packPath)).includes(Buffer.from(text));
const outputPath = (env: TestEnvironment, name: string) => path.join(env.dataDirectory, `${name}.pack`);

const multiFilter = (id: string, splits: Record<string, string>) =>
  node(id, "multifilter", {
    selectedColumn: "key",
    splitValues: Object.entries(splits).map(([splitId, value]) => ({ id: splitId, value, enabled: true })),
  });

describe("partial table flow reads", () => {
  it("lets a filter use the complete rows of a partial table, but refuses to save the result", async () => {
    const env = await setup([{ name: PARTIAL, buffer: partialBytes() }]);
    const before = await snapshotDirectory(env.directory);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables"),
        node("filter", "filter", { filters: [{ column: "val", value: "x", operator: "AND", matchMode: "full" }] }),
        saveNode("save", "out"),
      ],
      [...sourceEdges(), edge("select", "filter"), edge("filter", "save")],
    );
    expect(result("select").success).toBe(true);
    const selected = result("select").data.tables;
    expect(selected).toHaveLength(1);
    expect(selected[0].table.parseError).toBeTruthy();
    expect(result("filter").success).toBe(true);
    expect(result("filter").data.tables[0].table.schemaFields.map((cell: any) => cell.resolvedKeyValue)).toEqual([
      "p1",
      "x",
    ]);
    expect(result("save")).toMatchObject({
      success: false,
      error: expect.stringContaining(`partial table '${PARTIAL}'`),
    });
    expect(result("save").error).toContain(env.packPath);
    expect(isPartialSaveRefusal(result("save"))).toBe(true);
    expect(await snapshotDirectory(env.directory)).toEqual(before);
  });

  it("lets a lookup join a partial table, and refuses to save the join", async () => {
    const env = await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("p1") },
    ]);
    const before = await snapshotDirectory(env.directory);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables"),
        node("selectOther", "tableselection", { textValue: "other_tables" }),
        node("index", "indextable", { indexColumns: ["key"] }),
        node("lookup", "lookup", {
          lookupColumn: "key",
          joinType: "inner",
          indexColumns: ["key"],
          indexJoinColumn: "",
        }),
        saveNode("save", "joined"),
      ],
      [
        ...sourceEdges(),
        edge("packs", "selectOther"),
        edge("selectOther", "index"),
        edge("select", "lookup", undefined, "input-source"),
        edge("index", "lookup", undefined, "input-index"),
        edge("lookup", "save"),
      ],
    );
    expect(result("lookup").success).toBe(true);
    expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(await snapshotDirectory(env.directory)).toEqual(before);
  });

  it.each([
    ["the partial branch runs first", true],
    ["the clean branch runs first", false],
  ])("saves an unrelated complete table while the partial one is refused (%s)", async (_label, partialFirst) => {
    const env = await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    const branches = [edge("select", "save_partial"), edge("select", "remove"), edge("remove", "save_clean")];
    if (!partialFirst) branches.reverse();
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables\nother_tables"),
        node("remove", "removetables", { tablesToRemove: ["main_units_tables"] }),
        saveNode("save_partial", "partial_out"),
        saveNode("save_clean", "clean_out"),
      ],
      [...sourceEdges(), ...branches],
    );
    expect(result("save_partial")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(result("save_clean").success).toBe(true);
    expect(await packNames(outputPath(env, "clean_out"))).toEqual([expect.stringMatching(/^db\\other_tables\\/)]);
    expect(await packContains(outputPath(env, "clean_out"), "o1")).toBe(true);
    expect(await packContains(outputPath(env, "clean_out"), "p1")).toBe(false);
    await expect(readFile(outputPath(env, "partial_out"))).rejects.toThrow();
  });

  it("separates tables from one selection with a multi-filter, per output handle", async () => {
    const env = await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables\nother_tables"),
        multiFilter("split", { fromPartial: "p1", fromOther: "o1" }),
        saveNode("save_partial", "partial_out"),
        saveNode("save_clean", "clean_out"),
      ],
      [
        ...sourceEdges(),
        edge("select", "split"),
        edge("split", "save_partial", "fromPartial"),
        edge("split", "save_clean", "fromOther"),
      ],
    );
    expect(result("split").success).toBe(true);
    expect(result("save_partial")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(result("save_clean").success).toBe(true);
    expect(await packContains(outputPath(env, "clean_out"), "o1")).toBe(true);
  });

  it("keeps the else output of a filter tied to the entries it was built from", async () => {
    const env = await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    // Every row of the partial table matches, so only the complete table has rows left for else.
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables\nother_tables"),
        node("filter", "filter", { filters: [{ column: "key", value: "p", operator: "AND", matchMode: "partial" }] }),
        saveNode("save_match", "match_out"),
        saveNode("save_else", "else_out"),
      ],
      [...sourceEdges(), edge("select", "filter"), edge("filter", "save_match"), edge("filter", "save_else", "else")],
    );
    expect(result("save_match")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(result("save_else").success).toBe(true);
    expect(await packNames(outputPath(env, "else_out"))).toEqual([expect.stringMatching(/^db\\other_tables\\/)]);
  });

  it("refuses an else output that is empty because the partial table matched every row it has", async () => {
    await setup([{ name: PARTIAL, buffer: partialBytes() }]);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables"),
        node("filter", "filter", { filters: [{ column: "key", value: "p", operator: "AND", matchMode: "partial" }] }),
        saveNode("save_else", "else_out"),
      ],
      [...sourceEdges(), edge("select", "filter"), edge("filter", "save_else", "else")],
    );
    expect(result("save_else")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(isPartialSaveRefusal(result("save_else"))).toBe(true);
  });
});

describe("effective rows across partial files", () => {
  const separate = (key: string) => [multiFilter("split", { only: key }), saveNode("save", "out")];

  it("taints a complete table that a partial one with no rows could have beaten", async () => {
    const env = await setup([
      { name: ZERO_ROW_PARTIAL, buffer: zeroRowBytes() },
      { name: BEATEN_BY_PARTIAL, buffer: completeBytes("c1") },
    ]);
    const { result } = await runGraph(
      [...sourceNodes("main_units_tables"), ...separate("c1")],
      [...sourceEdges(), edge("select", "split"), edge("split", "save", "only")],
    );
    expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(ZERO_ROW_PARTIAL) });
    await expect(readFile(outputPath(env, "out"))).rejects.toThrow();
  });

  it("saves a complete table that always beats the partial one", async () => {
    const env = await setup([
      { name: ZERO_ROW_PARTIAL, buffer: zeroRowBytes() },
      { name: ALWAYS_BEATS_PARTIAL, buffer: completeBytes("a1") },
    ]);
    const { result } = await runGraph(
      [...sourceNodes("main_units_tables"), ...separate("a1")],
      [...sourceEdges(), edge("select", "split"), edge("split", "save", "only")],
    );
    expect(result("save").success).toBe(true);
    expect(await packContains(outputPath(env, "out"), "a1")).toBe(true);
  });

  it("decides a tie between equal file names by selection order", async () => {
    const entries = (buffer: Buffer) => [{ name: "db\\main_units_tables\\same", buffer }];
    const env = await setup(entries(partialBytes()), { "second.pack": entries(completeBytes("s1")) });
    const run = async (packs: string, key: string) => {
      const graph = await runGraph(
        [...sourceNodes("main_units_tables", packs), ...separate(key)],
        [...sourceEdges(), edge("select", "split"), edge("split", "save", "only")],
      );
      return graph.result("save");
    };
    // The partial file comes first and keeps its rows on a tie: it could have beaten the complete one.
    expect(await run("source.pack\nsecond.pack", "s1")).toMatchObject({ success: false });
    // The complete file comes first and keeps its rows on a tie: nothing the partial file lacks can matter.
    expect((await run("second.pack\nsource.pack", "s1")).success).toBe(true);
    expect(env.packPaths["second.pack"]).toBeTruthy();
  });

  const entry = (name: string, partial: boolean, schemaFields: any[] | undefined, withKey = true): any => ({
    name: "db\\main_units_tables",
    fileName: name,
    sourceFile: { name: "source.pack", path: "source.pack" },
    table: {
      name,
      ...(partial ? { readOnly: true, parseError: "Truncated" } : {}),
      tableSchema: { version: 0, fields: [{ name: "key", is_key: withKey }] },
      ...(schemaFields ? { schemaFields } : {}),
    },
  });
  const cell = (value: string) => ({
    name: "key",
    type: "StringU8",
    fields: [{ type: "String", val: value }],
    resolvedKeyValue: value,
    isKey: true,
  });

  it("works out which complete table a partial one taints before empty tables are dropped", () => {
    const entries = [
      entry("db\\main_units_tables\\b_empty_partial", true, []),
      entry("db\\main_units_tables\\c_complete", false, [cell("c1")]),
      entry("db\\main_units_tables\\a_first", false, [cell("a1")]),
    ];
    const provenance: EffectiveRowProvenance = { sourceIndex: [], inputTaint: [], ghost: CLEAN };
    const tables = resolveEffectiveTableRows(entries, undefined, provenance);
    // The partial table has no rows left and is gone, yet it still decides rows of c_complete.
    expect(tables.map((table) => table.fileName)).toEqual([
      "db\\main_units_tables\\c_complete",
      "db\\main_units_tables\\a_first",
    ]);
    expect(provenance.sourceIndex).toEqual([1, 2]);
    expect(provenance.inputTaint[1].map((source) => source.file)).toEqual(["db\\main_units_tables\\b_empty_partial"]);
    expect(provenance.inputTaint[2]).toEqual([]);
    // Other complete tables of the same logical table survive, so the vanished partial one is not a ghost.
    expect(provenance.ghost).toEqual([]);
  });

  it("keeps the taint of a partial table that vanished and left nothing of its table behind", () => {
    const provenance: EffectiveRowProvenance = { sourceIndex: [], inputTaint: [], ghost: CLEAN };
    const tables = resolveEffectiveTableRows(
      [entry("db\\main_units_tables\\only_partial", true, [])],
      undefined,
      provenance,
    );
    expect(tables).toEqual([]);
    expect(provenance.ghost.map((source) => source.file)).toEqual(["db\\main_units_tables\\only_partial"]);
  });

  it("ignores a partial table when the schema has no key column", () => {
    const provenance: EffectiveRowProvenance = { sourceIndex: [], inputTaint: [], ghost: CLEAN };
    resolveEffectiveTableRows(
      [
        entry("db\\main_units_tables\\b_partial", true, [cell("p")], false),
        entry("db\\main_units_tables\\c_complete", false, [cell("c1")], false),
      ],
      undefined,
      provenance,
    );
    expect(provenance.inputTaint[1]).toEqual([]);
  });
});

describe("safe default", () => {
  it("blocks the save after a node that does nothing special", async () => {
    await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    const graph = (tables: string) =>
      runGraph(
        [
          ...sourceNodes(tables),
          node("dedupe", "deduplicate", { dedupeByColumns: ["key"] }),
          saveNode("save", "dedupe_out"),
        ],
        [...sourceEdges(), edge("select", "dedupe"), edge("dedupe", "save")],
      );
    expect((await graph("main_units_tables")).result("save")).toMatchObject({
      success: false,
      error: expect.stringContaining(PARTIAL),
    });
    // Nothing partial in, nothing blocked.
    expect((await graph("other_tables")).result("save").success).toBe(true);
  });

  it("blocks text built from a partial table", async () => {
    await setup([{ name: PARTIAL, buffer: partialBytes() }]);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables"),
        node("group", "groupbycolumns", { selectedColumn1: "key", selectedColumn2: "val" }),
        node("text", "groupedcolumnstotext", { pattern: "{0}: {1}", joinSeparator: "," }),
        // These two read no table at all, so the taint can only arrive through their input.
        node("surround", "textsurround", { textValue: "[", groupedTextSelection: "Text" }),
        node("append", "appendtext", { beforeText: "a", afterText: "b", groupedTextSelection: "Text" }),
        saveNode("save", "text_out", { packedFileName: "out.txt" }),
      ],
      [
        ...sourceEdges(),
        edge("select", "group"),
        edge("group", "text"),
        edge("text", "surround"),
        edge("surround", "append"),
        edge("append", "save"),
      ],
    );
    expect(result("text").data?.type).toBe("Text");
    expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
  });

  it("blocks multi-output results of a node that does nothing special", async () => {
    await setup([{ name: PARTIAL, buffer: partialBytes() }]);
    const { result } = await runGraph(
      [
        ...sourceNodes("main_units_tables"),
        node("generate", "generaterows", {
          transformations: [
            { sourceColumn: "key", transformationType: "none", outputColumnName: "key", targetTableHandleId: "out" },
            { sourceColumn: "val", transformationType: "none", outputColumnName: "val", targetTableHandleId: "out" },
          ],
          outputTables: [
            { handleId: "out", name: "out", existingTableName: "main_units_tables", columnMapping: ["key", "val"] },
          ],
          DBNameToDBVersions: { main_units_tables: [twoColumnSchema()] },
        }),
        saveNode("save", "generated_out"),
      ],
      [...sourceEdges(), edge("select", "generate"), edge("generate", "save", "out")],
    );
    expect(result("generate").success).toBe(true);
    expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
  });

  it("treats a result with no taint record as unverified", () => {
    const record = getResultTaint({ success: true });
    expect(dataWhole(record.data)[0]).toMatchObject({ unverified: true });
  });

  it("blocks a save that merges a partial input after a clean one", async () => {
    await setup([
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
    ]);
    const branch = (id: string, tables: string) => [
      node(`select_${id}`, "tableselection", { textValue: tables }),
      node(`column_${id}`, "columnselection", { textValue: "val" }),
      node(`adjust_${id}`, "numericadjustment", { textValue: "42" }),
    ];
    const edges = (id: string) => [
      edge("packs", `select_${id}`),
      edge(`select_${id}`, `column_${id}`),
      edge(`column_${id}`, `adjust_${id}`),
    ];
    const run = (cleanFirst: boolean) => {
      const merges = [edge("adjust_clean", "merge"), edge("adjust_partial", "merge")];
      if (!cleanFirst) merges.reverse();
      return runGraph(
        [
          node("packs", "packedfiles", { textValue: "source.pack" }),
          ...branch("clean", "other_tables"),
          ...branch("partial", "main_units_tables"),
          node("merge", "mergechanges"),
          saveNode("save", cleanFirst ? "merged_a" : "merged_b"),
        ],
        [...edges("clean"), ...edges("partial"), ...merges, edge("merge", "save")],
      );
    };
    for (const cleanFirst of [true, false]) {
      const { result } = await run(cleanFirst);
      expect(result("merge").success).toBe(true);
      expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
      expect(isPartialSaveRefusal(result("save"))).toBe(true);
    }
  });
});

describe("narrowed outputs", () => {
  it("does not let a same-named file from another pack cover a read", () => {
    const file = { name: PARTIAL, parseError: "stopped" };
    const scope = createTaintScope({});
    runInTaintScope(scope, () => {
      recordPartialFile(file, "C:\\mods\\b.pack");
      setNarrowedOutput({
        data: { base: CLEAN, tables: [[{ file: PARTIAL, pack: "C:\\mods\\a.pack", reason: "stopped" }], CLEAN] },
      });
    });
    expect(finalizeResultTaint(scope).data.base).toEqual([
      { file: PARTIAL, pack: "C:\\mods\\b.pack", reason: "stopped" },
    ]);
  });
});

describe("caches, concurrency and counters", () => {
  const selectRequest = (nodeId: string, tables: string, context: ReturnType<typeof createFlowExecutionContext>) => ({
    nodeId,
    nodeType: "tableselection",
    textValue: tables,
    inputData: { type: "PackFiles", files: [{ name: "source.pack", path: environment!.packPath, loaded: true }] },
    executionContext: context,
  });
  const sources = (taint: DataTaint) => dataWhole(taint).map((source) => source.file);

  it("still records a partial table when a later node or flow is served from the caches", async () => {
    await setup([{ name: PARTIAL, buffer: partialBytes() }]);
    const context = createFlowExecutionContext();
    const nodes = [
      ...sourceNodes("main_units_tables"),
      node("select_again", "tableselection", { textValue: "main_units_tables" }),
      saveNode("save_first", "first_out"),
      saveNode("save_second", "second_out"),
    ];
    const connections = [
      ...sourceEdges(),
      edge("packs", "select_again"),
      edge("select", "save_first"),
      edge("select_again", "save_second"),
    ];
    for (let flow = 0; flow < 2; flow++) {
      const { result } = await runGraph(nodes, connections, context);
      expect(result("save_first")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
      expect(result("save_second")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    }
    expect(context.tableFilesByPackAndTable.size).toBeGreaterThan(0);
  });

  it("keeps the reads of nodes that run at the same time apart", async () => {
    await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    const context = createFlowExecutionContext();
    const [partial, clean, partialAgain] = await Promise.all([
      executeNodeAction(selectRequest("a", "main_units_tables", context)),
      executeNodeAction(selectRequest("b", "other_tables", context)),
      executeNodeAction(selectRequest("c", "main_units_tables", context)),
    ]);
    expect(sources(getResultTaint(partial).data)).toEqual([PARTIAL]);
    expect(sources(getResultTaint(clean).data)).toEqual([]);
    expect(sources(getResultTaint(partialAgain).data)).toEqual([PARTIAL]);
  });

  it("carries counter taint across flows until the counters are reset", async () => {
    await setup([
      { name: PARTIAL, buffer: partialBytes() },
      { name: OTHER, buffer: completeBytes("o1") },
    ]);
    const generate = node("generate", "generaterows", {
      transformations: [
        { sourceColumn: "key", transformationType: "none", outputColumnName: "key", targetTableHandleId: "out" },
        {
          sourceColumn: "key",
          transformationType: "counter",
          startNumber: 100,
          outputColumnName: "val",
          targetTableHandleId: "out",
        },
      ],
      outputTables: [
        { handleId: "out", name: "out", existingTableName: "main_units_tables", columnMapping: ["key", "val"] },
      ],
      DBNameToDBVersions: { main_units_tables: [twoColumnSchema()] },
    });
    const flow = (tables: string, resetCounters: boolean, packName: string) =>
      runGraph(
        [...sourceNodes(tables), generate, saveNode("save", packName)],
        [...sourceEdges(), edge("select", "generate"), edge("generate", "save", "out")],
        createFlowExecutionContext(),
        resetCounters,
      );
    resetCounterTracking();
    expect((await flow("main_units_tables", true, "counter_a")).result("save").success).toBe(false);
    // A second flow on clean data, sharing the counter state of the first, depends on numbers the partial rows used.
    const shared = await flow("other_tables", false, "counter_b");
    expect(shared.result("generate").success).toBe(true);
    expect(shared.result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    // A fresh run starts from fresh counters.
    const fresh = await flow("other_tables", true, "counter_c");
    expect(fresh.result("save").success).toBe(true);
  });
});
