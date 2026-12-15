// Steam discovery for the CLI/MCP and the main process: adapters over the Rust discovery
// (`native/crates/whmm-backend/src/app/folders.rs`, commands `steam_*`). The candidates, the `libraryfolders.vdf`
// parsing and the manifest search are Rust; the tools and the app share one implementation. Pass the commands of the
// process you are in (`createMainCommands()` in the Electron main process; the default is the headless backend).
import * as fs from "fs";
import * as os from "os";
import type { Commands } from "./backend/client";
import { createHeadlessCommands } from "./backend/headless";

export type SteamAppLocation = {
  steamInstallPath: string;
  steamAppsFolder: string;
};

export type SteamCommands = Pick<
  Commands,
  "steamInstallCandidates" | "steamParseLibraryFolders" | "steamFindAppLocation"
>;

/** The conventional Steam roots of native, Flatpak and Snap installs (the caller still verifies that a candidate exists). */
export const getSteamInstallCandidates = (
  platform: string = process.platform,
  homeDirectory = os.homedir(),
  commands: SteamCommands = createHeadlessCommands(),
): Promise<string[]> => commands.steamInstallCandidates({ platform, home: homeDirectory });

export const findSteamInstallPath = async (
  platform: string = process.platform,
  homeDirectory = os.homedir(),
  commands: SteamCommands = createHeadlessCommands(),
): Promise<string | undefined> => {
  for (const candidate of await getSteamInstallCandidates(platform, homeDirectory, commands)) {
    try {
      if ((await fs.promises.stat(candidate)).isDirectory()) return candidate;
    } catch {
      // Try the next conventional location.
    }
  }
  return undefined;
};

/** The library paths of a `libraryfolders.vdf` text (empty when it does not parse). */
export const parseLibraryFolders = (
  contents: string,
  commands: SteamCommands = createHeadlessCommands(),
): Promise<string[]> => commands.steamParseLibraryFolders({ contents });

/** The Steam library that holds the app's manifest, searching one install or every conventional one. */
export const findSteamAppLocation = async (
  appId: string,
  steamInstallPath?: string,
  platform: string = process.platform,
  homeDirectory = os.homedir(),
  commands: SteamCommands = createHeadlessCommands(),
): Promise<SteamAppLocation | undefined> =>
  (await commands.steamFindAppLocation({
    appId,
    steamInstallPath: steamInstallPath ?? null,
    platform,
    home: homeDirectory,
  })) ?? undefined;

export const findSteamAppsFolder = async (
  appId: string,
  steamInstallPath?: string,
  platform: string = process.platform,
  homeDirectory = os.homedir(),
  commands: SteamCommands = createHeadlessCommands(),
): Promise<string | undefined> =>
  (await findSteamAppLocation(appId, steamInstallPath, platform, homeDirectory, commands))?.steamAppsFolder;
