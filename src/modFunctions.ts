// Electron main. The mod list is built by the Rust backend (`native/crates/whmm-backend/src/app/mods.rs` and `scan.rs`);
// these are the adapters the main process still calls. The log lines the builders produce are written by Rust.
import { createMainCommands } from "./backend/main";

/** The mods of the current game as a scan lists them: unfiltered, and not published to the renderer. */
export const getMods = async (_log?: (msg: string) => void): Promise<Mod[]> =>
  JSON.parse(await createMainCommands().appListMods({})) as Mod[];

/** The mod of one pack in the data folder (or wherever the folders of the current game say it is). */
export const getDataMod = async (filePath: string, _log?: (msg: string) => void): Promise<Mod> => {
  const built = await createMainCommands().appBuildMod({ path: filePath });
  if (!built) throw new Error(`Could not build a mod for ${filePath}`);
  return JSON.parse(built) as Mod;
};
