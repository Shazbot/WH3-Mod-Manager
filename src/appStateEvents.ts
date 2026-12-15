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
export interface ScanPayload {
  game: string;
  importMods?: string[] | null;
}

export type HookHandler = (payload: never) => void | Promise<void>;
let hookHandlers: Record<string, HookHandler> = {};

/**
 * What the unported groups still do around a game change (their sessions and handles, the schema, the optimizer, the mod
 * scan). Rust asks through the main-only `app_hook` event and waits for `app_hook_done`.
 */
export const setAppHookHandlers = (handlers: Record<string, HookHandler>) => {
  hookHandlers = handlers;
};

const runHook = async (request: { id: number; kind: string; payload: unknown }) => {
  try {
    const handler = hookHandlers[request.kind];
    if (handler) await (handler as (payload: unknown) => void | Promise<void>)(request.payload);
    else console.warn(`No handler for the app hook ${request.kind}`);
  } catch (error) {
    console.error(`App hook ${request.kind} failed:`, error);
  } finally {
    await createMainCommands()
      .appHookDone({ id: request.id })
      .catch((error: unknown) => console.error("Could not answer an app hook:", error));
  }
};

/** Tests only: runs a hook handler directly, as the `app_hook` event would. */
export const runAppHookForTest = async (kind: string, payload: unknown) => {
  const handler = hookHandlers[kind];
  if (!handler) throw new Error(`No handler for the app hook ${kind}`);
  await (handler as (payload: unknown) => void | Promise<void>)(payload);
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
