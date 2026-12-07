import type { WatchHandle } from "./utility/watchNative";
import type { SupportedGames } from "./supportedGames";

/** Main-only: which mod scan may publish, and who owns the folder watchers. No Electron imports. */

export type ImportCallback = () => void | Promise<void>;

export interface ScanRun {
  readonly id: number;
  /** The game the run started with; everything it does after its first await uses this one. */
  readonly game: SupportedGames;
  /** True while no newer run has started and the current game is still the run's game. */
  isCurrent(): boolean;
  /** The pending import callbacks of this run's game, each handed out once. */
  takeImportCallbacks(): ImportCallback[];
}

/**
 * Numbers the runs, so only the newest one publishes, and makes every caller wait for the newest one.
 * A run's body never waits for another run, so the only waits are callers waiting for runs that started
 * no earlier than their own.
 */
export const createScanRuns = (getCurrentGame: () => SupportedGames) => {
  let generation = 0;
  let newest: Promise<void> = Promise.resolve();
  let pending: { game: SupportedGames; callback: ImportCallback }[] = [];
  return {
    async run(callback: ImportCallback | undefined, body: (run: ScanRun) => Promise<void>): Promise<void> {
      const id = ++generation;
      const game = getCurrentGame();
      // A callback belongs to its game; it is never run for another one.
      pending = pending.filter((entry) => entry.game === game);
      if (callback) pending.push({ game, callback });
      const run: ScanRun = {
        id,
        game,
        isCurrent: () => generation === id && getCurrentGame() === game,
        takeImportCallbacks: () => {
          const taken = pending.filter((entry) => entry.game === game);
          pending = pending.filter((entry) => entry.game !== game);
          return taken.map((entry) => entry.callback);
        },
      };
      const own = body(run).catch((error) => console.log(error));
      newest = own;
      let waited = own;
      await own;
      // Runs that started meanwhile, including ones that start while waiting.
      while (newest !== waited) {
        waited = newest;
        await waited;
      }
    },
  };
};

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
