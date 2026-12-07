// Main-process file watching. With the native addon this is the Rust `watch_start` command (one request per call, one
// root per path); with `WHMM_NATIVE=off` it is chokidar with the same options. The handle has the surface WHMM uses
// of chokidar's `FSWatcher`: `on`/`once` for add, change, unlink, ready and error, and `close()`.
// See docs/NATIVE.md "S11-4b".
import { EventEmitter } from "node:events";
import type * as fs from "node:fs";
import * as nodePath from "node:path";
import { watch } from "chokidar";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../backend/main";
import { getNativeBinding } from "../native/loader";

export type WatchFilters = {
  /** Paths containing one of these (case-sensitive) are never tracked or entered. */
  ignoreSubstrings?: string[];
  /** A file must end with one of these (case-insensitive); empty means every file. */
  fileExtensions?: string[];
};

/** The traversal filters of the app's ignore rules; the `ignored` callback still runs on every event. */
export const MOD_FOLDER_FILTERS: WatchFilters = { ignoreSubstrings: ["whmm_backups"], fileExtensions: [".pack"] };
export const CONTENT_FOLDER_FILTERS: WatchFilters = {
  ignoreSubstrings: ["whmm_backups"],
  fileExtensions: [".pack", "_legacy.bin"],
};
export const SAVES_FILTERS: WatchFilters = { fileExtensions: [".save"] };
export const GAME_LOG_FILTERS: WatchFilters = { fileExtensions: [".txt"] };

export type WatchFilesOptions = {
  depth?: number;
  followSymlinks?: boolean;
  /** `true` is `{ stabilityThreshold: 2000, pollInterval: 100 }`. */
  awaitWriteFinish?: boolean | { stabilityThreshold: number; pollInterval: number };
  /** Hold a removal this many ms (`true` is 100) to see if the path comes back; ignored when polling. */
  atomic?: boolean | number;
  backend?: "polling";
  pollingInterval?: number;
  ignoreInitial?: boolean;
  /** Native traversal filters; chokidar does not see them. */
  filters?: WatchFilters;
};

export type WatchIgnore = (path: string, stats?: fs.Stats) => boolean;

export interface WatchHandle {
  on(event: "add" | "change" | "unlink", listener: (path: string) => unknown): WatchHandle;
  on(event: "error", listener: (error: unknown) => void): WatchHandle;
  on(event: "ready", listener: () => void): WatchHandle;
  once(event: "ready", listener: () => void): WatchHandle;
  close(): Promise<void>;
}

const DEFAULT_SETTLE = { stabilityThreshold: 2000, pollInterval: 100 };
/** chokidar's default is unlimited; the command takes a u32. */
const UNLIMITED_DEPTH = 0xffffffff;
const CANCEL_RETRY_MS = 25;
const CANCEL_RETRIES = 80;

let requestSequence = 0;

const toUnits = (text: string) => Array.from(text, (_char, index) => text.charCodeAt(index));
const fromUnits = (units: number[]) => {
  let text = "";
  for (let start = 0; start < units.length; start += 8192)
    text += String.fromCharCode(...units.slice(start, start + 8192));
  return text;
};

type RustEventItem = {
  kind: "added" | "changed" | "removed" | "addedDir" | "removedDir";
  pathUnits: number[];
  isDirectory: boolean;
  isFile: boolean;
  isSymlink: boolean;
  size: number;
  mtimeMs: number;
};

const EVENT_NAMES = { added: "add", changed: "change", removed: "unlink" } as const;

const toError = (message: string, code?: string) => Object.assign(new Error(message), code ? { code } : {});

/**
 * Cancels the requests and waits for their commands to end. A cancel only finds a request that has been registered,
 * so it is repeated until the commands have ended (or about 2 s have passed).
 */
export const cancelUntilSettled = async (requestIds: string[], commands: Promise<unknown>): Promise<void> => {
  let settled = false;
  const done = commands.then(() => {
    settled = true;
  });
  for (let attempt = 0; attempt < CANCEL_RETRIES && !settled; attempt += 1) {
    for (const requestId of requestIds) {
      try {
        getMainBackend().cancel(requestId);
      } catch {
        // No addon: nothing runs.
      }
    }
    await Promise.race([done, new Promise((resolve) => setTimeout(resolve, CANCEL_RETRY_MS))]);
  }
};

class NativeWatcher extends EventEmitter implements WatchHandle {
  private readonly requestIds: string[] = [];
  private readonly readyRoots = new Set<string>();
  private readonly tasks: Promise<void>[] = [];
  private unsubscribe: (() => void) | undefined;
  private closed = false;
  private closing: Promise<void> | undefined;
  private readySent = false;
  private readonly rootCount: number;

  constructor(
    paths: string[],
    options: WatchFilesOptions,
    private readonly ignored: WatchIgnore | undefined,
  ) {
    super();
    const polling = options.backend === "polling";
    const settle = options.awaitWriteFinish
      ? options.awaitWriteFinish === true
        ? DEFAULT_SETTLE
        : options.awaitWriteFinish
      : undefined;
    const atomicMs = polling
      ? 0
      : options.atomic === false
        ? 0
        : typeof options.atomic === "number"
          ? options.atomic
          : 100;
    const filters = options.filters ?? {};
    const requestId = `watch-${(requestSequence += 1)}`;
    this.requestIds.push(requestId);
    const roots = paths.map((path, index) => ({
      rootId: String(index),
      pathUnits: toUnits(nodePath.resolve(path)),
      depth: options.depth ?? UNLIMITED_DEPTH,
      followSymlinks: options.followSymlinks ?? true,
      settle: settle ? { stabilityMs: settle.stabilityThreshold, pollMs: settle.pollInterval } : null,
    }));
    this.rootCount = roots.length;
    // Subscribe before the command starts, so no event of the request is missed.
    this.unsubscribe = subscribeBackendEvents((name, payloadJson) => this.onBackendEvent(requestId, name, payloadJson));
    const task = createMainCommands()
      .watchStart(
        {
          roots,
          atomicMs,
          polling: polling ? { intervalMs: options.pollingInterval ?? 100 } : null,
          ignoreSubstrings: filters.ignoreSubstrings ?? [],
          fileExtensions: filters.fileExtensions ?? [],
        },
        requestId,
      )
      .then(
        () => undefined,
        (error: unknown) => {
          if (this.closed || String((error as Error)?.message ?? error).includes("CANCELLED")) return;
          // A watch that could not start is an error, then ready, so nobody waits for it forever.
          this.emitIfOpen("error", toError(String((error as Error)?.message ?? error)));
          this.sendReady();
        },
      );
    this.tasks.push(task);
    if (roots.length === 0) queueMicrotask(() => this.sendReady());
  }

  private emitIfOpen(event: string, ...args: unknown[]) {
    if (!this.closed) this.emit(event, ...args);
  }

  private sendReady() {
    if (this.readySent || this.closed) return;
    this.readySent = true;
    this.emit("ready");
  }

  private onBackendEvent(requestId: string, name: string, payloadJson: string) {
    if (this.closed || !name.startsWith("watch_")) return;
    let payload: { requestId?: string; rootId?: string } & Record<string, unknown>;
    try {
      payload = JSON.parse(payloadJson);
    } catch {
      return;
    }
    if (payload.requestId !== requestId) return;
    if (name === "watch_ready") {
      this.readyRoots.add(String(payload.rootId));
      if (this.readyRoots.size >= this.rootCount) this.sendReady();
    } else if (name === "watch_error") {
      this.emitIfOpen("error", toError(String(payload.message ?? "watch error"), String(payload.code ?? "")));
    } else if (name === "watch_events") {
      for (const item of payload.events as RustEventItem[]) {
        const kind = EVENT_NAMES[item.kind as keyof typeof EVENT_NAMES];
        // WHMM listens to no directory events.
        if (!kind) continue;
        const path = fromUnits(item.pathUnits);
        if (this.ignored) {
          const stats = {
            isDirectory: () => item.isDirectory,
            isFile: () => item.isFile,
            isSymbolicLink: () => item.isSymlink,
            size: item.size,
            mtimeMs: item.mtimeMs,
          } as unknown as fs.Stats;
          let skip: boolean;
          try {
            skip = this.ignored(path, stats);
          } catch (error) {
            this.emitIfOpen("error", error);
            continue;
          }
          if (skip) continue;
        }
        // A listener may have closed the watcher.
        if (this.closed) return;
        this.emit(kind, path);
      }
    }
  }

  close(): Promise<void> {
    this.closing ??= (async () => {
      this.closed = true;
      this.unsubscribe?.();
      this.unsubscribe = undefined;
      this.removeAllListeners();
      await cancelUntilSettled(this.requestIds, Promise.all(this.tasks));
    })();
    return this.closing;
  }
}

/**
 * Watches `paths` like chokidar did. `ignored` is chokidar's callback: it is applied to every event of the native
 * watcher (with a stats-like object) and passed to chokidar as is when the addon is off.
 */
export const watchFiles = (
  paths: string | string[],
  options: WatchFilesOptions = {},
  ignored?: WatchIgnore,
): WatchHandle => {
  const list = Array.isArray(paths) ? paths : [paths];
  if (!getNativeBinding()) {
    const { filters: _filters, ...chokidarOptions } = options;
    return watch(list, { ...chokidarOptions, ...(ignored ? { ignored } : {}) }) as unknown as WatchHandle;
  }
  return new NativeWatcher(list, options, ignored);
};
