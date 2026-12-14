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
    pathname: window.location.pathname,
    settle: () => new Promise((resolve) => setTimeout(resolve, 1500)),
  });
};

window.addEventListener("error", (e) => errors.push(`error: ${e.message}`));
window.addEventListener("unhandledrejection", (e) => {
  const message = e.reason instanceof Error ? e.reason.message : String(e.reason);
  // The "not available" rejections are expected (and listed separately).
  if (!message.includes("is not available in the Tauri build yet")) errors.push(`unhandledrejection: ${message}`);
});

window.api = createTauriApi(
  { subscribeBackendEvents, onUnavailable },
  {
    rendererMainMounted: () => {
      void startSmoke().catch((error) => errors.push(`smoke: ${String(error)}`));
    },
  },
);
(window as unknown as { require: unknown }).require = createElectronRequire(onUnavailable);
