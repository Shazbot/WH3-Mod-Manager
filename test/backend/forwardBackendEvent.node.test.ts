import { beforeEach, describe, expect, it, vi } from "vitest";

const sent: { window: string; channel: string; args: unknown[] }[] = [];
const makeWindow = (name: string, destroyed = false) => ({
  isDestroyed: () => destroyed,
  webContents: {
    isDestroyed: () => false,
    send: (channel: string, ...args: unknown[]) => sent.push({ window: name, channel, args }),
  },
});
const open = [makeWindow("main"), makeWindow("viewer")];
vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => open },
  ipcMain: {
    removeHandler: () => undefined,
    handle: () => undefined,
    removeAllListeners: () => undefined,
    on: () => undefined,
  },
}));

import { windows } from "../../src/mainWindows";
import { forwardBackendEvent, subscribeBackendEvents } from "../../src/backend/main";

beforeEach(() => {
  sent.length = 0;
  windows.mainWindow = open[0] as never;
  windows.viewerWindow = open[1] as never;
  windows.skillsWindow = undefined;
  windows.techTreesWindow = makeWindow("tech", true) as never;
});

describe("forwardBackendEvent", () => {
  it("sends a targeted channel only to that window, as the parsed argument", () => {
    forwardBackendEvent("setIsAdmin", "true", "main");
    forwardBackendEvent("setStartArgs", '["-nogpu"]', "viewer");
    expect(sent).toEqual([
      { window: "main", channel: "setIsAdmin", args: [true] },
      { window: "viewer", channel: "setStartArgs", args: [["-nogpu"]] },
    ]);
  });

  it("sends target 'all' to every open window and skips missing or destroyed ones", () => {
    forwardBackendEvent("setCurrentLanguage", '"de"', "all");
    expect(sent.map((item) => item.window)).toEqual(["main", "viewer"]);
    sent.length = 0;
    forwardBackendEvent("setCurrentLanguage", '"de"', "skills");
    forwardBackendEvent("setCurrentLanguage", '"de"', "tech_trees");
    expect(sent).toEqual([]);
  });

  it("does not show targeted channels to the main-side listeners", () => {
    const listener = vi.fn();
    const off = subscribeBackendEvents(listener);
    forwardBackendEvent("setIsDev", "false", "main");
    expect(listener).not.toHaveBeenCalled();
    off();
  });

  it("keeps the plain event behaviour: listeners first, main-only events stay home, others reach every window", () => {
    const listener = vi.fn();
    const off = subscribeBackendEvents(listener);
    forwardBackendEvent("app_state_delta", '{"version":2,"changes":{}}');
    expect(listener).toHaveBeenCalledWith("app_state_delta", '{"version":2,"changes":{}}');
    expect(sent).toEqual([]);
    forwardBackendEvent("dev_tick", '{"n":1}');
    expect(sent.map((item) => [item.window, item.channel, item.args])).toEqual([
      ["main", "backendEvent", ["dev_tick", '{"n":1}']],
      ["viewer", "backendEvent", ["dev_tick", '{"n":1}']],
    ]);
    off();
  });
});
