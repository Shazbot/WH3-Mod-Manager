// Electron main only. The two main-only events Rust sends: `app_state_delta` (the `appData` mirror,
// `src/appStateMirror.ts`) and `app_hook` (Rust asking unported TypeScript to do its part of a game switch and waiting
// for `app_hook_done`). Light on purpose: `ipcMainListeners.ts` and the tests import it without electron-log or i18n.
import type { GameFolderPaths } from "./appData";
import { applyAppStateDeltaJson } from "./appStateMirror";
import { createMainCommands, subscribeBackendEvents } from "./backend/main";

const APP_STATE_DELTA_EVENT = "app_state_delta";

export interface GameActivatingPayload {
  game: string;
  clearPacks?: boolean;
  schemaOnly?: boolean;
  optimizerOnly?: boolean;
}
export interface ConfigReadPayload {
  currentGame: string;
  cleanUpWorkshopModStagingAfterGameExit: boolean;
  appFolderPaths: GameFolderPaths;
}
/** The TypeScript rest of a mod scan: Rust has published the mods and the pack headers of run `runId`. */
export interface ScanTailPayload {
  game: string;
  runId: number;
  /** The mods the scan listed before the Workshop subscription filter (JSON), `null` when the listing failed. */
  firstScan: string | null;
}

/** A Steam worker run for Rust: `args` are the `sub.js` arguments (app id, mode, mode arguments). */
export interface SteamWorkerPayload {
  game: string;
  args: string[];
}

/** What a hook answers with (JSON-encoded for Rust); the hooks that return nothing answer `undefined`. */
export type HookResult = unknown;
export type HookHandler = (payload: never) => HookResult | Promise<HookResult>;
let hookHandlers: Record<string, HookHandler> = {};

/**
 * What the unported groups still do around a game change (their sessions and handles, the schema, the optimizer, the mod
 * scan). Rust asks through the main-only `app_hook` event and waits for `app_hook_done`.
 */
export const setAppHookHandlers = (handlers: Record<string, HookHandler>) => {
  hookHandlers = handlers;
};

const runHook = async (request: { id: number; kind: string; payload: unknown }) => {
  let result: HookResult;
  try {
    const handler = hookHandlers[request.kind];
    if (handler) result = await (handler as (payload: unknown) => HookResult | Promise<HookResult>)(request.payload);
    else console.warn(`No handler for the app hook ${request.kind}`);
  } catch (error) {
    console.error(`App hook ${request.kind} failed:`, error);
  } finally {
    await createMainCommands()
      .appHookDone({ id: request.id, result: result === undefined ? null : JSON.stringify(result) })
      .catch((error: unknown) => console.error("Could not answer an app hook:", error));
  }
};

/** Tests only: runs a hook handler directly, as the `app_hook` event would. */
export const runAppHookForTest = async (kind: string, payload: unknown) => {
  const handler = hookHandlers[kind];
  if (!handler) throw new Error(`No handler for the app hook ${kind}`);
  return (handler as (payload: unknown) => HookResult | Promise<HookResult>)(payload);
};

let wired = false;

/** Subscribes to the two events once. */
export const wireAppStateEvents = () => {
  if (wired) return;
  wired = true;
  subscribeBackendEvents((name, payloadJson) => {
    if (name === APP_STATE_DELTA_EVENT) applyAppStateDeltaJson(payloadJson);
    else if (name === "app_hook") void runHook(JSON.parse(payloadJson));
  });
};
