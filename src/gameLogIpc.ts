import { BrowserWindow, ipcMain } from "electron";

import { createMainCommands } from "./backend/main";
import type { GameLogListResult, GameLogOpenResult, GameLogSearchResult } from "./utility/gameLogTypes";

// The game logs live in Rust (`native/crates/whmm-backend/src/app/game_logs.rs`): the list and its watcher, the open
// tail, the error-count cache and the search. This file only connects the renderer's channels to it. The events
// (`gameLogAppend`, `gameLogErrorCounts`, `gameLogListChanged`) go from Rust to the main window.


/** Closes the open tail and the log list watcher (main window closed, app quitting). Never rejects. */
export const stopGameLogWatchers = async (): Promise<void> => {
  try {
    await createMainCommands().appGameLogsStop({});
  } catch (error) {
    console.log("Stopping the game logs failed:", error);
  }
};

export const registerGameLogIpc = (mainWindow: BrowserWindow) => {
  const handle = (channel: string, run: (...args: unknown[]) => Promise<unknown>) => {
    ipcMain.removeHandler(channel);
    ipcMain.handle(channel, async (_event, ...args: unknown[]) => {
      try {
        return await run(...args);
      } catch (error) {
        return { success: false, error: error instanceof Error ? error.message : String(error) };
      }
    });
  };
  handle("gameLogList", () => createMainCommands().appGameLogList({}));
  handle("gameLogOpen", (path) =>
    createMainCommands().appGameLogOpen({ path: typeof path === "string" ? path : undefined }),
  );
  handle("gameLogClose", () => createMainCommands().appGameLogClose({}));
  handle("gameLogStopWatching", () => createMainCommands().appGameLogStopWatching({}));
  handle("gameLogSearch", (request) =>
    createMainCommands().appGameLogSearch(request && typeof request === "object" ? request : {}),
  );
  mainWindow.once("closed", () => {
    void stopGameLogWatchers();
  });
};
