import { getCurrentWebviewWindow } from "@tauri-apps/api/webviewWindow";
import type { EventCallback, UnlistenFn } from "@tauri-apps/api/event";

/**
 * Window-scoped listener. The global `listen` from `@tauri-apps/api/event` can also receive events the backend sent
 * to another window with `emit_to`; the webview window's own `listen` receives only events for this window plus
 * app-wide broadcasts (`emit`).
 */
export const listenInThisWindow = <T>(event: string, handler: EventCallback<T>): Promise<UnlistenFn> =>
  getCurrentWebviewWindow().listen<T>(event, handler);
