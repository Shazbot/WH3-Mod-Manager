import { EventEmitter } from "node:events";
import { describe, expect, it, vi } from "vitest";
import { createScanRuns, createWatcherOwner, type ImportCallback, type ScanRun } from "../src/modScanLifecycle";
import type { SupportedGames } from "../src/supportedGames";

const deferred = <T = void>() => {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};
const flush = async () => {
  for (let i = 0; i < 10; i++) await new Promise((resolve) => setImmediate(resolve));
};

describe("scan runs", () => {
  const setup = () => {
    const state = { game: "wh3" as SupportedGames };
    return { state, runs: createScanRuns(() => state.game) };
  };

  it("lets only the newest run be current and keeps a run's game", async () => {
    const { state, runs } = setup();
    const seen: ScanRun[] = [];
    const gate = deferred();
    const first = runs.run(undefined, async (run) => {
      seen.push(run);
      await gate.promise;
    });
    const second = runs.run(undefined, async (run) => {
      seen.push(run);
    });
    expect(seen[0].isCurrent()).toBe(false);
    expect(seen[1].isCurrent()).toBe(true);
    state.game = "rome2";
    expect(seen[1].isCurrent()).toBe(false);
    expect(seen[1].game).toBe("wh3");
    gate.resolve();
    await Promise.all([first, second]);
  });

  it("makes a superseded caller wait for the newest run, including a chain of three, without hanging", async () => {
    const { runs } = setup();
    const gates = [deferred(), deferred(), deferred()];
    const done: number[] = [];
    const calls = gates.map((gate, index) =>
      runs
        .run(undefined, async () => {
          await gate.promise;
        })
        .then(() => done.push(index)),
    );
    gates[0].resolve();
    gates[1].resolve();
    await flush();
    expect(done).toEqual([]);
    gates[2].resolve();
    await Promise.all(calls);
    expect(done.sort()).toEqual([0, 1, 2]);
  });

  it("waits for a run that starts while a caller is already waiting", async () => {
    const { runs } = setup();
    const gates = [deferred(), deferred(), deferred()];
    const finished: number[] = [];
    const track = (index: number) =>
      runs
        .run(undefined, async () => {
          await gates[index].promise;
        })
        .then(() => finished.push(index));
    const first = track(0);
    const second = track(1);
    gates[0].resolve();
    await flush();
    // The first caller now waits for the second run; a third one starts while it waits.
    const third = track(2);
    gates[1].resolve();
    await flush();
    expect(finished).toEqual([]);
    gates[2].resolve();
    await Promise.all([first, second, third]);
    expect(finished).toHaveLength(3);
  });

  it("resolves when the newest run's body throws", async () => {
    const { runs } = setup();
    vi.spyOn(console, "log").mockImplementation(() => undefined);
    await expect(
      runs.run(undefined, async () => {
        throw new Error("boom");
      }),
    ).resolves.toBeUndefined();
  });

  describe("import callback", () => {
    const callbackOf = () => {
      const calls: string[] = [];
      const callback: ImportCallback = () => {
        calls.push("called");
      };
      return { calls, callback };
    };

    it("is handed to a newer run of the same game and called once", async () => {
      const { runs } = setup();
      const { calls, callback } = callbackOf();
      const gate = deferred();
      const taken: ImportCallback[][] = [];
      const first = runs.run(callback, async () => {
        await gate.promise;
      });
      const second = runs.run(undefined, async (run) => {
        taken.push(run.takeImportCallbacks());
        taken.push(run.takeImportCallbacks());
      });
      gate.resolve();
      await Promise.all([first, second]);
      expect(taken[0]).toEqual([callback]);
      expect(taken[1]).toEqual([]);
      for (const cb of taken[0]) await cb();
      expect(calls).toEqual(["called"]);
    });

    it("is dropped when the game changed", async () => {
      const { state, runs } = setup();
      const { callback } = callbackOf();
      await runs.run(callback, async () => undefined);
      state.game = "rome2";
      let taken: ImportCallback[] = [callback];
      await runs.run(undefined, async (run) => {
        taken = run.takeImportCallbacks();
      });
      state.game = "wh3";
      await runs.run(undefined, async (run) => {
        expect(run.takeImportCallbacks()).toEqual([]);
      });
      expect(taken).toEqual([]);
    });

    it("stays pending when the newer run never takes it, for that game's next run", async () => {
      const { runs } = setup();
      const { callback } = callbackOf();
      vi.spyOn(console, "log").mockImplementation(() => undefined);
      await runs.run(callback, async () => undefined);
      await runs.run(undefined, async () => {
        throw new Error("scan failed before the callback");
      });
      let taken: ImportCallback[] = [];
      await runs.run(undefined, async (run) => {
        taken = run.takeImportCallbacks();
      });
      expect(taken).toEqual([callback]);
    });
  });
});

describe("watcher owner", () => {
  class FakeWatcher extends EventEmitter {
    closeCalls = 0;
    gate?: Promise<void>;
    async close() {
      this.closeCalls++;
      await this.gate;
    }
  }
  const make = () => {
    const state = { matches: true };
    const owner = createWatcherOwner(() => state.matches);
    return { state, owner };
  };

  it("closes a set once, even when asked repeatedly, and one at a time", async () => {
    const { owner } = make();
    const set = owner.create("wh3", "d", "c", []);
    const first = new FakeWatcher();
    const second = new FakeWatcher();
    first.gate = Promise.resolve();
    set.watchers.push(first as never, second as never);
    owner.install(set);
    expect(owner.take()).toBe(set);
    await Promise.all([owner.close(set), owner.close(set)]);
    expect([first.closeCalls, second.closeCalls]).toEqual([1, 1]);
  });

  it("takes the old set out before its slow close ends, so a newer set is never touched", async () => {
    const { owner } = make();
    const old = owner.create("wh3", "d", "c", []);
    const slow = new FakeWatcher();
    const gate = deferred();
    slow.gate = gate.promise;
    old.watchers.push(slow as never);
    owner.install(old);
    const closing = owner.close(owner.take()!);
    const next = owner.create("wh3", "d", "c", []);
    const fresh = new FakeWatcher();
    next.watchers.push(fresh as never);
    owner.install(next);
    gate.resolve();
    await closing;
    expect(fresh.closeCalls).toBe(0);
    expect(owner.isLive(next)).toBe(true);
    expect(owner.isLive(old)).toBe(false);
  });

  it("is live only while the app matches the set", () => {
    const { state, owner } = make();
    const set = owner.create("wh3", "d", "c", []);
    expect(owner.isLive(set)).toBe(false);
    owner.install(set);
    expect(owner.isLive(set)).toBe(true);
    state.matches = false;
    expect(owner.isLive(set)).toBe(false);
  });

  it("closes a stale set that is still installed when another one is installed", async () => {
    const { owner } = make();
    const first = owner.create("wh3", "d", "c", []);
    const watcher = new FakeWatcher();
    first.watchers.push(watcher as never);
    owner.install(first);
    owner.install(owner.create("wh3", "d", "c", []));
    await owner.close(first);
    expect(watcher.closeCalls).toBe(1);
  });

  it("answers ready once every watcher is ready, and false when the set is taken first", async () => {
    const { owner } = make();
    const set = owner.create("wh3", "d", "c", []);
    const a = new FakeWatcher();
    const b = new FakeWatcher();
    owner.install(set);
    const ready = owner.whenReady(set, [a as never, b as never]);
    a.emit("ready");
    let settled = false;
    void ready.then(() => (settled = true));
    await flush();
    expect(settled).toBe(false);
    b.emit("ready");
    await expect(ready).resolves.toBe(true);

    const other = owner.create("wh3", "d", "c", []);
    owner.install(other);
    const neverReady = owner.whenReady(other, [new FakeWatcher() as never]);
    owner.take();
    await expect(neverReady).resolves.toBe(false);
  });
});
