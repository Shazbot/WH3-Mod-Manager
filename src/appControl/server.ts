import { app, ipcMain, type BrowserWindow } from "electron";
import { createMainCommands, getMainBackend } from "../backend/main";
import { getNativeBinding, getNativeUnavailableReason } from "../native/loader";
import type { AppControlResponse } from "./protocol";

/**
 * Electron glue of the local control pipe for the CLI and MCP (docs/HEADLESS.md, "Control the running app"). The Rust
 * host (`app_control/`) owns everything else: the endpoint, the snapshot (built from its app state), the ready flag,
 * the requests to the main window (`appControlRequest`), the log lines and the post-exit hook. This adapter starts the
 * serve command, cancels it on quit, and passes the renderer's two messages and the page's reset events to Rust.
 */
const SERVE_REQUEST_ID = "app-control-serve";
const SHUTDOWN_WAIT_MS = 1000;

const logFailure = (what: string) => (error: unknown) =>
  console.log(`[appControl] ${what} failed:`, error instanceof Error ? error.message : error);

export const startAppControlServer = (getMainWindow: () => BrowserWindow | undefined) => {
  if (!getNativeBinding()) {
    console.log(
      "[appControl] Control pipe unavailable:",
      `The control server needs the WHMM native addon, which is unavailable: ${getNativeUnavailableReason() ?? "unknown reason"}.`,
    );
    return;
  }
  let isShuttingDown = false;
  let shutdownFinished = false;
  const trackedWebContents = new WeakSet<object>();

  const setNotReady = (source: number) =>
    void createMainCommands().appControlNotReady({ source }).catch(logFailure("Resetting the ready flag"));

  ipcMain.on("appControlReady", (event) => {
    const sender = event.sender;
    // Only the main window's page counts; a report from any other page leaves the app not ready.
    const window = getMainWindow();
    if (!window || window.isDestroyed() || window.webContents.id !== sender.id) {
      setNotReady(sender.id);
      return;
    }
    createMainCommands().appControlReady({ source: sender.id }).catch(logFailure("Reporting ready"));
    if (trackedWebContents.has(sender)) return;
    trackedWebContents.add(sender);
    // A reload or crash drops the renderer's handler until it reports ready again.
    const reset = () => setNotReady(sender.id);
    // Not did-start-loading: that also fires for in-page hash changes, such as clicking an
    // href="#" link, which keep the handler alive and never report ready again.
    sender.on("did-start-navigation", (details) => {
      if (details.isMainFrame && !details.isSameDocument) reset();
    });
    sender.on("render-process-gone", reset);
    sender.once("destroyed", reset);
  });
  // Every renderer answer goes to Rust unfiltered; it matches them by request id.
  ipcMain.on("appControlResponse", (_event, response: AppControlResponse) => {
    createMainCommands()
      .appControlForwardReply({ response: response ?? null })
      .catch(logFailure("Forwarding the app's answer"));
  });

  const serving = createMainCommands()
    .appControlServe({ packaged: app.isPackaged }, SERVE_REQUEST_ID)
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
