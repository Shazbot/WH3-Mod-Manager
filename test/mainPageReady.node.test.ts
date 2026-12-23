import { describe, expect, it, vi } from "vitest";
import { reportMainPageReady } from "../src/appControl/mainPageReady";

const fakeStore = (hasConfigBeenRead: boolean) => {
  let state = { app: { hasConfigBeenRead } };
  const listeners = new Set<() => void>();
  return {
    getState: () => state,
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    set: (read: boolean) => {
      state = { app: { hasConfigBeenRead: read } };
      for (const listener of [...listeners]) listener();
    },
    listeners,
  };
};

describe("main page ready", () => {
  it("is reported once, when the config is read, with no mod list or game folder", () => {
    const store = fakeStore(false);
    const report = vi.fn();
    reportMainPageReady(store, report);
    store.set(false);
    expect(report).not.toHaveBeenCalled();
    store.set(true);
    store.set(true);
    expect(report).toHaveBeenCalledOnce();
    expect(store.listeners.size).toBe(0);
  });

  it("is reported at once when the config was read before", () => {
    const report = vi.fn();
    reportMainPageReady(fakeStore(true), report);
    expect(report).toHaveBeenCalledOnce();
  });
});
