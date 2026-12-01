import { createHash } from "node:crypto";
import { readFile, readdir } from "node:fs/promises";
import path from "node:path";
import ts from "typescript";
import { afterEach, describe, expect, it, vi } from "vitest";

import appData from "../../src/appData";
import { createFlowExecutionContext } from "../../src/flowExecutionSupport";
import { executeNodeAction } from "../../src/nodeExecutor";
import { UNTRUSTED_INPUT, isPartialSaveRefusal, type InputTaint } from "../../src/nodeGraph/partialFlowTaint";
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
const OTHER = "db\\other_tables\\complete";
const partialBytes = () =>
  dbBytes(
    [
      ["p1", "10"],
      ["p2", "20"],
    ],
    3,
  );
const completeBytes = (key: string, val = "30") => dbBytes([[key, val]]);

const setup = async () => {
  registerSchema("main_units_tables", twoColumnSchema());
  registerSchema("other_tables", twoColumnSchema());
  environment = await createEnvironment([
    { name: PARTIAL, buffer: partialBytes() },
    { name: OTHER, buffer: completeBytes("o1") },
  ]);
  return environment;
};

const partialTaint: InputTaint = {
  single: { base: [{ file: PARTIAL, pack: "source.pack", reason: "Truncated I32 field" }] },
};

/** What the in-memory output pack cache holds, comparable before and after a refused save. */
const outputPackState = (context: ReturnType<typeof createFlowExecutionContext>) =>
  [...context.outputPackByPath.entries()].map(([packPath, files]) => [
    packPath,
    files.map((file) => [
      file.name,
      file.buffer ? createHash("sha1").update(file.buffer).digest("hex") : file.schemaFields?.length,
    ]),
  ]);

const changedColumnNodes = (tables: string) => [
  ...sourceNodes(tables),
  node("column", "columnselection", { textValue: "val" }),
  node("adjust", "numericadjustment", { textValue: "42" }),
];
const changedColumnEdges = () => [...sourceEdges(), edge("select", "column"), edge("column", "adjust")];

describe("sinks refuse data derived from a partial table", () => {
  it("refuses Save Changes with a table selection before anything is created, merged or written", async () => {
    const env = await setup();
    const context = createFlowExecutionContext();
    // A clean save creates the pack and fills the in-memory output cache.
    const clean = await runGraph(
      [...sourceNodes("other_tables"), saveNode("save", "shared")],
      [...sourceEdges(), edge("select", "save")],
      context,
    );
    expect(clean.result("save").success).toBe(true);
    const sharedPath = path.join(env.dataDirectory, "shared.pack");
    const bytesBefore = await readFile(sharedPath);
    const listingBefore = await snapshotDirectory(env.directory);
    const cacheBefore = outputPackState(context);

    const refused = await runGraph(
      [...sourceNodes("main_units_tables"), saveNode("save", "shared")],
      [...sourceEdges(), edge("select", "save")],
      context,
    );
    expect(refused.result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(isPartialSaveRefusal(refused.result("save"))).toBe(true);
    expect(await readFile(sharedPath)).toEqual(bytesBefore);
    expect(await snapshotDirectory(env.directory)).toEqual(listingBefore);
    expect(outputPackState(context)).toEqual(cacheBefore);

    // A later clean save to the same pack carries nothing of the refused data.
    const later = await runGraph(
      [...sourceNodes("other_tables"), saveNode("save", "shared")],
      [...sourceEdges(), edge("select", "save")],
      context,
    );
    expect(later.result("save").success).toBe(true);
    const finalBytes = await readFile(sharedPath);
    expect(finalBytes.includes(Buffer.from("p1"))).toBe(false);
    expect(finalBytes.includes(Buffer.from("o1"))).toBe(true);
  });

  it("refuses Save Changes with a changed column selection, and a Dump to TSV of it", async () => {
    const env = await setup();
    const before = await snapshotDirectory(env.directory);
    const { result } = await runGraph(
      [
        ...changedColumnNodes("main_units_tables"),
        saveNode("save", "changed_out"),
        node("dump", "dumptotsv", { filename: "changed_dump" }),
      ],
      [...changedColumnEdges(), edge("adjust", "save"), edge("adjust", "dump")],
    );
    expect(result("adjust").success).toBe(true);
    expect(result("save")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(result("dump")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(isPartialSaveRefusal(result("save"))).toBe(true);
    expect(isPartialSaveRefusal(result("dump"))).toBe(true);
    expect(await snapshotDirectory(env.directory)).toEqual(before);
  });

  it("writes the same changed column selection and dump when the table is complete", async () => {
    const env = await setup();
    const { result } = await runGraph(
      [
        ...changedColumnNodes("other_tables"),
        saveNode("save", "changed_out"),
        node("dump", "dumptotsv", { filename: "changed_dump" }),
      ],
      [...changedColumnEdges(), edge("adjust", "save"), edge("adjust", "dump")],
    );
    expect(result("save").success).toBe(true);
    expect(result("dump").success).toBe(true);
    expect((await readdir(env.directory)).sort()).toContain("changed_dump.tsv");
  });

  it("refuses Dump to TSV of a table selection and writes nothing", async () => {
    const env = await setup();
    const before = await snapshotDirectory(env.directory);
    const { result } = await runGraph(
      [...sourceNodes("main_units_tables"), node("dump", "dumptotsv", { filename: "table_dump" })],
      [...sourceEdges(), edge("select", "dump")],
    );
    expect(result("dump")).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(isPartialSaveRefusal(result("dump"))).toBe(true);
    expect(await snapshotDirectory(env.directory)).toEqual(before);

    const clean = await runGraph(
      [...sourceNodes("other_tables"), node("dump", "dumptotsv", { filename: "table_dump" })],
      [...sourceEdges(), edge("select", "dump")],
    );
    expect(clean.result("dump").success).toBe(true);
    expect((await readdir(env.directory)).sort()).toContain("table_dump.tsv");
  });

  it("refuses Save Text when its input is derived from a partial table", async () => {
    const env = await setup();
    const before = await snapshotDirectory(env.directory);
    const request = (inputTaint?: InputTaint) =>
      executeNodeAction({
        nodeId: "save_text",
        nodeType: "savechanges",
        textValue: "",
        config: { packName: "text_out", packedFileName: "out.txt", openInWindows: false },
        inputData: { type: "Text", text: "derived" },
        inputTaint,
      });
    const refused = await request(partialTaint);
    expect(refused).toMatchObject({ success: false, error: expect.stringContaining(PARTIAL) });
    expect(isPartialSaveRefusal(refused)).toBe(true);
    expect(await snapshotDirectory(env.directory)).toEqual(before);
    expect((await request()).success).toBe(true);
  });

  it("copies raw bytes of a partial file unchanged but still refuses taint from elsewhere", async () => {
    const env = await setup();
    const rawBytes = Buffer.from([0x10, 0x20, 0x30]);
    const rawSelection = {
      type: "TableSelection",
      tables: [
        {
          name: PARTIAL,
          fileName: PARTIAL,
          sourceFile: { name: "source.pack", path: "source.pack" },
          outputFileName: PARTIAL,
          table: {
            name: PARTIAL,
            readOnly: true,
            parseError: "Truncated",
            file_size: 3,
            start_pos: 0,
            buffer: rawBytes,
          },
        },
      ],
      sourceFiles: [],
      tableCount: 1,
    };
    const save = (packName: string, inputTaint: InputTaint) =>
      executeNodeAction({
        nodeId: "save_raw",
        nodeType: "savechanges",
        textValue: "",
        config: { packName, openInWindows: false },
        inputData: rawSelection,
        inputTaint,
      });

    // The file's own marker does not stop an explicit raw copy of it.
    const own = await save("raw_own", partialTaint);
    expect(own.success).toBe(true);
    const saved = await readFile(path.join(env.dataDirectory, "raw_own.pack"));
    expect(saved.includes(rawBytes)).toBe(true);

    // Taint that reached the raw entry from another partial file does.
    const before = await snapshotDirectory(env.directory);
    const foreign = await save("raw_foreign", {
      single: { base: [{ file: "db\\other_tables\\elsewhere", reason: "Truncated" }] },
    });
    expect(foreign).toMatchObject({ success: false, error: expect.stringContaining("elsewhere") });
    expect(await snapshotDirectory(env.directory)).toEqual(before);
  });

  it("refuses a table selection that is empty because of partial data, and keeps the clean empty no-op", async () => {
    const env = await setup();
    const empty = { type: "TableSelection", tables: [], sourceFiles: [], tableCount: 0 };
    const save = (inputTaint?: InputTaint) =>
      executeNodeAction({
        nodeId: "save_empty",
        nodeType: "savechanges",
        textValue: "",
        config: { packName: "empty_out", openInWindows: false },
        inputData: empty,
        inputTaint,
      });
    expect(await save({ single: { base: [], ghost: partialTaint.single!.base } })).toMatchObject({
      success: false,
      error: expect.stringContaining(PARTIAL),
    });
    expect(await save()).toMatchObject({ success: true, data: { message: "No changes to save" } });
    expect(await readdir(env.directory)).not.toContain("data");
  });
});

describe("single-node runs", () => {
  const sinkRequests = () => [
    {
      nodeType: "savechanges",
      inputData: { type: "Text", text: "x" },
      config: { packName: "ipc_text", openInWindows: false },
    },
    {
      nodeType: "savechanges",
      inputData: { type: "TableSelection", tables: [], sourceFiles: [], tableCount: 0 },
      config: { packName: "ipc_tables", openInWindows: false },
    },
    {
      nodeType: "savechanges",
      inputData: { type: "ChangedColumnSelection", adjustedInputData: { columns: [] }, originalData: { columns: [] } },
      config: { packName: "ipc_changed", openInWindows: false },
    },
    {
      nodeType: "dumptotsv",
      inputData: {
        type: "ChangedColumnSelection",
        adjustedInputData: { columns: [{ sourceTable: {} }] },
        originalData: {},
      },
      config: { filename: "ipc_dump" },
    },
  ];

  it("refuses every sink when its input cannot be vouched for, and writes nothing", async () => {
    const env = await setup();
    const before = await snapshotDirectory(env.directory);
    for (const request of sinkRequests()) {
      const result = await executeNodeAction({
        nodeId: "single",
        textValue: "",
        ...request,
        inputTaint: UNTRUSTED_INPUT,
      });
      expect(result, request.nodeType).toMatchObject({ success: false, error: expect.stringContaining("provenance") });
      expect(isPartialSaveRefusal(result)).toBe(true);
    }
    expect(await snapshotDirectory(env.directory)).toEqual(before);
  });

  it("leaves other node types working", async () => {
    const env = await setup();
    const result = await executeNodeAction({
      nodeId: "single",
      nodeType: "tableselection",
      textValue: "other_tables",
      inputData: { type: "PackFiles", files: [{ name: "source.pack", path: env.packPath, loaded: true }] },
      inputTaint: UNTRUSTED_INPUT,
      executionContext: createFlowExecutionContext(),
    });
    expect(result.success).toBe(true);
    expect((result.data as { tables: unknown[] }).tables).toHaveLength(1);
  });

  it("passes UNTRUSTED_INPUT from the executeNode IPC handler, whatever the renderer sent", async () => {
    const source = await readFile(path.join(process.cwd(), "src", "ipcMainListeners.ts"), "utf8");
    const start = source.indexOf('"executeNode"');
    const handler = source.slice(start, source.indexOf('"executeNodeGraph"', start));
    expect(handler).toContain("executeNodeAction({ ...nodeExecutionRequest, inputTaint: UNTRUSTED_INPUT })");
    expect(appData).toBeTruthy();
  });
});

describe("nodeExecutor.ts writes only through the guarded helpers", () => {
  const WRITE_NAMES = new Set([
    "writePack",
    "writePackStream",
    "writePackAppendFast",
    "writeRawPack",
    "writeFile",
    "writeFileSync",
    "appendFile",
    "appendFileSync",
    "copyFile",
    "copyFileSync",
    "cp",
    "cpSync",
    "createWriteStream",
    "mkdir",
    "mkdirSync",
    "mkdtemp",
    "mkdtempSync",
    "rename",
    "renameSync",
    "rm",
    "rmSync",
    "rmdir",
    "rmdirSync",
    "unlink",
    "unlinkSync",
    "truncate",
    "truncateSync",
    "ftruncate",
    "writeSync",
    "symlink",
    "symlinkSync",
    "link",
    "linkSync",
    "chmod",
    "chmodSync",
    "utimes",
    "utimesSync",
  ]);
  const FS_MODULES = new Set(["fs", "node:fs", "fs/promises", "node:fs/promises", "fs-extra"]);

  /** Every place the source names a disk-writing API: a call, a property access, an import or an alias. */
  const findWrites = (sourceText: string): string[] => {
    const source = ts.createSourceFile("nodeExecutor.ts", sourceText, ts.ScriptTarget.Latest, true);
    const found: string[] = [];
    const visit = (current: ts.Node) => {
      if (ts.isPropertyAccessExpression(current) && WRITE_NAMES.has(current.name.text)) {
        found.push(current.getText(source));
      } else if (ts.isElementAccessExpression(current) && ts.isStringLiteralLike(current.argumentExpression)) {
        if (WRITE_NAMES.has(current.argumentExpression.text)) found.push(current.getText(source));
      } else if (ts.isCallExpression(current) && ts.isIdentifier(current.expression)) {
        if (WRITE_NAMES.has(current.expression.text)) found.push(current.expression.text);
      } else if (ts.isImportDeclaration(current) && ts.isStringLiteral(current.moduleSpecifier)) {
        const bindings = current.importClause?.namedBindings;
        if (bindings && ts.isNamedImports(bindings)) {
          for (const element of bindings.elements) {
            const imported = (element.propertyName ?? element.name).text;
            if (WRITE_NAMES.has(imported)) found.push(`import ${imported}`);
          }
        }
      } else if (ts.isVariableDeclaration(current) && ts.isObjectBindingPattern(current.name)) {
        for (const element of current.name.elements) {
          const imported = ((element.propertyName ?? element.name) as ts.Identifier).text;
          if (WRITE_NAMES.has(imported)) found.push(`destructured ${imported}`);
        }
      }
      ts.forEachChild(current, visit);
    };
    visit(source);
    return found;
  };

  it("finds no write in the real executor", async () => {
    const text = await readFile(path.join(process.cwd(), "src", "nodeExecutor.ts"), "utf8");
    expect(findWrites(text)).toEqual([]);
    // The executor's only route to the disk is the guarded module, which needs a sink clearance.
    expect(text).toContain('from "./flowGuardedWrites"');
    expect(FS_MODULES.has("fs")).toBe(true);
  });

  it.each([
    ["a direct pack write", "await writePack(files, packPath);"],
    ["fs.writeFileSync", 'import * as fs from "fs"; fs.writeFileSync(a, b);'],
    ["a dynamic import", 'const fsModule = await import("fs"); fsModule.mkdirSync(folder, { recursive: true });'],
    ["a promises write", "await fs.promises.writeFile(a, b);"],
    ["a stream", "const stream = fs.createWriteStream(path);"],
    ["an aliased method", "const write = fs.writeFileSync; write(a, b);"],
    ["a destructured require", 'const { copyFileSync } = require("fs");'],
    ["a named import", 'import { appendFile } from "node:fs/promises";'],
    ["a bracket access", 'fs["rmSync"](folder);'],
  ])("catches %s added to the executor", async (_label, addition) => {
    const text = await readFile(path.join(process.cwd(), "src", "nodeExecutor.ts"), "utf8");
    expect(findWrites(`${text}\n${addition}\n`).length).toBeGreaterThan(0);
  });
});
