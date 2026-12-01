import { dirname, join } from "node:path";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../../src/appData";
import { createFlowExecutionContext } from "../../src/flowExecutionSupport";
import { executeNodeAction } from "../../src/nodeExecutor";
import { dataWhole, getResultTaint } from "../../src/nodeGraph/partialFlowTaint";
import { getNativeBinding } from "../../src/native/loader";
import { buildVanillaDbCacheExactNative } from "../../src/vanillaDbCache/exactBuild";
import { createMemorySource, openVanillaDbCache } from "../../src/vanillaDbCache/read";
import { schemaJson } from "../helpers/vanillaCacheSynthetic";
import { buildDbTables, dbDefinitions, dbIdentity, prepareDbInput } from "../helpers/vanillaDbCacheFixtures";
import type { AmendedSchemaField, DBVersion, PackedFile } from "../../src/packFileTypes";
import {
  createEnvironment,
  dbBytes,
  edge,
  field,
  node,
  registerSchema,
  restoreEnvironment,
  runGraph,
  saveNode,
  sourceEdges,
  sourceNodes,
  twoColumnSchema,
  writeTestPack,
  type TestEnvironment,
} from "../helpers/partialFlowFixtures";

vi.mock("../../src/native/zstd", () => ({
  decompress: vi.fn(async (input: Uint8Array) => input),
}));
vi.mock("electron-is-dev", () => ({
  default: false,
}));
// The vanilla DB cache needs Electron's app object; a temp db.pack is not vanilla anyway.
vi.mock("../../src/vanillaDbCache/store", async () => {
  const actual = await vi.importActual<typeof import("../../src/vanillaDbCache/store")>(
    "../../src/vanillaDbCache/store",
  );
  return { ...actual, readVanillaPackFromCache: vi.fn(async () => undefined) };
});

let environment: TestEnvironment | undefined;
const originalDataFolder = appData.gamesToGameFolderPaths.wh3.dataFolder;
afterEach(async () => {
  await environment?.cleanup();
  environment = undefined;
  appData.gamesToGameFolderPaths.wh3.dataFolder = originalDataFolder;
  restoreEnvironment();
});

const OTHER = "db\\other_tables\\complete";
const completeBytes = (key: string, val = "30") => dbBytes([[key, val]]);
const files = (taint: Parameters<typeof dataWhole>[0]) => dataWhole(taint).map((source) => source.file);

describe("Deduplicate against vanilla", () => {
  it.each([
    ["a partial vanilla table", dbBytes([["o1", "v"]], 2), false],
    ["a complete vanilla table", dbBytes([["o1", "v"]]), true],
  ])("treats %s", async (_label, vanillaBytes, saves) => {
    registerSchema("other_tables", twoColumnSchema());
    environment = await createEnvironment([{ name: OTHER, buffer: completeBytes("o1") }]);
    const vanillaFolder = dirname(environment.packPath);
    await writeTestPack(join(vanillaFolder, "db.pack"), [{ name: "db\\other_tables\\vanilla", buffer: vanillaBytes }]);
    appData.gamesToGameFolderPaths.wh3.dataFolder = vanillaFolder;

    const { result } = await runGraph(
      [
        ...sourceNodes("other_tables"),
        node("dedupe", "deduplicate", { dedupeByColumns: ["key"], dedupeAgainstVanilla: true }),
        saveNode("save", "dedupe_out"),
      ],
      [...sourceEdges(), edge("select", "dedupe"), edge("dedupe", "save")],
    );
    expect(result("dedupe").success).toBe(true);
    if (saves) {
      expect(result("save").success).toBe(true);
    } else {
      expect(result("save")).toMatchObject({
        success: false,
        error: expect.stringContaining("db\\other_tables\\vanilla"),
      });
      expect(result("save").error).toContain(join(vanillaFolder, "db.pack"));
    }
  });
});

describe("Deep Clone", () => {
  const rowCell = (value: string): AmendedSchemaField[] => [
    { name: "unit", type: "StringU8", fields: [{ type: "String", val: value }], resolvedKeyValue: value, isKey: true },
  ];
  const schema: DBVersion = { version: 1, fields: [{ ...field("unit"), is_key: true }] };
  const cloneRequest = (table: Partial<PackedFile>, sourceFiles: any[] = []) => ({
    nodeId: "deepclone",
    nodeType: "deepclone",
    textValue: "",
    config: {
      cloneTree: {
        table: "main_units_tables",
        keyColumn: "unit",
        linkColumn: "",
        direction: "forward",
        selected: true,
        children: [],
      },
      nameTemplate: "{original}_clone",
      useModdersPrefix: false,
      generateLoc: sourceFiles.length > 0,
      autoFollowReferences: false,
    },
    inputData: {
      type: "TableSelection",
      tables: [
        {
          name: "main_units_tables",
          fileName: "db\\main_units_tables\\data__",
          sourceFile: { name: "input.pack", path: "input.pack", loaded: true },
          table: {
            name: "db\\main_units_tables\\data__",
            file_size: 0,
            start_pos: 0,
            version: 1,
            tableSchema: schema,
            schemaFields: rowCell("u1"),
            ...table,
          } as PackedFile,
        },
      ],
      sourceFiles,
      tableCount: 1,
    },
  });

  it("clones the complete rows of a partial table and carries its taint onto the clones", async () => {
    const result = await executeNodeAction(cloneRequest({ readOnly: true, parseError: "Truncated I32 field" }));
    expect(result.success).toBe(true);
    expect(files(getResultTaint(result).data)).toEqual(["db\\main_units_tables\\data__"]);
  });

  it("stays clean for a complete table", async () => {
    const result = await executeNodeAction(cloneRequest({}));
    expect(result.success).toBe(true);
    expect(files(getResultTaint(result).data)).toEqual([]);
  });

  it("carries the taint of a partial localisation file used for generated text", async () => {
    registerSchema("main_units_tables", twoColumnSchema());
    environment = await createEnvironment([]);
    const locPackPath = join(dirname(environment.packPath), "loc.pack");
    // Not a LOC header: the reader marks the file partial and keeps whatever rows it could read.
    await writeTestPack(locPackPath, [{ name: "text\\db\\bad.loc", buffer: Buffer.alloc(24, 7) }]);
    appData.gamesToGameFolderPaths.wh3.dataFolder = dirname(environment.packPath);
    const result = await executeNodeAction({
      ...cloneRequest({}, [{ name: "loc.pack", path: locPackPath, loaded: true }]),
      executionContext: createFlowExecutionContext(),
    });
    expect(result.success).toBe(true);
    expect(files(getResultTaint(result).data)).toEqual(["text\\db\\bad.loc"]);
    expect(dataWhole(getResultTaint(result).data)[0].pack).toBe(locPackPath);
  });
});

describe("Reverse Reference Lookup", () => {
  const referencing = (name: string): DBVersion => ({
    version: 0,
    fields: [field(name === "key" ? "key" : "key"), { ...field("ref"), is_reference: ["other_tables", "key"] }],
  });

  const run = async (reverseTable: string, mainUnitsReferences: boolean) => {
    registerSchema("other_tables", twoColumnSchema());
    registerSchema("ref_tables", referencing("key"));
    registerSchema("main_units_tables", mainUnitsReferences ? referencing("key") : twoColumnSchema());
    environment = await createEnvironment([
      { name: OTHER, buffer: completeBytes("o1") },
      { name: "db\\ref_tables\\complete", buffer: completeBytes("r1", "o1") },
      { name: "db\\main_units_tables\\partial", buffer: dbBytes([["m1", "o1"]], 2) },
    ]);
    return runGraph(
      [
        ...sourceNodes("other_tables"),
        node("reverse", "reversereferencelookup", {
          selectedReverseTable: reverseTable,
          includeBaseGame: false,
          connectedTableName: "other_tables",
        }),
        saveNode("save", "reverse_out"),
      ],
      [...sourceEdges(), edge("select", "reverse"), edge("reverse", "save")],
    );
  };

  it("stays clean when only the schema probe touches a partial table", async () => {
    const { result } = await run("", false);
    expect(result("reverse").success).toBe(true);
    expect(result("reverse").data.tables.map((table: any) => table.name)).toEqual(["db\\ref_tables\\complete"]);
    expect(result("save").success).toBe(true);
  });

  it("is tainted once the partial table's rows are read", async () => {
    const { result } = await run("main_units_tables", true);
    expect(result("reverse").success).toBe(true);
    expect(result("save")).toMatchObject({
      success: false,
      error: expect.stringContaining("db\\main_units_tables\\partial"),
    });
  });
});

describe("a partial table with no rows at all", () => {
  it("still makes a lookup result partial, on the first read and when the flow context is reused", async () => {
    registerSchema("other_tables", twoColumnSchema());
    registerSchema("main_units_tables", {
      version: 0,
      fields: [field("key"), { ...field("ref"), is_reference: ["other_tables", "key"] }],
    });
    environment = await createEnvironment([
      { name: OTHER, buffer: completeBytes("o1") },
      // Stops inside the header: no schema, no rows to read, but rows that referenced the input are missing.
      { name: "db\\main_units_tables\\zero", buffer: Buffer.from([0]) },
    ]);
    const context = createFlowExecutionContext();
    const nodes = [
      ...sourceNodes("other_tables"),
      node("reverse", "reversereferencelookup", {
        selectedReverseTable: "main_units_tables",
        includeBaseGame: false,
        connectedTableName: "other_tables",
      }),
      saveNode("save", "zero_rows_out"),
    ];
    const connections = [...sourceEdges(), edge("select", "reverse"), edge("reverse", "save")];
    for (const pass of ["first read", "context reused"]) {
      const { result } = await runGraph(nodes, connections, context);
      expect(result("reverse").success, pass).toBe(true);
      expect(result("reverse").data.tables, pass).toEqual([]);
      expect(result("save"), pass).toMatchObject({
        success: false,
        error: expect.stringContaining("db\\main_units_tables\\zero"),
      });
    }
  });
});

describe("table cache hits", () => {
  it("record a partial table that a node only finds in the flow's table cache", async () => {
    registerSchema("other_tables", twoColumnSchema());
    registerSchema("main_units_tables", {
      version: 0,
      fields: [field("key"), { ...field("ref"), is_reference: ["other_tables", "key"] }],
    });
    environment = await createEnvironment([{ name: OTHER, buffer: completeBytes("o1") }]);
    const context = createFlowExecutionContext();
    // As left behind by an earlier node of the same flow: a partial file with no rows or schema to read.
    context.tableFilesByPackAndTable.set(`${environment.packPath}|db\\main_units_tables`, [
      {
        name: "db\\main_units_tables\\seeded",
        file_size: 0,
        start_pos: 0,
        readOnly: true,
        parseError: "Truncated",
      } as PackedFile,
    ]);
    const { result } = await runGraph(
      [
        ...sourceNodes("other_tables"),
        node("reverse", "reversereferencelookup", {
          selectedReverseTable: "main_units_tables",
          includeBaseGame: false,
          connectedTableName: "other_tables",
        }),
        saveNode("save", "cached_out"),
      ],
      [...sourceEdges(), edge("select", "reverse"), edge("reverse", "save")],
      context,
    );
    expect(result("reverse").data.tables).toEqual([]);
    expect(result("save")).toMatchObject({
      success: false,
      error: expect.stringContaining("db\\main_units_tables\\seeded"),
    });
  });
});

describe.skipIf(!getNativeBinding())("vanilla DB cache", () => {
  it("never holds a truncated table, so a flow cannot be served one as complete", async () => {
    const binding = getNativeBinding()!;
    const directory = await mkdtemp(join(tmpdir(), "whmm-partial-vanilla-cache-"));
    try {
      const input = await prepareDbInput(directory, buildDbTables());
      const built = await buildVanillaDbCacheExactNative(binding, {
        ...input,
        nativeSchema: binding.NativeSchema.fromJson(schemaJson(dbDefinitions)),
      });
      const truncated = "db\\strict_tables\\truncated__";
      // The builder decodes strictly and leaves the table out, with the reason on record...
      expect(built.skipped.find((item) => item.packedFilePath === truncated)?.reason).toMatch(/^parse failed: /);
      expect(built.meta.tables.map((table) => table.packedFilePath)).not.toContain(truncated);
      // ...so the reader has no entry for it, fillPackedFileFromReader returns false, and the caller reads the pack,
      // which marks the file partial. Complete tables of the same cache are served.
      const reader = openVanillaDbCache(createMemorySource(built.bytes), dbIdentity);
      expect(reader).toBeTruthy();
      try {
        expect(reader!.getTableMeta(truncated)).toBeUndefined();
        expect(reader!.listTablePaths().length).toBeGreaterThan(0);
      } finally {
        reader!.close();
      }
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
});
