// CLI/MCP: an in-process transport over the same Rust `NativeBackend` the main process uses. Node only.
import { createBackendCommands, toBackendCommandError, type CommandTransport, type Commands } from "./client";
import { createNativeBackend, type BackendEventCallback } from "./native";
import type { NativeBackendHandle } from "../native/loader";

let backend: NativeBackendHandle | undefined;
const eventListeners = new Set<BackendEventCallback>();

const getBackend = (): NativeBackendHandle =>
  (backend ??= createNativeBackend(
    (name, payloadJson) => {
      for (const listener of [...eventListeners]) listener(name, payloadJson);
    },
    // stdout may carry MCP traffic or JSON output: only warnings and errors, on stderr.
    (level, target, message) => {
      if (level === "error" || level === "warn") process.stderr.write(`[${target}] ${message}\n`);
    },
  ));

/** Transport over the in-process backend. Created lazily, so a missing addon rejects at call time. */
export const headlessTransport: CommandTransport = async (name, argsJson, requestId) => {
  try {
    return await getBackend().command(name, argsJson, requestId ?? null);
  } catch (error) {
    throw toBackendCommandError(error);
  }
};

export const createHeadlessCommands = (): Commands => createBackendCommands(headlessTransport);

export const cancelHeadlessRequest = (requestId: string): void => getBackend().cancel(requestId);

/** Subscribes to backend events; returns the remover. */
export const onHeadlessBackendEvent = (listener: BackendEventCallback): (() => void) => {
  eventListeners.add(listener);
  return () => eventListeners.delete(listener);
};
