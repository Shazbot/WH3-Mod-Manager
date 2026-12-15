// Opt-in (WHMM_FIDELITY=1) full-clone parity of `executeDBDuplication` on real game data (S4d-16b). Read-only against the
// game and Workshop folders: the clone writes into a temp data folder of hard links to the vanilla packs (never into
// the real data folder) and every cache lives in a temp userData folder.
//
// The same file runs on both sides:
//   * WHMM_DBCLONE_DUMP_DIR=<dir>: REFERENCE side, a pristine `git archive` of 74412197 (S4c, the last commit with all
//     of DB Clone in TypeScript). It builds each case's tree with its own `buildDBReferenceTree`, then executes the saved
//     tree for every selection and destination and writes `<case>.json.gz` (the tree, the selection and the results).
//   * WHMM_DBCLONE_ORACLE=<dir of those dumps>: NEW side. It executes the same saved trees and selections and compares
//     everything, bucketing the differences. Only buckets named in docs/NATIVE.md are accepted.
// Run in chunks with WHMM_DBCLONE_CASES=<comma list of case-id prefixes> (a single process of everything is too big).
// WHMM_DBCLONE_CAP (default 120) caps the selected nodes of a case; the `large` cases use WHMM_DBCLONE_LARGE_CAP (600).
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { createHash } from "node:crypto";
import { describe, expect, it, vi } from "vitest";

import { GAME_DIR, resolveCompatPackPaths } from "./helpers/compatPacks";
import { asWritable } from "./helpers/writableAppData";

const state = vi.hoisted(() => ({ userData: "" }));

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

const env = process.env;
const enabled = env.WHMM_FIDELITY === "1";
const describeFidelity = enabled ? describe : describe.skip;
const DUMP_DIR = env.WHMM_DBCLONE_DUMP_DIR;
const ORACLE_DIR = env.WHMM_DBCLONE_ORACLE;
const REPORT = env.WHMM_DBCLONE_REPORT ?? path.join(os.tmpdir(), "dbclone-parity.json");
const REAL_USER_DATA = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
const WORK_ROOT = env.WHMM_DBCLONE_WORK ?? "K:\\tmp\\s4d16b-work";
const CASE_FILTER = (env.WHMM_DBCLONE_CASES ?? "").split(/[,+]/).filter(Boolean);
const CAP = Number(env.WHMM_DBCLONE_CAP ?? 120);
const LARGE_CAP = Number(env.WHMM_DBCLONE_LARGE_CAP ?? 600);
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

const FAMILIES: [string, string[]][] = [
  ["units", ["main_units_tables", "land_units_tables"]],
  ["buildings", ["building_levels_tables"]],
  ["effects", ["effect_bundles_tables"]],
  ["agents", ["agent_subtypes_tables"]],
  ["technologies", ["technologies_tables"]],
];
const MODS_PER_SOURCE_FAMILIES = Number(env.WHMM_DBCLONE_MOD_FAMILIES ?? 2);

// -- harness ----------------------------------------------------------------------------------------------------------

const gcNow = () => {
  v8.setFlagsFromString("--expose-gc");
  vm.runInNewContext("gc")();
};
const gzJson = (file: string, value: unknown) =>
  fs.writeFileSync(file, zlib.gzipSync(Buffer.from(JSON.stringify(value))));
const readGzJson = (file: string) => JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString());
const sha = (buffer: Buffer) => createHash("sha1").update(buffer).digest("hex");

const listRealPacks = (dir: string) => {
  const out: Record<string, string> = {};
  for (const name of fs.readdirSync(dir)) {
    if (!name.toLowerCase().endsWith(".pack")) continue;
    const stat = fs.statSync(path.join(dir, name));
    out[name] = `${stat.size}:${stat.mtimeMs}`;
  }
  return out;
};

interface Env {
  dataFolder: string;
  userData: string;
  vanillaPaths: string[];
}

/** A temp data folder of hard links to the vanilla packs and a temp userData with the real vanilla caches copied in. */
const makeEnv = (vanillaPackNames: string[]): Env => {
  const root = path.join(WORK_ROOT, `p${process.pid}`);
  fs.rmSync(root, { recursive: true, force: true });
  const dataFolder = path.join(root, "data");
  const userData = path.join(os.tmpdir(), `s4d16b-userdata-${process.pid}`);
  fs.mkdirSync(dataFolder, { recursive: true });
  fs.mkdirSync(userData, { recursive: true });
  const realData = path.join(GAME_DIR, "data");
  const vanillaPaths: string[] = [];
  for (const name of vanillaPackNames) {
    const real = path.join(realData, name);
    if (!fs.existsSync(real)) continue;
    fs.linkSync(real, path.join(dataFolder, name));
    vanillaPaths.push(path.join(dataFolder, name));
  }
  fs.copyFileSync(path.join(realData, "manifest.txt"), path.join(dataFolder, "manifest.txt"));
  for (const name of fs.existsSync(REAL_USER_DATA) ? fs.readdirSync(REAL_USER_DATA) : []) {
    if (VANILLA_CACHE_FILES.some((pattern) => pattern.test(name))) {
      fs.copyFileSync(path.join(REAL_USER_DATA, name), path.join(userData, name));
    }
  }
  return { dataFolder, userData, vanillaPaths };
};

interface Loaded {
  appData: any;
  dbClone: any;
  schema: any;
  native: any;
  release: () => void;
}

const loadFresh = async (e: Env, allVanillaPackNames: string[]): Promise<Loaded> => {
  state.userData = e.userData;
  vi.resetModules();
  const { default: appData } = await import("../src/appData");
  const schema = await import("../src/schema");
  await schema.initializeAllSchemaForGame("wh3");
  asWritable(appData).currentGame = "wh3";
  asWritable(appData).currentLanguage = "en" as never;
  appData.gamesToGameFolderPaths.wh3 = {
    gamePath: GAME_DIR,
    dataFolder: e.dataFolder,
    contentFolder: undefined,
    customModFolders: [],
    modSourceOrder: ["data", "workshop"],
  } as never;
  asWritable(appData).allVanillaPackNames = new Set(allVanillaPackNames);
  const dbClone = await import("../src/DBClone");
  const packFile = await import("../src/packCore/packFile");
  const dbCodec = await import("../src/packCore/dbCodec");
  const serializer = await import("../src/packFileSerializer");
  let backendRelease = () => undefined as unknown;
  try {
    const main = await import("../src/backend/main");
    backendRelease = () => (main as any).getMainBackend?.().releaseMemory?.();
  } catch {
    // The reference has no addon backend module requirement.
  }
  return { appData, dbClone, schema, native: { packFile, dbCodec, serializer }, release: () => backendRelease() };
};

// -- case planning (reference side) -----------------------------------------------------------------------------------

interface RootPick {
  table: string;
  subname: string;
  row: number;
  col: number;
  key: string;
  nextKey: string | null;
}

const cellText = (cell: any): string => {
  const last = cell.fields[cell.fields.length - 1];
  return String(last.val);
};

const pickRoot = async (L: Loaded, packPath: string, tables: string[]): Promise<RootPick | undefined> => {
  const { readPackIndex, readPayload } = L.native.packFile;
  const { parseDbTable } = L.native.dbCodec;
  const pack = readPackIndex(packPath, { game: "wh3" });
  for (const table of tables) {
    const entries = pack.entries
      .filter((entry: any) => entry.name.startsWith(`db\\${table}\\`))
      .sort((a: any, b: any) => (a.name < b.name ? -1 : 1));
    const versions = L.schema.DBNameToDBVersions.wh3[table];
    if (entries.length === 0 || !versions?.length) continue;
    const entry = entries[0];
    const buffer = await readPayload(pack, entry);
    const preamble = L.native.dbCodec.readDbTablePreamble(buffer);
    const version = versions.find((v: any) => v.version === preamble.version) ?? versions[0];
    let parsed;
    try {
      parsed = parseDbTable(buffer, version);
    } catch {
      continue;
    }
    const refColumns: string[] = L.schema.gameToReferences.wh3[table] ?? [];
    const col = Math.max(
      0,
      version.fields.findIndex(
        (f: any) => f.name === (refColumns[0] ?? version.fields.find((x: any) => x.is_key)?.name),
      ),
    );
    const keyed = parsed.rows
      .map((row: any, index: number) => ({ key: cellText(row.cells[col]), index }))
      .filter((r: any) => r.key !== "");
    const distinct = [
      ...new Map<string, number>(keyed.map((r: any) => [r.key, r.index] as [string, number])).entries(),
    ].sort((a, b) => (a[0] < b[0] ? -1 : 1));
    if (distinct.length < 2) continue;
    const at = Math.floor(distinct.length / 3);
    return {
      table,
      subname: entry.name.split("\\")[2],
      row: distinct[at][1],
      col,
      key: distinct[at][0],
      nextKey: distinct[(at + 1) % distinct.length][0],
    };
  }
  return undefined;
};

interface CasePlan {
  id: string;
  source: string; // "vanilla" | mod pack name
  sourcePath: string;
  family: string;
  root: RootPick;
}

const planCases = async (L: Loaded, e: Env, modPaths: string[]): Promise<{ plans: CasePlan[]; skipped: string[] }> => {
  const plans: CasePlan[] = [];
  const skipped: string[] = [];
  const sources: { name: string; path: string; limit: number }[] = [
    { name: "vanilla", path: path.join(e.dataFolder, "db.pack"), limit: 99 },
    ...modPaths.map((p) => ({
      name: path.basename(p, ".pack").replace(/[^A-Za-z0-9]+/g, "_"),
      path: p,
      limit: MODS_PER_SOURCE_FAMILIES,
    })),
  ];
  console.log(`planning sources: ${sources.map((x) => x.name).join(", ")} filter=${CASE_FILTER.join("|")}`);
  for (const source of sources) {
    if (
      CASE_FILTER.length &&
      !CASE_FILTER.some((f) => `${source.name}.`.startsWith(f) || f.startsWith(`${source.name}.`))
    )
      continue;
    let taken = 0;
    for (const [family, tables] of FAMILIES) {
      if (taken >= source.limit) break;
      let root: RootPick | undefined;
      try {
        root = await pickRoot(L, source.path, tables);
      } catch (error) {
        skipped.push(`${source.name}/${family}: ${error instanceof Error ? error.message : String(error)}`);
        continue;
      }
      if (!root) {
        skipped.push(`${source.name}/${family}: no suitable table`);
        continue;
      }
      taken++;
      plans.push({ id: `${source.name}.${family}`, source: source.name, sourcePath: source.path, family, root });
    }
  }
  return { plans, skipped };
};

// -- selections ---------------------------------------------------------------------------------------------------------

interface Selection {
  label: string;
  names: string[];
  refs: Record<string, any>;
  renames: Record<string, string>;
  defaults: Record<string, string>;
  /** Indirect nodes selected (for the report). */
  indirect: number;
}

const flatten = (root: any) => {
  const out: any[] = [];
  const stack = [root];
  while (stack.length) {
    const node = stack.pop();
    out.push(node);
    for (let i = node.children.length - 1; i >= 0; i--) stack.push(node.children[i]);
  }
  return out;
};

/** Direct nodes (and, with `withIndirect`, the first indirect ones up to the cap). Rename values are fixed per name. */
const makeSelection = (tree: any, withIndirect: boolean, cap: number): Selection => {
  const nodes = flatten(tree).filter((n) => n !== tree);
  const direct = nodes.filter((n) => !n.isIndirectRef);
  const names: string[] = [];
  const refs: Record<string, any> = {};
  const renames: Record<string, string> = {};
  const take = (node: any) => {
    if (names.length >= cap || names.includes(node.name)) return;
    names.push(node.name);
    refs[node.name] = { ...node, children: [] };
  };
  direct.forEach(take);
  let indirect = 0;
  if (withIndirect) {
    for (const node of nodes.filter((n) => n.isIndirectRef)) {
      if (names.length >= cap) break;
      // Keep the reference side clear of its doubling list: an indirect node with many indirect children overflows it.
      if (flatten(node).length - 1 > 16) continue;
      take(node);
      indirect++;
    }
  }
  direct.forEach((node, index) => {
    renames[node.name] = /^-?\d+(\.\d+)?$/.test(node.value) ? String(910000 + index) : `${node.value}_s4d16b`;
  });
  return { label: withIndirect ? "direct+indirect" : "direct", names, refs, renames, defaults: {}, indirect };
};

// -- normalised results -------------------------------------------------------------------------------------------------

const MASK = "<id>";
/** A cell's bytes. The reference keeps unedited cells as parsed fields (numbers, strings); those are serialised. */
const cellBytes = (L: Loaded, cell: any): string => {
  const val = cell.fields?.[0]?.val;
  if (Buffer.isBuffer(val) || val instanceof Uint8Array) return Buffer.from(val).toString("base64");
  stats.refParsedCells++;
  return L.native.dbCodec.serializeSchemaFieldToBuffer(cell).toString("base64");
};

interface NormFile {
  name: string;
  version: unknown;
  file_size: number;
  tableSchema: string;
  keys: string[];
  cellKeys: string[];
  firstCellKeys: string[];
  columns: string[];
  rows: string[][]; // per row: "value\u0000bytes" per cell
  ids: string[];
}

const normFile = (L: Loaded, file: any): NormFile => {
  const tableName = /^db\\([^\\]+)\\/.exec(file.name)?.[1];
  const idColumn = tableName ? L.schema.gameToTablesWithNumericIds.wh3[tableName] : undefined;
  const width = file.tableSchema.fields.length;
  const rows: string[][] = [];
  const ids: string[] = [];
  const cells = file.schemaFields as any[];
  for (let start = 0; start < cells.length; start += width) {
    rows.push(
      cells.slice(start, start + width).map((cell: any) => {
        if (idColumn !== undefined && cell.name === idColumn) {
          ids.push(String(cell.resolvedKeyValue));
          return MASK;
        }
        return `${cell.resolvedKeyValue}\u0000${cellBytes(L, cell)}`;
      }),
    );
  }
  return {
    name: file.name,
    version: file.version === undefined ? "<undefined>" : file.version,
    file_size: file.file_size,
    tableSchema: JSON.stringify(file.tableSchema),
    keys: Object.keys(file),
    cellKeys: [...new Set(cells.flatMap((cell: any) => Object.keys(cell)))].sort(),
    firstCellKeys: cells.length ? Object.keys(cells[0]) : [],
    columns: cells.slice(0, width).map((c: any) => c.name),
    rows,
    ids,
  };
};

interface NormPackEntry {
  name: string;
  size: number;
  digest: string;
  rows?: string[][];
  preamble?: string;
  ids?: string[];
}

const normPack = async (L: Loaded, packPath: string) => {
  const { readPackIndex, readPayload } = L.native.packFile;
  const pack = readPackIndex(packPath, { game: "wh3" });
  const entries: NormPackEntry[] = [];
  for (const entry of pack.entries) {
    const buffer: Buffer = await readPayload(pack, entry);
    const table = /^db\\([^\\]+)\\/.exec(entry.name)?.[1];
    const idColumn = table ? L.schema.gameToTablesWithNumericIds.wh3[table] : undefined;
    const versions = table ? L.schema.DBNameToDBVersions.wh3[table] : undefined;
    const schema =
      versions?.find((v: any) => v.version === L.native.dbCodec.readDbTablePreamble(buffer).version) ?? versions?.[0];
    if (table && idColumn !== undefined && schema) {
      const parsed = L.native.dbCodec.parseDbTable(buffer, schema);
      const idIndex = schema.fields.findIndex((f: any) => f.name === idColumn);
      const ids: string[] = [];
      const rows = parsed.rows.map((row: any) =>
        row.cells.map((cell: any, i: number) => {
          if (i === idIndex) {
            ids.push(cell.bytes.toString("hex"));
            return MASK;
          }
          return cell.bytes.toString("base64");
        }),
      );
      entries.push({
        name: entry.name,
        size: buffer.length,
        digest: "",
        rows,
        preamble: parsed.preamble.bytes.toString("hex"),
        ids,
      });
    } else {
      entries.push({ name: entry.name, size: buffer.length, digest: sha(buffer) });
    }
  }
  return { entries, raw: sha(fs.readFileSync(packPath)), compressed: pack.entries.map((e: any) => e.is_compressed) };
};

interface RunSpec {
  label: string;
  selection: Selection;
  destination: "memory" | "pack";
  append: boolean;
  packedName: string;
  packName: string;
  /** Extra tree mutation applied on both sides (a synthetic RangeError case). */
  expectRangeError?: boolean;
}

interface RunResult {
  spec: { label: string; destination: string; append: boolean; names: number; indirect: number };
  ok: boolean;
  error?: string;
  outputPack?: string;
  files?: NormFile[];
  pack?: { entries: NormPackEntry[]; raw: string; compressed: boolean[] };
  progress: { stage: string; message?: string; current?: number; total?: number }[];
  ms: number;
}

const scrub = (text: string | undefined, dataFolder: string) =>
  text === undefined ? undefined : text.split(dataFolder).join("<data>").split("\\").join("/");

const runOne = async (L: Loaded, e: Env, plan: CasePlan, tree: any, spec: RunSpec): Promise<RunResult> => {
  const progress: RunResult["progress"] = [];
  const started = Date.now();
  const result = await L.dbClone.executeDBDuplication(
    plan.sourcePath,
    spec.selection.names,
    spec.selection.refs,
    { ...spec.selection.renames },
    { ...spec.selection.defaults },
    tree,
    {
      destination: spec.destination,
      isAppendSave: spec.append,
      savePackedFileName: spec.packedName,
      savePackFileName: spec.packName,
    },
    {
      isCanceled: () => false,
      report: (p: any) => progress.push({ stage: p.stage, message: p.message, current: p.current, total: p.total }),
    },
  );
  const out: RunResult = {
    spec: {
      label: spec.label,
      destination: spec.destination,
      append: spec.append,
      names: spec.selection.names.length,
      indirect: spec.selection.indirect,
    },
    ok: !!result.ok,
    error: scrub(result.error, e.dataFolder),
    outputPack: result.outputPackPath ? scrub(result.outputPackPath, e.dataFolder) : undefined,
    progress: progress.map((p) => ({ ...p, message: scrub(p.message, e.dataFolder) })),
    ms: Date.now() - started,
  };
  if (result.generatedPackedFiles) out.files = result.generatedPackedFiles.map((f: any) => normFile(L, f));
  if (result.ok && result.outputPackPath) out.pack = await normPack(L, result.outputPackPath);
  return out;
};

const buildSpecs = (plan: CasePlan, tree: any, large: boolean): RunSpec[] => {
  const cap = large ? LARGE_CAP : CAP;
  const direct = makeSelection(tree, false, cap);
  const both = makeSelection(tree, true, cap);
  const base = plan.id.replace(/[^A-Za-z0-9_]/g, "_");
  const specs: RunSpec[] = [];
  for (const sel of [direct, both]) {
    if (sel === both && both.indirect === 0 && both.names.length === direct.names.length) continue;
    const tag = sel === direct ? "d" : "i";
    specs.push({
      label: `${sel.label}/memory`,
      selection: sel,
      destination: "memory",
      append: false,
      packedName: "cl",
      packName: `s4d_${base}_${tag}_m`,
    });
    specs.push({
      label: `${sel.label}/pack`,
      selection: sel,
      destination: "pack",
      append: false,
      packedName: "cl",
      packName: `s4d_${base}_${tag}`,
    });
    specs.push({
      label: `${sel.label}/append`,
      selection: sel,
      destination: "pack",
      append: true,
      packedName: "cl",
      packName: `s4d_${base}_${tag}`,
    });
  }
  return specs;
};

const errorSpecs = (plan: CasePlan, tree: any, nextKey: string | null): RunSpec[] => {
  const sel = makeSelection(tree, false, 6);
  const rootName = sel.names[0];
  const specs: RunSpec[] = [];
  const mem = (label: string, selection: Selection, packedName = "cl"): RunSpec => ({
    label,
    selection,
    destination: "memory",
    append: false,
    packedName,
    packName: "s4d_err",
  });
  if (nextKey)
    specs.push(mem("error/vanilla-key-collision", { ...sel, renames: { ...sel.renames, [rootName]: nextKey } }));
  specs.push(mem("error/bad-name", sel, "bad<name"));
  specs.push(mem("error/missing-rename", { ...sel, renames: { ...sel.renames, [rootName]: "" } }));
  const wide = makeSelection(tree, false, 80);
  const first = wide.names.find((n) =>
    wide.names.some(
      (m) =>
        m !== n &&
        wide.refs[m].tableName === wide.refs[n].tableName &&
        wide.refs[m].columnName === wide.refs[n].columnName,
    ),
  );
  const other =
    first &&
    wide.names.find(
      (m) =>
        m !== first &&
        wide.refs[m].tableName === wide.refs[first].tableName &&
        wide.refs[m].columnName === wide.refs[first].columnName,
    );
  if (first && other)
    specs.push(mem("error/duplicate-rename", { ...wide, renames: { ...wide.renames, [other]: wide.renames[first] } }));
  return specs;
};

// -- comparison -----------------------------------------------------------------------------------------------------------

interface Diff {
  caseId: string;
  run: string;
  path: string;
  ref: unknown;
  neu: unknown;
}
const buckets = new Map<string, { count: number; example?: Diff }>();
const unexplained: Diff[] = [];
const stats = {
  refParsedCells: 0,
  cases: 0,
  runs: 0,
  files: 0,
  rows: 0,
  cells: 0,
  packs: 0,
  packEntries: 0,
  maskedIds: 0,
  rawIdentical: 0,
  rawComparable: 0,
  appendChecks: 0,
};

const accept = (bucket: string, diff: Diff) => {
  const entry = buckets.get(bucket) ?? { count: 0 };
  entry.count++;
  entry.example ??= diff;
  buckets.set(bucket, entry);
};
const record = (diff: Diff) => unexplained.push(diff);

/** The reference's doubling list overflows for an indirect node with many indirect children (docs/NATIVE.md, S4d-16a). */
const isDoublingError = (error: string | undefined) =>
  !!error && /Invalid array length|Maximum call stack size exceeded/.test(error);

const compareFiles = (caseId: string, run: string, a: NormFile[] | undefined, b: NormFile[] | undefined) => {
  const d = (p: string, ref: unknown, neu: unknown) => ref !== neu && record({ caseId, run, path: p, ref, neu });
  if (!a || !b) return d("files", !!a, !!b);
  d("files.length", a.length, b.length);
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    const [x, y] = [a[i], b[i]];
    stats.files++;
    const at = `files[${i}:${x.name}]`;
    d(`${at}.name`, x.name, y.name);
    d(`${at}.version`, String(x.version), String(y.version));
    d(`${at}.file_size`, x.file_size, y.file_size);
    d(`${at}.tableSchema`, x.tableSchema, y.tableSchema);
    if (x.keys.join() !== y.keys.join()) {
      const same = [...x.keys].sort().join() === [...y.keys].sort().join();
      if (same)
        accept("property-order-of-PackedFile (no consumer reads it)", {
          caseId,
          run,
          path: `${at}.keys`,
          ref: x.keys.join(),
          neu: y.keys.join(),
        });
      else record({ caseId, run, path: `${at}.keys`, ref: x.keys.join(), neu: y.keys.join() });
    }
    if (x.cellKeys.join() !== y.cellKeys.join()) {
      const onlyIsKey =
        x.cellKeys.filter((k) => k !== "isKey").join() === y.cellKeys.filter((k) => k !== "isKey").join() &&
        y.cellKeys.every((k) => x.cellKeys.includes(k));
      if (onlyIsKey)
        accept("isKey on source cells of the reference only (no consumer reads it)", {
          caseId,
          run,
          path: `${at}.cellKeys`,
          ref: x.cellKeys.join(),
          neu: y.cellKeys.join(),
        });
      else record({ caseId, run, path: `${at}.cellKeys`, ref: x.cellKeys.join(), neu: y.cellKeys.join() });
    }
    d(`${at}.columns`, x.columns.join(), y.columns.join());
    d(`${at}.rows.length`, x.rows.length, y.rows.length);
    stats.maskedIds += x.ids.length;
    for (let r = 0; r < Math.min(x.rows.length, y.rows.length); r++) {
      stats.rows++;
      for (let c = 0; c < Math.max(x.rows[r].length, y.rows[r].length); c++) {
        stats.cells++;
        if (x.rows[r][c] !== y.rows[r][c]) {
          record({ caseId, run, path: `${at}.rows[${r}][${x.columns[c]}]`, ref: x.rows[r][c], neu: y.rows[r][c] });
        }
      }
    }
  }
};

const comparePack = (caseId: string, run: string, a: RunResult["pack"], b: RunResult["pack"]) => {
  const d = (p: string, ref: unknown, neu: unknown) => ref !== neu && record({ caseId, run, path: p, ref, neu });
  if (!a || !b) return d("pack", !!a, !!b);
  stats.packs++;
  d("pack.entries.length", a.entries.length, b.entries.length);
  let masked = false;
  for (let i = 0; i < Math.min(a.entries.length, b.entries.length); i++) {
    const [x, y] = [a.entries[i], b.entries[i]];
    stats.packEntries++;
    const at = `pack[${i}:${x.name}]`;
    d(`${at}.name`, x.name, y.name);
    d(`${at}.size`, x.size, y.size);
    d(`${at}.digest`, x.digest, y.digest);
    d(`${at}.preamble`, x.preamble, y.preamble);
    if (x.ids) masked = true;
    stats.maskedIds += x.ids?.length ?? 0;
    if (x.rows && y.rows) {
      d(`${at}.rows.length`, x.rows.length, y.rows.length);
      for (let r = 0; r < Math.min(x.rows.length, y.rows.length); r++) {
        stats.cells += x.rows[r].length;
        for (let c = 0; c < x.rows[r].length; c++) {
          if (x.rows[r][c] !== y.rows[r][c])
            record({ caseId, run, path: `${at}.rows[${r}][${c}]`, ref: x.rows[r][c], neu: y.rows[r][c] });
        }
      }
    }
  }
  if (!masked) {
    stats.rawComparable++;
    if (a.raw === b.raw) stats.rawIdentical++;
    else record({ caseId, run, path: "pack.raw", ref: a.raw, neu: b.raw });
  }
};

const compareProgress = (caseId: string, run: string, a: RunResult["progress"], b: RunResult["progress"]) => {
  const norm = (p: RunResult["progress"]) =>
    p.map((x) => `${x.stage}|${x.message ?? ""}|${x.current ?? ""}|${x.total ?? ""}`);
  const [x, y] = [norm(a), norm(b)];
  if (x.join("\n") === y.join("\n")) return;
  // S4d-14 folded the per-localisation-file "Building localization rows" counts into one Rust call. Accepted
  // (docs/NATIVE.md, S4d-16b).
  const collapsed: string[] = [];
  for (const line of x) {
    if (/^localizing\|Building localization rows\|\d+\|\d+$/.test(line)) {
      if (collapsed[collapsed.length - 1] !== "localizing|Building localization rows||")
        collapsed.push("localizing|Building localization rows||");
    } else collapsed.push(line);
  }
  if (collapsed.join("\n") === y.join("\n")) {
    return accept("progress: 'Building localization rows' lost its per-file counts (S4d-14 27fffb80)", {
      caseId,
      run,
      path: "progress",
      ref: x.filter((l) => l.includes("Building localization rows")).join(" ; "),
      neu: "localizing|Building localization rows||",
    });
  }
  const at = x.findIndex((line, i) => line !== y[i]);
  record({
    caseId,
    run,
    path: `progress[${at < 0 ? Math.min(x.length, y.length) : at}]`,
    ref: x[at] ?? `<end of ${x.length}>`,
    neu: y[at] ?? `<end of ${y.length}>`,
  });
};

/** Generated IDs: unique per table, in the type's range, and not among the source packs' values. */
const checkIds = (
  caseId: string,
  run: string,
  files: NormFile[] | undefined,
  occupied: Map<string, Set<string>>,
  side: string,
) => {
  if (!files) return;
  const seen = new Map<string, Set<string>>();
  for (const file of files) {
    const table = /^db\\([^\\]+)\\/.exec(file.name)?.[1];
    if (!table || file.ids.length === 0) continue;
    const used = seen.get(table) ?? new Set<string>();
    seen.set(table, used);
    for (const id of file.ids) {
      const key = id.replace(/\.000$/, "");
      if (used.has(key)) record({ caseId, run, path: `${side}.id.unique:${table}`, ref: key, neu: "duplicate" });
      used.add(key);
      if (occupied.get(table)?.has(key))
        record({ caseId, run, path: `${side}.id.occupied:${table}`, ref: key, neu: "in source packs" });
      const n = Number(key);
      if (!Number.isFinite(n) || n < 0 || n >= 2 ** 63)
        record({ caseId, run, path: `${side}.id.range:${table}`, ref: key, neu: "out of range" });
    }
  }
};

const compareRun = (caseId: string, ref: RunResult, neu: RunResult) => {
  const run = ref.spec.label;
  stats.runs++;
  if (!ref.ok && isDoublingError(ref.error)) {
    if (neu.ok)
      accept("ts-indirect-doubling-RangeError (Rust succeeds)", {
        caseId,
        run,
        path: "result",
        ref: ref.error,
        neu: "ok",
      });
    else record({ caseId, run, path: "result.doubling", ref: ref.error, neu: neu.error });
    return;
  }
  if (ref.ok !== neu.ok)
    return record({ caseId, run, path: "ok", ref: ref.ok ? "ok" : ref.error, neu: neu.ok ? "ok" : neu.error });
  if (ref.error !== neu.error) record({ caseId, run, path: "error", ref: ref.error, neu: neu.error });
  if (ref.outputPack !== neu.outputPack)
    record({ caseId, run, path: "outputPack", ref: ref.outputPack, neu: neu.outputPack });
  compareProgress(caseId, run, ref.progress, neu.progress);
  compareFiles(caseId, run, ref.files, neu.files);
  if (ref.pack || neu.pack) comparePack(caseId, run, ref.pack, neu.pack);
};

// -- the test ---------------------------------------------------------------------------------------------------------------

describeFidelity("DB Clone full-clone parity on real data", () => {
  it("runs the cases", { timeout: 6 * 60 * 60 * 1000 }, async () => {
    if (!DUMP_DIR && !ORACLE_DIR)
      throw new Error("Set WHMM_DBCLONE_DUMP_DIR (reference side) or WHMM_DBCLONE_ORACLE (new side).");
    const compat = resolveCompatPackPaths((line) => console.log(line));
    const realData = path.join(GAME_DIR, "data");
    const before = listRealPacks(realData);
    const e = makeEnv(compat.allVanillaPackNames);
    const L0 = await loadFresh(e, compat.allVanillaPackNames);
    let planCasesResult: { plans: CasePlan[]; skipped: string[] } | undefined;
    const caseFiles = ORACLE_DIR
      ? fs
          .readdirSync(ORACLE_DIR)
          .filter((f) => f.endsWith(".json.gz") && f !== "_skipped.json.gz")
          .map((f) => f.replace(/\.json\.gz$/, ""))
      : [];
    if (DUMP_DIR) {
      fs.mkdirSync(DUMP_DIR, { recursive: true });
      planCasesResult = await planCases(L0, e, compat.modPaths);
      gzJson(path.join(DUMP_DIR, "_skipped.json.gz"), planCasesResult.skipped);
    }
    const wanted = (id: string) => CASE_FILTER.length === 0 || CASE_FILTER.some((prefix) => id.startsWith(prefix));
    const ids = DUMP_DIR
      ? planCasesResult!.plans.flatMap((p) => (p.id === "vanilla.units" ? [p.id, "vanilla.doubling"] : [p.id]))
      : caseFiles;
    const todo = ids.filter(wanted).filter((id) => id !== "plan");
    const skippedAll: string[] =
      planCasesResult?.skipped ??
      (ORACLE_DIR && fs.existsSync(path.join(ORACLE_DIR, "_skipped.json.gz"))
        ? readGzJson(path.join(ORACLE_DIR, "_skipped.json.gz"))
        : []);
    let loaded = L0;
    const largeCaseId = "vanilla.units";
    let nCases = 0;
    const occupiedCache = new Map<string, Map<string, Set<string>>>();

    for (const id of todo) {
      const large = id === largeCaseId;
      let plan: CasePlan;
      let tree: any;
      let refRuns: RunResult[] | undefined;
      let specsFromDump: RunSpec[] | undefined;
      if (DUMP_DIR) {
        plan = planCasesResult!.plans.find((p) => p.id === (id === "vanilla.doubling" ? "vanilla.units" : id))!;
        const rootSelection = { packPath: plan.sourcePath, dbName: plan.root.table, dbSubname: plan.root.subname };
        tree = await loaded.dbClone.buildDBReferenceTree(
          plan.sourcePath,
          rootSelection,
          { row: plan.root.row, col: plan.root.col },
          [],
          [],
        );
        if (!tree) {
          skippedAll.push(`${id}: the reference built no tree`);
          continue;
        }
      } else {
        const dump = readGzJson(path.join(ORACLE_DIR!, `${id}.json.gz`));
        plan = dump.plan;
        plan.sourcePath = plan.source === "vanilla" ? path.join(e.dataFolder, "db.pack") : plan.sourcePath;
        tree = dump.tree;
        refRuns = dump.runs;
        specsFromDump = dump.specs;
      }
      if (DUMP_DIR) tree = JSON.parse(JSON.stringify(tree)); // what the renderer would send over IPC
      let dumpSpecs: RunSpec[] = [];
      if (DUMP_DIR && id === "vanilla.doubling") {
        // The reference's doubling list overflows once an indirect node has about 17 indirect children (docs/NATIVE.md).
        const indirect = flatten(tree).filter((n: any) => n.isIndirectRef);
        if (indirect.length < 20) {
          skippedAll.push(`${id}: only ${indirect.length} indirect nodes to build the case from`);
          continue;
        }
        const host = indirect[0];
        for (const other of indirect.slice(1, 19)) host.children.push({ ...other, children: [] });
        const sel = makeSelection(tree, false, CAP);
        sel.names.push(host.name);
        sel.refs[host.name] = { ...host, children: [] };
        sel.label = "direct+doubling";
        sel.indirect = 1;
        dumpSpecs = [
          {
            label: "doubling/memory",
            selection: sel,
            destination: "memory",
            append: false,
            packedName: "cl",
            packName: "s4d_doubling",
          },
        ];
      } else if (DUMP_DIR) {
        dumpSpecs = [
          ...buildSpecs(plan, tree, large),
          ...(plan.source === "vanilla" && plan.family === "units" ? errorSpecs(plan, tree, plan.root.nextKey) : []),
        ];
      }
      const specs: RunSpec[] = DUMP_DIR ? JSON.parse(JSON.stringify(dumpSpecs)) : specsFromDump!;
      if (DUMP_DIR) tree = JSON.parse(JSON.stringify(tree));
      const runs: RunResult[] = [];
      for (const spec of specs) {
        // Each destination pack starts absent, except an append run, which extends the pack the run before it wrote.
        const target = path.join(e.dataFolder, `${spec.packName}.pack`);
        if (!spec.append) fs.rmSync(target, { force: true });
        const beforeAppend = spec.append && fs.existsSync(target) ? await normPack(loaded, target) : undefined;
        const run = await runOne(loaded, e, plan, tree, spec);
        if (beforeAppend && run.pack) {
          // Existing entries are untouched by an append.
          const after = new Map(run.pack.entries.map((x) => [x.name, JSON.stringify(x)]));
          for (const old of beforeAppend.entries) {
            if (after.get(old.name) !== JSON.stringify(old)) {
              record({
                caseId: id,
                run: spec.label,
                path: `append.existing:${old.name}`,
                ref: "unchanged",
                neu: after.has(old.name) ? "changed" : "missing",
              });
            }
          }
          stats.appendChecks++;
        }
        runs.push(run);
      }
      for (const spec of specs) fs.rmSync(path.join(e.dataFolder, `${spec.packName}.pack`), { force: true });

      if (DUMP_DIR) {
        gzJson(path.join(DUMP_DIR, `${id}.json.gz`), { plan, tree, specs, runs });
        console.log(`dumped ${id}: ${runs.map((r) => `${r.spec.label}=${r.ok ? "ok" : "ERR"}(${r.ms}ms)`).join(" ")}`);
      } else {
        stats.cases++;
        const occupied = occupiedCache.get(id) ?? new Map<string, Set<string>>();
        occupiedCache.set(id, occupied);
        const numericIdColumns = Object.entries(loaded.schema.gameToTablesWithNumericIds.wh3) as [string, string][];
        const numericTables = numericIdColumns.map(([table]) => `db\\${table}\\`);
        const sourcePacks = await Promise.all(
          [plan.sourcePath, ...e.vanillaPaths].map((packPath) =>
            loaded.native.serializer.readPack(packPath, { skipVanillaIndexCache: true, tablesToRead: numericTables }),
          ),
        );
        for (const [table, column] of numericIdColumns) {
          if (occupied.has(table)) continue;
          const values: string[] = [];
          const prefix = `db\\${table}\\`;
          for (const pack of sourcePacks) {
            for (const packedFile of pack.packedFiles.filter((entry: any) => entry.name.startsWith(prefix))) {
              const dbVersion = loaded.native.serializer.getDBVersion(packedFile);
              const columnIndex = dbVersion?.fields.findIndex((field: any) => field.name === column) ?? -1;
              if (columnIndex < 0) continue;
              const rows = loaded.native.serializer.chunkSchemaIntoRows(packedFile.schemaFields ?? [], dbVersion);
              for (const row of rows) {
                const cell = row[columnIndex];
                if (cell)
                  values.push(
                    String(
                      loaded.native.serializer.resolveKeyValue(dbVersion.fields[columnIndex].field_type, cell.fields),
                    ),
                  );
              }
            }
          }
          occupied.set(table, new Set(values.map((value) => value.replace(/\.000$/, ""))));
        }
        runs.forEach((neu, index) => {
          compareRun(id, refRuns![index], neu);
          checkIds(id, neu.spec.label, neu.files, occupied, "new");
          checkIds(id, refRuns![index].spec.label, refRuns![index].files, occupied, "ref");
        });
        console.log(`compared ${id}: ${runs.length} runs, ${unexplained.length} unexplained so far`);
      }
      nCases++;
      loaded.release();
      gcNow();
    }

    const after = listRealPacks(realData);
    const realUnchanged = JSON.stringify(before) === JSON.stringify(after);
    const report = {
      mode: DUMP_DIR ? "dump" : "compare",
      cases: nCases,
      skipped: skippedAll,
      stats,
      realFolderUnchanged: realUnchanged,
      realPackCount: Object.keys(before).length,
      buckets: Object.fromEntries([...buckets.entries()].map(([k, v]) => [k, { count: v.count, example: v.example }])),
      unexplainedCount: unexplained.length,
      unexplained: unexplained.slice(0, 40),
    };
    fs.writeFileSync(REPORT, JSON.stringify(report, null, 2));
    console.log(JSON.stringify({ ...report, unexplained: unexplained.slice(0, 5) }, null, 1));
    fs.rmSync(path.join(WORK_ROOT, `p${process.pid}`), { recursive: true, force: true });

    expect(realUnchanged, "the real data folder's packs changed").toBe(true);
    expect(nCases, "no case ran").toBeGreaterThan(0);
    expect(unexplained, "unexplained differences (see the report)").toEqual([]);
  });
});
