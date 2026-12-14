// Main process only. Game log discovery is the Rust `game_log_*` commands; with the addon off they reject with the
// native-binding error (no fallback).
import { createMainCommands } from "../backend/main";
import type { GameLogInfo } from "./gameLogTypes";
import { toUtf16Units } from "./launchIoNative";

/** All script_log_* files plus lua_mod_log.txt in the game folder, newest first. */
export const listGameLogs = async (gamePath: string): Promise<GameLogInfo[]> => {
  const logs = await createMainCommands().gameLogList({ gamePathUnits: toUtf16Units(gamePath) });
  return logs.map((log) => ({
    name: log.name,
    path: log.path,
    size: log.size ?? 0,
    mtimeMs: log.mtimeMs ?? 0,
    ...(log.parsedDate == null ? {} : { parsedDate: log.parsedDate }),
    isScriptLog: log.isScriptLog,
    ...(log.environment == null ? {} : { environment: log.environment }),
  }));
};

/** The newest `script_log_*` file in the game folder, or undefined when there is none. */
export const findLatestScriptLog = async (gamePath: string): Promise<string | undefined> =>
  (await createMainCommands().gameLogFindLatestScript({ gamePathUnits: toUtf16Units(gamePath) })).path ?? undefined;

/** Only the game's own log names may be opened or tailed. */
export const isGameLogFileName = async (fileName: string): Promise<boolean> =>
  (await createMainCommands().gameLogIsFileName({ names: [fileName] })).isGameLogFileName[0] === true;
