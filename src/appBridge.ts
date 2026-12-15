// Electron main only. The renderer channels whose behaviour lives in Rust (`native/crates/whmm-backend/src/app`),
// registered from one table: channel -> `app_*` backend command. The Tauri shell exposes the same Rust functions as
// webview commands (`src/platform/tauriShim.ts`). What is still sent from here is the shell's part (dialogs, window
// closing) and, until the mod scan moves to Rust (1c), the mod lists of a config payload.
import { ipcMain, type IpcMainEvent } from "electron";
import * as fs from "node:fs";
import appData from "./appData";
import { applyAppStateDeltaJson, getAppStateMirrorVersion } from "./appStateMirror";
import { syncAppStateMirror } from "./appStateSync";
import { createMainCommands, getMainBackend } from "./backend/main";
import { getLocaleDirectory } from "./configs/i18next.config";
import { windows } from "./mainWindows";
import { getEnabledMods } from "./modsHelpers";
import { showOpenDialog } from "./openDialog";
import type { SupportedGames } from "./supportedGames";

type Commands = ReturnType<typeof createMainCommands>;

const warn = (what: string) => (error: unknown) => console.error(`${what} failed:`, error);

/**
 * The mod lists of a payload: `appData.allMods`/`enabledMods` are still written by the TypeScript scan (they move to Rust
 * with it), so the lists the renderer sends go there; Rust gets the settings without them.
 */
const applyModLists = (payload: ConfigSavePayload) => {
  if (!payload.mods) return;
  const { config } = payload;
  appData.allMods = payload.mods.allMods;
  appData.enabledMods = getEnabledMods(
    payload.mods.currentPresetMods,
    config.alwaysEnabledModNames,
    config.canDisableAlwaysEnabledMods,
  );
};

const settingsOf = (payload: ConfigSavePayload) => {
  const { currentGame, config } = payload;
  return JSON.stringify({ currentGame, config });
};

/** `saveConfig`: Rust applies the settings and queues the file write on this thread; the mirror gets the result at once. */
export const saveConfigToRust = (payload: ConfigSavePayload) => {
  applyModLists(payload);
  const delta = getMainBackend().appSaveConfigSync(settingsOf(payload), getAppStateMirrorVersion());
  applyAppStateDeltaJson(delta);
};

/** Sends what the Electron adapter still owns of the start-up facts: the languages of the main i18n folder (deleted with 1e). */
const sendRemainingStartupEvents = () => {
  const main = windows.mainWindow;
  if (!main) return;
  try {
    const availableLocalizations = fs
      .readdirSync(getLocaleDirectory(), { withFileTypes: true })
      .filter((dirent) => dirent.isDirectory())
      .map((dirent) => dirent.name);
    main.webContents.send("setAvailableLanguages", availableLocalizations);
  } catch {
    // No locale folder: nothing to offer.
  }
};

let registered = false;

export const registerAppChannels = () => {
  if (registered) return;
  registered = true;
  /** Runs a command; the mirror then takes whatever it changed (events may trail the promise). */
  const run = async <T>(what: string, call: (commands: Commands) => Promise<T>): Promise<T | undefined> => {
    try {
      const result = await call(createMainCommands());
      await syncAppStateMirror();
      return result;
    } catch (error) {
      warn(what)(error);
      return undefined;
    }
  };
  ipcMain.on("sendApiExists", () => {
    void run("sendApiExists", (commands) => commands.appSendApiExists({})).then(sendRemainingStartupEvents);
  });
  ipcMain.on("rendererMainMounted", (event: IpcMainEvent) => {
    // Only the main window reports its mount; the other windows have no such handshake.
    if (event.sender.id !== windows.mainWindow?.webContents.id) return;
    void run("rendererMainMounted", (commands) => commands.appRendererMainMounted({}));
  });
  ipcMain.on("readAppConfig", () => run("readAppConfig", (commands) => commands.appReadConfig({})));
  ipcMain.on("requestLanguageChange", (_event, language: string) =>
    run("requestLanguageChange", (commands) => commands.appRequestLanguageChange({ language })),
  );
  ipcMain.on("requestGameChange", (_event, game: SupportedGames, payload: ConfigSavePayload) => {
    // Capture even a not-yet-debounced edit before leaving, then switch.
    applyModLists(payload);
    return run("requestGameChange", (commands) =>
      commands.appRequestGameChange({ game, payloadJson: settingsOf(payload) }),
    );
  });
  const selectFolder = async (requestedGame: SupportedGames | undefined) => {
    const window = windows.mainWindow;
    if (!window) return undefined;
    const result = await showOpenDialog(window, { properties: ["openDirectory", "showHiddenFiles"] });
    return result.canceled ? undefined : { game: requestedGame ?? null, path: result.filePaths[0] };
  };
  ipcMain.on("selectContentFolder", (_event, requestedGame: SupportedGames | undefined) =>
    selectFolder(requestedGame)
      .then((folder) => folder && run("selectContentFolder", (commands) => commands.appSetContentFolder(folder)))
      .catch(warn("selectContentFolder")),
  );
  ipcMain.on("selectWarhammer3Folder", (_event, requestedGame: SupportedGames | undefined) =>
    selectFolder(requestedGame)
      .then((folder) => folder && run("selectWarhammer3Folder", (commands) => commands.appSetGameFolder(folder)))
      .catch(warn("selectWarhammer3Folder")),
  );
  ipcMain.on("syncIsFeaturesForModdersEnabled", (_event, enabled: boolean) =>
    run("syncIsFeaturesForModdersEnabled", (commands) => commands.appSyncFeaturesForModders({ enabled })),
  );
  ipcMain.on("syncModdersPrefix", (_event, prefix: string) =>
    run("syncModdersPrefix", (commands) => commands.appSyncModdersPrefix({ prefix })),
  );
  ipcMain.on(
    "syncTreeDisplayModes",
    (_event, modes: { skillTreesDisplayMode: TreeDisplayMode; technologyTreesDisplayMode: TreeDisplayMode }) => {
      void run("syncTreeDisplayModes", (commands) =>
        commands.appSyncTreeDisplayModes({
          skillTreesDisplayMode: modes.skillTreesDisplayMode,
          technologyTreesDisplayMode: modes.technologyTreesDisplayMode,
        }),
      );
      // Window management is the shell's.
      if (modes.skillTreesDisplayMode !== "window" && windows.skillsWindow) windows.skillsWindow.close();
      if (modes.technologyTreesDisplayMode !== "window" && windows.techTreesWindow) windows.techTreesWindow.close();
    },
  );
  ipcMain.on("setSkillsViewOptions", (_event, options: SkillsViewOptions) =>
    run("setSkillsViewOptions", (commands) => commands.appSetSkillsViewOptions({ json: JSON.stringify(options) })),
  );
  ipcMain.handle("getDataFolder", async () => (await createMainCommands().appGetDataFolder({})) ?? undefined);
  ipcMain.handle("getCustomModFolderStatuses", async (_event, folderPaths: string[]) =>
    JSON.parse(await createMainCommands().appCustomModFolderStatuses({ paths: folderPaths })),
  );
  ipcMain.handle(
    "updateCustomModSources",
    async (_event, data: { game: SupportedGames; customModFolders: CustomModFolder[]; modSourceOrder: string[] }) => {
      const result = JSON.parse(
        await createMainCommands().appUpdateCustomModSources({ json: JSON.stringify(data) }),
      ) as unknown;
      await syncAppStateMirror();
      return result;
    },
  );
};
