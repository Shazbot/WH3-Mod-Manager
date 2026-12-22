// Electron main process only. Not reachable from any renderer bundle (.dependency-cruiser.renderer.cjs).
import { app, BrowserWindow, ipcMain } from "electron";
import { createBackendCommands, describeBackend, type Commands } from "./client";
import { createNativeBackend, logToConsole } from "./native";
import type { NativeBackendHandle } from "../native/loader";
import { setCacheHandleBackend } from "./cacheHandles";
import { windows } from "../mainWindows";

const MAX_REQUEST_ID_LENGTH = 200;
/**
 * Renderer allow-list, empty by default: the renderer calls no backend command directly. Main-process code uses
 * `createMainCommands`/`getMainBackend()` and never goes through `handleBackendCommand`. A new renderer use must add
 * the command here with a test.
 */
export const RENDERER_COMMANDS: ReadonlySet<string> = new Set([]);

let backend: NativeBackendHandle | undefined;
let knownNames: Set<string> | undefined;

export type BackendEventListener = (name: string, payloadJson: string) => void;

const eventListeners = new Set<BackendEventListener>();
/** Events main-process code consumes itself (`getCompatData`'s, `runGlobalSearch`'s and `executeDBDuplication`'s progress); they are not sent to windows. */
export const MAIN_ONLY_EVENTS: ReadonlySet<string> = new Set([
  "compat_progress",
  "global_search_progress",
  "global_search_results",
  "db_clone_progress",
  "workshop_staging_copy_progress",
  "workshop_staging_progress",
  "pack_compression_progress",
  "flows_launch_progress",
  "native_patches_skipped",
  "native_patches_attempt",
  "vanilla_pack_index_build_progress",
  "vanilla_db_cache_build_progress",
  "vanilla_pack_files_cache_progress",
  "watch_ready",
  "watch_events",
  "watch_error",
  "asset_host_started",
  "asset_host_line",
  "asset_host_reset",
  "asset_host_pid",
  "asset_host_decision_request",
  "asset_host_decision_cancelled",
  "asset_host_vanilla_cache_request",
  "asset_host_painter_save_path_request",
  "steam_worker_message",
  "steam_worker_protocol_error",
  "steam_download_wait_update",
  "workshop_optimizer_progress",
  "workshop_optimizer_background_status",
  "workshop_optimizer_log",
  "workshop_optimizer_run_report",
  "workshop_visual_check_progress",
  "visual_asset_check_state",
  "mixer_startpos_progress",
  // The versioned AppState delta for the appData mirror (src/appStateMirror.ts).
  "app_state_delta",
  // Rust asking unported TypeScript to do its part of a game switch (src/appStateBridge.ts).
  "app_hook",
]);

/** Main-side subscription to every backend event. Returns the unsubscribe function. */
export const subscribeBackendEvents = (listener: BackendEventListener): (() => void) => {
  eventListeners.add(listener);
  return () => {
    eventListeners.delete(listener);
  };
};

const liveWindow = (window: BrowserWindow | undefined) =>
  window && !window.isDestroyed() && !window.webContents.isDestroyed() ? window : undefined;

/**
 * A legacy window channel Rust sends (`setIsDev`...): the payload is the JSON of the one argument the renderer callback
 * receives. `target` names the window (`all`: every open one); a window that is not open gets nothing.
 */
const sendToWindows = (channel: string, payloadJson: string, target: string) => {
  const targets: Record<string, (BrowserWindow | undefined)[]> = {
    main: [windows.mainWindow],
    viewer: [windows.viewerWindow],
    skills: [windows.skillsWindow],
    tech_trees: [windows.techTreesWindow],
    all: [windows.mainWindow, windows.viewerWindow, windows.skillsWindow, windows.techTreesWindow],
  };
  const payload: unknown = JSON.parse(payloadJson);
  for (const window of targets[target] ?? []) liveWindow(window)?.webContents.send(channel, payload);
  // A tree sent to the skills window brings it to the front.
  if (target === "skills" && channel === "setSkillsData") liveWindow(windows.skillsWindow)?.focus();
};

/**
 * What the Rust event callback calls. A plain event goes to the main-side listeners and, unless it is main-only, to
 * every window unchanged as `backendEvent` (the renderer parses the string). An event with a `target` is a legacy
 * window channel and goes to that window only.
 */
export const forwardBackendEvent = (name: string, payloadJson: string, target?: string | null) => {
  if (target) {
    sendToWindows(name, payloadJson, target);
    return;
  }
  // Close-on-play: the Rust launch asks the app to quit (`EventSink::exit_requested`).
  if (name === "app_exit_requested") {
    app.exit();
    return;
  }
  for (const listener of [...eventListeners]) {
    try {
      listener(name, payloadJson);
    } catch (error) {
      console.error(`Backend event listener failed for ${name}:`, error);
    }
  }
  if (MAIN_ONLY_EVENTS.has(name)) return;
  for (const window of BrowserWindow.getAllWindows()) {
    if (!window.isDestroyed() && !window.webContents.isDestroyed())
      window.webContents.send("backendEvent", name, payloadJson);
  }
};

/** The one backend of this process, created on first use. Throws the clear addon error when it is unavailable. */
export const getMainBackend = (): NativeBackendHandle => {
  if (!backend) {
    backend = createNativeBackend(forwardBackendEvent, logToConsole);
    knownNames = new Set(backend.commandNames());
    setCacheHandleBackend(backend);
  }
  return backend;
};

const invalidArgs = (message: string) => new Error(JSON.stringify({ code: "INVALID_ARGS", message }));

/** Validates the renderer's arguments, then runs the command. Rejects with the `CommandError` JSON as the message. */
export const handleBackendCommand = (
  target: Pick<NativeBackendHandle, "command">,
  names: ReadonlySet<string>,
  name: unknown,
  argsJson: unknown,
  requestId: unknown,
  allowed: ReadonlySet<string> = RENDERER_COMMANDS,
): Promise<string> => {
  if (typeof name !== "string" || !names.has(name) || !allowed.has(name)) {
    return Promise.reject(
      new Error(JSON.stringify({ code: "UNKNOWN_COMMAND", message: `Unknown backend command: ${String(name)}` })),
    );
  }
  if (typeof argsJson !== "string")
    return Promise.reject(invalidArgs("Backend command arguments must be a JSON string"));
  if (requestId !== undefined && requestId !== null) {
    if (typeof requestId !== "string" || requestId.length === 0 || requestId.length > MAX_REQUEST_ID_LENGTH) {
      return Promise.reject(invalidArgs("Backend request id must be a non-empty string of at most 200 characters"));
    }
  }
  return target.command(name, argsJson, requestId ?? null);
};

/** Registers `backendCommand` (invoke) and `backendCancel` (send). The backend itself is created lazily. */
export const registerBackendIpc = () => {
  ipcMain.removeHandler("backendCommand");
  ipcMain.handle("backendCommand", async (_event, name: unknown, argsJson: unknown, requestId: unknown) => {
    const target = getMainBackend();
    return handleBackendCommand(target, knownNames ?? new Set(), name, argsJson, requestId);
  });
  ipcMain.removeAllListeners("backendCancel");
  ipcMain.on("backendCancel", (_event, requestId: unknown) => {
    if (typeof requestId !== "string" || requestId.length > MAX_REQUEST_ID_LENGTH) return;
    try {
      getMainBackend().cancel(requestId);
    } catch {
      // No addon: nothing is running.
    }
  });
};

/** Typed commands for main-process code, over the same backend. */
export const createMainCommands = (): Commands =>
  createBackendCommands(async (name, argsJson, requestId) =>
    getMainBackend().command(name, argsJson, requestId ?? null),
  );

/** `backend: ok (<n> commands)` or the error; for the startup smoke log. */
export const describeMainBackend = (): Promise<string> => describeBackend(createMainCommands());
