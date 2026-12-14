// Electron main only. The renderer channels whose behaviour lives in Rust (`native/crates/whmm-backend/src/app`),
// registered from one table: channel -> `app_*` backend command. The Tauri shell exposes the same Rust functions as
// webview commands (`src/platform/tauriShim.ts`). Anything that still has to be sent from here is listed per channel
// and shrinks as T1's sub-steps move it into Rust.
import { ipcMain } from "electron";
import * as fs from "node:fs";
import appData from "./appData";
import { createMainCommands } from "./backend/main";
import { getLocaleDirectory } from "./configs/i18next.config";
import { windows } from "./mainWindows";

type AppCommandName = "appSendApiExists" | "appRendererMainMounted";

/** Renderer channel -> the Rust command that implements it. */
export const APP_CHANNELS: Readonly<Record<string, AppCommandName>> = {
  sendApiExists: "appSendApiExists",
  rendererMainMounted: "appRendererMainMounted",
};

/**
 * Sent by the Electron adapter until the owning sub-step moves them to Rust: `setSkillsViewOptions` (its flags are config
 * state, 1b) and `setAvailableLanguages` (deleted with the renderer-side i18n, 1e).
 */
const sendRemainingStartupEvents = () => {
  const main = windows.mainWindow;
  if (!main) return;
  main.webContents.send("setSkillsViewOptions", {
    isShowingSkillNodeSetNames: appData.isShowingSkillNodeSetNames,
    isShowingSkillsRankPanel: appData.isShowingSkillsRankPanel,
    isShowingSkillDbKeys: appData.isShowingSkillDbKeys,
    hideRepeatedKeyPrefixes: appData.hideRepeatedKeyPrefixes,
    isGroupingSkillSetsByCulture: appData.isGroupingSkillSetsByCulture,
    isShowingHiddenSkills: appData.isShowingHiddenSkills,
    isShowingHiddenModifiersInsideSkills: appData.isShowingHiddenModifiersInsideSkills,
    isCheckingSkillRequirements: appData.isCheckingSkillRequirements,
  } as SkillsViewOptions);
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
  const run = (name: AppCommandName) => {
    const commands = createMainCommands();
    return commands[name]({}).catch((error: unknown) => console.error(`${name} failed:`, error));
  };
  ipcMain.on("sendApiExists", () => {
    void run(APP_CHANNELS.sendApiExists).then(sendRemainingStartupEvents);
  });
  ipcMain.on("rendererMainMounted", (event) => {
    // Only the main window reports its mount; the other windows have no such handshake.
    if (event.sender.id !== windows.mainWindow?.webContents.id) return;
    void run(APP_CHANNELS.rendererMainMounted);
  });
};
