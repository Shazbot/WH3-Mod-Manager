import { deserialize, serialize } from "node:v8";
import { describe, expect, it } from "vitest";
import {
  buildDbCloneExecuteArgs,
  buildDbCloneIndirectArgs,
  buildDbCloneTreeArgs,
  createDbCloneProgressListener,
  flattenDBCloneTree,
  flattenExistingDBCloneTree,
  rebuildDBCloneIndirectNodes,
  rebuildDBCloneTree,
  rebuildGeneratedPackedFiles,
  renamePairs,
  terminalDbCloneProgress,
  type DbCloneExecuteInputs,
} from "../../src/backend/dbClone";
import type { DbCloneGeneratedFile, DbCloneTreeWireNode } from "../../src/backend/bindings";
import { LocFields, LocVersion } from "../../src/packFileTypes";
import { dbClonePackedFilesToBuildingsRows } from "../../src/buildingsData/dbCloneRows";

const node = (name: string, children: IViewerTreeNodeWithData[] = [], extra: object = {}): IViewerTreeNodeWithData =>
  ({ name, children, tableName: "t_tables", columnName: "key", value: name, ...extra }) as IViewerTreeNodeWithData;

const inputs = (overrides: Partial<DbCloneExecuteInputs> = {}): DbCloneExecuteInputs => ({
  packPath: "C:\\mods\\a.pack",
  game: "wh3",
  schemaPath: "C:\\schema.zst",
  dataFolder: "C:\\data",
  dbPackName: "db.pack",
  vanillaPackIndex: null,
  nodesNamesToDuplicate: [],
  nodeNameToRef: {},
  nodeNameToRenameValue: {},
  defaultNodeNameToRenameValue: {},
  treeData: node(""),
  saveOptions: { isAppendSave: false, savePackedFileName: "", savePackFileName: "", destination: "memory" },
  timestamp: "010124_000000",
  ...overrides,
});

describe("flattenDBCloneTree", () => {
  it("lists parents before children and siblings in order, with the root's empty strings", () => {
    const root = node("", [node("a", [node("a1"), node("a2", [node("a2x")])]), node("b")], {
      tableName: "",
      columnName: "",
      value: "",
    });
    const tree = flattenDBCloneTree(root);
    expect(tree.map(({ name, parent }) => [name, parent])).toEqual([
      ["", null],
      ["a", 0],
      ["a1", 1],
      ["a2", 1],
      ["a2x", 3],
      ["b", 0],
    ]);
    expect(tree[0]).toEqual({ name: "", tableName: "", columnName: "", value: "", isIndirectRef: false, parent: null });
    expect(tree.every(({ parent }, index) => parent === null || parent < index)).toBe(true);
  });

  it("handles a tree a hundred thousand levels deep and wide sibling lists", () => {
    const depth = 100_000;
    let leaf = node("n" + depth);
    for (let level = depth - 1; level >= 0; level--) leaf = node("n" + level, [leaf]);
    const tree = flattenDBCloneTree(leaf);
    expect(tree).toHaveLength(depth + 1);
    expect(tree[depth]).toMatchObject({ name: "n" + depth, parent: depth - 1 });
    const wide = flattenDBCloneTree(
      node(
        "r",
        Array.from({ length: 5000 }, (_, i) => node("c" + i)),
      ),
    );
    expect(wide.slice(1).map(({ name }) => name)).toEqual(Array.from({ length: 5000 }, (_, i) => "c" + i));
  });

  it("turns a missing isIndirectRef into false and missing strings into empty strings", () => {
    const sparse = { name: "x", children: [{ name: "y", isIndirectRef: true } as never] } as never;
    expect(flattenDBCloneTree(sparse)).toEqual([
      { name: "x", tableName: "", columnName: "", value: "", isIndirectRef: false, parent: null },
      { name: "y", tableName: "", columnName: "", value: "", isIndirectRef: true, parent: 0 },
    ]);
  });
});

describe("renamePairs", () => {
  it("skips null and undefined values, keeps empty strings and lone surrogates", () => {
    expect(renamePairs({ a: "x", b: undefined as never, c: null as never, d: "", ["e\ud800"]: "v\udc00" })).toEqual([
      ["a", "x"],
      ["d", ""],
      ["e\ud800", "v\udc00"],
    ]);
    expect(renamePairs(undefined)).toEqual([]);
  });
});

describe("buildDbCloneExecuteArgs", () => {
  it("builds selected nodes from own properties only, skipping missing names", () => {
    const present = node("t_tables key : a", [node("child")], { isIndirectRef: undefined });
    const args = buildDbCloneExecuteArgs(
      inputs({
        nodesNamesToDuplicate: ["t_tables key : a", "missing", "constructor", "toString", "t_tables key : a\ud800"],
        nodeNameToRef: { "t_tables key : a": present, ["t_tables key : a\ud800"]: node("t_tables key : a\ud800") },
        nodeNameToRenameValue: { "t_tables key : a": "b", other: null as never, empty: "" },
        defaultNodeNameToRenameValue: { toString: "x" },
        treeData: node("", [present]),
      }),
    );
    expect(args.selectedNames).toHaveLength(5);
    expect(args.selectedNodes.map(({ lookupName }) => lookupName)).toEqual([
      "t_tables key : a",
      "t_tables key : a\ud800",
    ]);
    expect(args.selectedNodes[0]).toEqual({
      lookupName: "t_tables key : a",
      name: "t_tables key : a",
      tableName: "t_tables",
      columnName: "key",
      value: "t_tables key : a",
      isIndirectRef: false,
    });
    expect(args.renameValues).toEqual([
      ["t_tables key : a", "b"],
      ["empty", ""],
    ]);
    expect(args.defaultRenameValues).toEqual([["toString", "x"]]);
    expect(args.vanillaPackIndex).toBeNull();
    expect(args.vanillaLocCachePath).toBeNull();
    expect(args.tree.map(({ name }) => name)).toEqual(["", "t_tables key : a", "child"]);
    expect(JSON.parse(JSON.stringify(args)).selectedNodes[1].lookupName).toBe("t_tables key : a\ud800");
  });
});

describe("createDbCloneProgressListener", () => {
  it("forwards only this request's db_clone_progress events with the dialog's shape", () => {
    const sent: unknown[] = [];
    const listener = createDbCloneProgressListener("r1", (progress) => sent.push(progress));
    const payload = (requestId: string | null, extra: object) =>
      JSON.stringify({ requestId, stage: "cloning", ...extra });
    listener("db_clone_progress", payload("r1", { message: "Cloning t", current: 1, total: 2 }));
    listener("db_clone_progress", payload("r2", { message: "other" }));
    listener("db_clone_progress", payload(null, { message: "none" }));
    listener("global_search_progress", payload("r1", { message: "wrong event" }));
    listener("db_clone_progress", "not json");
    listener("db_clone_progress", payload("r1", {}));
    expect(sent).toEqual([
      { stage: "cloning", message: "Cloning t", current: 1, total: 2 },
      { stage: "cloning", message: undefined, current: undefined, total: undefined },
    ]);
    expect(Object.keys(sent[0] as object)).toEqual(["stage", "message", "current", "total"]);
  });

  it("builds the terminal update from the status and message, and nothing without a message", () => {
    expect(terminalDbCloneProgress({ status: "done", message: "Clone completed" })).toEqual({
      stage: "done",
      message: "Clone completed",
    });
    expect(terminalDbCloneProgress({ status: "canceled", message: "Canceled" })).toEqual({
      stage: "canceled",
      message: "Canceled",
    });
    expect(
      terminalDbCloneProgress({ status: "error", message: null, error: "Could not read selected pack: x" }),
    ).toBeUndefined();
    expect(terminalDbCloneProgress({ status: "error", error: "x" })).toBeUndefined();
    expect(terminalDbCloneProgress({ status: "error", message: "", error: "x" })).toEqual({
      stage: "error",
      message: "",
    });
  });
});

const b64 = (text: string) => Buffer.from(text).toString("base64");
const dbSchema = {
  version: 3,
  fields: [
    { name: "key", field_type: "StringU8", is_key: true },
    { name: "n", field_type: "I32", is_key: false },
  ],
};
const generated = (): DbCloneGeneratedFile[] => [
  {
    name: "db\\t_tables\\cloned",
    kind: "db",
    version: 3,
    fileSize: 123,
    tableSchema: JSON.stringify(dbSchema),
    cells: [
      { name: "key", value: "new\ud800", bytesBase64: b64("new") },
      { name: "n", value: "7", bytesBase64: Buffer.from([7, 0, 0, 0]).toString("base64") },
    ],
  },
  {
    name: "db\\u_tables\\cloned",
    kind: "db",
    version: null,
    fileSize: 9,
    tableSchema: JSON.stringify({ version: 0, fields: [{ name: "key", field_type: "StringU8", is_key: true }] }),
    cells: [{ name: "key", value: "k", bytesBase64: b64("k") }],
  },
  {
    name: "text\\db\\cloned.loc",
    kind: "loc",
    version: 1,
    fileSize: 50,
    cells: [
      { name: "key", value: "t_key", bytesBase64: b64("kk") },
      { name: "text", value: "Text é", bytesBase64: b64("tt") },
      { name: "tooltip", value: "false", bytesBase64: b64("o") },
    ],
  },
];

describe("rebuildGeneratedPackedFiles", () => {
  it("rebuilds the PackedFile objects exactly as the TypeScript clone built them", () => {
    const [db, noVersion, loc] = rebuildGeneratedPackedFiles(generated());
    expect(Object.keys(db)).toEqual(["name", "schemaFields", "version", "tableSchema", "file_size", "start_pos"]);
    expect(db).toEqual({
      name: "db\\t_tables\\cloned",
      schemaFields: [
        {
          name: "key",
          type: "Buffer",
          fields: [{ type: "Buffer", val: Buffer.from("new") }],
          resolvedKeyValue: "new\ud800",
        },
        {
          name: "n",
          type: "Buffer",
          fields: [{ type: "Buffer", val: Buffer.from([7, 0, 0, 0]) }],
          resolvedKeyValue: "7",
        },
      ],
      version: 3,
      tableSchema: dbSchema,
      file_size: 123,
      start_pos: -1,
    });
    expect(Object.keys(db.schemaFields![0])).toEqual(["name", "type", "fields", "resolvedKeyValue"]);
    expect(Buffer.isBuffer((db.schemaFields![0] as never as { fields: { val: unknown }[] }).fields[0].val)).toBe(true);
    expect("version" in noVersion).toBe(true);
    expect(noVersion.version).toBeUndefined();

    expect(Object.keys(loc)).toEqual(["name", "schemaFields", "file_size", "version", "tableSchema", "start_pos"]);
    expect(loc.tableSchema).toBe(LocVersion);
    expect(loc.version).toBe(1);
    expect(loc.file_size).toBe(50);
    expect(loc.schemaFields!.map((cell) => Object.keys(cell))).toEqual(
      LocFields.map(() => ["name", "resolvedKeyValue", "type", "fields", "isKey"]),
    );
    expect(loc.schemaFields!.map((cell) => (cell as never as { isKey: boolean }).isKey)).toEqual(
      LocFields.map((field) => field.is_key),
    );
    expect(loc.schemaFields!.map((cell) => (cell as never as { resolvedKeyValue: string }).resolvedKeyValue)).toEqual([
      "t_key",
      "Text é",
      "false",
    ]);
  });

  it("parses each file's table schema once, so every cell of a file shares nothing but the file's schema", () => {
    const [db] = rebuildGeneratedPackedFiles(generated());
    expect(db.tableSchema).toBe(db.tableSchema);
    expect(db.tableSchema!.fields).toHaveLength(2);
  });

  it("keeps the cell bytes correct through the IPC structured clone to the renderer", () => {
    const files = rebuildGeneratedPackedFiles(generated());
    const clone = deserialize(serialize(files)) as typeof files;
    const bytes = (file: (typeof files)[number]) =>
      file.schemaFields!.map((cell) => Buffer.from((cell as never as { fields: { val: Uint8Array }[] }).fields[0].val));
    expect(bytes(clone[0])).toEqual([Buffer.from("new"), Buffer.from([7, 0, 0, 0])]);
    expect(bytes(clone[2])).toEqual([Buffer.from("kk"), Buffer.from("tt"), Buffer.from("o")]);
    const viaStructured = structuredClone(files) as typeof files;
    expect(bytes(viaStructured[2])).toEqual(bytes(files[2]));
  });

  it("feeds the Buildings and Ancillaries consumer", () => {
    const rows = dbClonePackedFilesToBuildingsRows(rebuildGeneratedPackedFiles(generated()));
    expect(rows.rows[0]).toEqual({ table: "t_tables", values: { key: "new\ud800", n: "7" }, origin: "clone" });
    expect(rows.tableSchemas.t_tables).toEqual(dbSchema);
    expect(rows.rows.some((row) => row.table !== "t_tables" && row.values.key === "t_key")).toBe(true);
  });
});

describe("reference tree helpers", () => {
  const wire = (
    name: string,
    parent: number | null,
    extra: Partial<DbCloneTreeWireNode> = {},
  ): DbCloneTreeWireNode => ({
    name,
    tableName: "t_tables",
    columnName: "key",
    value: name,
    parent,
    ...extra,
  });

  it("flattens an existing tree in pre-order and keeps isIndirectRef only where it was set", () => {
    const tree = node("a", [node("b", [node("c")], { isIndirectRef: false }), node("d", [], { isIndirectRef: true })]);
    const flat = flattenExistingDBCloneTree(tree);
    expect(flat.map((n) => [n.name, n.parent])).toEqual([
      ["a", null],
      ["b", 0],
      ["c", 1],
      ["d", 0],
    ]);
    expect(flat.map((n) => n.isIndirectRef)).toEqual([undefined, false, undefined, true]);
    expect("isIndirectRef" in flat[0]).toBe(false);
    expect(flattenExistingDBCloneTree(undefined)).toEqual([]);
    expect(flattenExistingDBCloneTree(null)).toEqual([]);
  });

  it("round-trips a tree 5,000 levels deep and wide sibling lists", () => {
    let deep = node("n0");
    for (let i = 1; i < 5000; i++) deep = node(`n${i}`, [deep]);
    const flat = flattenExistingDBCloneTree(deep);
    expect(flat).toHaveLength(5000);
    let rebuilt = rebuildDBCloneTree(flat);
    let depth = 0;
    for (; rebuilt; rebuilt = rebuilt.children[0] as IViewerTreeNodeWithData) depth++;
    expect(depth).toBe(5000);
    const wide = rebuildDBCloneTree([wire("r", null), ...Array.from({ length: 3000 }, (_, i) => wire(`c${i}`, 0))]);
    expect(wide.children.map((c) => c.name)).toEqual(Array.from({ length: 3000 }, (_, i) => `c${i}`));
  });

  it("rejects a parent that does not come before its node, and builds parentless indirect nodes in order", () => {
    expect(() => rebuildDBCloneTree([wire("a", null), wire("b", 2), wire("c", 0)])).toThrow("Invalid DB clone tree");
    const nodes = rebuildDBCloneIndirectNodes([
      wire("x", null, { isIndirectRef: true }),
      wire("y", null, { isIndirectRef: true }),
    ]);
    expect(nodes.map((n) => n.name)).toEqual(["x", "y"]);
    expect(nodes.every((n) => n.isIndirectRef === true && Array.isArray(n.children) && n.children.length === 0)).toBe(
      true,
    );
  });

  it("builds the arguments with empty strings for missing values and an empty subname for none", () => {
    const base = {
      packPath: "p",
      game: "wh3",
      schemaPath: "s",
      dataFolder: null,
      dbPackName: "db.pack",
      vanillaPackIndex: null,
      dbName: "t_tables",
      deepCloneTarget: { row: -1, col: -1 },
      existingRefs: [["t", "c", "v"]] as DBCell[],
      selectedNodesByName: [{ ...node("x"), value: undefined as unknown as string }],
      existingTree: [],
    };
    const args = buildDbCloneTreeArgs(base);
    expect(args.dbSubname).toBe("");
    expect(args.dataFolder).toBeNull();
    expect(args.selectedNodes).toEqual([{ tableName: "t_tables", columnName: "key", value: "" }]);
    const bare = buildDbCloneTreeArgs({
      ...base,
      existingRefs: [[undefined, undefined, "v"]] as unknown as DBCell[],
      selectedNodesByName: [{ name: "x" } as IViewerTreeNodeWithData],
    });
    expect(bare.existingRefs).toEqual([{ tableName: "", columnName: "", value: "v" }]);
    expect(bare.selectedNodes).toEqual([{ tableName: "", columnName: "", value: "" }]);
    expect(args.existingRefs).toEqual([{ tableName: "t", columnName: "c", value: "v" }]);
    expect(buildDbCloneIndirectArgs({ ...base, selectedNode: node("x"), existingRefs: [] }).selectedNode).toEqual({
      tableName: "t_tables",
      columnName: "key",
      value: "x",
    });
  });

  it("keeps lone surrogates in names and values through the structured clone to the renderer", () => {
    const rebuilt = rebuildDBCloneTree([wire("a\ud800", null, { value: "v\udc00" })]);
    const clone = deserialize(serialize(rebuilt)) as IViewerTreeNodeWithData;
    expect(clone.name).toBe("a\ud800");
    expect(clone.value).toBe("v\udc00");
  });
});
