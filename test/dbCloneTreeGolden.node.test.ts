/*
 * Golden for the Rust DB Clone tree commands (`db_clone_tree`, `db_clone_indirect_refs`, S4d-18/S4d-18b).
 *
 * Each synthetic world below is built into temp packs and a temp schema. Every call goes through the adapters
 * `buildDBReferenceTree` / `buildDBIndirectReferences` of src/DBClone.ts (the nested result is flattened for the
 * comparison) and through the raw commands of the real addon. The complete results (flat pre-order lists, names,
 * order, key sets, absent `isIndirectRef`) must match test/fixtures/dbCloneTreeGolden.json.
 *
 * That file holds the results of the TypeScript builders, which were removed in S4d-18b. It is not regenerated from
 * Rust output, so `WHMM_UPDATE_GOLDEN=1` fails here: a change of the golden means a change of behaviour that was
 * agreed with the TypeScript, and needs a reviewed edit by hand.
 *
 * Lone surrogates are written as U+E000 (a lead) and U+E001 (a trail) in the world definitions.
 */
import { freezeRustFiles } from "./helpers/rustGoldenInputs";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, describe, expect, it, vi } from "vitest";
import { getNativeBinding } from "../src/native/loader";
import { compress } from "../src/native/zstd";
import { serializeDbTable, writeRawPack } from "../src/packCore";
import type { DBField, DBVersion, Field } from "../src/packFileTypes";
import { syncRustAppState } from "./helpers/rustAppState";
import { asWritable } from "./helpers/writableAppData";

const state = vi.hoisted(() => ({ userData: "", schemaPath: "" }));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: () => state.userData,
      getVersion: () => "0.0.0",
      getName: () => "wh3mm",
      getAppPath: () => process.cwd(),
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      whenReady: () => Promise.resolve(),
      setAppUserModelId: () => undefined,
    },
    ipcMain: {
      removeHandler: () => undefined,
      handle: () => undefined,
      removeAllListeners: () => undefined,
      on: () => undefined,
      once: () => undefined,
    },
    BrowserWindow: Object.assign(stub() as object, { getAllWindows: () => [], getFocusedWindow: () => null }),
    clipboard: stub(),
    dialog: stub(),
    shell: stub(),
    screen: stub(),
    Menu: stub(),
    net: stub(),
    session: stub(),
    protocol: stub(),
    nativeImage: stub(),
    powerMonitor: stub(),
    safeStorage: stub(),
    default: {},
  };
});
vi.unmock("../src/packsDataLoader");
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
vi.mock("electron-log/main", () => {
  const log = Object.assign(() => undefined, {
    initialize: () => undefined,
    transports: { file: {}, console: {} },
    errorHandler: { startCatching: () => undefined },
    functions: {},
    scope: () => log,
    info: () => undefined,
    warn: () => undefined,
    error: () => undefined,
    debug: () => undefined,
    log: () => undefined,
  });
  return { default: log };
});
vi.mock("../src/schema", async (importOriginal) => {
  const original = await importOriginal<typeof import("../src/schema")>();
  return { ...original, getSchemaFilePath: () => state.schemaPath };
});

const env = process.env;
const goldenPath = path.join(__dirname, "fixtures", "dbCloneTreeGolden.json");

// -- world definitions ------------------------------------------------------------------------------------------------

type Cell = [table: string, column: string, value: string];
/** `[name, referenced table without _tables, referenced column]`; a field with no reference has just the name. */
type FieldSpec = [name: string, refTable?: string, refColumn?: string];
type TableSpec = [name: string, fields: FieldSpec[]];
type FileSpec = [table: string, sub: string, rows: string[][]];
interface FlatIn {
  name: string;
  tableName: string;
  parent: number | null;
}
interface TreeCall {
  kind: "tree";
  db: string;
  subname?: string;
  row: number;
  col: number;
  refs?: Cell[];
  sel?: Cell[];
  tree?: FlatIn[];
  /** Derive `tree` from the result of the call with this index of the same world (a deep input tree). */
  treeFrom?: { call: number; rename?: string };
  /** The selected pack is the data folder's db.pack, spelled in another case with forward slashes. */
  spelled?: boolean;
}
interface IndirectCall {
  kind: "indirect";
  selected: Cell;
  refs?: Cell[];
}
interface World {
  name: string;
  tables: TableSpec[];
  mod: FileSpec[];
  vanilla?: FileSpec[];
  calls: (TreeCall | IndirectCall)[];
}

const tree = (db: string, row: number, col: number, extra: Partial<TreeCall> = {}): TreeCall => ({
  kind: "tree",
  db,
  row,
  col,
  ...extra,
});
const indirect = (selected: Cell, refs?: Cell[]): IndirectCall => ({ kind: "indirect", selected, refs });
const node = (name: string, tableName: string, parent: number | null): FlatIn => ({ name, tableName, parent });

const W1_TABLES: TableSpec[] = [
  ["a_tables", [["key"], ["b", "b", "key"], ["c", "c", "key"]]],
  ["b_tables", [["key"], ["d", "d", "key"]]],
  ["c_tables", [["key"], ["d", "d", "key"]]],
  ["d_tables", [["key"]]],
  ["e_tables", [["key"], ["a_ref", "a", "key"]]],
];
const SEL: Cell = ["b_tables", "key", "b1"];
const ROOT_NAME = "a_tables key : b1";

const mainWorld: World = {
  name: "main",
  tables: [...W1_TABLES, ["start_pos_x_tables", [["key"]]]],
  mod: [
    [
      "a_tables",
      "data__",
      [
        ["a1", "b1", "c1"],
        ["a2", "b1", "c2"],
        ["b1", "b9", "c1"],
      ],
    ],
    ["b_tables", "data__", [["b1", "d1"]]],
    [
      "c_tables",
      "data__",
      [
        ["c1", "d1"],
        ["c2", "d2"],
      ],
    ],
    ["d_tables", "data__", [["d1"], ["d2"]]],
    [
      "e_tables",
      "data__",
      [
        ["e1", "a1"],
        ["e2", "a2"],
      ],
    ],
  ],
  vanilla: [
    ["a_tables", "data__", [["av", "b1", "c1"]]],
    [
      "b_tables",
      "data__",
      [
        ["b1", "dv"],
        ["bv", "d2"],
      ],
    ],
    ["d_tables", "data__", [["dv"]]],
  ],
  calls: [
    tree("a_tables", 0, 0),
    tree("a_tables", 0, 1),
    tree("a_tables", 2, 0, { sel: [SEL] }),
    tree("a_tables", -1, -1, { sel: [SEL] }),
    tree("a_tables", -1, 0, { sel: [SEL] }),
    tree("a_tables", 0, -1, { sel: [SEL] }),
    tree("a_tables", -1, -1),
    tree("a_tables", 0, 0, { sel: [SEL] }),
    tree("a_tables", -1, -1, { sel: [["a_tables", "key", "a2"]] }),
    tree("a_tables", -1, -1, {
      sel: [
        ["a_tables", "key", "b1"],
        ["b_tables", "key", "zzz"],
      ],
    }),
    tree("a_tables", 2, 0, { sel: [["b_tables", "key", "a1"]] }),
    tree("a_tables", 2, 0, {
      sel: [SEL],
      refs: [
        ["a_tables", "key", "a2"],
        ["c_tables", "key", "c1"],
        ["e_tables", "a_ref", "a1"],
      ],
    }),
    tree("a_tables", 0, 0, {
      refs: [
        ["b_tables", "key", "b1"],
        ["e_tables", "a_ref", "a1"],
      ],
    }),
    tree("b_tables", 0, 0),
    tree("d_tables", 1, 0),
    // existingTree: the parent of the node named like the build's parent, the root as its own parent, the first
    // depth-first match and a missing name.
    tree("a_tables", 2, 0, {
      sel: [SEL],
      tree: [node("", "", null), node("p", "a_tables", 0), node(ROOT_NAME, "x_tables", 1)],
    }),
    tree("a_tables", 2, 0, {
      sel: [SEL],
      tree: [node("", "", null), node("p", "x_tables", 0), node(ROOT_NAME, "a_tables", 1)],
    }),
    tree("a_tables", 2, 0, { sel: [SEL], tree: [node("", "", null), node("other", "a_tables", 0)] }),
    tree("a_tables", 2, 0, { sel: [SEL], tree: [node(ROOT_NAME, "a_tables", null)] }),
    tree("a_tables", 2, 0, { sel: [SEL], tree: [node(ROOT_NAME, "x_tables", null)] }),
    tree("a_tables", 2, 0, {
      sel: [SEL],
      tree: [
        node("", "", null),
        node("A", "x_tables", 0),
        node("B", "a_tables", 0),
        node(ROOT_NAME, "t", 2),
        node(ROOT_NAME, "t", 1),
      ],
    }),
    tree("a_tables", 2, 0, {
      sel: [SEL],
      tree: [
        node("", "", null),
        node("A", "a_tables", 0),
        node("B", "x_tables", 0),
        node(ROOT_NAME, "t", 2),
        node(ROOT_NAME, "t", 1),
      ],
    }),
    tree("a_tables", 0, 0, { tree: [node("a_tables key : a1", "b_tables", null)] }),
    // early exits
    tree("start_pos_x_tables", 0, 0),
    tree("not_a_table_tables", 0, 0),
    tree("a_tables", 5, 0),
    tree("a_tables", 0, 9),
    tree("a_tables", 0, 0, { subname: "data__nope" }),
    tree("a_tables", 0, 0, { subname: "data__" }),
    indirect(["b_tables", "key", "b1"]),
    indirect(["a_tables", "key", "a1"]),
    indirect(["c_tables", "key", "c1"]),
    indirect(["d_tables", "key", "d1"]),
    indirect(["d_tables", "key", "d1"], [["b_tables", "d", "d1"]]),
    indirect(
      ["b_tables", "key", "b1"],
      [
        ["a_tables", "key", "a2"],
        ["a_tables", "key", "av"],
      ],
    ),
    indirect(["b_tables", "key", "nothing"]),
    indirect(["a_tables", "b", "b1"]),
    indirect(["zz_tables", "key", "b1"]),
    indirect(["start_pos_x_tables", "key", "b1"]),
  ],
};

const emptyKeyWorld = (name: string, tRow: string[]): World => ({
  name,
  tables: [
    ["s_tables", [["key"]]],
    ["t_tables", [["k1"], ["k2"], ["rs", "s", "key"]]],
    ["u_tables", [["uk"], ["ru", "s", "key"]]],
    [
      "w_tables",
      [
        ["wk1", "t", "k1"],
        ["wk2", "t", "k2"],
        ["wu", "u", "uk"],
      ],
    ],
  ],
  mod: [
    ["s_tables", "data__", [["sv"]]],
    ["t_tables", "data__", [tRow]],
    ["u_tables", "data__", [["u1", "sv"]]],
  ],
  calls: [
    tree("s_tables", 0, 0, { sel: [["s_tables", "key", "sv"]] }),
    tree("s_tables", 0, 0, { sel: [["s_tables", "key", "sv"]], refs: [["t_tables", "k1", "t1k1"]] }),
    tree("s_tables", 0, 0),
    indirect(["s_tables", "key", "sv"]),
  ],
});

const REMAP_TABLES: TableSpec[] = [
  ["s_tables", [["key"]]],
  ["t_tables", [["k"], ["z", "z", "key"], ["r", "s", "key"], ["r2", "s", "key"]]],
  ["w_tables", [["wk", "t", "k"]]],
  ["z_tables", [["key"]]],
];
const SV_SEL: Cell = ["s_tables", "key", "sv"];

const worlds: World[] = [
  mainWorld,
  emptyKeyWorld("empty-key-last", ["t1k1", "", "sv"]),
  emptyKeyWorld("empty-key-first", ["", "t1k2", "sv"]),
  emptyKeyWorld("empty-key-none", ["t1k1", "t1k2", "sv"]),
  {
    name: "remap-pinned-to-file",
    tables: REMAP_TABLES,
    mod: [
      ["s_tables", "data__", [["sv"]]],
      ["t_tables", "data__a", [["x", "za", "other", "other"]]],
      ["t_tables", "data__b", [["x", "zb", "sv", "other"]]],
      ["z_tables", "data__", [["za"], ["zb"]]],
    ],
    calls: [tree("s_tables", 0, 0, { sel: [SV_SEL] }), indirect(SV_SEL)],
  },
  {
    name: "remap-pinned-to-pack",
    tables: REMAP_TABLES,
    mod: [
      ["s_tables", "data__", [["sv"]]],
      ["t_tables", "data__", [["x", "zm", "other", "other"]]],
      ["z_tables", "data__", [["zm"], ["zv"]]],
    ],
    vanilla: [["t_tables", "data__", [["x", "zv", "sv", "other"]]]],
    calls: [tree("s_tables", 0, 0, { sel: [SV_SEL] }), indirect(SV_SEL)],
  },
  {
    // Two columns named k: the remap reads the first one, a lookup compares the last one.
    name: "remap-finds-nothing",
    tables: [
      ["s_tables", [["key"]]],
      ["t_tables", [["k"], ["k"], ["r", "s", "key"], ["r2", "s", "key"]]],
      ["w_tables", [["wk", "t", "k"]]],
    ],
    mod: [
      ["s_tables", "data__", [["sv"]]],
      ["t_tables", "data__a", [["x", "q", "sv", "no"]]],
      ["t_tables", "data__b", [["x", "x", "no", "sv"]]],
    ],
    calls: [tree("s_tables", 0, 0, { sel: [SV_SEL] }), indirect(SV_SEL)],
  },
  {
    name: "duplicate-rows",
    tables: [
      ["a_tables", [["key"], ["x", "x", "key"]]],
      ["x_tables", [["key"], ["z", "z", "key"], ["z2", "z", "key"]]],
      ["z_tables", [["key"]]],
    ],
    mod: [
      ["a_tables", "data__", [["a1", "x1"]]],
      [
        "x_tables",
        "data__",
        [
          ["x1", "z1", "z1"],
          ["x1", "z2", "z1"],
        ],
      ],
      ["z_tables", "data__", [["z1"], ["z2"]]],
    ],
    calls: [tree("a_tables", 0, 0), tree("x_tables", 1, 0), indirect(["z_tables", "key", "z1"])],
  },
  {
    name: "cycles",
    tables: [["c_tables", [["key"], ["next", "c", "key"]]]],
    mod: [
      [
        "c_tables",
        "data__",
        [
          ["c1", "c2"],
          ["c2", "c1"],
          ["c3", "c3"],
        ],
      ],
    ],
    calls: [
      tree("c_tables", 0, 0),
      tree("c_tables", 1, 0),
      tree("c_tables", 2, 0),
      tree("c_tables", -1, -1, { sel: [["c_tables", "key", "c3"]] }),
      tree("c_tables", 0, 0, { sel: [["c_tables", "key", "c2"]] }),
    ],
  },
  {
    // (t, x, "y : z") and (t, "x : y", "z") have one name and two keys.
    name: "name-collision",
    tables: [
      ["a_tables", [["key"], ["p", "t", "x"], ["q", "t", "x : y"]]],
      ["t_tables", [["x"], ["x : y"], ["r", "s", "key"]]],
      ["s_tables", [["key"]]],
      [
        "w_tables",
        [
          ["wp", "t", "x"],
          ["wq", "t", "x : y"],
        ],
      ],
    ],
    mod: [
      ["a_tables", "data__", [["a1", "y : z", "z"]]],
      ["t_tables", "data__", [["y : z", "z", "sv"]]],
      ["s_tables", "data__", [["sv"]]],
    ],
    calls: [tree("a_tables", 0, 0), tree("s_tables", 0, 0, { sel: [SV_SEL] }), indirect(SV_SEL)],
  },
  {
    name: "ignored-tables",
    tables: [
      ["a_tables", [["key"], ["sp", "start_pos_x", "key"], ["al", "allied_recruitment_core_units", "key"]]],
      ["start_pos_x_tables", [["key"], ["a_ref", "a", "key"]]],
      ["allied_recruitment_core_units_tables", [["key"], ["a_ref", "a", "key"]]],
    ],
    mod: [
      ["a_tables", "data__", [["a1", "s1", "al1"]]],
      ["start_pos_x_tables", "data__", [["s1", "a1"]]],
      ["allied_recruitment_core_units_tables", "data__", [["al1", "a1"]]],
    ],
    calls: [
      tree("a_tables", 0, 0),
      tree("start_pos_x_tables", 0, 0),
      tree("allied_recruitment_core_units_tables", 0, 0),
      tree("a_tables", 0, 0, { sel: [["start_pos_x_tables", "key", "a1"]] }),
      tree("a_tables", 0, 0, { sel: [["a_tables", "key", "a1"]] }),
      indirect(["start_pos_x_tables", "key", "s1"]),
      indirect(["a_tables", "key", "a1"]),
      indirect(["allied_recruitment_core_units_tables", "key", "al1"]),
    ],
  },
  {
    name: "same-column",
    tables: [
      ["a_tables", [["key"], ["b", "b", "key"]]],
      ["b_tables", [["key", "d", "key"]]],
      ["d_tables", [["key"]]],
    ],
    mod: [
      ["a_tables", "data__", [["a1", "b1"]]],
      ["b_tables", "data__", [["b1"]]],
      ["d_tables", "data__", [["b1"]]],
    ],
    calls: [
      tree("a_tables", 0, 0),
      tree("b_tables", 0, 0),
      tree("b_tables", -1, -1, { sel: [["b_tables", "key", "b1"]] }),
    ],
  },
  {
    // The unit 0xD800 (U+E000) and 0xDC00 (U+E001) as lone surrogates, and non-ASCII text.
    name: "utf16-units",
    tables: [
      ["a_tables", [["key"], ["b", "b", "key"]]],
      ["b_tables", [["key"], ["c", "c", "key"]]],
      ["c_tables", [["key"]]],
    ],
    mod: [
      [
        "a_tables",
        "data__",
        [
          ["a\u{E000}", "b\u{E000}"],
          ["\u{E001}x", "b\u{E001}"],
          ["a😀", "b😀"],
        ],
      ],
      [
        "b_tables",
        "data__",
        [
          ["b\u{E000}", "日本ü"],
          ["b\u{E001}", "日本x"],
          ["b😀", "日本ü"],
        ],
      ],
      ["c_tables", "data__", [["日本ü"], ["日本x"]]],
    ],
    calls: [
      tree("a_tables", 0, 0),
      tree("a_tables", 1, 0),
      tree("a_tables", 2, 0),
      tree("b_tables", -1, -1, { sel: [["b_tables", "key", "b\u{E000}"]] }),
      tree("b_tables", -1, -1, { sel: [["b_tables", "key", "b\u{E001}"]] }),
      indirect(["c_tables", "key", "日本ü"]),
      indirect(["b_tables", "key", "b\u{E000}"]),
      indirect(["b_tables", "key", "b\u{E001}"], [["a_tables", "b", "b\u{E001}"]]),
    ],
  },
  {
    // Integer-like column names are enumerated first by a JS object: 2, 10, then b.
    name: "integer-like-columns",
    tables: [
      ["s_tables", [["key"]]],
      ["t_tables", [["tk"], ["b", "s", "key"], ["10", "s", "key"], ["2", "s", "key"]]],
      ["w_tables", [["wa", "t", "tk"]]],
    ],
    mod: [
      ["s_tables", "data__", [["sv"]]],
      [
        "t_tables",
        "data__",
        [
          ["r1", "sv", "n", "n"],
          ["r2", "n", "sv", "n"],
          ["r3", "n", "n", "sv"],
        ],
      ],
    ],
    calls: [tree("s_tables", 0, 0), indirect(SV_SEL), tree("s_tables", 0, 0, { sel: [SV_SEL] })],
  },
  {
    // The selected pack is db.pack itself, written in another case with forward slashes.
    name: "same-pack-spelling",
    tables: W1_TABLES,
    mod: [["a_tables", "data__", [["a1", "b1", "c1"]]]],
    vanilla: [
      ["a_tables", "data__", [["a1", "b1", "c1"]]],
      ["b_tables", "data__", [["b1", "d1"]]],
      ["c_tables", "data__", [["c1", "d1"]]],
      ["d_tables", "data__", [["d1"]]],
      ["e_tables", "data__", [["e1", "a1"]]],
    ],
    calls: [tree("a_tables", 0, 0, { spelled: true }), tree("a_tables", 0, 0)],
  },
];

const DEPTH = 1100;
const deepRows = Array.from({ length: DEPTH + 1 }, (_, i) => [`c${i}`, i === DEPTH ? "" : `c${i + 1}`]);
worlds.push({
  name: "deep-chain",
  tables: [["c_tables", [["key"], ["next", "c", "key"]]]],
  mod: [["c_tables", "data__", deepRows]],
  calls: [
    tree("c_tables", 0, 0),
    tree("c_tables", -1, -1, { sel: [["c_tables", "key", "c5"]] }),
    tree("c_tables", -1, -1, { sel: [["c_tables", "key", "c5"]], treeFrom: { call: 0 } }),
    tree("c_tables", -1, -1, { sel: [["c_tables", "key", "c5"]], treeFrom: { call: 0, rename: "c_tables key : c5" } }),
    indirect(["c_tables", "key", "c700"]),
  ],
});

// -- harness ----------------------------------------------------------------------------------------------------------

const lone = (text: string) => text.replace(/\u{E000}/gu, "\ud800").replace(/\u{E001}/gu, "\udc00");

const metadata = {
  game: "wh3" as const,
  byteMask: 3,
  refFileCount: 0,
  headerBuffer: Buffer.from([255, 255, 255, 127]),
  dependencies: [],
};
const field = (name: string, ref: string[] | null): DBField => ({
  name,
  field_type: "StringU16",
  is_reference: ref,
  is_key: false,
  default_value: "",
  is_filename: false,
  description: "",
  ca_order: 0,
  is_bitwise: 0,
  enum_values: {},
});
const versionOf = (fields: FieldSpec[], suffix: boolean): DBVersion => ({
  version: 0,
  fields: fields.map(([name, refTable, refColumn]) =>
    field(name, refTable ? [suffix ? `${refTable}_tables` : refTable, refColumn!] : null),
  ),
});
const writePack = (file: string, files: FileSpec[]) =>
  writeRawPack(
    file,
    files.map(([table, sub, rows]) => {
      const spec = worldTables.get(table)!;
      return {
        name: `db\\${table}\\${sub}`,
        buffer: serializeDbTable(
          versionOf(spec, false),
          rows.map((row) => row.map((value): Field[] => [{ type: "String", val: lone(value) }])),
        ),
      };
    }),
    metadata,
  );
let worldTables = new Map<string, FieldSpec[]>();

interface FlatOut {
  name: string;
  tableName: string;
  columnName: string;
  value: string;
  parent: number | null;
  isIndirectRef?: boolean;
}

/** The nested TypeScript tree as a flat pre-order list; an unset `isIndirectRef` stays absent. */
const flatten = (root: IViewerTreeNodeWithData): FlatOut[] => {
  const out: FlatOut[] = [];
  const stack: [IViewerTreeNodeWithData, number | null][] = [[root, null]];
  while (stack.length > 0) {
    const [current, parent] = stack.pop()!;
    const index = out.length;
    const entry: FlatOut = {
      name: current.name,
      tableName: current.tableName,
      columnName: current.columnName,
      value: current.value,
      parent,
    };
    if (current.isIndirectRef !== undefined) entry.isIndirectRef = current.isIndirectRef;
    out.push(entry);
    for (let child = current.children.length - 1; child >= 0; child--)
      stack.push([current.children[child] as IViewerTreeNodeWithData, index]);
  }
  return out;
};

/** A tree input node as the flat wire shape: the hand-written ones have the column `key` and no value. */
const toWire = (item: FlatIn | FlatOut) => ({
  name: item.name,
  tableName: item.tableName,
  columnName: "columnName" in item ? (item as FlatOut).columnName : "key",
  value: "value" in item ? (item as FlatOut).value : "",
  parent: item.parent,
});

const nest = (flat: (FlatIn | FlatOut)[]): IViewerTreeNodeWithData => {
  const nodes = flat.map((item) => ({ ...toWire(item), children: [] as IViewerTreeNodeWithData[] }));
  flat.forEach((item, index) => {
    if (item.parent !== null) nodes[item.parent].children.push(nodes[index]);
  });
  return nodes[0];
};

/** Same keys on every entry: an absent `isIndirectRef` is not an `undefined` one. */
const expectSameKeys = (actual: Result, expected: Result, label: string) => {
  expect(actual?.length, label).toBe(expected?.length);
  actual?.forEach((entry, index) =>
    expect(Object.keys(entry).sort(), `${label} #${index}`).toEqual(Object.keys(expected![index]).sort()),
  );
};

/** Every node of the nested result has an array of children (the renderer relies on it). */
const expectNestedShape = (root: IViewerTreeNodeWithData) => {
  const stack = [root];
  while (stack.length > 0) {
    const current = stack.pop()!;
    expect(Array.isArray(current.children)).toBe(true);
    stack.push(...(current.children as IViewerTreeNodeWithData[]));
  }
};

const cellNode = ([tableName, columnName, rawValue]: Cell): IViewerTreeNodeWithData => {
  const value = lone(rawValue);
  return { name: `${tableName} ${columnName} : ${value}`, children: [], tableName, columnName, value };
};
const cellTuple = ([tableName, columnName, value]: Cell): Cell => [tableName, columnName, lone(value)];
const cellRef = ([tableName, columnName, value]: Cell) => ({ tableName, columnName, value: lone(value) });

type Result = FlatOut[] | null;
const goldenFile = async (): Promise<Record<string, { call: unknown; ts: Result }[]>> =>
  JSON.parse(await fs.readFile(goldenPath, "utf8")) as Record<string, { call: unknown; ts: Result }[]>;

const describeNative = getNativeBinding() ? describe : describe.skip;

describeNative("DB Clone tree adapters and commands against the TypeScript golden", () => {
  const dirs: string[] = [];
  afterAll(async () => {
    const { getMainBackend } = await import("../src/backend/main");
    getMainBackend().releaseMemory?.();
    await Promise.all(dirs.map((dir) => fs.rm(dir, { recursive: true, force: true })));
  });

  it(
    "gives the golden results for every call of every world, through the adapters and the raw commands",
    { timeout: 600_000 },
    async () => {
      const dir = await fs.mkdtemp(path.join(os.tmpdir(), "whmm-db-clone-tree-golden-"));
      dirs.push(dir);
      state.userData = dir;
      const { default: appData } = await import("../src/appData");
      const dbClone = await import("../src/DBClone");
      const { createMainCommands } = await import("../src/backend/main");
      const commands = createMainCommands();
      const dataFolder = path.join(dir, "data");
      await fs.mkdir(dataFolder);
      asWritable(appData).currentGame = "wh3";
      appData.gamesToGameFolderPaths.wh3 = {
        gamePath: dir,
        dataFolder,
        contentFolder: undefined,
        customModFolders: [],
        modSourceOrder: ["data", "workshop"],
      };

      const recorded: Record<string, { call: unknown; ts: Result }[]> = {};
      // the packs, schema and raw command arguments of every world, for the Rust replay
      const frozenFiles: Record<string, Uint8Array> = {};
      const frozenCalls: { world: string; command: string; args: string }[] = [];
      for (const world of worlds) {
        worldTables = new Map(world.tables);
        // The adapters take the schema from the Rust capture, so each world has its own schema folder.
        const schemaDir = path.join(dir, `schema-${world.name}`);
        await fs.mkdir(schemaDir);
        state.schemaPath = path.join(schemaDir, "schema_wh3.json.zst");
        env.WHMM_SCHEMA_DIR = schemaDir;
        const definitions = Object.fromEntries(
          world.tables.map(([name, fields]) => [name, [versionOf(fields, false)]]),
        );
        await fs.writeFile(state.schemaPath, await compress(Buffer.from(JSON.stringify({ definitions }))));
        const modPack = path.join(dir, `${world.name}-mod.pack`);
        await writePack(modPack, world.mod);
        await writePack(path.join(dataFolder, "db.pack"), world.vanilla ?? []);
        await syncRustAppState(dir);
        const spelledPack = path.join(dataFolder, "db.pack").toUpperCase().replace(/\\/g, "/");
        const context = {
          game: "wh3",
          schemaPath: state.schemaPath,
          dataFolder,
          dbPackName: "db.pack",
          vanillaPackIndex: null,
        };

        const vanillaPack = path.join(dataFolder, "db.pack");
        const spellings: Record<string, string> = {
          [modPack]: `ROOT/${world.name}/${world.name}-mod.pack`,
          [dataFolder]: `ROOT/${world.name}`,
          [vanillaPack]: `ROOT/${world.name}/db.pack`,
          [spelledPack]: `SPELLED/${world.name}/db.pack`,
          [state.schemaPath]: `ROOT/${world.name}/schema_wh3.json.zst`,
        };
        frozenFiles[`${world.name}/${world.name}-mod.pack`] = await fs.readFile(modPack);
        frozenFiles[`${world.name}/db.pack`] = await fs.readFile(vanillaPack);
        frozenFiles[`${world.name}/schema_wh3.json.zst`] = await fs.readFile(state.schemaPath);
        const freeze = (command: string, args: unknown) =>
          frozenCalls.push({
            world: world.name,
            command,
            args: JSON.stringify(args, (_key, item) => (typeof item === "string" ? (spellings[item] ?? item) : item)),
          });

        const results: { call: unknown; ts: Result }[] = [];
        for (const call of world.calls) {
          let viaAdapter: Result;
          let raw: Result;
          if (call.kind === "tree") {
            let existing: FlatIn[] | FlatOut[] | undefined = call.tree;
            if (call.treeFrom) {
              // A deep input tree: the result of an earlier call, optionally with every name replaced but the last.
              const { call: from, rename } = call.treeFrom;
              const source = results[from].ts as FlatOut[];
              existing = rename
                ? source.map((item, index) => ({ ...item, name: index === source.length - 1 ? rename : `x${index}` }))
                : source;
            }
            const packPath = call.spelled ? spelledPack : modPack;
            const built = await dbClone.buildDBReferenceTree(
              packPath,
              { packPath, dbName: call.db, dbSubname: call.subname ?? "" },
              { row: call.row, col: call.col },
              (call.refs ?? []).map(cellTuple),
              (call.sel ?? []).map(cellNode),
              existing?.length ? nest(existing) : undefined,
            );
            if (built) expectNestedShape(built);
            viaAdapter = built ? flatten(built) : null;
            const treeArgs = {
              ...context,
              packPath,
              dbName: call.db,
              dbSubname: call.subname ?? null,
              row: call.row,
              col: call.col,
              existingRefs: (call.refs ?? []).map(cellRef),
              selectedNodes: (call.sel ?? []).map(cellRef),
              existingTree: (existing ?? []).map(toWire),
            };
            freeze("db_clone_tree", treeArgs);
            raw = (await commands.dbCloneTree(treeArgs)) as Result;
          } else {
            const selected = cellNode(call.selected);
            const found = await dbClone.buildDBIndirectReferences(modPack, selected, (call.refs ?? []).map(cellTuple));
            found.forEach(expectNestedShape);
            viaAdapter = found.map((item) => ({ ...flatten(item)[0], parent: null }));
            const indirectArgs = {
              ...context,
              packPath: modPack,
              selectedNode: cellRef(call.selected),
              existingRefs: (call.refs ?? []).map(cellRef),
            };
            freeze("db_clone_indirect_refs", indirectArgs);
            raw = (await commands.dbCloneIndirectRefs(indirectArgs)) as Result;
          }
          results.push({ call: JSON.parse(JSON.stringify(call)), ts: viaAdapter });
          // The whole result, including order, names, key sets and absent flags, must agree.
          const label = `${world.name}: ${JSON.stringify(call).slice(0, 160)}`;
          expect(raw, label).toStrictEqual(viaAdapter);
          expectSameKeys(raw, viaAdapter, label);
        }
        recorded[world.name] = results;
        // Every world must exercise something.
        expect(
          results.some((result) => result.ts && result.ts.length > 0),
          world.name,
        ).toBe(true);
      }

      freezeRustFiles("dbCloneTree", frozenFiles, { calls: frozenCalls }, dir);

      // The golden holds the TypeScript results and must stay that way (see the header).
      expect(
        env.WHMM_UPDATE_GOLDEN,
        "WHMM_UPDATE_GOLDEN would overwrite the TypeScript results with Rust ones",
      ).toBeUndefined();
      const golden = await goldenFile();
      expect(Object.keys(recorded)).toEqual(Object.keys(golden));
      for (const name of Object.keys(recorded)) {
        expect(recorded[name], name).toStrictEqual(golden[name]);
        recorded[name].forEach((entry, index) =>
          expectSameKeys(entry.ts, golden[name][index].ts, `${name} #${index} against the golden`),
        );
      }
    },
  );
});
