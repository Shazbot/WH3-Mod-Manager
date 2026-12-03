// Steam Workshop subscription reads run in the Rust backend when its addon is loaded; Steam path resolution and logs
// stay in main. A command error propagates and never causes the Node reader to repeat the filesystem reads.
import { createMainCommands } from "../backend/main";
import type { Commands } from "../backend/client";
import { getNativeBinding } from "../native/loader";
import { toUtf16Units } from "./launchIoNative";

export type SteamWorkshopCommands = Pick<Commands, "steamWorkshopReadSubscriptions">;

export const steamWorkshopNative: { commands: () => SteamWorkshopCommands | undefined } = {
  commands: () => (getNativeBinding() ? createMainCommands() : undefined),
};

export const readSteamWorkshopSubscriptions = (
  commands: SteamWorkshopCommands,
  steamInstallPath: string,
  appId: string,
) => commands.steamWorkshopReadSubscriptions({ steamInstallPathUnits: toUtf16Units(steamInstallPath), appId });
