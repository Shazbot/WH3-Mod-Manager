// Renderer-safe: no Node, Electron or native imports. See docs/NATIVE.md "Backend commands (F1)".
import { createCommands, type CommandError, type CommandTransport, type Commands } from "./bindings";

export type { CommandTransport, Commands } from "./bindings";
export type { BackendEvents } from "./bindings";

/** Error of a backend command; `code` is `UNKNOWN_COMMAND`, `INVALID_ARGS`, `CANCELLED`, `INTERNAL` or a command's own. */
export class BackendCommandError extends Error {
  readonly code: string;
  constructor(code: string, message: string) {
    super(message);
    this.name = "BackendCommandError";
    this.code = code;
  }
}

const isCommandError = (value: unknown): value is CommandError =>
  typeof value === "object" &&
  value !== null &&
  typeof (value as CommandError).code === "string" &&
  typeof (value as CommandError).message === "string";

const tryParse = (text: string): CommandError | undefined => {
  try {
    const parsed: unknown = JSON.parse(text);
    return isCommandError(parsed) ? parsed : undefined;
  } catch {
    return undefined;
  }
};

/**
 * Turns whatever a transport rejected with into a `BackendCommandError`. The addon rejects with the JSON of
 * `CommandError` as the message; Electron wraps that as `Error invoking remote method 'backendCommand': Error: {...}`,
 * so the JSON is also looked for at the end of the message. Anything else (for example the "native addon is
 * unavailable" error) becomes `INTERNAL` with the original message.
 */
export const toBackendCommandError = (error: unknown): BackendCommandError => {
  if (error instanceof BackendCommandError) return error;
  const message = error instanceof Error ? error.message : String(error);
  const direct = tryParse(message);
  if (direct) return new BackendCommandError(direct.code, direct.message);
  const start = message.indexOf('{"code"');
  const embedded = start >= 0 ? tryParse(message.slice(start)) : undefined;
  if (embedded) return new BackendCommandError(embedded.code, embedded.message);
  return new BackendCommandError("INTERNAL", message);
};

/** Wraps a raw transport so every rejection is a `BackendCommandError`. */
export const withCommandErrors =
  (transport: CommandTransport): CommandTransport =>
  async (name, argsJson, requestId) => {
    try {
      return await transport(name, argsJson, requestId);
    } catch (error) {
      throw toBackendCommandError(error);
    }
  };

/** Typed commands over any transport (window, headless, a test fake). Errors are `BackendCommandError`. */
export const createBackendCommands = (transport: CommandTransport): Commands =>
  createCommands(withCommandErrors(transport));

/** The slice of `window.api` (preload) the renderer transport needs. */
export interface BackendWindowApi {
  backendCommand(name: string, argsJson: string, requestId?: string): Promise<string>;
  backendCancel(requestId: string): void;
  onBackendEvent(callback: (name: string, payloadJson: string) => void): () => void;
}

/** `createBackendCommands(windowTransport(window.api))` in a renderer. */
export const windowTransport =
  (api: Pick<BackendWindowApi, "backendCommand">): CommandTransport =>
  (name, argsJson, requestId) =>
    api.backendCommand(name, argsJson, requestId);

/** One status line for logs and `whmm native status`. */
export const describeBackend = async (commands: Commands): Promise<string> => {
  try {
    const status = await commands.nativeStatus({});
    return `backend: ok (${status.commands.length} commands)`;
  } catch (error) {
    return `backend: error (${error instanceof Error ? error.message : String(error)})`;
  }
};
