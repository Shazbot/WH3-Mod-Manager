import * as fs from "node:fs";
import * as net from "node:net";
import * as os from "node:os";
import * as path from "node:path";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import appData from "../src/appData";
import { setAppStateMirrorForTest } from "../src/appStateMirror";
import { beginGameLaunch } from "../src/appControl/launchOutcome";
import { type AppControlRequest, type AppControlResponse } from "../src/appControl/protocol";
import { startAppControlServer } from "../src/appControl/server";
import { notifyAppControlStateChanged } from "../src/appControl/stateChange";
import { getNativeBinding } from "../src/native/loader";
import { writableAppData } from "./helpers/writableAppData";

import { asWritable } from "./helpers/writableAppData";
// Adapter test: the real Rust server (through the native addon) with a fake Electron. The protocol gates, stop and
// launch waits and transport are replayed in `native/crates/whmm-backend/src/app_control/tests/`.
const electron = vi.hoisted(() => {
  const handlers = new Map<string, (...args: unknown[]) => void>();
  const quitHandlers: Array<(event: { preventDefault: () => void }) => void> = [];
  return {
    handlers,
    quitHandlers,
    module: {
      app: {
        getVersion: () => "test-version",
        isPackaged: false,
        getPath: () => "",
        quit: () => undefined,
        on: (_event: string, handler: (event: { preventDefault: () => void }) => void) => quitHandlers.push(handler),
      },
      ipcMain: { on: (channel: string, handler: (...args: unknown[]) => void) => handlers.set(channel, handler) },
      BrowserWindow: { getAllWindows: () => [] },
    },
  };
});
const endpoint = vi.hoisted(() => `\\\\.\\pipe\\whmm-app-control-test-${process.pid}-${Date.now()}`);

vi.mock("electron", () => electron.module);
vi.mock("../src/appControl/endpoint", async () => {
  const nodeOs = await import("node:os");
  const nodePath = await import("node:path");
  return {
    appControlEndpoint: () =>
      process.platform === "win32"
        ? endpoint
        : nodePath.join(nodeOs.tmpdir(), `whmm-app-control-test-${process.pid}.sock`),
  };
});

const endpointPath = () =>
  process.platform === "win32" ? endpoint : path.join(os.tmpdir(), `whmm-app-control-test-${process.pid}.sock`);

const rendererRequests: AppControlRequest[] = [];
let rendererReply: (request: AppControlRequest) => Omit<AppControlResponse, "v" | "id">;
const afterGameExit = vi.fn(async () => undefined);
const senderListeners = new Map<string, (details?: unknown) => void>();

/** Stands in for the main window: records forwarded requests and answers them like the renderer. */
const fakeWindow = {
  isDestroyed: () => false,
  webContents: {
    id: 1,
    send: (_channel: string, request: AppControlRequest) => {
      rendererRequests.push(request);
      const reply = rendererReply(request);
      setImmediate(() => electron.handlers.get("appControlResponse")!({}, { v: 1, id: request.id, ...reply }));
    },
  },
};

const send = (method: string, params: unknown) =>
  new Promise<AppControlResponse>((resolve, reject) => {
    const socket = net.connect(endpointPath());
    let buffer = "";
    socket.setEncoding("utf8");
    socket.on("connect", () => socket.write(`${JSON.stringify({ v: 1, id: "request", method, params })}\n`));
    socket.on("data", (chunk: string) => {
      buffer += chunk;
      if (!buffer.includes("\n")) return;
      socket.end();
      resolve(JSON.parse(buffer.slice(0, buffer.indexOf("\n"))));
    });
    socket.on("error", reject);
  });

const settle = () => new Promise((resolve) => setTimeout(resolve, 100));
const pushState = async () => {
  notifyAppControlStateChanged();
  await settle();
};
const reportReady = async () => {
  const listen = (event: string, listener: (details?: unknown) => void) => senderListeners.set(event, listener);
  electron.handlers.get("appControlReady")!({ sender: { id: 1, on: listen, once: listen } });
  await settle();
};

describe.skipIf(!getNativeBinding())("app control server adapter", () => {
  beforeAll(async () => {
    startAppControlServer(() => fakeWindow as never, afterGameExit);
    await reportReady();
  });

  beforeEach(async () => {
    rendererRequests.length = 0;
    writableAppData().isAppControlEnabled = true;
    setAppStateMirrorForTest({ isWH3Running: false });
    asWritable(appData).enabledMods = [];
    rendererReply = (request) => {
      const params = request.params as { validateOnly?: boolean };
      // A real launch makes the startGame handler report its outcome.
      if (request.method === "launch" && !params.validateOnly)
        setTimeout(() => beginGameLaunch()({ started: true }), 10);
      return { ok: true, result: { game: "wh3", enabledMods: [] } };
    };
    await pushState();
  });

  afterAll(() => {
    electron.quitHandlers.forEach((handler) => handler({ preventDefault: () => undefined }));
    if (process.platform !== "win32") fs.rmSync(endpointPath(), { force: true });
  });

  it("reports the state the adapter pushed", async () => {
    setAppStateMirrorForTest({ isWH3Running: true });
    asWritable(appData).enabledMods = [{ name: "a.pack" }, { name: "b.pack" }] as never;
    await pushState();
    expect(await send("status", {})).toMatchObject({
      ok: true,
      result: {
        appVersion: "test-version",
        ready: true,
        controlEnabled: true,
        isGameRunning: true,
        enabledModCount: 2,
      },
    });
  });

  it("stays ready through in-page hash changes but not a page reload", async () => {
    senderListeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: true });
    await settle();
    expect(await send("status", {})).toMatchObject({ ok: true, result: { ready: true } });
    senderListeners.get("did-start-navigation")!({ isMainFrame: true, isSameDocument: false });
    await settle();
    expect(await send("status", {})).toMatchObject({ ok: true, result: { ready: false } });
    expect(await send("listMods", {})).toMatchObject({ ok: false, error: { code: "NOT_READY" } });
    await reportReady();
    expect(await send("status", {})).toMatchObject({ ok: true, result: { ready: true } });
  });

  it("answers DISABLED once the control switch is off", async () => {
    writableAppData().isAppControlEnabled = false;
    await pushState();
    expect(await send("listMods", {})).toMatchObject({ ok: false, error: { code: "DISABLED" } });
  });

  it("forwards mod requests to the window and returns its answer under the client's id", async () => {
    const response = await send("listMods", { filter: "x" });
    expect(response).toMatchObject({ ok: true, id: "request", result: { game: "wh3" } });
    expect(rendererRequests).toHaveLength(1);
    expect(rendererRequests[0]).toMatchObject({ method: "listMods", params: { filter: "x" } });
    expect(rendererRequests[0].id).not.toBe("request");
  });

  it("launches through the window and answers with the reported outcome", async () => {
    expect(await send("launch", {})).toMatchObject({ ok: true, result: { started: true, restarted: false } });
    rendererReply = () => ({ ok: true, result: {} });
    // The outcome of a launch the client did not start is ignored; this one reports a failure.
    const failing = send("launch", { timeoutSeconds: 5 });
    await settle();
    beginGameLaunch()({ started: false, message: "boom" });
    expect(await failing).toMatchObject({ ok: false, error: { code: "LAUNCH_FAILED" } });
  });

  it("refuses to launch over a running game unless asked to restart", async () => {
    setAppStateMirrorForTest({ isWH3Running: true });
    await pushState();
    expect(await send("launch", {})).toMatchObject({ ok: false, error: { code: "CONFLICT" } });
    expect(rendererRequests).toHaveLength(0);
  });

  it("reports when there is no game to stop", async () => {
    expect(await send("stopGame", {})).toMatchObject({ ok: true, result: { wasRunning: false } });
  });

  it("ignores an answer nobody is waiting for", () => {
    expect(() => electron.handlers.get("appControlResponse")!({}, { v: 1, id: "nobody", ok: true })).not.toThrow();
    expect(() => electron.handlers.get("appControlResponse")!({}, undefined)).not.toThrow();
  });
});
