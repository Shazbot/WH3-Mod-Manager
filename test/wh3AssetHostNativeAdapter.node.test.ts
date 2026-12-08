import { describe, expect, it } from "vitest";
import { createBackendOrdinal } from "../src/assetHostOrdinal";
import { registerLazyMainIpcDelegates } from "../src/lazyMainIpc";

describe("native WH3AssetHost adapter startup", () => {
  it("waits for lazy setup before dispatching calls and never invokes the replaced handler", async () => {
    const handlers = new Map<string, (event: unknown, ...args: unknown[]) => unknown>();
    const ipcMain = {
      removeHandler: (channel: string) => { handlers.delete(channel); },
      handle: (channel: string, handler: (event: unknown, ...args: any[]) => unknown) => { handlers.set(channel, handler); },
    };
    let release!: (value: { invoke: (channel: string, ...args: unknown[]) => string }) => void;
    const ready = new Promise<{ invoke: (channel: string, ...args: unknown[]) => string }>((resolve) => { release = resolve; });
    handlers.set("startWh3AssetHost", () => "node fallback");
    registerLazyMainIpcDelegates(ipcMain, ["startWh3AssetHost"], ready, (adapter, channel, _event, ...args) => adapter.invoke(channel, ...args));

    let settled = false;
    const pending = Promise.resolve(handlers.get("startWh3AssetHost")?.({}, "request")).then((result) => { settled = true; return result; });
    await Promise.resolve();
    expect(settled).toBe(false);
    release({ invoke: (channel, ...args) => `${channel}:${args.join(",")}` });
    await expect(pending).resolves.toBe("startWh3AssetHost:request");
  });

  it("restarts command ordinals for a replacement backend instance", () => {
    let backend = {};
    const next = createBackendOrdinal(() => backend);
    expect(next()).toBe(1);
    expect(next()).toBe(2);
    backend = {};
    expect(next()).toBe(1);
  });
});
