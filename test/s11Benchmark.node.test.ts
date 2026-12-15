import { EventEmitter } from "node:events";
import { createHash, randomFillSync } from "node:crypto";
import * as fs from "node:fs/promises";
import * as os from "node:os";
import * as path from "node:path";
import { performance } from "node:perf_hooks";
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import { writeRawPack } from "../src/packCore";
import { getNativeBinding } from "../src/native/loader";
import {
  appDriver,
  chokidarDriver,
  rustDriver,
  type WatcherDriver,
  type WatchRoot,
  type WatchSession,
} from "./watchers/driver";
import { asWritable } from "./helpers/writableAppData";

/**
 * S11 benchmark harness (opt-in: WHMM_BENCH=s11). It drives the real IPC handlers (`copyToData`, `fakeUpdatePack`) and
 * a `WatcherDriver`, so the same run measures whatever implementation is behind them: TypeScript today, the addon
 * after S11-1/S11-4. Method: audit s11/audit.md section 13.
 *
 * - WHMM_BENCH_OUT: where the raw samples and medians go (JSON). Must be inside os.tmpdir(); default there too.
 * - WHMM_BENCH_IMPL: a label for the run ("typescript", "rust", ...). Default "typescript"; `addonLoaded` is recorded separately.
 * - WHMM_BENCH_WATCHER: "rust" runs the watcher cases against the Rust watcher core (needs the addon), "app" through the app adapter `watchFiles` (Rust with the addon, chokidar without); default chokidar.
 * - WHMM_BENCH_RUNS (default 5 per case), WHMM_BENCH_MIB (default 300), WHMM_BENCH_IDLE_SECONDS (default 60),
 *   WHMM_BENCH_IDLE_REPEATS (default 1), WHMM_BENCH_READY_RUNS (default 7), WHMM_BENCH_ONLY (comma list of case names).
 * Everything is created in temp folders under os.tmpdir() and removed afterwards; real mod folders are never touched.
 */
const enabled = process.env.WHMM_BENCH === "s11";
const RUNS = Number(process.env.WHMM_BENCH_RUNS ?? 5);
const BIG_MIB = Number(process.env.WHMM_BENCH_MIB ?? 300);
const IDLE_SECONDS = Number(process.env.WHMM_BENCH_IDLE_SECONDS ?? 60);
const IDLE_REPEATS = Number(process.env.WHMM_BENCH_IDLE_REPEATS ?? 1);
const READY_RUNS = Number(process.env.WHMM_BENCH_READY_RUNS ?? 7);
const ONLY = process.env.WHMM_BENCH_ONLY?.split(",").filter(Boolean);
const MIB = 1024 * 1024;
const driver: WatcherDriver =
  process.env.WHMM_BENCH_WATCHER === "rust"
    ? rustDriver
    : process.env.WHMM_BENCH_WATCHER === "app"
      ? appDriver
      : chokidarDriver;

type Listener = (...args: unknown[]) => unknown;
vi.setConfig({ testTimeout: 15 * 60_000, hookTimeout: 60_000 });
const ipc = vi.hoisted(() => ({
  main: new Map<string, (...args: unknown[]) => unknown>(),
  root: "",
  sent: [] as [string, ...unknown[]][],
}));
vi.mock("electron", () => {
  const stub = (): (() => unknown) =>
    new Proxy(function () {}, {
      get: (_target, key) => (key === "then" ? undefined : stub()),
      apply: () => undefined,
    });
  return {
    app: {
      getPath: (key: string) => (key === "exe" ? path.join(ipc.root, "app.exe") : path.join(ipc.root, "userData")),
      getAppPath: () => process.cwd(),
      getVersion: () => "0.0.0",
      getLocale: () => "en-US",
      isPackaged: false,
      on: () => undefined,
      once: () => undefined,
      getName: () => "WHMM",
      whenReady: () => Promise.resolve(),
    },
    ipcMain: {
      on: (name: string, handler: Listener) => ipc.main.set(name, handler),
      handle: () => undefined,
      removeHandler: () => undefined,
      removeAllListeners: (name: string) => ipc.main.delete(name),
      once: (name: string, handler: Listener) => ipc.main.set(name, handler),
    },
    ipcRenderer: { on: () => undefined, send: () => undefined },
    webUtils: stub(),
    // `Object.assign` on the stub proxy is lost (its `get` trap answers every key), so name the two methods here.
    BrowserWindow: new Proxy(stub(), {
      get: (target, key) =>
        key === "getAllWindows" ? () => [] : key === "getFocusedWindow" ? () => null : Reflect.get(target, key),
    }),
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
  };
});
vi.mock("../src/utility/githubWh3PatchHistory", () => ({ fetchGithubWh3PatchHistory: async () => [] }));
vi.mock("electron-is-dev", () => ({ default: false }));
vi.mock("electron-log/preload", () => ({}));
vi.mock("../src/steamWorker", () => ({
  forkSteamWorker: () => new EventEmitter(),
  terminateSteamWorker: () => undefined,
}));
let scannedMods: Mod[] = [];
vi.mock("../src/modFunctions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/modFunctions")>()),
  getMods: async () => scannedMods,
  getFolderPaths: async () => undefined,
}));
vi.mock("../src/openDialog", () => ({ showOpenDialog: async () => ({ canceled: false, filePaths: [] }) }));
vi.mock("../src/schema", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/schema")>()),
  initializeAllSchemaForGame: async () => undefined,
}));
vi.mock("../src/gameSaves", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../src/gameSaves")>()),
  getSaveFiles: async () => [],
  setupSavesWatcher: async () => undefined,
}));
vi.mock("../src/native/zstd", () => ({ decompress: vi.fn(async (input: Uint8Array) => input) }));

type Summary = { samplesMs: number[]; medianMs: number; minMs: number; maxMs: number };
const median = (values: number[]) => {
  const sorted = [...values].sort((a, b) => a - b);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 === 0 ? (sorted[middle - 1] + sorted[middle]) / 2 : sorted[middle];
};
const summarize = (samplesMs: number[]): Summary => ({
  samplesMs: samplesMs.map((value) => Math.round(value * 100) / 100),
  medianMs: Math.round(median(samplesMs) * 100) / 100,
  minMs: Math.round(Math.min(...samplesMs) * 100) / 100,
  maxMs: Math.round(Math.max(...samplesMs) * 100) / 100,
});
const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

const results: Record<string, unknown> = {};
const sandboxes: string[] = [];
const sessions: WatchSession[] = [];
const root = async (name: string) => {
  const folder = await fs.mkdtemp(path.join(os.tmpdir(), `whmm-bench-${name}-`));
  sandboxes.push(folder);
  return folder;
};
const dropSandbox = async (folder: string) => {
  const index = sandboxes.indexOf(folder);
  if (index >= 0) sandboxes.splice(index, 1);
  await fs.rm(folder, { recursive: true, force: true, maxRetries: 3 });
};
const diskFreeBytes = async () => {
  const stats = await fs.statfs(os.tmpdir());
  return Number(stats.bavail) * Number(stats.bsize);
};
let minFreeBytes = Number.POSITIVE_INFINITY;
const noteDisk = async () => {
  minFreeBytes = Math.min(minFreeBytes, await diskFreeBytes());
};

/** Writes `mib` MiB of random bytes in 8 MiB steps, so the file is not compressible and memory stays small. */
const writeRandomFile = async (file: string, mib: number, mtime?: Date) => {
  await fs.mkdir(path.dirname(file), { recursive: true });
  const handle = await fs.open(file, "w");
  try {
    const chunk = Buffer.allocUnsafe(8 * MIB);
    for (let written = 0; written < mib * MIB; written += chunk.length) {
      randomFillSync(chunk);
      await handle.write(chunk.subarray(0, Math.min(chunk.length, mib * MIB - written)));
    }
  } finally {
    await handle.close();
  }
  if (mtime) await fs.utimes(file, mtime, mtime);
};
const sha = async (file: string) => {
  const hash = createHash("sha256");
  const handle = await fs.open(file, "r");
  try {
    const chunk = Buffer.allocUnsafe(8 * MIB);
    for (;;) {
      const { bytesRead } = await handle.read(chunk, 0, chunk.length, null);
      if (bytesRead === 0) break;
      hash.update(chunk.subarray(0, bytesRead));
    }
  } finally {
    await handle.close();
  }
  return hash.digest("hex");
};
const toMod = async (file: string, extra: Partial<Mod> = {}) => {
  const stats = await fs.lstat(file);
  return {
    humanName: "",
    name: path.basename(file),
    path: file,
    imgPath: "",
    workshopId: "",
    isEnabled: false,
    isInData: false,
    loadOrder: undefined,
    lastChangedLocal: stats.mtimeMs,
    author: "",
    isDeleted: false,
    isMovie: false,
    size: stats.size,
    isSymbolicLink: false,
    tags: ["mod"],
    sourceKind: "workshop",
    ...extra,
  } as Mod;
};

const boot = async (base: string) => {
  ipc.root = base;
  vi.stubGlobal("window", {});
  vi.spyOn(console, "log").mockImplementation(() => undefined);
  const { default: appData } = await import("../src/appData");
  const { default: initialState } = await import("../src/initialAppState");
  const { emptyGameConfig } = await import("../src/config/emptyGameConfig");
  const { registerIpcMainListeners } = await import("../src/ipcMainListeners");
  const folders = {
    gamePath: path.join(base, "game"),
    dataFolder: path.join(base, "game", "data"),
    contentFolder: path.join(base, "content"),
  };
  await fs.mkdir(folders.dataFolder, { recursive: true });
  await fs.mkdir(folders.contentFolder, { recursive: true });
  asWritable(appData).currentGame = "wh3";
  appData.gameToConfig.wh3 = { ...emptyGameConfig() };
  appData.gamesToGameFolderPaths.wh3 = { ...initialState.appFolderPaths, ...folders, customModFolders: [] };
  ipc.sent.length = 0;
  registerIpcMainListeners(
    {
      webContents: {
        send: (name: string, ...args: unknown[]) => ipc.sent.push([name, ...args]),
        isDestroyed: () => false,
      },
      isDestroyed: () => false,
      setTitle: vi.fn(),
      once: vi.fn(),
    } as never,
    false,
  );
  return { appData, folders, call: (name: string, ...args: unknown[]) => ipc.main.get(name)!({}, ...args) };
};

const wanted = (name: string) => !ONLY || ONLY.includes(name);

beforeAll(async () => {
  if (enabled) await noteDisk();
});
afterEach(() => {
  vi.restoreAllMocks();
});
afterAll(async () => {
  await Promise.all(sessions.splice(0).map((session) => session.close().catch(() => undefined)));
  for (const folder of sandboxes.splice(0)) await fs.rm(folder, { recursive: true, force: true, maxRetries: 3 });
  if (!enabled) return;
  const tmp = path.resolve(os.tmpdir());
  const requested = process.env.WHMM_BENCH_OUT;
  const out = path.resolve(requested ?? path.join(tmp, `whmm-s11-bench-${Date.now()}.json`));
  // Raw samples are only ever written inside the temp folder.
  if (!out.toLowerCase().startsWith(tmp.toLowerCase() + path.sep)) {
    throw new Error(`WHMM_BENCH_OUT must be inside ${tmp}: ${out}`);
  }
  const cpus = os.cpus();
  const report = {
    meta: {
      impl: process.env.WHMM_BENCH_IMPL ?? "typescript",
      addonLoaded: getNativeBinding() !== undefined,
      whmmNative: process.env.WHMM_NATIVE ?? null,
      watcherDriver: driver.name,
      node: process.version,
      platform: `${os.platform()} ${os.release()} ${os.arch()}`,
      cpu: `${cpus[0]?.model} x${cpus.length}`,
      totalMemMiB: Math.round(os.totalmem() / MIB),
      tmpdir: tmp,
      runs: RUNS,
      bigMiB: BIG_MIB,
      idleSeconds: IDLE_SECONDS,
      idleRepeats: IDLE_REPEATS,
      readyRuns: READY_RUNS,
      only: ONLY ?? null,
      diskMinFreeBytesObserved: minFreeBytes,
      startedAt: new Date().toISOString(),
    },
    cases: results,
  };
  await fs.writeFile(out, JSON.stringify(report, null, 2));
  console.warn(`S11 benchmark written to ${out}`);
  console.warn(JSON.stringify(report.cases, (key, value) => (key === "samplesMs" ? undefined : value), 2));
});

const SETTLE = { stabilityMs: 2000, pollMs: 100 };
const dataRoot = (folder: string, extra: Partial<WatchRoot> = {}): WatchRoot => ({
  path: folder,
  depth: 0,
  followSymlinks: false,
  settle: SETTLE,
  kind: "mods",
  ...extra,
});
const startWatching = async (roots: WatchRoot[]) => {
  const session = await driver.start({ roots });
  sessions.push(session);
  await session.ready;
  return session;
};
const stopWatching = async (session: WatchSession) => {
  await session.close();
  const index = sessions.indexOf(session);
  if (index >= 0) sessions.splice(index, 1);
};
const waitForEvent = async (session: WatchSession, file: string, kind: string, timeoutMs = 30_000) => {
  const deadline = performance.now() + timeoutMs;
  for (;;) {
    const event = session.events.find(
      (entry) => entry.kind === kind && entry.path.toLowerCase() === file.toLowerCase(),
    );
    if (event) return event;
    if (performance.now() > deadline) throw new Error(`no ${kind} event for ${file}`);
    await sleep(5);
  }
};

describe.skipIf(!enabled)("S11 benchmark (TypeScript baseline; rerun with the addon on)", () => {
  it.skipIf(!wanted("copySingle"))("copyToData: one big pack, fresh and over an existing file", async () => {
    const base = await root("copy-single");
    const app = await boot(base);
    const source = path.join(app.folders.contentFolder, "1", "big.pack");
    await writeRandomFile(source, BIG_MIB, new Date("2022-02-02T02:02:02.222Z"));
    scannedMods = [await toMod(source, { workshopId: "1" })];
    const destination = path.join(app.folders.dataFolder, "big.pack");
    const fresh: number[] = [];
    const overwrite: number[] = [];
    let verified = false;
    for (let run = 0; run < RUNS; run += 1) {
      await fs.rm(destination, { force: true });
      let start = performance.now();
      await app.call("copyToData", [source]);
      fresh.push(performance.now() - start);
      await noteDisk();
      if (!verified) {
        verified = true;
        expect((await fs.stat(destination)).size).toBe((await fs.stat(source)).size);
        expect(await sha(destination)).toBe(await sha(source));
      }
      start = performance.now();
      await app.call("copyToData", [source]);
      overwrite.push(performance.now() - start);
    }
    expect((await fs.stat(destination)).size).toBe((await fs.stat(source)).size);
    results.copyToDataSingle = { bytes: BIG_MIB * MIB, fresh: summarize(fresh), overwrite: summarize(overwrite) };
    scannedMods = [];
    await dropSandbox(base);
  });

  it.skipIf(!wanted("copyBatch"))("copyToData: a batch of 50 packs (about the same total size)", async () => {
    const base = await root("copy-batch");
    const app = await boot(base);
    const sizes = Array.from({ length: 50 }, (_, index) => 1 + ((index * 37) % 60));
    const scale = BIG_MIB / sizes.reduce((sum, mib) => sum + mib, 0);
    const mods: Mod[] = [];
    let totalBytes = 0;
    for (const [index, mib] of sizes.entries()) {
      const file = path.join(app.folders.contentFolder, String(1000 + index), `pack${index}.pack`);
      const bytes = Math.max(1, Math.round(mib * scale * MIB));
      await writeRandomFile(file, Math.max(bytes / MIB, 0.01));
      totalBytes += (await fs.stat(file)).size;
      mods.push(await toMod(file, { workshopId: String(1000 + index) }));
    }
    scannedMods = mods;
    const fresh: number[] = [];
    const overwrite: number[] = [];
    for (let run = 0; run < RUNS; run += 1) {
      await fs.rm(app.folders.dataFolder, { recursive: true, force: true });
      await fs.mkdir(app.folders.dataFolder, { recursive: true });
      let start = performance.now();
      await app.call(
        "copyToData",
        mods.map((mod) => mod.path),
      );
      fresh.push(performance.now() - start);
      await noteDisk();
      start = performance.now();
      await app.call(
        "copyToData",
        mods.map((mod) => mod.path),
      );
      overwrite.push(performance.now() - start);
    }
    expect((await fs.readdir(app.folders.dataFolder)).length).toBe(50);
    expect(ipc.sent.filter(([name]) => name === "addToast")).toEqual([]);
    results.copyToDataBatch50 = {
      packs: 50,
      bytes: totalBytes,
      fresh: summarize(fresh),
      overwrite: summarize(overwrite),
    };
    scannedMods = [];
    await dropSandbox(base);
  });

  it.skipIf(!wanted("fakeUpdate"))("fakeUpdatePack: backup, read, write, move on a big pack", async () => {
    const base = await root("fake-update");
    const app = await boot(base);
    const pristine = path.join(base, "pristine.pack");
    const entryCount = 6;
    const entries = Array.from({ length: entryCount }, (_, index) => {
      const buffer = Buffer.allocUnsafe(Math.round((BIG_MIB / entryCount) * MIB));
      randomFillSync(buffer);
      return { name: `text\\blob${index}.bin`, buffer, is_compressed: false };
    });
    await writeRawPack(pristine, entries, {
      game: "wh3",
      byteMask: 3,
      refFileCount: 0,
      headerBuffer: Buffer.from([255, 255, 255, 127]),
      dependencies: [],
    });
    entries.length = 0;
    const modPath = path.join(app.folders.dataFolder, "fake.pack");
    const samples: number[] = [];
    for (let run = 0; run < RUNS; run += 1) {
      await fs.rm(path.join(app.folders.dataFolder, "whmm_backups"), { recursive: true, force: true });
      await fs.copyFile(pristine, modPath);
      const mod = await toMod(modPath, { isInData: true, sourceKind: "data" });
      asWritable(app.appData).allMods = [mod];
      await noteDisk();
      const start = performance.now();
      await app.call("fakeUpdatePack", mod);
      samples.push(performance.now() - start);
      const { readPack } = await import("../src/packFileSerializer");
      const written = await readPack(modPath, { skipParsingTables: true, skipVanillaIndexCache: true });
      expect(written.packedFiles.map((file) => file.name)).toContain("whmm_update.txt");
    }
    results.fakeUpdate = { bytes: (await fs.stat(pristine)).size, endToEnd: summarize(samples) };
    await dropSandbox(base);
  });

  it.skipIf(!wanted("watchLatency"))(
    "watcher latency: add, change in place, change by rename, unlink of a big pack",
    async () => {
      const base = await root("watch-latency");
      const folder = path.join(base, "data");
      await fs.mkdir(folder, { recursive: true });
      const donorA = path.join(base, "donor-a.pack");
      const donorB = path.join(base, "donor-b.pack");
      await writeRandomFile(donorA, BIG_MIB);
      await writeRandomFile(donorB, BIG_MIB);
      for (let index = 0; index < 400; index += 1) {
        await fs.writeFile(path.join(folder, `small${index}.pack`), `small pack ${index}`);
      }
      const session = await startWatching([dataRoot(folder)]);
      const fromStart = {
        add: [] as number[],
        changeInPlace: [] as number[],
        changeByRename: [] as number[],
        unlink: [] as number[],
      };
      const fromEnd = {
        add: [] as number[],
        changeInPlace: [] as number[],
        changeByRename: [] as number[],
        unlink: [] as number[],
      };
      for (let run = 0; run < RUNS; run += 1) {
        // add: copy a new big pack in; latency from the start of the copy and from its end
        const added = path.join(folder, `big-add-${run}.pack`);
        let start = performance.now();
        await fs.copyFile(donorA, added);
        let end = performance.now();
        let event = await waitForEvent(session, added, "add");
        fromStart.add.push(event.atMs - start);
        fromEnd.add.push(event.atMs - end);
        await noteDisk();

        // change in place: copy over the pack that exists now
        start = performance.now();
        await fs.copyFile(donorB, added);
        end = performance.now();
        event = await waitForEvent(session, added, "change");
        fromStart.changeInPlace.push(event.atMs - start);
        fromEnd.changeInPlace.push(event.atMs - end);

        // change by rename: the new bytes are written beside it, then renamed over (only the rename is timed)
        const temp = `${added}.tmp`;
        await fs.copyFile(donorA, temp);
        session.events.length = 0;
        start = performance.now();
        await fs.rename(temp, added);
        end = performance.now();
        event = await waitForEvent(session, added, "change");
        fromStart.changeByRename.push(event.atMs - start);
        fromEnd.changeByRename.push(event.atMs - end);

        // unlink of the big pack
        session.events.length = 0;
        start = performance.now();
        await fs.rm(added);
        end = performance.now();
        event = await waitForEvent(session, added, "unlink");
        fromStart.unlink.push(event.atMs - start);
        fromEnd.unlink.push(event.atMs - end);
        session.events.length = 0;
      }
      results.watcherLatency = {
        bytes: BIG_MIB * MIB,
        smallPacksInFolder: 400,
        note: "fromOpStart includes the copy itself for add/changeInPlace; fromOpEnd is the wait after the operation returned",
        fromOpStart: Object.fromEntries(Object.entries(fromStart).map(([key, value]) => [key, summarize(value)])),
        fromOpEnd: Object.fromEntries(Object.entries(fromEnd).map(([key, value]) => [key, summarize(value)])),
      };
      await stopWatching(session);
      await dropSandbox(base);
    },
  );

  it.skipIf(!wanted("whenReady"))("whenReady: ready after the initial scan of 400 packs", async () => {
    const base = await root("ready");
    const content = path.join(base, "content");
    for (let index = 0; index < 400; index += 1) {
      await fs.mkdir(path.join(content, String(5000 + index)), { recursive: true });
      await fs.writeFile(path.join(content, String(5000 + index), `mod${index}.pack`), `pack ${index}`);
    }
    const samples: number[] = [];
    for (let run = 0; run < READY_RUNS; run += 1) {
      const start = performance.now();
      const session = await driver.start({
        roots: [
          {
            path: content,
            depth: 1,
            followSymlinks: true,
            settle: { stabilityMs: 2000, pollMs: 100 },
            kind: "content",
          },
        ],
      });
      await session.ready;
      samples.push(performance.now() - start);
      await session.close();
      expect(session.events).toEqual([]);
    }
    results.whenReady400Packs = {
      note: "in one warm process; the audit's cold-process method would start a new process per sample",
      ready: summarize(samples),
    };
    await dropSandbox(base);
  });

  it.skipIf(!wanted("idleCpu"))(
    "idle CPU: the four mod watchers, saves and the game log list for a minute",
    async () => {
      const base = await root("idle");
      const content = path.join(base, "content");
      for (let index = 0; index < 400; index += 1) {
        await fs.mkdir(path.join(content, String(7000 + index)), { recursive: true });
        await fs.writeFile(path.join(content, String(7000 + index), `mod${index}.pack`), `pack ${index}`);
      }
      const [data, custom, downloads, saves, logs] = ["data", "custom", "downloads", "saves", "logs"].map((name) =>
        path.join(base, name),
      );
      await Promise.all([data, custom, downloads, saves, logs].map((folder) => fs.mkdir(folder, { recursive: true })));
      await fs.writeFile(path.join(logs, "script_log_010126_1200.txt"), "line\n");
      const eventCounts: number[] = [];
      const repeats: Array<{ cpuMsTotal: number; cpuMsPerSecond: Summary; seconds: number }> = [];
      for (let repeat = 0; repeat < IDLE_REPEATS; repeat += 1) {
        const session = await startWatching([
          { path: content, depth: 1, followSymlinks: true, settle: SETTLE, kind: "content" },
          dataRoot(data),
          dataRoot(custom, { depth: 1 }),
          { path: downloads, depth: 1, followSymlinks: true, settle: SETTLE, kind: "downloads" },
          { path: saves, depth: 0, followSymlinks: true, settle: null, kind: "saves" },
          { path: logs, depth: 0, followSymlinks: true, settle: null, kind: "log" },
        ]);
        await sleep(1000);
        const perSecond: number[] = [];
        let last = process.cpuUsage();
        const begin = last;
        for (let second = 0; second < IDLE_SECONDS; second += 1) {
          await sleep(1000);
          const now = process.cpuUsage();
          perSecond.push((now.user - last.user + (now.system - last.system)) / 1000);
          last = now;
        }
        const total = process.cpuUsage(begin);
        repeats.push({
          cpuMsTotal: Math.round((total.user + total.system) / 1000),
          cpuMsPerSecond: summarize(perSecond),
          seconds: IDLE_SECONDS,
        });
        // Polling may report one change for a log that already existed; anything else idle is a bug.
        eventCounts.push(session.events.length);
        expect(session.events.every((event) => event.rootIndex === 5)).toBe(true);
        await stopWatching(session);
      }
      results.idleCpu = {
        note: "process.cpuUsage of the whole test process (includes the test runner's own idle cost)",
        repeats: repeats.map(({ cpuMsTotal, seconds }) => ({ cpuMsTotal, seconds })),
        eventsWhileIdle: eventCounts,
        cpuMsTotalMedian: median(repeats.map((entry) => entry.cpuMsTotal)),
        cpuMsPerSecond: repeats.map((entry) => entry.cpuMsPerSecond),
      };
      await dropSandbox(base);
    },
  );
  it.skipIf(!wanted("tailIdleCpu"))("idle CPU: one open game log tail", async () => {
    const base = await root("tail-idle");
    const file = path.join(base, "script_log_010126_1200.txt");
    await fs.writeFile(file, "line\n".repeat(1000));
    const { GameLogTail } = await import("../src/gameLogTail");
    const { getNativeBinding } = await import("../src/native/loader");
    let appended = 0;
    const tail = new GameLogTail(file, { onAppend: (lines) => (appended += lines.length) });
    expect((await tail.open()).length).toBe(1000);
    await sleep(1000);
    const perSecond: number[] = [];
    let last = process.cpuUsage();
    const begin = last;
    for (let second = 0; second < IDLE_SECONDS; second += 1) {
      await sleep(1000);
      const now = process.cpuUsage();
      perSecond.push((now.user - last.user + (now.system - last.system)) / 1000);
      last = now;
    }
    const total = process.cpuUsage(begin);
    await tail.close();
    expect(appended).toBe(0);
    results.tailIdleCpu = {
      tail: getNativeBinding() ? "rust game_log_tail_start" : "node timer",
      note: "process.cpuUsage of the whole test process (includes the test runner's own idle cost)",
      seconds: IDLE_SECONDS,
      cpuMsTotal: Math.round((total.user + total.system) / 1000),
      cpuMsPerSecond: summarize(perSecond),
    };
    await dropSandbox(base);
  });
});
