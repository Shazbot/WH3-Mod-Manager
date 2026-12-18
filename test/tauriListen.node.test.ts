import { describe, expect, it, vi } from "vitest";

const windowListen = vi.fn(async () => () => {});
const globalListen = vi.fn(async () => () => {});

vi.mock("@tauri-apps/api/webviewWindow", () => ({ getCurrentWebviewWindow: () => ({ listen: windowListen }) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: globalListen }));

import { listenInThisWindow } from "../src/platform/tauriListen";

describe("listenInThisWindow", () => {
  it("registers on the current webview window, never the global listener", async () => {
    const handler = () => {};
    await listenInThisWindow("setGlobalSearchResults", handler);
    expect(windowListen).toHaveBeenCalledWith("setGlobalSearchResults", handler);
    expect(globalListen).not.toHaveBeenCalled();
  });
});
