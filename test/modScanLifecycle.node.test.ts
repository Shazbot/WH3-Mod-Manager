import { EventEmitter } from "node:events";
import { describe, expect, it, vi } from "vitest";
import { createWatcherOwner } from "../src/modScanLifecycle";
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
