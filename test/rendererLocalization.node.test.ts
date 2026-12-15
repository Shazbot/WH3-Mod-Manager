import { describe, expect, it } from "vitest";
import { rendererLanguages, rendererStaticText, rendererTranslator } from "../src/rendererLocalization";

describe("renderer translations", () => {
  it("loads the eleven bundled locales and preserves English fallback for unknown languages", () => {
    expect(rendererLanguages).toEqual(["de", "en", "es", "fr", "ja", "ko", "pl", "pt", "ru", "tr", "zh"]);
    for (const language of rendererLanguages) {
      expect(rendererStaticText(language).errorSomethingWentWrong).toBeTruthy();
    }
    expect(rendererStaticText("unknown")).toEqual(rendererStaticText("en"));
    expect(rendererStaticText("de").errorSomethingWentWrong).not.toBe(rendererStaticText("en").errorSomethingWentWrong);
  });

  it("uses the current language and interpolates singular and plural counts", () => {
    const english = rendererTranslator("en");
    expect(english("numModsEnabled", { count: 1 })).toBe("1 mod enabled");
    expect(english("numModsEnabled", { count: 2 })).toBe("2 mods enabled");
    expect(rendererTranslator("de")("numModsEnabled", { count: 2 })).not.toBe("2 mods enabled");
  });
});
