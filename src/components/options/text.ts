import { useLocalizations } from "../../localizationContext";
import type { OptionText } from "./types";

/** Resolves an option text in the current language: the one place its English fallback is applied. */
export const useOptionText = () => {
  const localized = useLocalizations() as unknown as Record<string, string | undefined>;
  return (text: OptionText) => localized[text.key] || text.fallback || text.key;
};
