// Node only (main process, CLI, MCP). Never import from renderer code.
import { requireNativeBinding } from "../native/loader";
import type { NativeBackendHandle } from "../native/loader";

/**
 * `target` is set for a legacy window channel Rust sends to one window (`main`, `viewer`, `skills`, `tech_trees`) or to all
 * (`all`); plain backend events have none.
 */
export type BackendEventCallback = (name: string, payloadJson: string, target?: string | null) => void;
export type BackendLogCallback = (level: string, target: string, message: string) => void;

/** Creates a Rust `NativeBackend`. Throws the clear `requireNativeBinding` error when the addon is unavailable. */
export const createNativeBackend = (onEvent: BackendEventCallback, onLog: BackendLogCallback): NativeBackendHandle => {
  const binding = requireNativeBinding("The Rust backend");
  return new binding.NativeBackend(onEvent, onLog);
};

/** Routes a Rust log record to `console` (electron-log in the main process) at the matching level. */
export const logToConsole: BackendLogCallback = (level, target, message) => {
  const line = `[${target}] ${message}`;
  if (level === "error") console.error(line);
  else if (level === "warn") console.warn(line);
  else if (level === "info") console.info(line);
  else console.debug(line);
};
