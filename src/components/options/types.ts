import type { ComponentType } from "react";
import type { SupportedGameOptions } from "../../supportedGames";

export type OptionCategoryId =
  | "general"
  | "modList"
  | "folders"
  | "launch"
  | "share"
  | "troubleshooting"
  | "modders"
  | "about";

/** A localization key, with the English text the code falls back to when it has one. */
export type OptionText = { key: string; fallback?: string };

/** A heading shared by consecutive options of one category. */
export type OptionSection = { id: string; title: OptionText; help?: OptionText; helpClassName?: string };

/** What decides whether an option is offered. */
export type OptionVisibility = {
  isEpic: boolean;
  isModder: boolean;
  isDualModListLayoutEnabled: boolean;
  gameOptions: readonly SupportedGameOptions[];
};

export type OptionDefinition = {
  /** Unique across all categories. */
  id: string;
  category: OptionCategoryId;
  section?: OptionSection;
  /** The option this one is a sub-option of: listed right after it, and found together with it. */
  parent?: string;
  label: OptionText;
  /** Help texts, and the labels of further controls of a grouped option. */
  help: OptionText[];
  /** Always shown when left out. */
  isVisible?: (visibility: OptionVisibility) => boolean;
  Component: ComponentType<{ optionId: string }>;
};
