/**
 * Tauri entry shim. Every Tauri renderer entry (`entries/*.ts`) imports this module FIRST, so `window.api` exists
 * before the renderer code runs (ES imports execute in order). It installs:
 * - `window.api` (`tauriApi.ts`): the Electron preload type, with every unported member a placeholder;
 * - `window.require("electron")` for `visuals/modelPreviewApi.ts` (invokes reject like the placeholders);
 * - the smoke hook (`WHMM_TAURI_SMOKE`), driven by the main window's `rendererMainMounted` call.
 * It never runs in the Electron build.
 */
import { listen } from "@tauri-apps/api/event";
import { commands } from "./tauriBindings";
import { createElectronRequire, createTauriApi } from "./tauriApi";
import { runSmoke } from "./tauriSmoke";

type BackendMessage = { name: string; payload: unknown };
type Listener = (name: string, payloadJson: string) => void;

const listeners = new Set<Listener>();
const unavailable = new Set<string>();
const errors: string[] = [];

// One Tauri listener feeds every `onBackendEvent` subscriber (and the smoke check).
void listen<BackendMessage>("backend_event", (event) => {
  const { name, payload } = event.payload;
  const json = JSON.stringify(payload);
  for (const listener of [...listeners]) listener(name, json);
}).catch((error) => errors.push(`listen backend_event: ${String(error)}`));

const subscribeBackendEvents = (callback: Listener): (() => void) => {
  listeners.add(callback);
  return () => {
    listeners.delete(callback);
  };
};

// Tauri registers a listener asynchronously. `pendingListens` lets `sendApiExists` wait for all of them.
const pendingListens = new Set<Promise<unknown>>();
const handshakeEvents: string[] = [];
const HANDSHAKE_CHANNELS = new Set(["setIsDev", "setStartArgs", "setIsAdmin", "setCanCreateSymbolicLinks"]);

const listenChannel = (channel: string, callback: (payload: unknown) => void): (() => void) => {
  const registration = listen<unknown>(channel, (event) => {
    if (HANDSHAKE_CHANNELS.has(channel)) handshakeEvents.push(channel);
    callback(event.payload);
  });
  pendingListens.add(registration);
  registration
    .catch((error) => errors.push(`listen ${channel}: ${String(error)}`))
    .finally(() => pendingListens.delete(registration));
  return () => {
    void registration.then((off) => off()).catch(() => {});
  };
};

/** Settles when no registration is pending, including ones made while waiting. */
const listenersReady = async (): Promise<void> => {
  while (pendingListens.size > 0) await Promise.allSettled([...pendingListens]);
};

const onUnavailable = (name: string, kind: string) => unavailable.add(`${kind}:${name}`);

const smokeInfo = commands.appInfo().catch(() => undefined);
let smokeStarted = false;
const startSmoke = async () => {
  const info = await smokeInfo;
  if (smokeStarted || !info?.smoke || !window.location.pathname.includes("/main_window")) return;
  smokeStarted = true;
  const pong = new Promise<void>((resolve) => {
    const off = subscribeBackendEvents((name) => {
      if (name === "smoke_pong") {
        off();
        resolve();
      }
    });
  });
  await runSmoke({
    appInfo: () => commands.appInfo(),
    ping: () => commands.smokePing(),
    pong,
    report: (report) => commands.smokeReport(report),
    unavailableMembers: () => [...unavailable].sort(),
    errors: () => errors.slice(0, 20),
    handshakeEvents: () => [...handshakeEvents],
    pathname: window.location.pathname,
    settle: () => new Promise((resolve) => setTimeout(resolve, 1500)),
  });
};

/** Uncaught renderer errors also go to the app log file (main.log), where electron-log's renderer errors would be. */
const logRendererError = (message: string) => {
  errors.push(message);
  commands.rendererLog("error", message).catch(() => {});
};

window.addEventListener("error", (e) => logRendererError(`error: ${e.message} (${e.filename}:${e.lineno})`));
window.addEventListener("unhandledrejection", (e) => {
  const message = e.reason instanceof Error ? e.reason.message : String(e.reason);
  // The "not available" rejections are expected (and listed separately).
  if (!message.includes("is not available in the Tauri build yet")) logRendererError(`unhandledrejection: ${message}`);
});

// Asset URLs (`assetUrl` in `assetUrls.ts`) point at the `whmm` protocol the Tauri shell registers; WebView2 reaches it here.
(globalThis as { __WHMM_ASSET_BASE__?: string }).__WHMM_ASSET_BASE__ = "http://whmm.localhost";

window.api = createTauriApi(
  {
    subscribeBackendEvents,
    onUnavailable,
    listenChannel,
    listenersReady,
    commands,
    onError: (message) => errors.push(message),
  },
  {
    rendererMainMounted: () => {
      commands.appRendererMainMounted().catch((error) => errors.push(`rendererMainMounted: ${String(error)}`));
      void startSmoke().catch((error) => errors.push(`smoke: ${String(error)}`));
    },
  },
);
(window as unknown as { require: unknown }).require = createElectronRequire(onUnavailable);
