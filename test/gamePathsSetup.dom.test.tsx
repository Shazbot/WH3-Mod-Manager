import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import GamePathsSetup from "../src/components/GamePathsSetup";
import { rendererStaticText } from "../src/rendererLocalization";

const languages = ["de", "en", "es", "fr", "ja", "ko", "pl", "pt", "ru", "tr", "zh"];

const renderSetup = (userAgent: string, language: string) => {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(userAgent);
  const app = { ...initialState, currentGame: "wh3" as const, currentLanguage: language };
  render(
    <Provider store={configureStore({ reducer: { app: appReducer }, preloadedState: { app } })}>
      <localizationContext.Provider value={rendererStaticText(language)}>
        <GamePathsSetup isOpen={true} setIsOpen={() => {}} />
      </localizationContext.Provider>
    </Provider>,
  );
  return document.body.textContent ?? "";
};

describe("game folder welcome text", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it.each(languages)("does not mention the Windows Registry on Linux (%s)", (language) => {
    const text = renderSetup("Mozilla/5.0 (X11; Linux x86_64)", language);

    expect(text).toContain("Steam");
    expect(text).toContain("Warhammer 3");
    expect(text).not.toContain("Windows");
  });

  it("keeps the registry text on Windows", () => {
    expect(renderSetup("Mozilla/5.0 (Windows NT 10.0; Win64; x64)", "en")).toContain("Windows Registry");
  });
});
