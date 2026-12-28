import { rendererTranslator } from "../../rendererLocalization";
import type { OptionDefinition, OptionText } from "./types";

const english = rendererTranslator("en");

/**
 * The options whose texts contain every word of the query, in the current language or in English.
 * @param options The options that are offered now.
 * @param query What was typed.
 * @param localized The strings of the current language.
 * @param categoryLabel The name of an option's category.
 * @returns The matching options, in their order.
 */
export const searchOptions = (
  options: OptionDefinition[],
  query: string,
  localized: Record<string, string | undefined>,
  categoryLabel: (option: OptionDefinition) => OptionText,
) => {
  const words = query.toLocaleLowerCase().split(/\s+/).filter(Boolean);
  const variants = ({ key, fallback }: OptionText) => [
    localized[key],
    key && String(english(key, { defaultValue: fallback ?? "" })),
    fallback,
  ];

  return options.filter((option) => {
    const texts = [option.label, ...option.help, categoryLabel(option)];
    if (option.section) texts.push(option.section.title);
    if (option.section?.help) texts.push(option.section.help);
    const haystack = texts.flatMap(variants).filter(Boolean).join("\n").toLocaleLowerCase();
    return words.every((word) => haystack.includes(word));
  });
};
