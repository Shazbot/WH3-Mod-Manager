import { aboutOptions } from "./AboutOptions";
import { folderOptions } from "./FolderOptions";
import { gameLaunchOptions } from "./GameLaunchOptions";
import { generalOptions } from "./GeneralOptions";
import { modderOptions } from "./ModderOptions";
import { modListOptions } from "./ModListOptions";
import { shareOptions } from "./ShareOptions";
import { troubleshootingOptions } from "./TroubleshootingOptions";
import type { OptionCategoryId, OptionDefinition, OptionText, OptionVisibility } from "./types";

/** The categories in the order the window lists them. */
export const optionCategories: { id: OptionCategoryId; label: OptionText }[] = [
  { id: "general", label: { key: "optionsCategoryGeneral", fallback: "General" } },
  { id: "modList", label: { key: "optionsCategoryModList", fallback: "Mod list & display" } },
  { id: "folders", label: { key: "optionsCategoryFolders", fallback: "Folders & Workshop" } },
  { id: "launch", label: { key: "optionsCategoryLaunch", fallback: "Game launch" } },
  { id: "share", label: { key: "optionsCategoryShare", fallback: "Share" } },
  { id: "troubleshooting", label: { key: "optionsCategoryTroubleshooting", fallback: "Troubleshooting" } },
  { id: "modders", label: { key: "optionsCategoryModders", fallback: "Modders" } },
  { id: "about", label: { key: "about" } },
];

/** Every option of the window. The order within a category is the order shown. */
export const optionRegistry: OptionDefinition[] = [
  ...generalOptions,
  ...modListOptions,
  ...folderOptions,
  ...gameLaunchOptions,
  ...shareOptions,
  ...troubleshootingOptions,
  ...modderOptions,
  ...aboutOptions,
];

export const visibleOptions = (visibility: OptionVisibility) =>
  optionRegistry.filter((option) => option.isVisible?.(visibility) ?? true);
