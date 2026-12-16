import { watch, type FSWatcher } from "chokidar";
import type * as fs from "node:fs";
import * as nodePath from "node:path";
import { performance } from "node:perf_hooks";

import { getNativeBinding } from "../../src/native/loader";
import {
  CONTENT_FOLDER_FILTERS,
  GAME_LOG_FILTERS,
  MOD_FOLDER_FILTERS,
  SAVES_FILTERS,
  watchFiles,
  type WatchFilesOptions,
  type WatchHandle,
} from "../../src/utility/watchNative";

/**
 * A watcher driver for the behaviour suite. The suite only talks to `WatcherDriver`, so the Rust driver (S11-4) can be
 * added next to `chokidarDriver` and run the same cases.
 */
export type WatchKind = "mods" | "content" | "downloads" | "saves" | "log";

export type WatchRoot = {
  path: string;
  depth: number;
  followSymlinks: boolean;
  /** `awaitWriteFinish`; null means events are delivered unsettled. */
  settle: { stabilityMs: number; pollMs: number } | null;
  kind: WatchKind;
};

export type WatchIgnore = {
  /** Data root only: vanilla pack names (lower or mixed case as the game spells them) that are never mods. */
  vanillaPackNames?: string[];
  dataFolder?: string;
  /** Test only: no ignore function at all, to see what chokidar itself does with links and folders. */
  none?: boolean;
};

export type WatchStart = { roots: WatchRoot[]; ignored?: WatchIgnore };
export type WatchEvent = { kind: "add" | "change" | "unlink"; path: string; atMs: number; rootIndex: number };

export type WatchSession = {
  /** Every event in arrival order. `atMs` is `performance.now()`. */
  events: WatchEvent[];
  errors: unknown[];
  /** Resolves when every root has reported ready. */
  ready: Promise<void>;
  /** How many times each root reported ready (always 1 for a healthy watcher). */
  readyCounts: number[];
  readyAtMs: () => number | undefined;
  close(): Promise<void>;
};

export type WatcherDriver = { name: string; start(start: WatchStart): Promise<WatchSession> };

/** What the chokidar driver does that the Rust one does not: the documented differences, used by the suite. */
export const driverTraits = (name: string) => ({
  /** A root created two or more levels below an existing folder is followed (chokidar 6 misses it). */
  followsDeepGap: name === "rust" || (name === "app" && !!getNativeBinding()),
  /** The polling log watcher reports a `change` for a log that already existed (chokidar). */
  spuriousInitialPollChange: name === "chokidar" || (name === "app" && !getNativeBinding()),
});

/**
 * Ignore rules, copied from the app so the suite sees what the handlers see.
 * - `isIgnoredInModFolder`: src/ipcMainListeners.ts 3390-3391 (runModScan).
 * - `isIgnoredInContentFolder`: src/ipcMainListeners.ts 3392-3395; `isLegacyWorkshopBin` is
 *   src/utility/legacyWorkshopPack.ts 15 (`/_legacy\.bin$/i`, repeated here because that module imports Electron code).
 * - `isVanillaDataPack`: src/ipcMainListeners.ts 3462-3465.
 * - saves: src/gameSaves.ts 92.
 * - game log list: `app/game_logs.rs` (was src/gameLogIpc.ts 129-132 before T2b).
 */
const LEGACY_WORKSHOP_BIN_REGEX = /_legacy\.bin$/i;
const isIgnoredInModFolder = (path: string, stats?: fs.Stats) =>
  /whmm_backups/.test(path) || (!!stats && !stats.isDirectory() && !path.endsWith(".pack"));
const isIgnoredInContentFolder = (path: string, stats?: fs.Stats) =>
  /whmm_backups/.test(path) ||
  (!!stats && !stats.isDirectory() && !path.endsWith(".pack") && !LEGACY_WORKSHOP_BIN_REGEX.test(path));

/** The game's own log names, as the Rust `game_log_is_file_name` command decides them. */
const isGameLogFileName = (name: string) =>
  name === "lua_mod_log.txt" || (name.startsWith("script_log_") && name.endsWith(".txt"));

const ignoreFor = (root: WatchRoot, extra: WatchIgnore | undefined) => {
  if (extra?.none) return () => false;
  switch (root.kind) {
    case "content":
      return isIgnoredInContentFolder;
    case "saves":
      return (path: string, stats?: fs.Stats) => !!stats && !stats.isDirectory() && !path.endsWith(".save");
    case "log":
      return (path: string, stats?: fs.Stats) => {
        if (path === root.path) return false;
        return stats ? stats.isFile() && !isGameLogFileName(nodePath.basename(path)) : false;
      };
    default: {
      const dataFolder = extra?.dataFolder && nodePath.resolve(extra.dataFolder);
      const vanilla = new Set(extra?.vanillaPackNames ?? []);
      const isVanillaDataPack = (path: string) =>
        !!dataFolder && vanilla.has(nodePath.basename(path)) && nodePath.resolve(nodePath.dirname(path)) === dataFolder;
      return (path: string, stats?: fs.Stats) => isIgnoredInModFolder(path, stats) || isVanillaDataPack(path);
    }
  }
};

/**
 * The chokidar options of each watcher, from the app:
 * - content: src/ipcMainListeners.ts 3398-3410 (`depth 1`, `awaitWriteFinish {2000, 100}`, follows links)
 * - downloads: 3442-3447 (`depth 1`, `awaitWriteFinish: true`, follows links)
 * - data: 3467-3474 (`depth 0`, `awaitWriteFinish: true`, `followSymlinks: false`)
 * - custom folders: 3499-3506 (`depth 1`, `awaitWriteFinish: true`, `followSymlinks: false`)
 * - saves: src/gameSaves.ts 89-93 (`depth 0`, no settling, follows links)
 * - game log list: `app/game_logs.rs` `ensure_list_watcher` (was src/gameLogIpc.ts 123-128 before T2b: `depth 0`, `backend: "polling"`, `pollingInterval: 1000`)
 * `awaitWriteFinish: true` is `{stabilityThreshold: 2000, pollInterval: 100}` in chokidar 6 (`DEF_AWF`).
 * All of them set `ignoreInitial: true`; none sets `atomic`, so it is chokidar's default (on, 100 ms, unless polling).
 */
export const chokidarOptionsFor = (root: WatchRoot, ignored?: WatchIgnore) => ({
  depth: root.depth,
  ignoreInitial: true,
  ...(root.followSymlinks ? {} : { followSymlinks: false }),
  ...(root.kind === "log" ? { backend: "polling" as const, pollingInterval: 1000 } : {}),
  ...(root.settle
    ? { awaitWriteFinish: { stabilityThreshold: root.settle.stabilityMs, pollInterval: root.settle.pollMs } }
    : {}),
  ignored: ignoreFor(root, ignored),
});

export const chokidarDriver: WatcherDriver = {
  name: "chokidar",
  async start({ roots, ignored }) {
    const events: WatchEvent[] = [];
    const errors: unknown[] = [];
    const readyCounts = roots.map(() => 0);
    let lastReadyAt: number | undefined;
    const watchers: FSWatcher[] = [];
    const readies = roots.map((root, rootIndex) => {
      const watcher = watch(root.path, chokidarOptionsFor(root, ignored));
      watchers.push(watcher);
      for (const kind of ["add", "change", "unlink"] as const) {
        watcher.on(kind, (path) => events.push({ kind, path, atMs: performance.now(), rootIndex }));
      }
      // Without an error listener chokidar's error event throws, as in the app.
      watcher.on("error", (error) => errors.push(error));
      return new Promise<void>((resolve) =>
        // `on`, not `once`: a second `ready` would show in `readyCounts`.
        watcher.on("ready", () => {
          readyCounts[rootIndex] += 1;
          lastReadyAt = performance.now();
          resolve();
        }),
      );
    });
    const ready = Promise.all(readies).then(() => undefined);
    return {
      events,
      errors,
      ready,
      readyCounts,
      readyAtMs: () => lastReadyAt,
      close: async () => {
        await Promise.all(watchers.map((watcher) => watcher.close()));
      },
    };
  },
};

/**
 * The Rust watcher core (`watch_start`, S11-4a) through the main-process commands. One request per root, because the
 * traversal filters and polling are per command. The same TS `ignored` callbacks as the app run again on every event,
 * with stats-like objects built from the event's `isDirectory`/`isFile`, as the app's handlers will (S11-4b).
 */
const EXTENSIONS: Record<WatchKind, string[]> = {
  mods: [".pack"],
  downloads: [".pack"],
  content: [".pack", "_legacy.bin"],
  saves: [".save"],
  log: [".txt"],
};
let requestSequence = 0;
const toUnits = (text: string) => Array.from(text, (_char, index) => text.charCodeAt(index));
const fromUnits = (units: number[]) => String.fromCharCode(...units);
type RustEventItem = {
  kind: "added" | "changed" | "removed" | "addedDir" | "removedDir";
  pathUnits: number[];
  isDirectory: boolean;
  isFile: boolean;
};

export const rustDriver: WatcherDriver = {
  name: "rust",
  async start({ roots, ignored }) {
    const { createMainCommands, subscribeBackendEvents } = await import("../../src/backend/main");
    const commands = createMainCommands();
    const events: WatchEvent[] = [];
    const errors: unknown[] = [];
    const readyCounts = roots.map(() => 0);
    let lastReadyAt: number | undefined;
    let open = true;
    const requests = roots.map((root, rootIndex) => ({
      root,
      rootIndex,
      requestId: `watch-driver-${(requestSequence += 1)}`,
      ignore: ignoreFor(root, ignored) as (path: string, stats?: fs.Stats) => boolean,
    }));
    const byRequest = new Map(requests.map((request) => [request.requestId, request]));
    const unsubscribe = subscribeBackendEvents((name, payloadJson) => {
      if (!open || !name.startsWith("watch_")) return;
      const payload = JSON.parse(payloadJson) as { requestId: string } & Record<string, unknown>;
      const request = byRequest.get(payload.requestId);
      if (!request) return;
      if (name === "watch_ready") {
        readyCounts[request.rootIndex] += 1;
        lastReadyAt = performance.now();
        readyResolvers[request.rootIndex]();
      } else if (name === "watch_error") {
        errors.push(payload);
      } else if (name === "watch_events") {
        const atMs = performance.now();
        for (const item of payload.events as RustEventItem[]) {
          const kind = (
            { added: "add", changed: "change", removed: "unlink" } as Record<string, WatchEvent["kind"] | undefined>
          )[item.kind];
          if (!kind) continue;
          const path = fromUnits(item.pathUnits);
          const stats = { isDirectory: () => item.isDirectory, isFile: () => item.isFile } as fs.Stats;
          if (request.ignore(path, stats)) continue;
          events.push({ kind, path, atMs, rootIndex: request.rootIndex });
        }
      }
    });
    const readyResolvers: Array<() => void> = [];
    const readies = roots.map((_root, index) => new Promise<void>((resolve) => (readyResolvers[index] = resolve)));
    const tasks = requests.map(({ root, rootIndex, requestId }) => {
      const filtered = !ignored?.none;
      return commands
        .watchStart(
          {
            roots: [
              {
                rootId: String(rootIndex),
                pathUnits: toUnits(root.path),
                depth: root.depth,
                followSymlinks: root.followSymlinks,
                settle: root.settle,
              },
            ],
            atomicMs: root.kind === "log" ? 0 : 100,
            polling: root.kind === "log" ? { intervalMs: 1000 } : null,
            ignoreSubstrings: filtered && root.kind !== "saves" && root.kind !== "log" ? ["whmm_backups"] : [],
            fileExtensions: filtered ? EXTENSIONS[root.kind] : [],
          },
          requestId,
        )
        .catch((error: unknown) => {
          // A cancelled request ends with CANCELLED; anything else is a failure of the watcher.
          if (!String((error as Error)?.message ?? error).includes("CANCELLED")) errors.push(error);
        });
    });
    return {
      events,
      errors,
      ready: Promise.all(readies).then(() => undefined),
      readyCounts,
      readyAtMs: () => lastReadyAt,
      close: async () => {
        if (!open) return;
        const { getMainBackend } = await import("../../src/backend/main");
        for (const { requestId } of requests) getMainBackend().cancel(requestId);
        await Promise.all(tasks);
        open = false;
        unsubscribe();
      },
    };
  },
};

/**
 * The app adapter (`watchFiles`, S11-4b): Rust with the addon, chokidar without. The options are the ones the app
 * passes, so the adapter itself is held to the same contract as the cores.
 */
const FILTERS: Record<WatchKind, WatchFilesOptions["filters"]> = {
  mods: MOD_FOLDER_FILTERS,
  downloads: MOD_FOLDER_FILTERS,
  content: CONTENT_FOLDER_FILTERS,
  saves: SAVES_FILTERS,
  log: GAME_LOG_FILTERS,
};

export const appDriver: WatcherDriver = {
  name: "app",
  async start({ roots, ignored }) {
    const events: WatchEvent[] = [];
    const errors: unknown[] = [];
    const readyCounts = roots.map(() => 0);
    let lastReadyAt: number | undefined;
    const watchers: WatchHandle[] = [];
    const readies = roots.map((root, rootIndex) => {
      const options: WatchFilesOptions = {
        depth: root.depth,
        ignoreInitial: true,
        ...(root.followSymlinks ? {} : { followSymlinks: false }),
        ...(root.kind === "log" ? { backend: "polling" as const, pollingInterval: 1000 } : {}),
        ...(root.settle
          ? { awaitWriteFinish: { stabilityThreshold: root.settle.stabilityMs, pollInterval: root.settle.pollMs } }
          : {}),
        ...(ignored?.none ? {} : { filters: FILTERS[root.kind] }),
      };
      const watcher = watchFiles(root.path, options, ignoreFor(root, ignored));
      watchers.push(watcher);
      for (const kind of ["add", "change", "unlink"] as const) {
        watcher.on(kind, (path) => events.push({ kind, path, atMs: performance.now(), rootIndex }));
      }
      watcher.on("error", (error) => errors.push(error));
      return new Promise<void>((resolve) =>
        watcher.on("ready", () => {
          readyCounts[rootIndex] += 1;
          lastReadyAt = performance.now();
          resolve();
        }),
      );
    });
    return {
      events,
      errors,
      ready: Promise.all(readies).then(() => undefined),
      readyCounts,
      readyAtMs: () => lastReadyAt,
      close: async () => {
        await Promise.all(watchers.map((watcher) => watcher.close()));
      },
    };
  },
};
