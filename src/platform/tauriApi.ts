/**
 * The Tauri build's `window.api`. Pure logic (no `@tauri-apps` imports) so Vitest can drive it; `tauriShim.ts`
 * supplies the real Tauri calls.
 *
 * Every member listed in `apiMembers.ts` gets a placeholder by kind. Ported members are listed in `implemented`
 * and win over the table. Callbacks that Electron calls with an `IpcRendererEvent` first must receive
 * `placeholderIpcEvent` there, so the renderer code stays unchanged.
 */
import { API_MEMBER_KINDS, type ApiMemberKind } from "./apiMembers";
import type { WhmmApi, WhmmApiMember } from "./apiContract";

/** Stands in for the `IpcRendererEvent` first argument of Electron callbacks (renderers never read it). */
export const placeholderIpcEvent = Object.freeze({}) as never;

export const unavailableMessage = (name: string): string => `${name} is not available in the Tauri build yet`;

export interface TauriApiDeps {
  /** Subscribes to every `backend_event`; returns the unsubscribe function. */
  subscribeBackendEvents: (callback: (name: string, payloadJson: string) => void) => () => void;
  /** Called the first time a member that is not ported is used (also for `invoke`s, every time they reject). */
  onUnavailable?: (name: string, kind: ApiMemberKind) => void;
  warn?: (message: string) => void;
}

/** Members the Tauri build really implements (the rest stay placeholders). */
export type ImplementedMembers = Partial<{ [K in WhmmApiMember]: WhmmApi[K] }>;

/** A stand-in for the `ipcRenderer` that Electron's `on` members return. */
const ipcRendererStub = new Proxy(
  {},
  {
    get: () => () => ipcRendererStub,
  },
);

export function createTauriApi(deps: TauriApiDeps, extra: ImplementedMembers = {}): WhmmApi {
  const warned = new Set<string>();
  const warn = deps.warn ?? ((message: string) => console.warn(message));
  const noteUnavailable = (name: string, kind: ApiMemberKind) => deps.onUnavailable?.(name, kind);

  const placeholder = (name: string, kind: ApiMemberKind): unknown => {
    switch (kind) {
      case "invoke":
        return () => {
          noteUnavailable(name, kind);
          return Promise.reject(new Error(unavailableMessage(name)));
        };
      case "send":
      case "custom":
        return () => {
          noteUnavailable(name, kind);
          if (!warned.has(name)) {
            warned.add(name);
            warn(unavailableMessage(name));
          }
          return kind === "custom" ? "" : undefined;
        };
      case "on":
        return () => {
          noteUnavailable(name, kind);
          return ipcRendererStub;
        };
      case "subscribe":
        return () => {
          noteUnavailable(name, kind);
          return () => {};
        };
    }
  };

  const api: Record<string, unknown> = {};
  for (const [name, kind] of Object.entries(API_MEMBER_KINDS) as [WhmmApiMember, ApiMemberKind][]) {
    api[name] = placeholder(name, kind);
  }

  const implemented: ImplementedMembers = {
    onBackendEvent: (callback: (name: string, payloadJson: string) => void) => {
      const off = deps.subscribeBackendEvents(callback);
      // Electron's remover returns the ipcRenderer (`removeListener`); nobody uses it.
      return () => {
        off();
        return ipcRendererStub as never;
      };
    },
    ...extra,
  };
  Object.assign(api, implemented);
  return api as unknown as WhmmApi;
}

/**
 * `window.require("electron")` for `visuals/modelPreviewApi.ts`, which calls `ipcRenderer.invoke` on 9 channels
 * directly. Under Tauri those reject with the same message as an unported `window.api` invoke.
 */
export function createElectronRequire(
  onUnavailable?: TauriApiDeps["onUnavailable"],
): (moduleName: string) => { ipcRenderer: { invoke: (channel: string) => Promise<never> } } {
  return (moduleName: string) => {
    if (moduleName !== "electron") throw new Error(`Cannot find module '${moduleName}' in the Tauri build`);
    return {
      ipcRenderer: {
        invoke: (channel: string) => {
          onUnavailable?.(channel, "invoke");
          return Promise.reject(new Error(unavailableMessage(channel)));
        },
      },
    };
  };
}
