import { describe, expect, it, vi } from "vitest";

import { toBackendCommandError } from "../src/backend/client";
import { createMainCommands } from "../src/backend/main";
import { getNativeBinding } from "../src/native/loader";
import { Wh3AssetHostClient } from "../src/wh3AssetHostClient";

vi.mock("electron", () => ({
  BrowserWindow: { getAllWindows: () => [] },
  ipcMain: { removeHandler: () => undefined, handle: () => undefined },
}));

const toUnits = (text: string) => Array.from({ length: text.length }, (_, index) => text.charCodeAt(index));

// The real addon, on Windows only. It never starts the real host: the path does not exist.
describe.skipIf(process.platform !== "win32" || !getNativeBinding())("asset_host_serve_start (real addon)", () => {
  const missingHost = "C:\\whmm-s15-test-nonexistent\\WH3AssetHost.exe";

  it("rejects a host that cannot start like the Node client and leaves no session behind", async () => {
    const commands = createMainCommands();
    const failure = await commands
      .assetHostServeStart(
        {
          executableUnits: toUnits(missingHost),
          pipeName: "wh3mm-s15-smoke",
          parentPid: process.pid,
          connectTimeoutMs: 1000,
          connectRetryDelayMs: 10,
        },
        "s15-smoke-1",
      )
      .catch((error: unknown) => toBackendCommandError(error));
    expect(failure).toMatchObject({ code: "ProcessError", message: "WH3AssetHost failed to start or run." });

    const nodeFailure = await new Wh3AssetHostClient({
      executablePath: missingHost,
      connectTimeoutMs: 1000,
      connectRetryDelayMs: 10,
    })
      .start()
      .catch((error: unknown) => error);
    expect(nodeFailure).toMatchObject({ code: "ProcessError", message: "WH3AssetHost failed to start or run." });

    const request = await commands
      .assetHostServeRequest({ sessionId: "s15-smoke-1", command: "hello", fieldsJson: "{}", timeoutMs: 1000 })
      .catch((error: unknown) => toBackendCommandError(error));
    expect(request).toMatchObject({ code: "NotConnected", message: "WH3AssetHost is not connected." });
  });
});
