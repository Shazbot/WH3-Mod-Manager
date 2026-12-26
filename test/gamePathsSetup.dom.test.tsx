import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import appReducer, { requestGameFolderPaths, setCurrentGame } from "../src/appSlice";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import GamePathsSetup from "../src/components/GamePathsSetup";
import { rendererStaticText } from "../src/rendererLocalization";
import type { SupportedLanguage } from "../src/supportedGames";

const languages: SupportedLanguage[] = ["de", "en", "es", "fr", "ja", "ko", "pl", "pt", "ru", "tr", "zh"];

const renderSetup = (userAgent: string, language: SupportedLanguage) => {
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

describe("folder setup for a requested game", () => {
  it("shows that game's folders, not the current game's", () => {
    const appFolderPaths = {
      gamePath: "C:\\Epic\\Troy",
      contentFolder: "",
      dataFolder: "C:\\Epic\\Troy\\data",
      store: "epic" as const,
    };
    const app = { ...initialState, currentGame: "troy" as const, appFolderPaths, isSetAppFolderPathsDone: true };
    const store = configureStore({ reducer: { app: appReducer }, preloadedState: { app } });
    render(
      <Provider store={store}>
        <localizationContext.Provider value={{ selectContentFolder: "Select content folder" }}>
          <GamePathsSetup isOpen={false} setIsOpen={() => {}} />
        </localizationContext.Provider>
      </Provider>,
    );
    const boxes = () => screen.getAllByRole("textbox").map((box) => (box as HTMLInputElement).value);

    act(() => {
      store.dispatch(
        requestGameFolderPaths({
          game: "wh3",
          folderPaths: { gamePath: "", contentFolder: "D:\\content", dataFolder: "" },
        }),
      );
    });
    expect(boxes()).toEqual(["", "D:\\content"]);
    expect(screen.getByText("Select content folder")).toBeInTheDocument();

    // Once the game is current, its paths are the app's own.
    act(() => {
      store.dispatch(setCurrentGame({ game: "wh3", presets: [] } as unknown as Parameters<typeof setCurrentGame>[0]));
    });
    expect(boxes()).toEqual(["C:\\Epic\\Troy"]);
  });
});
