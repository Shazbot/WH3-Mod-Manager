// Renderer-safe: types only. The listing itself is the Rust `game_log_list` command (`gameLogFilesNative.ts`).

export type GameLogEnvironment = "frontend" | "campaign" | "battle";

export type GameLogInfo = {
  name: string;
  path: string;
  size: number;
  mtimeMs: number;
  /** Local time parsed from a script_log_DDMMYY_HHMM filename, as epoch ms. */
  parsedDate?: number;
  isScriptLog: boolean;
  /** Script environment the log was written in, from its lib_header line; undefined until the game writes it. */
  environment?: GameLogEnvironment;
};
