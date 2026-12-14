import * as path from "node:path";
import { app, ipcMain, type BrowserWindow, type WebContents } from "electron";
import appData from "../appData";
import type { AppControlSetStateArgs } from "../backend/bindings";
import { createMainCommands, getMainBackend, subscribeBackendEvents } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import { gameToProcessName } from "../supportedGames";
import { toUtf16Units } from "../utility/launchIoNative";
import { appControlEndpoint } from "./endpoint";
import { runInAppControlOrder } from "./launchOutcome";
import { setAppControlStateListener } from "./stateChange";
import { APP_CONTROL_INFO_FILE_NAME, type AppControlRequest, type AppControlResponse } from "./protocol";

/**
 * Electron side of the local control pipe for the CLI and MCP (docs/HEADLESS.md, "Control the running app").
 * The Rust `app_control_serve` command owns the pipe or socket, the protocol gates, `status`, the stop and launch
 * waits and the campaign-load timing. This adapter pushes the app state, forwards the mod and launch requests to the
 * main window (which owns the mod list), runs the Workshop cleanup after a stop and writes the log lines.
 */
const SERVE_REQUEST_ID = "app-control-serve";
const SHUTDOWN_WAIT_MS = 1000;

type EventPayload = { requestId?: string | null };

const parse = (payloadJson: string): unknown => {
  try {
    return JSON.parse(payloadJson);
  } catch {
    return undefined;
  }
};

export const startAppControlServer = (
  getMainWindow: () => BrowserWindow | undefined,
  /** Post-exit work a relaunch must wait for (Workshop staging cleanup). */
  afterGameExit: () => Promise<void>,
) => {
  if (!getNativeBinding()) {
    console.log(
      "[appControl] Control pipe unavailable:",
      `The control server needs the WHMM native addon, which is unavailable: ${getNativeUnavailableReason() ?? "unknown reason"}.`,
    );
    return;
  }
  let readyWebContentsId: number | undefined;
  let isShuttingDown = false;
  let shutdownFinished = false;
  const trackedWebContents = new WeakSet<WebContents>();

  const logFailure = (what: string) => (error: unknown) =>
    console.log(`[appControl] ${what} failed:`, error instanceof Error ? error.message : error);

  const isReady = () => {
    const window = getMainWindow();
    return !!window && !window.isDestroyed() && window.webContents.id === readyWebContentsId;
  };

  const snapshot = (): AppControlSetStateArgs => {
    const game = appData.currentGame;
    const gamePath = appData.gamesToGameFolderPaths[game]?.gamePath;
    return {
      appVersion: app.getVersion(),
      ready: isReady(),
      controlEnabled: appData.isAppControlEnabled,
      game,
      processName: gameToProcessName[game],
      gamePathUnits: gamePath ? toUtf16Units(gamePath) : null,
      isGameRunning: appData.isWH3Running,
      enabledModCount: appData.enabledMods.length,
    };
  };

  /** Pushes the whole snapshot, unless it equals the last one pushed. */
  let lastPushed: string | undefined;
  const pushState = () => {
    const state = snapshot();
    const key = JSON.stringify(state);
    if (key === lastPushed) return Promise.resolve();
    lastPushed = key;
    return runInAppControlOrder(() => createMainCommands().appControlSetState(state)).then(
      () => undefined,
      (error) => {
        lastPushed = undefined;
        logFailure("State update")(error);
      },
    );
  };

  ipcMain.on("appControlReady", (event) => {
    readyWebContentsId = event.sender.id;
    void pushState();
    if (trackedWebContents.has(event.sender)) return;
    trackedWebContents.add(event.sender);
    // A reload or crash drops the renderer's handler until it reports ready again.
    const reset = () => {
      if (readyWebContentsId !== event.sender.id) return;
      readyWebContentsId = undefined;
      void pushState();
    };
    // Not did-start-loading: that also fires for in-page hash changes, such as clicking an
    // href="#" link, which keep the handler alive and never report ready again.
    event.sender.on("did-start-navigation", (details) => {
      if (details.isMainFrame && !details.isSameDocument) reset();
    });
    event.sender.on("render-process-gone", reset);
    event.sender.once("destroyed", reset);
  });
  // Every renderer answer goes to Rust unfiltered; it matches them by request id.
  ipcMain.on("appControlResponse", (_event, response: AppControlResponse) => {
    createMainCommands()
      .appControlForwardReply({ response: response ?? null })
      .catch(logFailure("Forwarding the app's answer"));
  });

  subscribeBackendEvents((name, payloadJson) => {
    if (name !== "app_control_forward" && name !== "app_control_after_game_exit" && name !== "app_control_log") return;
    const payload = parse(payloadJson) as (EventPayload & Record<string, unknown>) | undefined;
    if (!payload || payload.requestId !== SERVE_REQUEST_ID) return;
    if (name === "app_control_log") {
      const detail = payload.detail;
      console.log(String(payload.text), ...(detail == null ? [] : [detail]));
    } else if (name === "app_control_forward") {
      const window = getMainWindow();
      // Without a window Rust answers INTERNAL after its own 30 s timeout.
      if (window && !window.isDestroyed())
        window.webContents.send("appControlRequest", payload.request as AppControlRequest);
    } else {
      const exitId = payload.exitId as number;
      afterGameExit()
        .then(
          () => createMainCommands().appControlAfterGameExitReply({ exitId }),
          (error) =>
            createMainCommands().appControlAfterGameExitReply({
              exitId,
              error: error instanceof Error ? error.message : String(error),
            }),
        )
        .catch(logFailure("Reporting the game-exit cleanup"));
    }
  });

  setAppControlStateListener(() => void pushState());

  const infoFile = app.isPackaged
    ? {
        pathUnits: toUtf16Units(path.join(app.getPath("userData"), APP_CONTROL_INFO_FILE_NAME)),
        exePath: process.execPath,
      }
    : undefined;
  // The state must be there before the first request is served.
  const serving = pushState()
    .then(() =>
      createMainCommands().appControlServe(
        { endpoint: appControlEndpoint(), ...(infoFile ? { infoFile } : {}) },
        SERVE_REQUEST_ID,
      ),
    )
    .then(
      () => undefined,
      (error) => {
        // Shutdown cancels the serve; that is not a failure.
        if (!isShuttingDown) logFailure("Control server")(error);
      },
    );
  app.on("will-quit", (event) => {
    if (shutdownFinished) return;
    isShuttingDown = true;
    try {
      getMainBackend().cancel(SERVE_REQUEST_ID);
    } catch (error) {
      console.error("Failed to cancel the control server:", error);
    }
    // Cancelling removes the Unix socket asynchronously; Windows pipes need no cleanup.
    if (process.platform === "win32") return;
    shutdownFinished = true;
    event.preventDefault();
    void Promise.race([serving, new Promise((resolve) => setTimeout(resolve, SHUTDOWN_WAIT_MS))]).finally(() =>
      app.quit(),
    );
  });
};
