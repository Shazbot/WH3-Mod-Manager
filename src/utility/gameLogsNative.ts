// Main-process Rust byte operations for Game Log tailing and error counting. TypeScript retains
// polling, path validation, log ownership, and cache state. A native failure never falls back.
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import type { NativeGameLogReadTailResult } from "../native/loader";
import { rethrowNativeError, toUtf16Units } from "./launchIoNative";

export type GameLogsNativeCommands = Pick<Commands, "gameLogCountErrors"> & {
  /** The long-lived Rust tail (S11-4b); a stub without it keeps the TypeScript timer. */
  gameLogTailStart?: Commands["gameLogTailStart"];
  gameLogReadTail: (args: { pathUnits: number[]; offset: number }) => Promise<NativeGameLogReadTailResult>;
};

/** Tests replace `commands` to force the TypeScript path or prove that Rust handled the operation. */
export const gameLogsNative: { commands: () => GameLogsNativeCommands | undefined } = {
  commands: () => {
    const binding = getNativeBinding();
    if (!binding) return undefined;
    const commands = createMainCommands();
    return {
      gameLogReadTail: async ({ pathUnits, offset }) => {
        try {
          return await binding.gameLogReadTail(pathUnits, offset);
        } catch (error) {
          return rethrowNativeError(error);
        }
      },
      gameLogCountErrors: commands.gameLogCountErrors,
      gameLogTailStart: commands.gameLogTailStart,
    };
  },
};

export { toUtf16Units };
