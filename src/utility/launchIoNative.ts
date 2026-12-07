// Where the launch I/O (mod-list files, steam_appid.txt, process checks) runs: the Rust commands of `launch_io.rs`
// when the addon is loaded, else the Node code next to each caller. A native failure throws and never falls back.
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";

export type LaunchIoCommands = Pick<
  Commands,
  | "launchWriteModList"
  | "launchWriteStructuredModList"
  | "launchStageModdingPacks"
  | "launchWriteSteamAppid"
  | "launchFindGameProcesses"
  | "launchIsWindowsProcessRunning"
  | "launchTerminateGameProcess"
  | "launchStartProcess"
>;

/** Tests replace `commands` to inject failures into the native path or to prove it ran. */
export const launchIoNative: { commands: () => LaunchIoCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

/** The UTF-16 code units of a string, lone surrogates included (JSON strings cannot carry those). */
export const toUtf16Units = (value: string): number[] => {
  const units: number[] = [];
  for (let index = 0; index < value.length; index += 1) units.push(value.charCodeAt(index));
  return units;
};

/** A native failure as the Error the Node code would have thrown: the OS error code on `code`. */
export const nativeError = (message: string, code: string | null | undefined): Error =>
  Object.assign(new Error(message), code ? { code } : {});

/** The backend rejects with the JSON of its `CommandError` as the message; turn it into a plain Error with `code`. */
export const rethrowNativeError = (error: unknown): never => {
  const message = error instanceof Error ? error.message : String(error);
  try {
    const parsed = JSON.parse(message) as { code?: unknown; message?: unknown };
    if (typeof parsed.code === "string" && typeof parsed.message === "string") {
      throw nativeError(parsed.message, parsed.code);
    }
  } catch (inner) {
    if (inner instanceof SyntaxError) throw error;
    throw inner;
  }
  throw error;
};
