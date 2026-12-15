// Opt-in (WHMM_FIDELITY=1) real-data parity of the DB Clone reference tree (S4d-18). Read-only against the game and
// Workshop folders (nothing is written there; every cache lives in a temp userData copy).
//
// The same file runs on both sides and calls the exported `buildDBReferenceTree` and `buildDBIndirectReferences`:
//   * WHMM_DBCLONE_TREE_DUMP_DIR=<dir>: REFERENCE side, a `git archive` of 74412197 (all of DB Clone in TypeScript). It
//     plans the cases, calls the builders and writes `<case>.json.gz` (the inputs and the complete results) plus a
//     manifest of what was planned, done and capped.
//   * WHMM_DBCLONE_TREE_ORACLE=<dir of those dumps>: NEW side. It calls the builders with the SAME inputs (taken from
//     the dump, never from its own results) and compares every result completely.
// Run in chunks: WHMM_DBCLONE_TREE_CASES=<comma list of case-id prefixes>, WHMM_DBCLONE_TREE_TAG=<manifest name>,
// WHMM_DBCLONE_TREE_BUDGET_MS=<stop starting new cases after this long>, WHMM_DBCLONE_TREE_PLAN_ONLY=1 (list the cases), WHMM_DBCLONE_TREE_NOINDEX=1 (no vanilla pack
// index on both sides: the db-pack fallback), WHMM_DBCLONE_TREE_IMPACT=1 (index impact report only).
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "./helpers/compatPacks";
import { asWritable } from "./helpers/writableAppData";

const state = vi.hoisted(() => ({
  userData: "",
  noIndex: false,
  commandCalls: [] as { command: string; index: string | null }[],
}));

vi.mock("electron", () => {
  const stub = (): unknown =>
    new Proxy(function () {}, {
      get: (_target, property) => (property === "then" ? undefined : stub()),
      apply: () => undefined,
      construct: () => ({}),
    });
  return {
    app: {
      getPath: (name: string) => (name === "userData" ? state.userData : path.join(state.userData, name)),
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
// "No index" runs hide the index from both sides (the TS getVanillaPackIndex and whichever index API the port provides).
vi.mock("../src/vanillaPackIndex/store", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const wrapped: Record<string, unknown> = { ...actual };
  for (const name of ["getVanillaPackIndex", "getVanillaPackIndexFile"]) {
    const original = actual[name] as ((...args: unknown[]) => Promise<unknown>) | undefined;
    if (original) wrapped[name] = async (...args: unknown[]) => (state.noIndex ? undefined : original(...args));
  }
  const resolve = actual.resolveVanillaPackIndex as ((...args: unknown[]) => Promise<unknown>) | undefined;
  if (resolve) {
    wrapped.resolveVanillaPackIndex = async (...args: unknown[]) =>
      state.noIndex ? { arg: null, confirmation: undefined, index: undefined } : resolve(...args);
  }
  return wrapped;
});
// Records what the new adapters hand to the two tree commands (the reference never calls them).
vi.mock("../src/backend/main", async (importOriginal) => {
  const actual = await importOriginal<Record<string, any>>();
  return {
    ...actual,
    createMainCommands: (...args: unknown[]) =>
      new Proxy(actual.createMainCommands(...args), {
        get(target, property, receiver) {
          const value = Reflect.get(target, property, receiver);
          if ((property === "dbCloneTree" || property === "dbCloneIndirectRefs") && typeof value === "function") {
            return (commandArgs: any, ...rest: unknown[]) => {
              state.commandCalls.push({
                command: String(property),
                index: commandArgs?.vanillaPackIndex?.path ?? commandArgs?.vanillaPackIndexPath ?? null,
              });
              return value.apply(target, [commandArgs, ...rest]);
            };
          }
          return value;
        },
      }),
  };
});

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1";
const describeFidelity = enabled ? describe : describe.skip;
const DUMP_DIR = env.WHMM_DBCLONE_TREE_DUMP_DIR;
const ORACLE_DIR = env.WHMM_DBCLONE_TREE_ORACLE;
const REPORT = env.WHMM_DBCLONE_TREE_REPORT ?? path.join(os.tmpdir(), "dbclone-tree-parity.json");
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const CASE_FILTER = (env.WHMM_DBCLONE_TREE_CASES ?? "").split(/[,+]/).filter(Boolean);
const TAG = env.WHMM_DBCLONE_TREE_TAG ?? "all";
const BUDGET_MS = Number(env.WHMM_DBCLONE_TREE_BUDGET_MS ?? 0);
const NO_INDEX = env.WHMM_DBCLONE_TREE_NOINDEX === "1";
const IMPACT = env.WHMM_DBCLONE_TREE_IMPACT === "1";
const DIRECT_PICKS = Number(env.WHMM_DBCLONE_TREE_PICKS ?? 7);
const MOD_PICKS = Number(env.WHMM_DBCLONE_TREE_MOD_PICKS ?? 4);
/** Trees larger than this are not used as `existingTree` (each such call rebuilds and rewalks the whole tree). */
const EXPAND_MAX_NODES = Number(env.WHMM_DBCLONE_TREE_EXPAND_MAX ?? 30000);
const COPY_CACHES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
];
const DB_PACK = "db.pack";

const FAMILIES = [
  "main_units_tables",
  "land_units_tables",
  "building_levels_tables",
  "effect_bundles_tables",
  "agent_subtypes_tables",
  "technologies_tables",
];

// -- flat, complete representation of a result (undefined, key sets and child order are kept) ---------------------------------

type Prop = ["u"] | ["z"] | ["s", string] | ["b", boolean] | ["n", number] | ["j", string] | ["x", string];
interface FlatNode {
  parent: number;
  keys: string[]; // own enumerable keys in insertion order, `children` included
  props: Record<string, Prop>; // everything but `children`
}
type Outcome =
  | { kind: "undefined" }
  | { kind: "error"; message: string }
  | { kind: "tree"; flat: FlatNode[] }
  | { kind: "nodes"; flats: FlatNode[][] };

const encodeProp = (value: unknown): Prop => {
  if (value === undefined) return ["u"];
  if (value === null) return ["z"];
  if (typeof value === "string") return ["s", value];
  if (typeof value === "boolean") return ["b", value];
  if (typeof value === "number") return ["n", Object.is(value, -0) ? 0 : value];
  if (typeof value === "object") return ["j", JSON.stringify(value)];
  return ["x", typeof value];
};

const deflate = (root: any): FlatNode[] => {
  const out: FlatNode[] = [];
  const stack: [any, number][] = [[root, -1]];
  while (stack.length) {
    const [node, parent] = stack.pop()!;
    const index = out.length;
    const keys = Object.keys(node);
    const props: Record<string, Prop> = {};
    for (const key of keys) if (key !== "children") props[key] = encodeProp(node[key]);
    out.push({ parent, keys, props });
    const children = node.children;
    if (Array.isArray(children)) for (let i = children.length - 1; i >= 0; i--) stack.push([children[i], index]);
    else props.children = ["x", `not an array: ${typeof children}`];
  }
  return out;
};

const decodeProp = (prop: Prop): unknown => {
  switch (prop[0]) {
    case "u":
      return undefined;
    case "z":
      return null;
    case "j":
      return JSON.parse(prop[1]);
    case "x":
      return undefined;
    default:
      return prop[1];
  }
};

/** A fresh nested copy with the same keys in the same order (the builders may mutate what they are given). */
const inflate = (flat: FlatNode[]): any => {
  const nodes = flat.map((entry) => {
    const node: Record<string, unknown> = {};
    for (const key of entry.keys) node[key] = key === "children" ? [] : decodeProp(entry.props[key]);
    return node;
  });
  flat.forEach((entry, index) => {
    if (entry.parent >= 0) (nodes[entry.parent].children as unknown[]).push(nodes[index]);
  });
  return nodes[0];
};

const depthsOf = (flat: FlatNode[]): number[] => {
  const depths = new Array<number>(flat.length);
  flat.forEach((entry, index) => (depths[index] = entry.parent < 0 ? 0 : depths[entry.parent] + 1));
  return depths;
};
const propText = (flat: FlatNode[], index: number, key: string): string => {
  const prop = flat[index]?.props[key];
  return prop && prop[0] === "s" ? prop[1] : "";
};
const pathOf = (flat: FlatNode[], index: number): string => {
  const parts: string[] = [];
  for (let at = index, guard = 0; at >= 0 && guard < 100000; at = flat[at].parent, guard++)
    parts.push(JSON.stringify(propText(flat, at, "name")).slice(0, 80));
  return parts.reverse().slice(-6).join(" > ");
};
const showProp = (prop: Prop | undefined): string => (prop === undefined ? "<absent>" : JSON.stringify(prop));

interface Difference {
  group: string;
  detail: string;
}

const compareFlat = (reference: FlatNode[], current: FlatNode[]): Difference | undefined => {
  const length = Math.min(reference.length, current.length);
  for (let i = 0; i < length; i++) {
    const a = reference[i];
    const b = current[i];
    if (a.parent !== b.parent) {
      return {
        group: "structure/child order",
        detail: `entry ${i} parent ${a.parent} vs ${b.parent} at ${pathOf(reference, i)}`,
      };
    }
    const keysA = [...a.keys].sort().join(",");
    const keysB = [...b.keys].sort().join(",");
    if (keysA !== keysB)
      return { group: "key set", detail: `entry ${i} keys [${keysA}] vs [${keysB}] at ${pathOf(reference, i)}` };
    // Both sides' keys: a property that only the current side has (for example `children: null`) is a difference too.
    for (const key of new Set([...Object.keys(a.props), ...Object.keys(b.props)])) {
      if (JSON.stringify(a.props[key]) !== JSON.stringify(b.props[key])) {
        return {
          group: `value of ${key}`,
          detail: `entry ${i} ${key}: ${showProp(a.props[key])} vs ${showProp(b.props[key])} at ${pathOf(reference, i)}`,
        };
      }
    }
    if (a.keys.join(",") !== b.keys.join(",")) {
      return {
        group: "key order (values and key sets equal)",
        detail: `entry ${i} keys ${a.keys.join(",")} vs ${b.keys.join(",")}`,
      };
    }
  }
  if (reference.length !== current.length) {
    const longer = reference.length > current.length ? reference : current;
    return {
      group: "structure/node count",
      detail: `${reference.length} vs ${current.length} nodes; first extra entry at ${pathOf(longer, length)}`,
    };
  }
  return undefined;
};

const compareOutcome = (reference: Outcome, current: Outcome): Difference | undefined => {
  if (reference.kind !== current.kind) {
    const text = (o: Outcome) =>
      o.kind === "error" ? `error: ${o.message}` : o.kind === "undefined" ? "undefined" : o.kind;
    return {
      group: `result kind (${reference.kind} vs ${current.kind})`,
      detail: `${text(reference)} vs ${text(current)}`,
    };
  }
  if (reference.kind === "error" && current.kind === "error") {
    return reference.message === current.message
      ? undefined
      : { group: "error text", detail: `${reference.message} vs ${current.message}` };
  }
  if (reference.kind === "tree" && current.kind === "tree") return compareFlat(reference.flat, current.flat);
  if (reference.kind === "nodes" && current.kind === "nodes") {
    if (reference.flats.length !== current.flats.length)
      return {
        group: "structure/node count",
        detail: `${reference.flats.length} vs ${current.flats.length} indirect nodes`,
      };
    for (let i = 0; i < reference.flats.length; i++) {
      const difference = compareFlat(reference.flats[i], current.flats[i]);
      if (difference) return { ...difference, detail: `indirect node ${i}: ${difference.detail}` };
    }
  }
  return undefined;
};

// -- calls ----------------------------------------------------------------------------------------------------------------

type Cell = [string, string, string];
interface NodeLite {
  name: string;
  tableName: string;
  columnName: string;
  value: string;
  isIndirectRef?: boolean;
}
interface CallSpec {
  id: string;
  scenario: string;
  kind: "tree" | "indirect";
  packPath: string;
  selection: { dbName: string; dbSubname: string; packPath: string };
  target: { row: number; col: number };
  existingRefs: Cell[];
  selected: NodeLite[];
  /** The id of an earlier call of the case whose (reference) result is passed as `existingTree`. */
  existingTreeFrom?: string;
  /** For `indirect`: the node. */
  node?: NodeLite;
}
interface CallRecord {
  spec: CallSpec;
  outcome: Outcome;
}
interface CaseDump {
  id: string;
  source: string;
  table: string;
  noIndex: boolean;
  calls: CallRecord[];
}

// -- accepted differences (comparison side only; the reference side never reads this) ------------------------------------------

const KEY_MODE_OLD_ERROR = "TypeError: Cannot read properties of undefined (reading 'value')";
const MISSING_ROW_OLD_ERROR = "TypeError: Cannot read properties of undefined (reading '0')";

/**
 * Why a difference of one call is accepted (S4d-3, `ca8adc9e`; documented in docs/NATIVE.md S4d-18), or undefined. It decides from
 * the call's inputs and both results, never from anything stored in a dump, and accepts only these two calls:
 *  - key mode (row or column below 0) with no selected node: the old code threw on `undefined.value`, now `undefined`;
 *  - a row that does not exist: the old code threw on `undefined[0]`, now `undefined`.
 */
const acceptedReason = (spec: CallSpec, expected: Outcome, actual: Outcome): string | undefined => {
  if (spec.kind !== "tree" || expected.kind !== "error" || actual.kind !== "undefined") return undefined;
  const keyModeId = spec.id.endsWith("/key-mode-unselected") || spec.id === "vanilla.misc/negative-row";
  if (
    keyModeId &&
    (spec.target.row < 0 || spec.target.col < 0) &&
    Array.isArray(spec.selected) &&
    spec.selected.length === 0 &&
    expected.message === KEY_MODE_OLD_ERROR
  ) {
    return "key mode with no selected node: the old code threw on undefined.value, now undefined (S4d-3)";
  }
  if (
    spec.id === "vanilla.misc/missing-row" &&
    spec.target.row === 99999999 &&
    spec.target.col === 0 &&
    expected.message === MISSING_ROW_OLD_ERROR
  ) {
    return "a row that does not exist: the old code threw on undefined[0], now undefined (S4d-3)";
  }
  return undefined;
};

const nodeCopy = (node: NodeLite): any => {
  const copy: Record<string, unknown> = {
    name: node.name,
    children: [],
    tableName: node.tableName,
    columnName: node.columnName,
    value: node.value,
  };
  if (node.isIndirectRef !== undefined) copy.isIndirectRef = node.isIndirectRef;
  return copy;
};

const execute = async (L: any, spec: CallSpec, results: Map<string, Outcome>): Promise<Outcome> => {
  try {
    if (spec.kind === "tree") {
      let existingTree: any;
      if (spec.existingTreeFrom) {
        const from = results.get(spec.existingTreeFrom);
        if (from?.kind !== "tree") throw new Error(`harness: call ${spec.existingTreeFrom} has no tree to expand`);
        existingTree = inflate(from.flat);
      }
      const result = await L.dbClone.buildDBReferenceTree(
        spec.packPath,
        { ...spec.selection },
        { ...spec.target },
        spec.existingRefs.map((cell) => [...cell]),
        spec.selected.map(nodeCopy),
        existingTree,
      );
      return result === undefined ? { kind: "undefined" } : { kind: "tree", flat: deflate(result) };
    }
    const nodes = await L.dbClone.buildDBIndirectReferences(
      spec.packPath,
      nodeCopy(spec.node!),
      spec.existingRefs.map((cell) => [...cell]),
    );
    return nodes === undefined ? { kind: "undefined" } : { kind: "nodes", flats: nodes.map(deflate) };
  } catch (error) {
    return { kind: "error", message: error instanceof Error ? `${error.name}: ${error.message}` : String(error) };
  }
};

// -- harness --------------------------------------------------------------------------------------------------------------

const gcNow = () => {
  v8.setFlagsFromString("--expose-gc");
  vm.runInNewContext("gc")();
};
const gzJson = (file: string, value: unknown) =>
  fs.writeFileSync(file, zlib.gzipSync(Buffer.from(JSON.stringify(value)), { level: 3 }));
const readGzJson = (file: string) => JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString());
const safeName = (id: string) => id.replace(/[^A-Za-z0-9._-]+/g, "_");

const makeUserData = () => {
  const userData = path.join(os.tmpdir(), "b1b2", `tree-userdata-${process.pid}`);
  fs.rmSync(userData, { recursive: true, force: true });
  fs.mkdirSync(userData, { recursive: true });
  for (const name of fs.existsSync(REAL_USER_DATA) ? fs.readdirSync(REAL_USER_DATA) : []) {
    if (COPY_CACHES.some((pattern) => pattern.test(name)))
      fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(userData, name));
  }
  return userData;
};

const loadFresh = async (allVanillaPackNames: string[]) => {
  state.userData = makeUserData();
  vi.resetModules();
  const { default: appData } = await import("../src/appData");
  const schema = await import("../src/schema");
  await schema.initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  // The REAL data folder: nothing writes there (the folder snapshots of the run check it).
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder: path.join(GAME_DIR, "data"),
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  const dbClone = await import("../src/DBClone");
  const packFile = await import("../src/packCore/packFile");
  const dbCodec = await import("../src/packCore/dbCodec");
  const indexFormat = await import("../src/vanillaPackIndex/format");
  const zstd = await import("../src/native/zstd");
  return { appData, dbClone, schema, packFile, dbCodec, indexFormat, zstd };
};

// -- vanilla index facts ----------------------------------------------------------------------------------------------------

interface IndexFacts {
  /** Table name -> the vanilla packs (other than db.pack) that win at least one of its files. */
  otherPackTables: Map<string, Map<string, number>>;
  /** Table name -> number of files won by db.pack. */
  dbPackFiles: Map<string, number>;
  packNames: string[];
  totalDbFiles: number;
}

const readIndexFacts = async (L: any): Promise<IndexFacts | undefined> => {
  const file = path.join(state.userData, "vanilla-pack-index-wh3.bin");
  if (!fs.existsSync(file)) return undefined;
  const index = L.indexFormat.decodeVanillaPackIndex(Buffer.from(await L.zstd.decompress(fs.readFileSync(file))));
  if (!index) return undefined;
  const files: Map<string, string> = L.indexFormat.collectVanillaFilesUnderPrefix(index, "db\\");
  const otherPackTables = new Map<string, Map<string, number>>();
  const dbPackFiles = new Map<string, number>();
  for (const [filePath, pack] of files) {
    const table = filePath.split("\\")[1];
    if (!table) continue;
    if (pack === DB_PACK) dbPackFiles.set(table, (dbPackFiles.get(table) ?? 0) + 1);
    else {
      const packs = otherPackTables.get(table) ?? new Map<string, number>();
      packs.set(pack, (packs.get(pack) ?? 0) + 1);
      otherPackTables.set(table, packs);
    }
  }
  return { otherPackTables, dbPackFiles, packNames: index.packNames, totalDbFiles: files.size };
};

// -- planning (reference side only) -----------------------------------------------------------------------------------------

interface Pick {
  key: string;
  row: number;
}
interface TableInfo {
  table: string;
  subname: string;
  columnNames: string[];
  keyCol: number;
  otherCol: number;
  rowCount: number;
  picks: Pick[];
}

const cellText = (cell: any): string => String(cell.fields[cell.fields.length - 1].val);

/** Even picks over the sorted distinct keys of the key column, first and last included. */
const evenPicks = (distinct: [string, number][], count: number): Pick[] => {
  if (distinct.length === 0) return [];
  const take = Math.min(count, distinct.length);
  const chosen = new Set<number>();
  for (let i = 0; i < take; i++) chosen.add(take === 1 ? 0 : Math.round((i * (distinct.length - 1)) / (take - 1)));
  return [...chosen].map((at) => ({ key: distinct[at][0], row: distinct[at][1] }));
};

const readTable = async (L: any, packPath: string, table: string, count: number): Promise<TableInfo | undefined> => {
  const { readPackIndex, readPayload } = L.packFile;
  const pack = readPackIndex(packPath, { game: "wh3" });
  const entries = pack.entries
    .filter((entry: any) => entry.name.startsWith(`db\\${table}\\`))
    .sort((a: any, b: any) => (a.name < b.name ? -1 : 1));
  const versions = L.schema.DBNameToDBVersions.wh3[table];
  if (entries.length === 0 || !versions?.length) return undefined;
  const entry = entries[0];
  const buffer = await readPayload(pack, entry);
  const version = versions.find((v: any) => v.version === L.dbCodec.readDbTablePreamble(buffer).version) ?? versions[0];
  let parsed;
  try {
    parsed = L.dbCodec.parseDbTable(buffer, version);
  } catch {
    return undefined;
  }
  const referenced: string[] = L.schema.gameToReferences.wh3[table] ?? [];
  const names: string[] = version.fields.map((f: any) => f.name);
  const keyCol = Math.max(
    0,
    names.findIndex((name) => name === (referenced[0] ?? version.fields.find((f: any) => f.is_key)?.name)),
  );
  const otherIndex = names.findIndex((name, i) => i !== keyCol && !referenced.includes(name));
  const keyed = parsed.rows
    .map((row: any, index: number) => ({ key: cellText(row.cells[keyCol]), index }))
    .filter((r: any) => r.key !== "");
  const distinct = [
    ...new Map<string, number>(keyed.map((r: any) => [r.key, r.index] as [string, number])).entries(),
  ].sort((a, b) => (a[0] < b[0] ? -1 : 1));
  return {
    table,
    subname: entry.name.split("\\")[2],
    columnNames: names,
    keyCol,
    otherCol: otherIndex < 0 ? keyCol : otherIndex,
    rowCount: parsed.rows.length,
    picks: evenPicks(distinct, count),
  };
};

interface CasePlan {
  id: string;
  source: string;
  packPath: string;
  table: string;
  extra: boolean;
}

/** Referencing columns per table (how many `table.column` pairs point into it), the "many references" tables. */
const referenceWeights = (L: any): [string, number][] => {
  const referencedBy = L.schema.gameToDBFieldsReferencedBy.wh3 as Record<string, Record<string, unknown[]>>;
  return Object.entries(referencedBy)
    .map(
      ([table, columns]) =>
        [table, Object.values(columns).reduce((sum: number, list) => sum + list.length, 0)] as [string, number],
    )
    .sort((a, b) => b[1] - a[1] || (a[0] < b[0] ? -1 : 1));
};

const planCases = async (L: any, facts: IndexFacts | undefined, mods: string[]): Promise<CasePlan[]> => {
  const plans: CasePlan[] = [];
  const sources = [{ name: "vanilla", packPath: path.join(GAME_DIR, "data", DB_PACK), extras: 10 }].concat(
    mods.map((modPath) => ({
      name: path.basename(modPath, ".pack").replace(/[^A-Za-z0-9]+/g, "_"),
      packPath: modPath,
      extras: 2,
    })),
  );
  const weights = referenceWeights(L).filter(
    ([table]) => !FAMILIES.includes(table) && L.schema.DBNameToDBVersions.wh3[table],
  );
  // Tables with files from more than one vanilla pack (db.pack plus another winner), most files first.
  const multiPack = facts
    ? [...facts.otherPackTables.entries()]
        .filter(
          ([table]) =>
            facts.dbPackFiles.has(table) && !FAMILIES.includes(table) && L.schema.gameToReferences.wh3[table]?.length,
        )
        .sort(
          (a, b) =>
            [...b[1].values()].reduce((x, y) => x + y, 0) - [...a[1].values()].reduce((x, y) => x + y, 0) ||
            (a[0] < b[0] ? -1 : 1),
        )
        .map(([table]) => table)
    : [];
  for (const source of sources) {
    const { readPackIndex } = L.packFile;
    let present: Set<string>;
    try {
      present = new Set(
        readPackIndex(source.packPath, { game: "wh3" })
          .entries.map((entry: any) => /^db\\([^\\]+)\\/.exec(entry.name)?.[1])
          .filter(Boolean),
      );
    } catch {
      continue;
    }
    const extraTables =
      source.name === "vanilla"
        ? [...weights.slice(0, 6).map(([table]) => table), ...multiPack.slice(0, 4)]
        : weights.filter(([table]) => present.has(table)).map(([table]) => table);
    const seen = new Set<string>();
    for (const table of FAMILIES)
      if (present.has(table))
        // The comma expression (push, then remember the table) is kept as it was on the reference side, which must not change.
        // eslint-disable-next-line @typescript-eslint/no-unused-expressions
        (plans.push({
          id: `${source.name}.${table}`,
          source: source.name,
          packPath: source.packPath,
          table,
          extra: false,
        }),
          seen.add(table));
    for (const table of extraTables) {
      if (seen.has(table) || !present.has(table) || seen.size >= FAMILIES.length + source.extras) continue;
      seen.add(table);
      plans.push({ id: `${source.name}.${table}`, source: source.name, packPath: source.packPath, table, extra: true });
    }
  }
  return plans;
};

// -- the calls of one case --------------------------------------------------------------------------------------------------

const refsOf = (flat: FlatNode[]): Cell[] => {
  const refs: Cell[] = [];
  const seen = new Set<string>();
  flat.forEach((_entry, index) => {
    const cell: Cell = [
      propText(flat, index, "tableName"),
      propText(flat, index, "columnName"),
      propText(flat, index, "value"),
    ];
    if (!cell[0]) return;
    const key = JSON.stringify(cell);
    if (!seen.has(key)) {
      seen.add(key);
      refs.push(cell);
    }
  });
  return refs;
};
const liteOf = (flat: FlatNode[], index: number): NodeLite => {
  const lite: NodeLite = {
    name: propText(flat, index, "name"),
    tableName: propText(flat, index, "tableName"),
    columnName: propText(flat, index, "columnName"),
    value: propText(flat, index, "value"),
  };
  const flag = flat[index].props.isIndirectRef;
  if (flag && flag[0] === "b") lite.isIndirectRef = flag[1];
  return lite;
};

/** Runs the plan of one case. In dump mode `decide` creates specs from earlier results; the new side replays the dump. */
const runCase = async (
  plan: CasePlan,
  info: TableInfo,
  results: Map<string, Outcome>,
  emit: (spec: CallSpec) => Promise<Outcome>,
) => {
  const selection = { dbName: plan.table, dbSubname: info.subname, packPath: plan.packPath };
  const base = (id: string, scenario: string, extra: Partial<CallSpec>): CallSpec => ({
    id: `${plan.id}/${id}`,
    scenario,
    kind: "tree",
    packPath: plan.packPath,
    selection,
    target: { row: 0, col: 0 },
    existingRefs: [],
    selected: [],
    ...extra,
  });
  const picks = info.picks.slice(0, plan.source === "vanilla" ? DIRECT_PICKS : MOD_PICKS);
  const direct: { id: string; pick: Pick }[] = [];
  for (const pick of picks) {
    const id = `direct-${pick.row}`;
    await emit(base(id, "direct", { target: { row: pick.row, col: info.keyCol } }));
    direct.push({ id: `${plan.id}/${id}`, pick });
  }
  if (picks.length === 0) return;
  // A root that is not in the key column.
  if (info.otherCol !== info.keyCol)
    await emit(
      base(`direct-other-col-${picks[0].row}`, "direct", { target: { row: picks[0].row, col: info.otherCol } }),
    );
  // The largest direct tree is the base of everything below.
  let best: { id: string; nodes: number } | undefined;
  for (const entry of direct) {
    const outcome = results.get(entry.id);
    const nodes = outcome?.kind === "tree" ? outcome.flat.length : 0;
    if (!best || nodes > best.nodes) best = { id: entry.id, nodes };
  }
  const bestPick = direct.find((entry) => entry.id === best!.id)!.pick;
  const keyNode: NodeLite = {
    name: "key",
    tableName: plan.table,
    columnName: info.columnNames[info.keyCol],
    value: bestPick.key,
  };
  // Key mode and an indirect start, all four combinations.
  await emit(base("key-mode-selected", "key mode", { target: { row: -1, col: -1 }, selected: [keyNode] }));
  await emit(base("key-mode-unselected", "key mode", { target: { row: -1, col: -1 } }));
  await emit(
    base("key-mode-missing-key", "key mode", {
      target: { row: -1, col: -1 },
      selected: [{ ...keyNode, value: "\u0001no such key" }],
    }),
  );
  await emit(
    base("start-indirect-direct-cell", "indirect start", {
      target: { row: bestPick.row, col: info.keyCol },
      selected: [keyNode],
    }),
  );
  const bestOutcome = results.get(best!.id);
  if (bestOutcome?.kind !== "tree" || bestOutcome.flat.length < 3) return;
  const flat = bestOutcome.flat;
  const depths = depthsOf(flat);
  const childCounts = new Array<number>(flat.length).fill(0);
  flat.forEach((entry) => entry.parent >= 0 && childCounts[entry.parent]++);
  // Nodes of several kinds: a child of the root, the node with the most children, the deepest one, an indirect one.
  const chosen = new Map<string, number>();
  const pickNode = (label: string, index: number | undefined) =>
    index !== undefined && index > 1 && !chosen.has(label) && chosen.set(label, index);
  pickNode(
    "first-child",
    flat.findIndex((_e, i) => depths[i] === 2),
  );
  let most = -1;
  flat.forEach((_e, i) => i > 1 && (most < 0 || childCounts[i] > childCounts[most]) && (most = i));
  pickNode("most-children", most);
  let deepest = -1;
  flat.forEach((_e, i) => i > 1 && (deepest < 0 || depths[i] > depths[deepest]) && (deepest = i));
  pickNode("deepest", deepest);
  const indirect = flat.findIndex(
    (entry, i) => i > 1 && entry.props.isIndirectRef?.[0] === "b" && entry.props.isIndirectRef[1] === true,
  );
  pickNode("indirect", indirect < 0 ? undefined : indirect);
  pickNode("last", flat.length - 1);
  const seenKeys = new Set<string>();
  const nodes = [...chosen.entries()].filter(([, index]) => {
    const key = JSON.stringify(liteOf(flat, index));
    return !seenKeys.has(key) && seenKeys.add(key);
  });
  const allRefs = refsOf(flat);
  const expand = flat.length <= EXPAND_MAX_NODES;
  for (const [label, index] of nodes.slice(0, 3)) {
    const selected = [liteOf(flat, index)];
    // The combinations of the three inputs that matter for an expansion.
    if (expand) {
      await emit(
        base(`expand-${label}-tree-refs`, "expanded", {
          target: { row: bestPick.row, col: info.keyCol },
          selected,
          existingTreeFrom: best!.id,
          existingRefs: allRefs,
        }),
      );
      await emit(
        base(`expand-${label}-tree-only`, "expanded", {
          target: { row: bestPick.row, col: info.keyCol },
          selected,
          existingTreeFrom: best!.id,
        }),
      );
      await emit(
        base(`expand-${label}-refs-only`, "expanded", {
          target: { row: bestPick.row, col: info.keyCol },
          selected,
          existingRefs: allRefs,
        }),
      );
    }
    await emit(
      base(`expand-${label}-neither`, "expanded", { target: { row: bestPick.row, col: info.keyCol }, selected }),
    );
  }
  if (expand && nodes.length > 1) {
    // Two nodes at once, with the whole tree.
    await emit(
      base("expand-two-nodes", "expanded", {
        target: { row: bestPick.row, col: info.keyCol },
        selected: nodes.slice(0, 2).map(([, index]) => liteOf(flat, index)),
        existingTreeFrom: best!.id,
        existingRefs: allRefs,
      }),
    );
  }
  // Indirect references for several node types, with and without existingRefs.
  for (const [label, index] of nodes) {
    const node = liteOf(flat, index);
    await emit(base(`indirect-${label}-norefs`, "indirect refs", { kind: "indirect", node }));
    await emit(base(`indirect-${label}-refs`, "indirect refs", { kind: "indirect", node, existingRefs: allRefs }));
  }
  // The root column's own value and a made-up cell.
  await emit(base("indirect-root", "indirect refs", { kind: "indirect", node: keyNode }));
  await emit(
    base("indirect-unreferenced-column", "indirect refs", {
      kind: "indirect",
      node: { name: "x", tableName: plan.table, columnName: info.columnNames[info.otherCol], value: bestPick.key },
    }),
  );
};

/** Ignored and unknown tables, a missing row, subnames, an empty one included (vanilla only). */
const miscCalls = (L: any, vanillaInfo: TableInfo, dbPackPath: string): CallSpec[] => {
  const table = vanillaInfo.table;
  const sel = (dbName: string, dbSubname: string) => ({ dbName, dbSubname, packPath: dbPackPath });
  const make = (id: string, scenario: string, extra: Partial<CallSpec>): CallSpec => ({
    id: `vanilla.misc/${id}`,
    scenario,
    kind: "tree",
    packPath: dbPackPath,
    selection: sel(table, vanillaInfo.subname),
    target: { row: vanillaInfo.picks[0]?.row ?? 0, col: vanillaInfo.keyCol },
    existingRefs: [],
    selected: [],
    ...extra,
  });
  const node = (tableName: string, columnName: string, value: string): NodeLite => ({
    name: "n",
    tableName,
    columnName,
    value,
  });
  const ignored = L.schema.tablesToIgnore[0] as string;
  const startPos = Object.keys(L.schema.DBNameToDBVersions.wh3).find((name) => name.startsWith("start_pos_"));
  return [
    make("ignored-table", "misc", { selection: sel(ignored, "") }),
    make("ignored-start-pos", "misc", { selection: sel(startPos ?? "start_pos_missing_tables", "") }),
    make("ignored-db-path-variant", "misc", { selection: sel(`db\\${ignored}\\x`, "x") }),
    make("unknown-table", "misc", { selection: sel("no_such_thing_tables", "") }),
    make("unknown-subname", "misc", { selection: sel(table, "no_such_subname") }),
    make("empty-subname", "misc", { selection: sel(table, "") }),
    make("missing-row", "misc", { target: { row: 99999999, col: 0 } }),
    make("missing-col", "misc", { target: { row: 0, col: 9999 } }),
    make("negative-row", "misc", { target: { row: -1, col: 0 } }),
    make("indirect-ignored", "misc", { kind: "indirect", node: node(ignored, "x", "y") }),
    make("indirect-unknown-table", "misc", { kind: "indirect", node: node("no_such_thing_tables", "x", "y") }),
    make("indirect-unknown-column", "misc", { kind: "indirect", node: node(table, "no_such_column", "y") }),
    make("indirect-empty-value", "misc", {
      kind: "indirect",
      node: node(table, vanillaInfo.columnNames[vanillaInfo.keyCol], ""),
    }),
    make("indirect-no-refs-value", "misc", {
      kind: "indirect",
      node: node(table, vanillaInfo.columnNames[vanillaInfo.keyCol], "\u0001nothing"),
    }),
  ];
};

// -- statistics -------------------------------------------------------------------------------------------------------------

interface Stats {
  calls: number;
  undef: number;
  errors: number;
  nodes: number;
  indirectNodes: number;
  deepest: { depth: number; id: string };
  largest: { nodes: number; id: string };
  otherPack: number;
  indexCommandCalls: number;
  commandCallsWithoutIndex: number;
  diffs: number;
}
const newStats = (): Stats => ({
  calls: 0,
  undef: 0,
  errors: 0,
  nodes: 0,
  indirectNodes: 0,
  deepest: { depth: -1, id: "" },
  largest: { nodes: -1, id: "" },
  otherPack: 0,
  indexCommandCalls: 0,
  commandCallsWithoutIndex: 0,
  diffs: 0,
});
const addStats = (stats: Stats, id: string, outcome: Outcome, facts: IndexFacts | undefined) => {
  stats.calls++;
  if (outcome.kind === "undefined") stats.undef++;
  if (outcome.kind === "error") stats.errors++;
  const lists = outcome.kind === "tree" ? [outcome.flat] : outcome.kind === "nodes" ? outcome.flats : [];
  let touchesOtherPack = false;
  let count = 0;
  for (const flat of lists) {
    count += flat.length;
    const depths = depthsOf(flat);
    flat.forEach((entry, index) => {
      if (entry.props.isIndirectRef?.[0] === "b" && entry.props.isIndirectRef[1]) stats.indirectNodes++;
      if (depths[index] > stats.deepest.depth) stats.deepest = { depth: depths[index], id };
      const table = entry.props.tableName?.[0] === "s" ? entry.props.tableName[1] : "";
      if (table && facts?.otherPackTables.has(table)) touchesOtherPack = true;
    });
  }
  stats.nodes += count;
  if (count > stats.largest.nodes) stats.largest = { nodes: count, id };
  if (touchesOtherPack) stats.otherPack++;
};
const mergeStats = (into: Stats, from: Stats) => {
  for (const key of [
    "calls",
    "undef",
    "errors",
    "nodes",
    "indirectNodes",
    "otherPack",
    "indexCommandCalls",
    "commandCallsWithoutIndex",
    "diffs",
  ] as const)
    into[key] += from[key];
  if (from.deepest.depth > into.deepest.depth) into.deepest = from.deepest;
  if (from.largest.nodes > into.largest.nodes) into.largest = from.largest;
};

// -- the comparison itself: always runs, pure, no game data -------------------------------------------------------------------

describe("DB Clone tree parity: comparison and accepted differences", () => {
  const leaf = (name: string, extra: Record<string, unknown> = {}) => ({ name, children: [] as unknown[], ...extra });
  const tree = (root: unknown): Outcome => ({ kind: "tree", flat: deflate(root) });
  const error = (message: string): Outcome => ({ kind: "error", message });
  const undef: Outcome = { kind: "undefined" };
  const callSpec = (id: string, extra: Partial<CallSpec> = {}): CallSpec => ({
    id,
    scenario: "x",
    kind: "tree",
    packPath: "p",
    selection: { dbName: "t", dbSubname: "", packPath: "p" },
    target: { row: -1, col: -1 },
    existingRefs: [],
    selected: [],
    ...extra,
  });
  const selectedNode: NodeLite = { name: "n", tableName: "t", columnName: "c", value: "v" };
  const missingRowSpec = (extra: Partial<CallSpec> = {}) =>
    callSpec("vanilla.misc/missing-row", { target: { row: 99999999, col: 0 }, ...extra });
  /** What the harness does for one call: the difference, and whether it is accepted. */
  const judge = (spec: CallSpec, expected: Outcome, actual: Outcome) => {
    const difference = compareOutcome(expected, actual);
    return difference && { ...difference, accepted: acceptedReason(spec, expected, actual) };
  };
  const base = () => leaf("root", { value: "1", children: [leaf("a"), leaf("b")] });

  it("finds no difference between identical trees, errors and indirect node lists", () => {
    expect(compareOutcome(tree(base()), tree(base()))).toBeUndefined();
    expect(compareOutcome(undef, undef)).toBeUndefined();
    expect(compareOutcome(error("Error: x"), error("Error: x"))).toBeUndefined();
    expect(
      compareOutcome({ kind: "nodes", flats: [deflate(base())] }, { kind: "nodes", flats: [deflate(base())] }),
    ).toBeUndefined();
  });

  it.each(["vanilla.main_units.k0/key-mode-unselected", "mod.x.y/key-mode-unselected", "vanilla.misc/negative-row"])(
    "accepts key mode with nothing selected: %s",
    (id) => {
      const found = judge(callSpec(id), error(KEY_MODE_OLD_ERROR), undef);
      expect(found?.group).toBe("result kind (error vs undefined)");
      expect(found?.accepted).toContain("key mode");
      expect(
        judge(callSpec(id, { target: { row: 3, col: -1 } }), error(KEY_MODE_OLD_ERROR), undef)?.accepted,
      ).toContain("key mode");
      expect(
        judge(callSpec(id, { target: { row: -1, col: 3 } }), error(KEY_MODE_OLD_ERROR), undef)?.accepted,
      ).toContain("key mode");
    },
  );

  it("accepts a row that does not exist", () => {
    const found = judge(missingRowSpec(), error(MISSING_ROW_OLD_ERROR), undef);
    expect(found?.group).toBe("result kind (error vs undefined)");
    expect(found?.accepted).toContain("does not exist");
  });

  it("does not accept another old error text", () => {
    expect(
      judge(
        callSpec("a/key-mode-unselected"),
        error("TypeError: Cannot read properties of undefined (reading 'name')"),
        undef,
      )?.accepted,
    ).toBeUndefined();
    expect(
      judge(callSpec("vanilla.misc/negative-row"), error(`${KEY_MODE_OLD_ERROR} `), undef)?.accepted,
    ).toBeUndefined();
    expect(
      judge(missingRowSpec(), error("TypeError: Cannot read properties of undefined (reading '1')"), undef)?.accepted,
    ).toBeUndefined();
    expect(judge(missingRowSpec(), error("RangeError: row"), undef)?.accepted).toBeUndefined();
  });

  it("does not accept the old error against any other new result", () => {
    const others: Outcome[] = [
      tree(base()),
      error("Error: boom"),
      error(KEY_MODE_OLD_ERROR),
      { kind: "nodes", flats: [] },
    ];
    for (const other of others) {
      expect(
        judge(callSpec("a/key-mode-unselected"), error(KEY_MODE_OLD_ERROR), other)?.accepted,
        `key mode vs ${other.kind}`,
      ).toBeUndefined();
      expect(
        judge(missingRowSpec(), error(MISSING_ROW_OLD_ERROR), other)?.accepted,
        `missing row vs ${other.kind}`,
      ).toBeUndefined();
    }
    expect(judge(callSpec("a/key-mode-unselected"), undef, error(KEY_MODE_OLD_ERROR))?.accepted).toBeUndefined();
    expect(judge(callSpec("a/key-mode-unselected"), tree(base()), undef)?.accepted).toBeUndefined();
  });

  it("does not accept the right outcome in another call", () => {
    for (const id of [
      "vanilla.misc/missing-col",
      "vanilla.misc/ignored-table",
      "a/key-mode-selected",
      "a/key-mode-missing-key",
      "a/key-mode-unselected-2",
      "vanilla.misc/negative-row-2",
      "a/missing-row",
    ]) {
      expect(judge(callSpec(id), error(KEY_MODE_OLD_ERROR), undef)?.accepted, id).toBeUndefined();
      expect(judge(missingRowSpec({ id }), error(MISSING_ROW_OLD_ERROR), undef)?.accepted, id).toBeUndefined();
    }
    // Each call only gets its own error text.
    expect(judge(callSpec("a/key-mode-unselected"), error(MISSING_ROW_OLD_ERROR), undef)?.accepted).toBeUndefined();
    expect(judge(missingRowSpec(), error(KEY_MODE_OLD_ERROR), undef)?.accepted).toBeUndefined();
  });

  it("does not accept the right call and outcome with other inputs", () => {
    const keyMode = error(KEY_MODE_OLD_ERROR);
    expect(
      judge(callSpec("a/key-mode-unselected", { selected: [selectedNode] }), keyMode, undef)?.accepted,
    ).toBeUndefined();
    expect(
      judge(callSpec("vanilla.misc/negative-row", { selected: [selectedNode] }), keyMode, undef)?.accepted,
    ).toBeUndefined();
    expect(
      judge(callSpec("a/key-mode-unselected", { target: { row: 0, col: 0 } }), keyMode, undef)?.accepted,
    ).toBeUndefined();
    expect(
      judge(callSpec("vanilla.misc/negative-row", { target: { row: 5, col: 2 } }), keyMode, undef)?.accepted,
    ).toBeUndefined();
    expect(
      judge(callSpec("a/key-mode-unselected", { kind: "indirect", node: selectedNode }), keyMode, undef)?.accepted,
    ).toBeUndefined();
    const missing = error(MISSING_ROW_OLD_ERROR);
    expect(judge(missingRowSpec({ target: { row: 99999998, col: 0 } }), missing, undef)?.accepted).toBeUndefined();
    expect(judge(missingRowSpec({ target: { row: 99999999, col: 1 } }), missing, undef)?.accepted).toBeUndefined();
    expect(judge(missingRowSpec({ target: { row: 0, col: 0 } }), missing, undef)?.accepted).toBeUndefined();
    expect(judge(missingRowSpec({ kind: "indirect", node: selectedNode }), missing, undef)?.accepted).toBeUndefined();
  });

  it("accepts nothing for ignored-db-path-variant, not even with an acceptedDifference left in an old dump's spec", () => {
    const legacy = callSpec("vanilla.misc/ignored-db-path-variant", { target: { row: 0, col: 0 } });
    (legacy as unknown as Record<string, unknown>).acceptedDifference =
      "is_ignored_table also treats db\\<table>\\ paths as ignored (S4d-18)";
    for (const [expected, actual] of [
      [tree(base()), undef],
      [undef, tree(base())],
      [error(KEY_MODE_OLD_ERROR), undef],
      [tree(base()), tree(leaf("other"))],
    ] as const) {
      const found = judge(legacy, expected, actual);
      expect(found, `${expected.kind} vs ${actual.kind}`).toBeDefined();
      expect(found?.accepted).toBeUndefined();
    }
  });

  it("reports a leaf with children: [] against the same leaf with children: null, as root and as last leaf, both ways", () => {
    const asRoot = (children: unknown) => deflate({ name: "r", children });
    const asLast = (children: unknown) => deflate(leaf("root", { children: [leaf("a"), { name: "b", children }] }));
    for (const make of [asRoot, asLast]) {
      expect(compareFlat(make([]), make(null))?.group).toBe("value of children");
      expect(compareFlat(make(null), make([]))?.group).toBe("value of children");
      expect(compareFlat(make(null), make(null))).toBeUndefined();
    }
  });

  it("reports a tree with children: null against the same tree with children: []", () => {
    const withNull = { ...base(), children: null };
    const found = compareFlat(deflate(base()), deflate(withNull));
    expect(found?.group).toBe("value of children");
    expect(compareFlat(deflate(withNull), deflate(base()))?.group).toBe("value of children");
    expect(compareFlat(deflate(withNull), deflate(withNull))).toBeUndefined();
  });

  it("reports a changed value, swapped children, an added key and a missing node, each in its group", () => {
    const reference = deflate(base());
    expect(compareFlat(reference, deflate({ ...base(), value: "2" }))?.group).toBe("value of value");
    expect(compareFlat(reference, deflate({ ...base(), children: [leaf("b"), leaf("a")] }))?.group).toBe(
      "value of name",
    );
    expect(
      compareFlat(
        deflate(leaf("r", { children: [leaf("a", { children: [leaf("x")] }), leaf("b")] })),
        deflate(leaf("r", { children: [leaf("a"), leaf("b", { children: [leaf("x")] })] })),
      )?.group,
    ).toBe("structure/child order");
    expect(
      compareFlat(reference, deflate({ ...base(), children: [leaf("a"), leaf("b", { isIndirectRef: false })] }))?.group,
    ).toBe("key set");
    expect(
      compareFlat(deflate({ ...base(), children: [leaf("a"), leaf("b", { isIndirectRef: false })] }), reference)?.group,
    ).toBe("key set");
    expect(compareFlat(reference, deflate({ ...base(), children: [leaf("a")] }))?.group).toBe("structure/node count");
    expect(compareFlat(deflate({ ...base(), children: [leaf("a")] }), reference)?.group).toBe("structure/node count");
    expect(compareFlat(deflate(leaf("r", { a: 1, b: 2 })), deflate(leaf("r", { b: 2, a: 1 })))?.group).toBe(
      "key order (values and key sets equal)",
    );
    expect(compareOutcome(tree(base()), error("Error: x"))?.group).toBe("result kind (tree vs error)");
    expect(compareOutcome({ kind: "nodes", flats: [reference] }, { kind: "nodes", flats: [] })?.group).toBe(
      "structure/node count",
    );
  });
});

// -- the real-data test (opt-in) ----------------------------------------------------------------------------------------------

describeFidelity("DB Clone tree parity on real data (S4d-18)", { timeout: 6 * 3600_000 }, () => {
  it.skipIf(!IMPACT)("reports which vanilla db table files are won by a pack other than db.pack", async () => {
    const { allVanillaPackNames } = resolveCompatPackPaths();
    const L = await loadFresh(allVanillaPackNames);
    const facts = await readIndexFacts(L);
    expect(facts, "the vanilla pack index file was not found in the userData copy").toBeDefined();
    const perPack: Record<string, { files: number; tables: Set<string>; examples: string[] }> = {};
    const decoded = L.indexFormat.decodeVanillaPackIndex(
      Buffer.from(await L.zstd.decompress(fs.readFileSync(path.join(state.userData, "vanilla-pack-index-wh3.bin")))),
    );
    if (!decoded) throw new Error("the vanilla pack index file in the userData copy could not be decoded");
    const files: Map<string, string> = L.indexFormat.collectVanillaFilesUnderPrefix(decoded, "db\\");
    for (const [filePath, pack] of files) {
      if (pack === DB_PACK) continue;
      const table = filePath.split("\\")[1];
      const entry = (perPack[pack] ??= { files: 0, tables: new Set(), examples: [] });
      entry.files++;
      entry.tables.add(table);
      if (entry.examples.length < 10) entry.examples.push(filePath);
    }
    // An independent check of the index: the entry names of every vanilla pack, read from the packs themselves.
    const direct: Record<string, number> = {};
    for (const name of allVanillaPackNames) {
      const file = path.join(GAME_DIR, "data", name);
      if (!fs.existsSync(file)) continue;
      try {
        const count = L.packFile
          .readPackIndex(file, { game: "wh3" })
          .entries.filter((entry: any) => entry.name.toLowerCase().startsWith("db\\")).length;
        if (count) direct[name] = count;
      } catch {
        direct[`${name} (unreadable)`] = -1;
      }
    }
    const report = {
      packsWithDbFilesByDirectScan: direct,
      indexPacks: facts!.packNames.length,
      dbFilesInIndex: facts!.totalDbFiles,
      dbFilesWonByDbPack: [...facts!.dbPackFiles.values()].reduce((a, b) => a + b, 0),
      dbFilesWonByOthers: Object.values(perPack).reduce((sum, e) => sum + e.files, 0),
      tablesWithAnyOtherWinner: facts!.otherPackTables.size,
      tablesWithBoth: [...facts!.otherPackTables.keys()].filter((t) => facts!.dbPackFiles.has(t)).length,
      perPack: Object.fromEntries(
        Object.entries(perPack).map(([pack, e]) => [
          pack,
          { files: e.files, tables: [...e.tables].sort(), examples: e.examples },
        ]),
      ),
    };
    fs.writeFileSync(REPORT, JSON.stringify(report, null, 1));
    console.info(`index impact: ${JSON.stringify({ ...report, perPack: Object.keys(perPack).length })}`);
  });

  it.skipIf(IMPACT)("builds the same trees", async () => {
    expect(
      !!DUMP_DIR !== !!ORACLE_DIR,
      "set exactly one of WHMM_DBCLONE_TREE_DUMP_DIR and WHMM_DBCLONE_TREE_ORACLE",
    ).toBe(true);
    const dumping = !!DUMP_DIR;
    const dir = (DUMP_DIR ?? ORACLE_DIR)!;
    fs.mkdirSync(dir, { recursive: true });
    state.noIndex = NO_INDEX;
    const say = (line: string) => process.stderr.write(`${line}\n`);
    const log = vi.spyOn(console, "log").mockImplementation(() => undefined);
    const started = Date.now();
    const { modPaths, allVanillaPackNames } = resolveCompatPackPaths(say);
    const L = await loadFresh(allVanillaPackNames);
    const facts = await readIndexFacts(L);
    const byScenario = new Map<string, Stats>();
    const total = newStats();
    const differences: { id: string; scenario: string; group: string; detail: string; accepted?: string }[] = [];
    const prefix = NO_INDEX ? "noindex." : "";
    const matchesFilter = (id: string) =>
      CASE_FILTER.length === 0 || CASE_FILTER.some((f) => id.startsWith(f) || f.startsWith(id));

    // The cases: planned by the reference, listed by its manifest on the new side.
    let plans: CasePlan[] = [];
    let done: string[] = [];
    const capped: string[] = [];
    let planned: string[] = [];
    if (dumping) {
      plans = (await planCases(L, facts, modPaths)).filter((plan) => matchesFilter(prefix + plan.id));
      planned = plans
        .map((plan) => prefix + plan.id)
        .concat(matchesFilter(`${prefix}vanilla.misc`) ? [`${prefix}vanilla.misc`] : []);
      if (env.WHMM_DBCLONE_TREE_PLAN_ONLY === "1") {
        fs.writeFileSync(REPORT, JSON.stringify({ planned }, null, 1));
        log.mockRestore();
        return;
      }
    } else {
      const manifest = readGzJson(path.join(dir, `manifest-${prefix}${TAG}.json.gz`));
      planned = manifest.planned;
      done = manifest.done;
    }

    const runOne = async (
      caseId: string,
      specsFor: (results: Map<string, Outcome>, emit: (spec: CallSpec) => Promise<Outcome>) => Promise<void>,
    ) => {
      const dumpFile = path.join(dir, `${safeName(caseId)}.json.gz`);
      const results = new Map<string, Outcome>();
      const calls: CallRecord[] = [];
      let saved: CaseDump | undefined;
      if (!dumping) {
        expect(fs.existsSync(dumpFile), `missing dump ${dumpFile}`).toBe(true);
        saved = readGzJson(dumpFile) as CaseDump;
        expect(saved.noIndex).toBe(NO_INDEX);
        for (const call of saved.calls) results.set(call.spec.id, call.outcome);
      }
      let replay = 0;
      const emit = async (requested: CallSpec): Promise<Outcome> => {
        // The new side replays the saved specs in order (inputs come from the dump, not from its own results).
        const spec = dumping ? requested : saved!.calls[replay++]?.spec;
        expect(spec, `dump of ${caseId} has fewer calls than the harness makes`).toBeDefined();
        if (!dumping) expect(spec!.id).toBe(requested.id);
        state.commandCalls.length = 0;
        const outcome = await execute(L, spec!, dumping ? results : new Map([...results].map(([id, o]) => [id, o])));
        const scenario = spec!.scenario;
        const stats = byScenario.get(`${prefix}${scenario}`) ?? newStats();
        byScenario.set(`${prefix}${scenario}`, stats);
        if (dumping) {
          results.set(spec!.id, outcome);
          calls.push({ spec: spec!, outcome });
          addStats(stats, spec!.id, outcome, facts);
          return outcome;
        }
        const expected = saved!.calls[replay - 1].outcome;
        addStats(stats, spec!.id, expected, facts);
        for (const call of state.commandCalls) {
          if (call.index) stats.indexCommandCalls++;
          else stats.commandCallsWithoutIndex++;
        }
        const difference = compareOutcome(expected, outcome);
        if (difference) {
          stats.diffs++;
          differences.push({
            id: spec!.id,
            scenario,
            ...difference,
            accepted: acceptedReason(spec!, expected, outcome),
          });
        }
        return expected;
      };
      await specsFor(results, emit);
      if (dumping)
        gzJson(dumpFile, {
          id: caseId,
          source: caseId.split(".")[0],
          table: caseId.split(".")[1],
          noIndex: NO_INDEX,
          calls,
        } satisfies CaseDump);
      else expect(replay, `dump of ${caseId} has more calls than the harness makes`).toBe(saved!.calls.length);
      gcNow();
    };

    const caseIds: string[] = [];
    if (dumping) {
      for (const plan of plans) {
        if (BUDGET_MS && Date.now() - started > BUDGET_MS) {
          capped.push(prefix + plan.id);
          continue;
        }
        const info = await readTable(
          L,
          plan.packPath,
          plan.table,
          plan.source === "vanilla" ? DIRECT_PICKS : MOD_PICKS,
        );
        if (!info || info.picks.length === 0) {
          capped.push(`${prefix}${plan.id} (no usable rows)`);
          continue;
        }
        const t0 = Date.now();
        await runOne(prefix + plan.id, (results, emit) => runCase(plan, info, results, emit));
        caseIds.push(prefix + plan.id);
        say(`dumped ${prefix}${plan.id} in ${Date.now() - t0} ms`);
      }
      if (planned.includes(`${prefix}vanilla.misc`) && !(BUDGET_MS && Date.now() - started > BUDGET_MS)) {
        const dbPack = path.join(GAME_DIR, "data", DB_PACK);
        const info = await readTable(L, dbPack, "main_units_tables", 3);
        await runOne(`${prefix}vanilla.misc`, async (_results, emit) => {
          for (const spec of miscCalls(L, info!, dbPack)) await emit(spec);
        });
        caseIds.push(`${prefix}vanilla.misc`);
      }
      done = caseIds;
      gzJson(path.join(dir, `manifest-${prefix}${TAG}.json.gz`), {
        planned,
        done,
        capped,
        elapsedMs: Date.now() - started,
      });
    } else {
      expect(planned.length, "the manifest lists no planned cases").toBeGreaterThan(0);
      const onDisk = done.filter((id) => fs.existsSync(path.join(dir, `${safeName(id)}.json.gz`)));
      expect(onDisk, "manifest lists dumps that are missing").toEqual(done);
      for (const id of done) {
        const saved = readGzJson(path.join(dir, `${safeName(id)}.json.gz`)) as CaseDump;
        if (id === `${prefix}vanilla.misc`) {
          await runOne(id, async (_results, emit) => {
            for (const call of saved.calls) await emit(call.spec);
          });
        } else {
          // The harness builds nothing on this side: it replays the saved specs under the same ids.
          await runOne(id, async (_results, emit) => {
            for (const call of saved.calls) await emit(call.spec);
          });
        }
        caseIds.push(id);
        say(`compared ${id} (${saved.calls.length} calls)`);
      }
    }

    for (const stats of byScenario.values()) mergeStats(total, stats);
    const unaccepted = differences.filter((d) => !d.accepted);
    const report = {
      mode: dumping ? "dump" : "compare",
      noIndex: NO_INDEX,
      tag: TAG,
      planned,
      done,
      capped,
      elapsedMs: Date.now() - started,
      total,
      scenarios: Object.fromEntries(byScenario),
      differences,
      mixedIndexCommandCalls: total.indexCommandCalls,
      withoutIndexCommandCalls: total.commandCallsWithoutIndex,
    };
    fs.writeFileSync(REPORT, JSON.stringify(report, null, 1));
    log.mockRestore();
    say(
      `${dumping ? "dumped" : "compared"} ${caseIds.length} cases, ${total.calls} calls, ${differences.length} differences (${differences.length - unaccepted.length} accepted, ${unaccepted.length} not accepted)`,
    );

    expect(total.calls, "enabled but nothing was compared").toBeGreaterThan(0);
    if (!dumping) {
      expect([...caseIds].sort(), "the cases compared differ from the manifest").toEqual([...done].sort());
      // The new side must really have used (or not used) the index: without it the test would only compare the fallback.
      if (NO_INDEX) {
        expect(total.indexCommandCalls, "an index path reached Rust in a no-index run").toBe(0);
      } else {
        expect(facts, "no vanilla pack index in the userData copy").toBeDefined();
        expect(total.indexCommandCalls, "no command received an index path").toBeGreaterThan(0);
        expect(total.commandCallsWithoutIndex, "commands ran without an index path in an index run").toBe(0);
      }
      expect(unaccepted.slice(0, 5), "differences").toEqual([]);
    }
  });
});
