import type { WatchHandle } from "./utility/watchNative";
import type { SupportedGames } from "./supportedGames";

/**
 * Main-only: the part of a mod scan that is still TypeScript's, and who owns the folder watchers. No Electron imports.
 * Which scan may publish, and the first-run import callback, are Rust's (`native/crates/whmm-backend/src/app/scan.rs`).
 */

export interface ScanTailRun {
  readonly id: number;
  /** The game the run started with; everything it does after its first await uses this one. */
  readonly game: SupportedGames;
  /** True while no newer scan has started and the current game is still the run's game. */
  isCurrent(): boolean;
}

export interface WatcherSet {
  readonly game: SupportedGames;
  readonly dataFolder: string;
  readonly contentFolder: string;
  readonly customFolders: readonly string[];
  readonly watchers: WatchHandle[];
  /** Resolves when the set is taken out of the owner. */
  readonly retired: Promise<void>;
  closing?: Promise<void>;
}

/** Holds the one live watcher set. `matches` tells whether the app still is on the set's game and folders. */
export const createWatcherOwner = (matches: (set: WatcherSet) => boolean) => {
  let active: WatcherSet | undefined;
  const retire = new WeakMap<WatcherSet, () => void>();
  const close = (set: WatcherSet): Promise<void> => {
    set.closing ??= (async () => {
      for (const watcher of set.watchers) {
        try {
          await watcher.close();
        } catch (error) {
          console.log("watcher close failed:", error);
        }
      }
    })();
    return set.closing;
  };
  const take = (): WatcherSet | undefined => {
    const set = active;
    active = undefined;
    if (set) retire.get(set)?.();
    return set;
  };
  return {
    create(
      game: SupportedGames,
      dataFolder: string,
      contentFolder: string,
      customFolders: readonly string[],
    ): WatcherSet {
      let resolveRetired!: () => void;
      const retired = new Promise<void>((resolve) => (resolveRetired = resolve));
      const set: WatcherSet = { game, dataFolder, contentFolder, customFolders, watchers: [], retired };
      retire.set(set, resolveRetired);
      return set;
    },
    /** Removes the live set from the owner at once; the caller closes it. */
    take,
    close,
    /** Makes `set` the live set. Another live set would be a bug, so it is closed rather than leaked. */
    install(set: WatcherSet) {
      const stale = take();
      if (stale) void close(stale);
      active = set;
    },
    /** True while the set is the live one and the app is still on its game and folders. */
    isLive: (set: WatcherSet) => active === set && matches(set),
    /** Resolves true once every watcher emitted `ready`, false if the set is taken first. Add it where the watchers are created. */
    whenReady(set: WatcherSet, watchers: WatchHandle[]): Promise<boolean> {
      const ready = Promise.all(
        watchers.map((watcher) => new Promise<void>((resolve) => watcher.once("ready", resolve))),
      );
      return Promise.race([ready.then(() => active === set), set.retired.then(() => false)]);
    },
  };
};
