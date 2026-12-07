import { watch, type FSWatcher } from "chokidar";
import type * as fs from "node:fs";
import * as nodePath from "node:path";
import { performance } from "node:perf_hooks";

import { isGameLogFileName } from "../../src/utility/logPaths";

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

/**
 * Ignore rules, copied from the app so the suite sees what the handlers see.
 * - `isIgnoredInModFolder`: src/ipcMainListeners.ts 3390-3391 (runModScan).
 * - `isIgnoredInContentFolder`: src/ipcMainListeners.ts 3392-3395; `isLegacyWorkshopBin` is
 *   src/utility/legacyWorkshopPack.ts 15 (`/_legacy\.bin$/i`, repeated here because that module imports Electron code).
 * - `isVanillaDataPack`: src/ipcMainListeners.ts 3462-3465.
 * - saves: src/gameSaves.ts 92.
 * - game log list: src/gameLogIpc.ts 129-132.
 */
const LEGACY_WORKSHOP_BIN_REGEX = /_legacy\.bin$/i;
const isIgnoredInModFolder = (path: string, stats?: fs.Stats) =>
  /whmm_backups/.test(path) || (!!stats && !stats.isDirectory() && !path.endsWith(".pack"));
const isIgnoredInContentFolder = (path: string, stats?: fs.Stats) =>
  /whmm_backups/.test(path) ||
  (!!stats && !stats.isDirectory() && !path.endsWith(".pack") && !LEGACY_WORKSHOP_BIN_REGEX.test(path));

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
 * - game log list: src/gameLogIpc.ts 123-128 (`depth 0`, `backend: "polling"`, `pollingInterval: 1000`)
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
