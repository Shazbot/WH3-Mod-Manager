import { readFileSync } from "node:fs";
import { describe, expect, it, vi } from "vitest";

import { API_MEMBER_KINDS } from "../src/platform/apiMembers";
import {
  createElectronRequire,
  createTauriApi,
  placeholderIpcEvent,
  unavailableMessage,
} from "../src/platform/tauriApi";
import { runSmoke } from "../src/platform/tauriSmoke";

/** Member names of the preload `api` object: lines `  name:` at two-space indent inside `const api = {` ... `};`. */
const preloadMembers = (): string[] => {
  const lines = readFileSync(new URL("../src/preload.ts", import.meta.url), "utf8").split(/\r?\n/);
  const start = lines.findIndex((line) => line.startsWith("const api = {"));
  const end = lines.findIndex((line, i) => i > start && line === "};");
  const names: string[] = [];
  for (const line of lines.slice(start + 1, end)) {
    const match = /^ {2}([A-Za-z0-9_]+):/.exec(line);
    if (match) names.push(match[1]);
  }
  return names;
};

const makeApi = (extra?: Parameters<typeof createTauriApi>[1]) => {
  const unavailable: string[] = [];
  const warn = vi.fn();
  const subscribe = vi.fn(() => () => {});
  const api = createTauriApi(
    { subscribeBackendEvents: subscribe, onUnavailable: (name, kind) => unavailable.push(`${kind}:${name}`), warn },
    extra,
  );
  return { api: api as unknown as Record<string, (...args: unknown[]) => unknown>, unavailable, warn, subscribe };
};

describe("tauri window.api shim", () => {
  it("lists exactly the members of the Electron preload api", () => {
    expect(Object.keys(API_MEMBER_KINDS).sort()).toEqual(preloadMembers().sort());
  });

  it("installs every member as a function", () => {
    const { api } = makeApi();
    expect(Object.keys(api).sort()).toEqual(Object.keys(API_MEMBER_KINDS).sort());
    for (const value of Object.values(api)) expect(typeof value).toBe("function");
  });

  it("rejects unported invokes with the standard message", async () => {
    const { api, unavailable } = makeApi();
    await expect(api.translate("x")).rejects.toThrow(unavailableMessage("translate"));
    expect(unavailable).toContain("invoke:translate");
    await expect(api.getDataFolder()).rejects.toThrow("getDataFolder is not available in the Tauri build yet");
  });

  it("warns once per unported send", () => {
    const { api, warn } = makeApi();
    api.openPack("x");
    api.openPack("y");
    api.openFolderInExplorer("z");
    expect(warn).toHaveBeenCalledTimes(2);
    expect(warn).toHaveBeenCalledWith("openPack is not available in the Tauri build yet");
  });

  it("registers nothing for on members and returns a no-op unsubscribe for subscribe members", () => {
    const { api, subscribe } = makeApi();
    const callback = vi.fn();
    expect(() => api.setIsDev(callback)).not.toThrow();
    const off = api.onGameLogAppend(callback) as () => void;
    expect(typeof off).toBe("function");
    expect(() => off()).not.toThrow();
    expect(callback).not.toHaveBeenCalled();
    expect(subscribe).not.toHaveBeenCalled();
  });

  it("implements onBackendEvent through the subscription dependency", () => {
    const { api, subscribe } = makeApi();
    const callback = vi.fn();
    api.onBackendEvent(callback);
    expect(subscribe).toHaveBeenCalledWith(callback);
  });

  it("lets ported members override placeholders", () => {
    const rendererMainMounted = vi.fn();
    const { api, warn } = makeApi({ rendererMainMounted });
    api.rendererMainMounted();
    expect(rendererMainMounted).toHaveBeenCalledOnce();
    expect(warn).not.toHaveBeenCalled();
  });

  it("exposes a placeholder for the IpcRendererEvent first argument", () => {
    expect(placeholderIpcEvent).toBeDefined();
    expect(Object.isFrozen(placeholderIpcEvent)).toBe(true);
  });

  it("routes window.require('electron') invokes through the same rejection", async () => {
    const seen: string[] = [];
    const req = createElectronRequire((name) => seen.push(name));
    await expect(req("electron").ipcRenderer.invoke("exportVisualsModel")).rejects.toThrow(
      "exportVisualsModel is not available in the Tauri build yet",
    );
    expect(seen).toEqual(["exportVisualsModel"]);
    expect(() => req("fs")).toThrow();
  });
});

describe("tauri smoke sequence", () => {
  const base = () => ({
    appInfo: vi.fn(async () => ({})),
    ping: vi.fn(async () => null),
    pong: Promise.resolve(),
    report: vi.fn(async () => null),
    unavailableMembers: () => ["invoke:translate"],
    errors: () => [],
    pathname: "/main_window/index.html",
  });

  it("reports success after app_info and the event round trip", async () => {
    const deps = base();
    await runSmoke(deps);
    expect(deps.report).toHaveBeenCalledWith({
      pathname: "/main_window/index.html",
      mounted: true,
      appInfoOk: true,
      pongReceived: true,
      unavailableMembers: ["invoke:translate"],
      errors: [],
    });
  });

  it("reports failures instead of throwing", async () => {
    const deps = { ...base(), appInfo: vi.fn(async () => Promise.reject(new Error("no ipc"))) };
    await runSmoke(deps);
    const report = (deps.report.mock.calls as unknown as [{ appInfoOk: boolean; errors: string[] }][])[0][0];
    expect(report.appInfoOk).toBe(false);
    expect(report.errors[0]).toContain("no ipc");
  });
});
