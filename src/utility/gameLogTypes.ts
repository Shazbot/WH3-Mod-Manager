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

export type GameLogSearchMatch = { file: string; lineNumber: number; text: string };
export type GameLogSearchResult = {
  success: boolean;
  error?: string;
  matches?: GameLogSearchMatch[];
  truncated?: boolean;
};
export type GameLogOpenResult = { success: boolean; error?: string; lines?: string[] };
export type GameLogListResult = {
  success: boolean;
  error?: string;
  logs?: GameLogInfo[];
  /** Log path -> error count, for logs already counted at their current size; the rest arrive via gameLogErrorCounts. */
  errorCounts?: Record<string, number>;
};
