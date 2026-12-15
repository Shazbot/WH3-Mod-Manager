// Opt-in (WHMM_BENCH=1) benchmark of `executeDBDuplication` (S4d-16b). One process runs one case and destination: the
// first run is COLD (a new process, nothing opened in memory), the next WHMM_BENCH_RUNS - 1 runs are WARM (the same
// process again). The tree and selection are the saved ones of a parity dump (WHMM_DBCLONE_ORACLE), so tree building
// is not measured. The same file runs in the three trees: the original TypeScript (74412197), the pre-wiring HEAD
// (34f4fa43, many small commands) and the new version. Results are appended as JSON lines to WHMM_BENCH_OUT.
//
// Read-only against the game: the clone writes into a temp data folder of hard links to the vanilla packs, and the
// caches are copies in a temp userData. Counts of backend calls and bytes come from a wrapper around the backend's
// `command` here, not from production code (the original TypeScript makes no backend calls for DB Clone).
//
//   WHMM_BENCH_CASE=vanilla.effects WHMM_BENCH_SPEC=direct/memory WHMM_BENCH_VERSION=new WHMM_BENCH_RUNS=4
import * as fs from "node:fs";
import * as os from "node:os";
import * as path from "node:path";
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
const VANILLA_CACHE_FILES = [
  /^vanilla-db-cache-wh3\.bin$/,
  /^vanilla-loc-cache-wh3-.*\.bin(\.id)?$/,
  /^vanilla-pack-index-wh3\.bin$/,
  /^vanilla-pack-files-cache\.bin$/,
  /^default-table-versions-cache\.bin$/,
];

(enabled ? describe : describe.skip)("DB Clone benchmark", () => {
  it("runs one case", { timeout: 20 * 60 * 1000 }, async () => {
    const dumpDir = env.WHMM_DBCLONE_ORACLE!;
    const caseId = env.WHMM_BENCH_CASE!;
    const specLabel = env.WHMM_BENCH_SPEC!;
    const version = env.WHMM_BENCH_VERSION ?? "unknown";
    const runs = Number(env.WHMM_BENCH_RUNS ?? 4);
    const out = env.WHMM_BENCH_OUT ?? path.join(os.tmpdir(), "dbclone-bench.jsonl");
    const realUserData = env.WHMM_PROFILE_USERDATA ?? path.join(env.APPDATA ?? "", "wh3mm");
    const realData = path.join(GAME_DIR, "data");
    const realBefore = fs
      .readdirSync(realData)
      .filter((n) => n.endsWith(".pack"))
      .map((n) => `${n}:${fs.statSync(path.join(realData, n)).size}:${fs.statSync(path.join(realData, n)).mtimeMs}`)
      .join("|");

    const compat = resolveCompatPackPaths();
    // Persistent per version: the first launch ("prime", WHMM_BENCH_PRIME=1) builds the caches on disk; measured launches
    // start a new process but find them there, as the app does after its first start.
    const root = path.join(env.WHMM_DBCLONE_WORK ?? "K:\\tmp\\s4d16b-work", `bench-${version}`);
    const dataFolder = path.join(root, "data");
    const userData = path.join(os.tmpdir(), `s4d16b-bench-userdata-${version}`);
    fs.mkdirSync(dataFolder, { recursive: true });
    fs.mkdirSync(userData, { recursive: true });
    for (const name of compat.allVanillaPackNames) {
      if (fs.existsSync(path.join(realData, name)) && !fs.existsSync(path.join(dataFolder, name)))
        fs.linkSync(path.join(realData, name), path.join(dataFolder, name));
    }
    fs.copyFileSync(path.join(realData, "manifest.txt"), path.join(dataFolder, "manifest.txt"));
    for (const name of fs.readdirSync(realUserData)) {
      if (VANILLA_CACHE_FILES.some((p) => p.test(name)) && !fs.existsSync(path.join(userData, name)))
        fs.copyFileSync(path.join(realUserData, name), path.join(userData, name));
    }

    const dump = JSON.parse(zlib.gunzipSync(fs.readFileSync(path.join(dumpDir, `${caseId}.json.gz`))).toString());
    const spec = dump.specs.find((s: any) => s.label === specLabel);
    if (!spec) throw new Error(`no spec ${specLabel} in ${caseId}`);
    const sourcePath = dump.plan.source === "vanilla" ? path.join(dataFolder, "db.pack") : dump.plan.sourcePath;

    state.userData = userData;
    vi.resetModules();
    const { default: appData } = await import("../src/appData");
    const schema = await import("../src/schema");
    await schema.initializeAllSchemaForGame("wh3");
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
    const { executeDBDuplication } = await import("../src/DBClone");

    // A counting wrapper around the backend's command transport, when the version has one.
    const counts = { calls: 0, sent: 0, received: 0 };
    let release = () => undefined as unknown;
    try {
      const main: any = await import("../src/backend/main");
      const backend = main.getMainBackend();
      const original = backend.command.bind(backend);
      backend.command = async (name: string, args: string, id?: string | null) => {
        counts.calls++;
        counts.sent += Buffer.byteLength(args);
        const result = await original(name, args, id);
        counts.received += Buffer.byteLength(result);
        return result;
      };
      release = () => backend.releaseMemory?.();
    } catch {
      // No backend module in this version.
    }

    const results: unknown[] = [];
    for (let run = 0; run < runs; run++) {
      const before = { ...counts };
      let last = performance.now();
      let maxGap = 0;
      const timer = setInterval(() => {
        const now = performance.now();
        maxGap = Math.max(maxGap, now - last - 5);
        last = now;
      }, 5);
      const progress: string[] = [];
      const tree = JSON.parse(JSON.stringify(dump.tree)); // what the renderer would send
      const started = performance.now();
      const result = await executeDBDuplication(
        sourcePath,
        spec.selection.names,
        spec.selection.refs,
        { ...spec.selection.renames },
        { ...spec.selection.defaults },
        tree,
        { destination: spec.destination, isAppendSave: false, savePackedFileName: "cl", savePackFileName: "s4d_bench" },
        {
          isCanceled: () => false,
          report: (p: any) =>
            progress.push(
              `${Math.round(performance.now() - started)}ms ${p.stage} ${p.message ?? ""} ${p.current ?? ""}/${p.total ?? ""}`,
            ),
        },
      );
      const ms = performance.now() - started;
      clearInterval(timer);
      expect(result.ok, result.error).toBe(true);
      const rows = (result.generatedPackedFiles ?? []).reduce(
        (n: number, f: any) => n + (f.schemaFields?.length ?? 0),
        0,
      );
      results.push({
        version,
        case: caseId,
        spec: specLabel,
        kind: run === 0 ? "cold" : "warm",
        run,
        ms: Math.round(ms * 10) / 10,
        calls: counts.calls - before.calls,
        sentBytes: counts.sent - before.sent,
        receivedBytes: counts.received - before.received,
        maxLoopGapMs: Math.round(maxGap * 10) / 10,
        peakRssMb: Math.round(process.resourceUsage().maxRSS / 1024),
        cells: rows,
        progress: progress.length,
        stages: env.WHMM_BENCH_STAGES === "1" ? progress : undefined,
      });
    }
    if (env.WHMM_BENCH_PRIME !== "1") fs.appendFileSync(out, results.map((r) => JSON.stringify(r)).join("\n") + "\n");
    release();
    const realAfter = fs
      .readdirSync(realData)
      .filter((n) => n.endsWith(".pack"))
      .map((n) => `${n}:${fs.statSync(path.join(realData, n)).size}:${fs.statSync(path.join(realData, n)).mtimeMs}`)
      .join("|");
    fs.rmSync(path.join(dataFolder, "s4d_bench.pack"), { force: true });
    const [before, after] = [realBefore.split("|"), realAfter.split("|")];
    // Both directions: a deleted pack is only missing from the second list.
    expect(
      {
        removed: before.filter((entry) => !after.includes(entry)),
        added: after.filter((entry) => !before.includes(entry)),
      },
      "real data folder packs changed",
    ).toEqual({ removed: [], added: [] });
  });
});
