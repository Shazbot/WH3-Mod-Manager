import { createMainCommands } from "./backend/main";
import { sortByNameAndLoadOrder } from "./modSortingHelpers";
import { toUtf16Units } from "./utility/launchIoNative";

export const WHMM_MODDING_FOLDER = "whmm_modding";

export interface ModdingFolderPackResult {
  folderPath: string;
  packName: string;
  packPath: string;
  sourceMod?: Mod;
}

export const replaceEnabledModsWithGeneratedPacks = (enabledMods: Mod[], generatedMods: Mod[]): Mod[] => {
  const generatedByName = new Map(generatedMods.map((mod) => [mod.name, mod]));
  return sortByNameAndLoadOrder([...enabledMods.filter((mod) => !generatedByName.has(mod.name)), ...generatedMods]);
};

/**
 * Builds one `<folder>.pack` per folder of `<data>/modding` through the Rust `modding_folder_packs_create` command.
 * A folder named like an enabled mod is appended to that mod's pack; Rust returns the index of the mod it used.
 */
export const createModdingFolderPacks = async (
  moddingPath: string,
  outputPath: string,
  enabledMods: Mod[],
  game: string,
  schemaPath: string,
): Promise<ModdingFolderPackResult[]> => {
  const { packs } = await createMainCommands().moddingFolderPacksCreate({
    moddingPathUnits: toUtf16Units(moddingPath),
    outputPathUnits: toUtf16Units(outputPath),
    game,
    enabledMods: enabledMods.map((mod) => ({ name: mod.name, pathUnits: toUtf16Units(mod.path) })),
    schemaPath,
  });
  return packs.map((pack) => ({
    folderPath: pack.folderPath,
    packName: pack.packName,
    packPath: pack.packPath,
    sourceMod: pack.sourceModIndex == null ? undefined : enabledMods[pack.sourceModIndex],
  }));
};
