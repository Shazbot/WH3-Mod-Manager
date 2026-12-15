// Opt-in (WHMM_BENCH=1) benchmark of the DB Clone reference tree builders (S4d-18). One process measures one case of one
// version. The same file runs in the three trees: the original TypeScript (74412197), the intermediate one (2f6f3b67,
// TypeScript tree with the temporary forward/reverse row commands) and the new one (Rust tree commands).
//
// Inputs are the saved reference dumps of the parity harness (WHMM_BENCH_DUMPS), so every version gets the same calls.
// Every timed sample is checked against the dump's result afterwards (outside the clock); a mismatch fails the run.
// Read-only against the game and the real userData: the caches are copied to a temp userData.
//
// Modes (WHMM_BENCH_MODE):
//   call  (default) cold sample = the first call of a new process (the clock covers that call only: the module imports,
//         the schema load and the cache copy happen before it; the backend and the vanilla index lookup are part of it),
//         then WHMM_BENCH_WARMUPS unmeasured calls, then WHMM_BENCH_WARM measured warm calls, then untimed calls that
//         count backend calls and bytes and measure the longest main-thread stall, then a check of the stall method.
//   index (new only) `getVanillaPackIndexFile`: cold (first call of the process, loads the file from disk) and warm.
//   split (new only) the argument build (`flattenExistingDBCloneTree`, `buildDbCloneTreeArgs`, JSON) and the result
//         rebuild (`rebuildDBCloneTree`) of the medium, large and expansion cases.
//
//   WHMM_BENCH=1 WHMM_BENCH_VERSION=new WHMM_BENCH_CASE=large WHMM_BENCH_OUT=<file.json> WHMM_NATIVE_PATH=<addon>
import * as crypto from "node:crypto";
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
import * as v8 from "node:v8";
import * as vm from "node:vm";
import * as zlib from "node:zlib";
import { performance } from "node:perf_hooks";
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
const enabled = env.WHMM_BENCH === "1";
const COPY_CACHES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
];

// The same five calls for every version, chosen by node count from the parity dumps (see native/BENCHMARKS.md).
const CASES: Record<string, { file: string; id: string; label: string }> = {
  small: {
    file: "vanilla.building_levels_tables",
    id: "vanilla.building_levels_tables/direct-1895",
    label: "small direct",
  },
  medium: { file: "vanilla.technologies_tables", id: "vanilla.technologies_tables/direct-350", label: "medium direct" },
  large: {
    file: "vanilla.agent_subtypes_tables",
    id: "vanilla.agent_subtypes_tables/direct-220",
    label: "large direct",
  },
  expand: {
    file: "vanilla.main_units_tables",
    id: "vanilla.main_units_tables/expand-first-child-tree-only",
    label: "expansion with a large existing tree",
  },
  indirect: {
    file: "vanilla.effects_tables",
    id: "vanilla.effects_tables/indirect-first-child-norefs",
    label: "indirect references (many nodes)",
  },
};

// -- the flat form of a result, as in the parity harness (keys, order and undefined are kept) ------------------------------

type Prop = ["u"] | ["z"] | ["s", string] | ["b", boolean] | ["n", number] | ["j", string] | ["x", string];
interface FlatNode {
  parent: number;
  keys: string[];
  props: Record<string, Prop>;
}
type Outcome =
  | { kind: "undefined" }
  | { kind: "error"; message: string }
  | { kind: "tree"; flat: FlatNode[] }
  | { kind: "nodes"; flats: FlatNode[][] };
interface NodeLite {
  name: string;
  tableName: string;
  columnName: string;
  value: string;
  isIndirectRef?: boolean;
}
interface CallSpec {
  id: string;
  kind: "tree" | "indirect";
  packPath: string;
  selection: { dbName: string; dbSubname: string; packPath: string };
  target: { row: number; col: number };
  existingRefs: [string, string, string][];
  selected: NodeLite[];
  existingTreeFrom?: string;
  node?: NodeLite;
}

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
const digest = (value: unknown): string => crypto.createHash("sha256").update(JSON.stringify(value)).digest("hex");
const gcNow = () => {
  v8.setFlagsFromString("--expose-gc");
  vm.runInNewContext("gc")();
};
const round1 = (value: number) => Math.round(value * 10) / 10;
const sha256File = (file: string) => crypto.createHash("sha256").update(fs.readFileSync(file)).digest("hex");
const median = (values: number[]) => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];

const readGz = (file: string) => JSON.parse(zlib.gunzipSync(fs.readFileSync(file)).toString());

/** The addon this process really loaded, from the process report (not from the environment variable). */
const loadedAddons = () => {
  const report: any = (process.report as any).getReport();
  return (report.sharedObjects as string[])
    .filter((file) => /whmm_node.*\.node$/i.test(file))
    .map((file) => ({ path: file, sha256: sha256File(file) }));
};

(enabled ? describe : describe.skip)("DB Clone tree benchmark", () => {
  it("measures one case", { timeout: 30 * 60 * 1000 }, async () => {
    const version = env.WHMM_BENCH_VERSION ?? "unknown";
    const mode = env.WHMM_BENCH_MODE ?? "call";
    const caseName = env.WHMM_BENCH_CASE ?? "small";
    const dumps = env.WHMM_BENCH_DUMPS ?? path.join(os.tmpdir(), "b1b2", "dumps");
    const out = env.WHMM_BENCH_OUT ?? path.join(os.tmpdir(), `dbclone-tree-bench-${process.pid}.json`);
    const warmups = Number(env.WHMM_BENCH_WARMUPS ?? 2);
    const warmRuns = Number(env.WHMM_BENCH_WARM ?? 3);
    const realUserData = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
    const record: Record<string, any> = {
      version,
      mode,
      case: caseName,
      round: env.WHMM_BENCH_ROUND ?? null,
      pid: process.pid,
      cwd: process.cwd(),
      node: process.version,
      harnessSha256: sha256File(__filename),
      startedAt: new Date().toISOString(),
      samples: [],
    };
    const save = () => fs.writeFileSync(out, JSON.stringify(record, null, 1));
    try {
      const dataFolder = path.join(GAME_DIR, "data");
      const realBefore = fs
        .readdirSync(dataFolder)
        .filter((name) => name.endsWith(".pack"))
        .map(
          (name) =>
            `${name}:${fs.statSync(path.join(dataFolder, name)).size}:${fs.statSync(path.join(dataFolder, name)).mtimeMs}`,
        )
        .join("|");

      // The userData is a copy of the caches (never the real folder).
      const userData = path.join(os.tmpdir(), "b1b2", `bench-userdata-${process.pid}`);
      fs.rmSync(userData, { recursive: true, force: true });
      fs.mkdirSync(userData, { recursive: true });
      for (const name of fs.existsSync(realUserData) ? fs.readdirSync(realUserData) : []) {
        if (COPY_CACHES.some((pattern) => pattern.test(name)))
          fs.copyFileSync(path.join(realUserData, name), path.join(userData, name));
      }
      state.userData = userData;

      // Inputs from the dump: cloned and inflated before every clock starts.
      const definition = CASES[caseName === "all" ? "large" : caseName];
      const dump = readGz(path.join(dumps, `${definition.file}.json.gz`));
      const call = dump.calls.find((entry: any) => entry.spec.id === definition.id);
      if (!call) throw new Error(`no call ${definition.id} in ${definition.file}`);
      const spec: CallSpec = call.spec;
      const expected: Outcome = call.outcome;
      const sourceTree: FlatNode[] | undefined = spec.existingTreeFrom
        ? dump.calls.find((entry: any) => entry.spec.id === spec.existingTreeFrom).outcome.flat
        : undefined;
      const expectedDigest = digest(
        expected.kind === "tree" ? expected.flat : expected.kind === "nodes" ? expected.flats : expected,
      );
      const nodeCount =
        expected.kind === "tree"
          ? expected.flat.length
          : expected.kind === "nodes"
            ? expected.flats.reduce((n, f) => n + f.length, 0)
            : 0;
      Object.assign(record, {
        callId: spec.id,
        label: definition.label,
        resultKind: expected.kind,
        resultNodes: nodeCount,
        existingTreeNodes: sourceTree?.length ?? 0,
        selectedNodes: spec.selected.length,
        existingRefs: spec.existingRefs.length,
      });

      vi.resetModules();
      const { default: appData } = await import("../src/appData");
      const schema = await import("../src/schema");
      await schema.initializeAllSchemaForGame("wh3");
      const compat = resolveCompatPackPaths();
      asWritable(appData).currentGame = "wh3";
      asWritable(appData).currentLanguage = "en" as never;
      appData.gamesToGameFolderPaths.wh3 = {
        gamePath: GAME_DIR,
        dataFolder,
        contentFolder: undefined,
        customModFolders: [],
        modSourceOrder: ["data", "workshop"],
      } as never;
      asWritable(appData).allVanillaPackNames = new Set(compat.allVanillaPackNames);

      if (mode === "index") {
        const { captureVanillaPackIndexRequest, resolveVanillaPackIndex } =
          await import("../src/vanillaPackIndex/store");
        const times: { kind: string; index: number; ms: number; file: string | undefined }[] = [];
        for (let index = 0; index < 1 + 5; index++) {
          if (index > 0) gcNow();
          const started = performance.now();
          const file = (await resolveVanillaPackIndex(captureVanillaPackIndexRequest())).arg?.path ?? undefined;
          const ms = performance.now() - started;
          times.push({ kind: index === 0 ? "cold" : "warm", index, ms: round1(ms), file });
          expect(file, "no index file").toBeDefined();
        }
        record.samples = times;
      } else if (mode === "split") {
        const wire = await import("../src/backend/dbClone");
        const parts: Record<string, any> = {};
        for (const name of ["medium", "large", "expand"]) {
          const wanted = CASES[name];
          const dumpOf = readGz(path.join(dumps, `${wanted.file}.json.gz`));
          const entry = dumpOf.calls.find((item: any) => item.spec.id === wanted.id);
          const existing: FlatNode[] | undefined = entry.spec.existingTreeFrom
            ? dumpOf.calls.find((item: any) => item.spec.id === entry.spec.existingTreeFrom).outcome.flat
            : undefined;
          const resultWire = wire.flattenExistingDBCloneTree(inflate(entry.outcome.flat));
          const rows: Record<string, number[]> = { flatten: [], buildArgs: [], stringify: [], rebuild: [], parse: [] };
          for (let index = 0; index < 11; index++) {
            gcNow();
            // Inputs prepared before each clock.
            const tree = existing ? inflate(existing) : undefined;
            const selected = entry.spec.selected.map(nodeCopy);
            const resultText = JSON.stringify(resultWire);
            let t = performance.now();
            const flat = wire.flattenExistingDBCloneTree(tree);
            rows.flatten.push(performance.now() - t);
            t = performance.now();
            const args = wire.buildDbCloneTreeArgs({
              packPath: entry.spec.packPath,
              game: "wh3",
              schemaPath: "schema.json",
              dataFolder,
              dbPackName: "db.pack",
              vanillaPackIndex: null,
              dbName: entry.spec.selection.dbName,
              dbSubname: entry.spec.selection.dbSubname,
              deepCloneTarget: entry.spec.target,
              existingRefs: [],
              selectedNodesByName: selected,
              existingTree: flat,
            });
            rows.buildArgs.push(performance.now() - t);
            t = performance.now();
            const argsText = JSON.stringify(args);
            rows.stringify.push(performance.now() - t);
            t = performance.now();
            const parsed = JSON.parse(resultText);
            rows.parse.push(performance.now() - t);
            t = performance.now();
            const rebuilt = wire.rebuildDBCloneTree(parsed);
            rows.rebuild.push(performance.now() - t);
            // Checked outside the clock: the rebuilt tree is the dump's tree.
            expect(digest(deflate(rebuilt)), `${name} rebuilt tree`).toBe(digest(entry.outcome.flat));
            if (index === 0)
              parts[name] = {
                wireNodes: resultWire.length,
                existingNodes: flat.length,
                argsBytes: Buffer.byteLength(argsText),
                resultBytes: Buffer.byteLength(resultText),
              };
          }
          parts[name].ms = Object.fromEntries(
            Object.entries(rows).map(([key, list]) => [
              key,
              { first: round1(list[0]), warm: list.slice(1).map(round1) },
            ]),
          );
        }
        record.parts = parts;
      } else {
        const dbClone = await import("../src/DBClone");
        const run = async (): Promise<{ result: unknown; ms: number }> => {
          // Inputs are cloned before the clock starts.
          const existingTree = sourceTree ? inflate(sourceTree) : undefined;
          const selected = spec.selected.map(nodeCopy);
          const refs = spec.existingRefs.map((cell) => [...cell]) as any;
          const selection = { ...spec.selection };
          const target = { ...spec.target };
          const node = spec.node ? nodeCopy(spec.node) : undefined;
          const started = performance.now();
          const result =
            spec.kind === "tree"
              ? await dbClone.buildDBReferenceTree(spec.packPath, selection, target, refs, selected, existingTree)
              : await dbClone.buildDBIndirectReferences(spec.packPath, node, refs);
          return { result, ms: performance.now() - started };
        };
        const check = (result: unknown, label: string) => {
          const flat =
            result === undefined
              ? { kind: "undefined" }
              : spec.kind === "tree"
                ? deflate(result)
                : (result as unknown[]).map((entry) => deflate(entry));
          expect(digest(flat), `${label}: result differs from the dump`).toBe(expectedDigest);
        };
        /** The longest gap between two ticks of a timer minus its period: what the main thread was blocked for. */
        const watch = (period: number) => {
          let last = performance.now();
          let max = 0;
          const timer = setInterval(() => {
            const now = performance.now();
            max = Math.max(max, now - last - period);
            last = now;
          }, period);
          return () => {
            clearInterval(timer);
            return Math.max(max, performance.now() - last - period);
          };
        };

        // Cold: the first call of this process. The timer (10 ms period) only watches for stalls.
        const stopCold = watch(10);
        const first = await run();
        const coldStall = stopCold();
        check(first.result, "cold");
        record.samples.push({ kind: "cold", index: 0, ms: round1(first.ms), stallMs: round1(coldStall) });
        for (let index = 0; index < warmups; index++) {
          gcNow();
          check((await run()).result, "warm-up");
        }
        for (let index = 0; index < warmRuns; index++) {
          gcNow();
          const sample = await run();
          check(sample.result, "warm");
          record.samples.push({ kind: "warm", index, ms: round1(sample.ms) });
        }

        // Untimed calls: backend calls and bytes (a counting wrapper on the backend's command) and the longest stall.
        const counts = { calls: 0, sent: 0, received: 0, byName: {} as Record<string, number> };
        let restore = () => undefined as unknown;
        try {
          const main: any = await import("../src/backend/main");
          const backend: any = main.getMainBackend();
          const original = backend.command;
          backend.command = async (name: string, args: string, id?: string | null) => {
            counts.calls++;
            counts.byName[name] = (counts.byName[name] ?? 0) + 1;
            counts.sent += Buffer.byteLength(args);
            const result = await original.call(backend, name, args, id);
            counts.received += Buffer.byteLength(result);
            return result;
          };
          restore = () => (backend.command = original);
        } catch {
          // No backend module in this version: it makes no backend calls.
        }
        const stalls: number[] = [];
        const perCall: { calls: number; sent: number; received: number }[] = [];
        for (let index = 0; index < 2; index++) {
          gcNow();
          const before = { ...counts };
          const stop = watch(2);
          const sample = await run();
          stalls.push(round1(stop()));
          perCall.push({
            calls: counts.calls - before.calls,
            sent: counts.sent - before.sent,
            received: counts.received - before.received,
          });
          check(sample.result, "counted");
        }
        restore();
        record.warmStallMs = stalls;
        record.backend = { perCall, byNameTotal: counts.byName };

        // The stall method must see a stall: a deliberate synchronous block of 60 ms inside a watched call.
        const stop = watch(2);
        await new Promise<void>((resolve) =>
          setTimeout(() => {
            const until = performance.now() + 60;
            while (performance.now() < until);
            resolve();
          }, 5),
        );
        await new Promise((resolve) => setTimeout(resolve, 10));
        record.stallCalibration = { blockMs: 60, observedMs: round1(stop()) };
      }

      record.medianMs = median((record.samples as { ms: number }[]).map((sample) => sample.ms));
      record.peakRssMb = Math.round(process.resourceUsage().maxRSS / 1024);
      record.addons = loadedAddons();
      record.addonPathEnv = env.WHMM_NATIVE_PATH ?? null;
      const realAfter = fs
        .readdirSync(dataFolder)
        .filter((name) => name.endsWith(".pack"))
        .map(
          (name) =>
            `${name}:${fs.statSync(path.join(dataFolder, name)).size}:${fs.statSync(path.join(dataFolder, name)).mtimeMs}`,
        )
        .join("|");
      fs.rmSync(userData, { recursive: true, force: true });
      expect(realAfter, "real data folder packs changed").toBe(realBefore);
      record.finishedAt = new Date().toISOString();
    } catch (error) {
      record.error = error instanceof Error ? error.stack : String(error);
      throw error;
    } finally {
      save();
    }
  });
});
