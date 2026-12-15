import { createInstance } from "i18next";
import de from "../locales/de/translation.json";
import en from "../locales/en/translation.json";
import es from "../locales/es/translation.json";
import fr from "../locales/fr/translation.json";
import ja from "../locales/ja/translation.json";
import ko from "../locales/ko/translation.json";
import pl from "../locales/pl/translation.json";
import pt from "../locales/pt/translation.json";
import ru from "../locales/ru/translation.json";
import tr from "../locales/tr/translation.json";
import zh from "../locales/zh/translation.json";

const bundles = { de, en, es, fr, ja, ko, pl, pt, ru, tr, zh };
export const rendererLanguages = Object.keys(bundles);

const translations = createInstance();
void translations.init({
  resources: Object.fromEntries(Object.entries(bundles).map(([language, translation]) => [language, { translation }])),
  lng: "en",
  fallbackLng: "en",
  interpolation: { escapeValue: false },
  initImmediate: false,
});

export const rendererTranslator = (language: string | undefined) => translations.getFixedT(language || "en");

export function rendererStaticText(language: string | undefined): typeof en {
  const translate = rendererTranslator(language);
  return Object.fromEntries(
    Object.entries(en).map(([key, fallback]) => [key, translate(key, { defaultValue: String(fallback) })]),
  ) as typeof en;
}
