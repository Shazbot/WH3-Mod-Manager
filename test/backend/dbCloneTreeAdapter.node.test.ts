// `buildDBReferenceTree` / `buildDBIndirectReferences` over a fake backend: which arguments reach the commands, what is
// skipped before any index or schema work, and how builds are shared and queued.
import { beforeEach, describe, expect, it, vi } from "vitest";
import appData from "../../src/appData";
import { buildDBIndirectReferences, buildDBReferenceTree } from "../../src/DBClone";
import type { DbCloneIndirectRefsArgs, DbCloneTreeArgs, DbCloneTreeWireNode } from "../../src/backend/bindings";
import { writableAppData } from "../helpers/writableAppData";

const h = vi.hoisted(() => ({
  command: vi.fn<(name: string, args: string, id: string | null) => Promise<string>>(),
  hostEnabled: false,
  index: vi.fn<() => Promise<string | null | undefined>>(),
  schemaPath: vi.fn<(game: string) => string>(),
}));

vi.mock("../../src/backend/native", () => ({
  createNativeBackend: () => ({
    command: (name: string, args: string, id?: string | null) => h.command(name, args, id ?? null),
    cancel: () => undefined,
    commandNames: () =>
      h.hostEnabled
        ? ["app_db_clone_capture", "app_db_clone_tree", "app_db_clone_indirect_refs"]
        : ["db_clone_tree", "db_clone_indirect_refs"],
  }),
  logToConsole: () => undefined,
}));
vi.mock("../../src/packsDataLoader", () => ({ getVanillaLocCache: () => Promise.resolve(undefined) }));
vi.mock("../../src/vanillaPackIndex/main", () => ({
  captureMainVanillaPackIndexRequest: () => ({
    identity: {
      game: appData.currentGame,
      dataFolder: "C:\\game\\data",
      manifestSize: 1,
      manifestMtimeMs: 2,
      packCount: 3,
    },
  }),
  resolveMainVanillaPackIndex: async (request: { identity: object }) => {
    const path = await h.index();
    return { arg: path === undefined ? null : { identity: request.identity, path }, confirmation: undefined };
  },
}));
vi.mock("../../src/schema", async (importOriginal) => {
  const original = await importOriginal<typeof import("../../src/schema")>();
  return { ...original, getSchemaFilePath: (game: string) => h.schemaPath(game) };
});

const wire = (name: string, parent: number | null, extra: Partial<DbCloneTreeWireNode> = {}): DbCloneTreeWireNode => ({
  name,
  tableName: name ? "t_tables" : "",
  columnName: name ? "key" : "",
  value: name,
  parent,
  ...extra,
});
const node = (name: string, children: IViewerTreeNodeWithData[] = []): IViewerTreeNodeWithData =>
  ({ name, children, tableName: "t_tables", columnName: "key", value: name }) as IViewerTreeNodeWithData;
const selection = (dbName = "t_tables"): DBTableSelection =>
  ({ dbName, dbSubname: "", packPath: "C:\\mods\\a.pack" }) as DBTableSelection;

const setFolder = (game: string, dataFolder: string | undefined) => {
  appData.gamesToGameFolderPaths[game] = {
    gamePath: "C:\\game",
    dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as (typeof appData.gamesToGameFolderPaths)[string];
};
const build = (
  target = { row: 0, col: 0 },
  refs: DBCell[] = [],
  selected: IViewerTreeNodeWithData[] = [],
  existing?: IViewerTreeNodeWithData,
) => buildDBReferenceTree("C:\\mods\\a.pack", selection(), target, refs, selected, existing);
const treeArgs = (call = 0) => {
  const [name, json] = h.command.mock.calls[call];
  const outer = JSON.parse(json);
  return JSON.parse(name === "app_db_clone_tree" ? outer.argsJson : json) as DbCloneTreeArgs;
};
const reply = (nodes: DbCloneTreeWireNode[] | null) => JSON.stringify(nodes);
const tick = () => new Promise<void>((resolve) => setTimeout(resolve, 5));

beforeEach(() => {
  h.command.mockReset().mockResolvedValue(reply([wire("key", null), wire("a", 0)]));
  h.hostEnabled = false;
  h.index.mockReset().mockResolvedValue(undefined);
  h.schemaPath.mockReset().mockImplementation((game) => `C:\\schema-${game}.zst`);
  writableAppData().currentGame = "wh3";
  setFolder("wh3", "C:\\game\\data");
  setFolder("rome2", "C:\\rome\\data");
});

describe("arguments", () => {
  it("passes the game, schema, data folder, db pack and the cells to the command", async () => {
    await build({ row: 3, col: 1 }, [["t_tables", "key", "r"]], [node("sel")]);
    expect(h.command.mock.calls[0][0]).toBe("db_clone_tree");
    expect(treeArgs()).toEqual({
      packPath: "C:\\mods\\a.pack",
      game: "wh3",
      schemaPath: "C:\\schema-wh3.zst",
      dataFolder: "C:\\game\\data",
      dbPackName: "db.pack",
      vanillaPackIndex: null,
      dbName: "t_tables",
      dbSubname: "",
      row: 3,
      col: 1,
      existingRefs: [{ tableName: "t_tables", columnName: "key", value: "r" }],
      selectedNodes: [{ tableName: "t_tables", columnName: "key", value: "sel" }],
      existingTree: [],
    });
  });

  it("flattens an existing tree, also one without children or with a missing table name", async () => {
    const odd = { name: "x", value: "v" } as unknown as IViewerTreeNodeWithData;
    await build({ row: -1, col: -1 }, [], [], node("root", [odd, node("y", [node("z")])]));
    expect(treeArgs().existingTree.map((n) => [n.name, n.parent, n.tableName])).toEqual([
      ["root", null, "t_tables"],
      ["x", 0, ""],
      ["y", 0, "t_tables"],
      ["z", 2, "t_tables"],
    ]);
  });

  it("flattens and keys a tree 5,000 levels deep", async () => {
    let deep = node("n0");
    for (let i = 1; i < 5000; i++) deep = node(`n${i}`, [deep]);
    await build({ row: -1, col: -1 }, [], [], deep);
    expect(treeArgs().existingTree).toHaveLength(5000);
    expect(treeArgs().existingTree[4999].parent).toBe(4998);
  });

  it("passes the indirect arguments", async () => {
    h.command.mockResolvedValue(reply([wire("i1", null, { isIndirectRef: true })]));
    const found = await buildDBIndirectReferences("C:\\mods\\a.pack", node("sel"), [["a_tables", "k", "v"]]);
    expect(h.command.mock.calls[0][0]).toBe("db_clone_indirect_refs");
    expect(JSON.parse(h.command.mock.calls[0][1]) as DbCloneIndirectRefsArgs).toEqual({
      packPath: "C:\\mods\\a.pack",
      game: "wh3",
      schemaPath: "C:\\schema-wh3.zst",
      dataFolder: "C:\\game\\data",
      dbPackName: "db.pack",
      vanillaPackIndex: null,
      selectedNode: { tableName: "t_tables", columnName: "key", value: "sel" },
      existingRefs: [{ tableName: "a_tables", columnName: "k", value: "v" }],
    });
    expect(found).toStrictEqual([
      { name: "i1", children: [], tableName: "t_tables", columnName: "key", value: "i1", isIndirectRef: true },
    ]);
  });
});

describe("result", () => {
  it("rebuilds the nested tree with the three isIndirectRef states, children on every node and sibling order", async () => {
    h.command.mockResolvedValue(
      reply([
        wire("key", null),
        wire("root", 0),
        wire("first", 1),
        wire("second", 1, { isIndirectRef: true }),
        wire("third", 1, { isIndirectRef: false }),
        wire("grandchild", 2),
        wire("explicit-null", 1, { isIndirectRef: null }),
      ]),
    );
    const tree = (await build())!;
    const root = tree.children[0] as IViewerTreeNodeWithData;
    expect(root.children.map((c) => c.name)).toEqual(["first", "second", "third", "explicit-null"]);
    const [first, second, third, nul] = root.children as IViewerTreeNodeWithData[];
    expect("isIndirectRef" in first).toBe(false);
    expect(second.isIndirectRef).toBe(true);
    expect(third.isIndirectRef).toBe(false);
    expect("isIndirectRef" in nul).toBe(false);
    expect(first.children.map((c) => c.name)).toEqual(["grandchild"]);
    expect(tree.name).toBe("key");
    const everyNodeHasChildren = (n: IViewerTreeNodeWithData): boolean =>
      Array.isArray(n.children) && (n.children as IViewerTreeNodeWithData[]).every(everyNodeHasChildren);
    expect(everyNodeHasChildren(tree)).toBe(true);
  });

  it("returns undefined for a null result and [] for no indirect nodes", async () => {
    h.command.mockResolvedValue(reply(null));
    expect(await build()).toBeUndefined();
    h.command.mockResolvedValue(reply([]));
    expect(await buildDBIndirectReferences("C:\\mods\\a.pack", node("sel"), [])).toEqual([]);
  });

  it("rebuilds a tree 5,000 levels deep", async () => {
    h.command.mockResolvedValue(reply(Array.from({ length: 5000 }, (_, i) => wire(`n${i}`, i === 0 ? null : i - 1))));
    let depth = 0;
    for (let cursor = (await build())!; cursor; cursor = cursor.children[0] as IViewerTreeNodeWithData) depth++;
    expect(depth).toBe(5000);
  });

  it("passes a command error on", async () => {
    h.command.mockRejectedValue(new Error("native backend is off"));
    await expect(build()).rejects.toThrow("native backend is off");
    await expect(buildDBIndirectReferences("p", node("s"), [])).rejects.toThrow("native backend is off");
  });
});

describe("vanilla pack index", () => {
  it("passes the file the store confirmed, and null when it has none", async () => {
    await build();
    expect(h.index).toHaveBeenCalledTimes(1);
    expect(treeArgs(0).vanillaPackIndex).toBeNull();

    h.index.mockResolvedValue("C:\\userdata\\index-wh3.bin");
    await buildDBReferenceTree("p3", selection(), { row: 0, col: 0 }, [], []);
    expect(treeArgs(1).vanillaPackIndex?.path).toBe("C:\\userdata\\index-wh3.bin");
    await buildDBIndirectReferences("p", node("s"), []);
    expect(JSON.parse(h.command.mock.calls[2][1]).vanillaPackIndex?.path).toBe("C:\\userdata\\index-wh3.bin");
    h.index.mockResolvedValue(null);
    await build();
    expect(treeArgs(3).vanillaPackIndex).toMatchObject({ identity: { game: "wh3" }, path: null });
    await buildDBIndirectReferences("p", node("s"), []);
    expect(JSON.parse(h.command.mock.calls[4][1]).vanillaPackIndex).toMatchObject({
      identity: { game: "wh3" },
      path: null,
    });
  });

  it("starts the lookup before the call yields, and keeps its answer when the game changes while it waits", async () => {
    let answer!: (path: string) => void;
    h.index.mockImplementation(() => new Promise<string>((resolve) => (answer = resolve)));
    const pending = build();
    expect(h.index).toHaveBeenCalledTimes(1); // synchronously, for the game of the call
    writableAppData().currentGame = "rome2";
    answer("C:\\userdata\\index-wh3.bin");
    await pending;
    expect(treeArgs()).toMatchObject({
      game: "wh3",
      schemaPath: "C:\\schema-wh3.zst",
      dataFolder: "C:\\game\\data",
      vanillaPackIndex: { identity: { game: "wh3" }, path: "C:\\userdata\\index-wh3.bin" },
    });
    expect(h.schemaPath).not.toHaveBeenCalledWith("rome2");
  });

  it("starts the lookup before queueing, so a game switch while queued changes nothing", async () => {
    let release!: () => void;
    h.command.mockImplementationOnce(() => new Promise<string>((resolve) => (release = () => resolve(reply(null)))));
    const first = build();
    await vi.waitFor(() => expect(h.command).toHaveBeenCalledTimes(1));
    h.index.mockClear().mockResolvedValue("C:\\userdata\\index-wh3.bin");
    const second = buildDBReferenceTree("p2", selection(), { row: 0, col: 0 }, [], []);
    expect(h.index).toHaveBeenCalledTimes(1); // while still queued
    writableAppData().currentGame = "rome2";
    release();
    await first;
    await second;
    expect(treeArgs(1)).toMatchObject({
      game: "wh3",
      vanillaPackIndex: { identity: { game: "wh3" }, path: "C:\\userdata\\index-wh3.bin" },
    });
  });
});

describe("early exits", () => {
  it("skips an ignored table before the index and the schema", async () => {
    expect(
      await buildDBReferenceTree("p", selection("start_pos_regions_tables"), { row: 0, col: 0 }, [], []),
    ).toBeUndefined();
    expect(await buildDBIndirectReferences("p", { ...node("s"), tableName: "start_pos_regions_tables" }, [])).toEqual(
      [],
    );
    expect(h.index).not.toHaveBeenCalled();
    expect(h.schemaPath).not.toHaveBeenCalled();
    expect(h.command).not.toHaveBeenCalled();
  });

  it("skips a missing or empty data folder before the index and the schema", async () => {
    for (const folder of [undefined, ""]) {
      setFolder("wh3", folder);
      expect(await build()).toBeUndefined();
      expect(await buildDBIndirectReferences("p", node("s"), [])).toEqual([]);
    }
    appData.gamesToGameFolderPaths.wh3 = undefined as never;
    expect(await build()).toBeUndefined();
    expect(h.index).not.toHaveBeenCalled();
    expect(h.schemaPath).not.toHaveBeenCalled();
    expect(h.command).not.toHaveBeenCalled();
  });

  it("reads the game before the first await, also while queued behind another build", async () => {
    let release!: () => void;
    h.command.mockImplementationOnce(() => new Promise<string>((resolve) => (release = () => resolve(reply(null)))));
    const first = build();
    await vi.waitFor(() => expect(h.command).toHaveBeenCalledTimes(1));
    const second = buildDBReferenceTree("p2", selection(), { row: 0, col: 0 }, [], []);
    writableAppData().currentGame = "rome2"; // switched while the second one waits in the queue
    release();
    await first;
    await second;
    expect(treeArgs(1)).toMatchObject({ game: "wh3", schemaPath: "C:\\schema-wh3.zst", dataFolder: "C:\\game\\data" });
  });
});

describe("serialized builds", () => {
  const gate = () => {
    const calls: Array<(value: string) => void> = [];
    h.command.mockImplementation(() => new Promise<string>((resolve) => calls.push(resolve)));
    return calls;
  };

  it("shares one build between identical requests", async () => {
    const calls = gate();
    const a = build();
    const b = build();
    await tick();
    expect(h.command).toHaveBeenCalledTimes(1);
    calls[0](reply([wire("key", null)]));
    expect(await a).toBe(await b);
  });

  it("makes different requests wait for the build in flight", async () => {
    const calls = gate();
    const a = build({ row: 0, col: 0 });
    const b = build({ row: 1, col: 0 });
    await tick();
    expect(h.command).toHaveBeenCalledTimes(1);
    calls[0](reply(null));
    await a;
    await vi.waitFor(() => expect(h.command).toHaveBeenCalledTimes(2));
    expect(treeArgs(1).row).toBe(1);
    calls[1](reply(null));
    await b;
  });

  it("does not let a failed build block the next one", async () => {
    let rejectFirst!: (error: Error) => void;
    h.command.mockImplementationOnce(() => new Promise<string>((_, reject) => (rejectFirst = reject)));
    const failed = build({ row: 0, col: 0 }).then(
      () => "ok",
      (error: Error) => error.message,
    );
    const next = build({ row: 1, col: 0 });
    await tick();
    expect(h.command).toHaveBeenCalledTimes(1);
    rejectFirst(new Error("boom"));
    expect(await failed).toBe("boom");
    expect(await next).toBeDefined();
    expect(h.command).toHaveBeenCalledTimes(2);
  });
});

describe("shared AppState host", () => {
  it("captures the game before a queued host tree call and preserves that snapshot", async () => {
    h.hostEnabled = true;
    let releaseFirst!: () => void;
    const captures: string[] = [];
    h.command.mockImplementation(async (name, json) => {
      if (name === "app_db_clone_capture") {
        const capture = JSON.stringify({ game: appData.currentGame });
        return JSON.stringify(capture);
      }
      if (name !== "app_db_clone_tree") throw new Error(`unexpected command ${name}`);
      const request = JSON.parse(json) as { captureJson: string };
      captures.push(request.captureJson);
      if (captures.length === 1)
        return new Promise<string>((resolve) => (releaseFirst = () => resolve(JSON.stringify(reply(null)))));
      return JSON.stringify(reply(null));
    });

    const first = buildDBReferenceTree("p1", selection(), { row: 0, col: 0 }, [], []);
    await vi.waitFor(() => expect(h.command.mock.calls.some(([name]) => name === "app_db_clone_tree")).toBe(true));
    const second = buildDBReferenceTree("p2", selection(), { row: 0, col: 0 }, [], []);
    await vi.waitFor(() => expect(captures).toHaveLength(1));
    writableAppData().currentGame = "rome2";
    releaseFirst();
    await Promise.all([first, second]);

    expect(captures).toEqual([JSON.stringify({ game: "wh3" }), JSON.stringify({ game: "wh3" })]);
    expect(h.index).not.toHaveBeenCalled();
  });
});
