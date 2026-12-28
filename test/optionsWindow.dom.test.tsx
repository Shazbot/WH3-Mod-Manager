import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import OptionsMenu from "../src/components/OptionsMenu";
import { optionCategories, optionRegistry } from "../src/components/options/registry";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import en from "../locales/en/translation.json";

vi.mock("react-select", () => ({ default: () => <div /> }));
vi.mock("react-select/creatable", () => ({ default: () => <div /> }));

const localized = en as unknown as Record<string, string>;
let stubs: Record<string, unknown>;

beforeEach(() => {
  // Calls a test does not care about: subscriptions return an unsubscribe, the rest resolve to nothing useful.
  stubs = {};
  window.api = new Proxy(stubs, {
    get: (target, key: string) =>
      (target[key] ??= key.startsWith("on") ? vi.fn(() => () => undefined) : vi.fn(async () => ({}))),
  }) as unknown as NonNullable<Window["api"]>;
});

const renderMenu = (state: Partial<AppState> = {}) => {
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: { ...initialState, currentGame: "wh3" as const, ...state } },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={localized}>
        <OptionsMenu />
      </localizationContext.Provider>
    </Provider>,
  );
  return store;
};

const openButton = () => screen.getByRole("button", { name: localized.otherOptions });
const optionsWindow = () => screen.queryByRole("dialog", { name: localized.otherOptions });
const openWindow = () => fireEvent.click(openButton());
const tab = (key: string) => screen.getByRole("tab", { name: localized[key] });
const showCategory = (key: string) => fireEvent.click(tab(key));
const button = (key: string) => screen.queryByRole("button", { name: localized[key] });
const pressEscape = () => fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });

describe("options window", () => {
  it("has unique option ids and no empty category", () => {
    const ids = optionRegistry.map((option) => option.id);
    expect(new Set(ids).size).toBe(ids.length);
    for (const category of optionCategories) {
      expect(optionRegistry.filter((option) => option.category === category.id)).not.toHaveLength(0);
    }
  });

  it("offers no Workshop or Steam collection actions on Epic", () => {
    for (const store of ["steam", "epic"] as const) {
      renderMenu({ appFolderPaths: { ...initialState.appFolderPaths, store } });
      openWindow();
      const expected = store === "steam";
      showCategory("optionsCategoryFolders");
      for (const key of ["forceReDownload", "forceResubscribe"]) expect(!!button(key)).toBe(expected);
      showCategory("shareMods");
      for (const key of ["createSteamCollection", "importSteamCollection"]) expect(!!button(key)).toBe(expected);
      expect(button("shareModLists")).toBeInTheDocument();
      cleanup();
    }
  });

  it("offers a game only its own launch options", () => {
    renderMenu({ currentGame: "attila" });
    openWindow();
    showCategory("optionsCategoryLaunch");
    expect(screen.getByRole("checkbox", { name: new RegExp(localized.enableScriptLogging) })).toBeInTheDocument();
    for (const key of ["optimizeGame", "lowDetailAssets", "nativeLogging", "skipIntroMovies"]) {
      expect(screen.queryByRole("checkbox", { name: new RegExp(localized[key]) })).not.toBeInTheDocument();
    }
  });

  it("has no launch category for a game without launch options", () => {
    renderMenu({ currentGame: "rome2" });
    openWindow();
    expect(screen.queryByRole("tab", { name: localized.optionsCategoryLaunch })).not.toBeInTheDocument();
    expect(tab("forModders")).toBeInTheDocument();
  });

  it("moves between categories with the arrow keys and remembers the last one", () => {
    renderMenu();
    openWindow();
    showCategory("optionsCategoryGeneral");
    fireEvent.keyDown(tab("optionsCategoryGeneral"), { key: "ArrowDown" });
    expect(tab("optionsCategoryModList")).toHaveFocus();
    expect(tab("optionsCategoryModList")).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(tab("optionsCategoryModList"), { key: "End" });
    expect(tab("forModders")).toHaveFocus();
    pressEscape();
    openWindow();
    expect(tab("forModders")).toHaveAttribute("aria-selected", "true");
    expect(tab("forModders")).toHaveFocus();
  });

  it("closes a dialog opened from it on Escape before closing itself, then returns focus to its button", () => {
    renderMenu({ isGameOptimizationsEnabled: true });
    openWindow();
    showCategory("optionsCategoryLaunch");
    fireEvent.click(button("chooseGameOptimizations") as HTMLElement);
    const dialog = () => screen.queryByRole("dialog", { name: localized.gameOptimizationsTitle });
    expect(dialog()).toBeInTheDocument();

    pressEscape();
    expect(dialog()).not.toBeInTheDocument();
    expect(optionsWindow()).toBeInTheDocument();

    pressEscape();
    expect(optionsWindow()).not.toBeInTheDocument();
    expect(openButton()).toHaveFocus();
  });

  it("keeps messages and work in progress while another category shows and while closed", async () => {
    stubs.openDiagnosticPath = vi.fn(async () => ({ success: false, error: "no log here" }));
    stubs.syncWorkshopModsToCustomFolder = vi.fn(() => new Promise(() => undefined));
    stubs.getCustomModFolderStatuses = vi.fn(async () => ({}));
    renderMenu({
      appFolderPaths: { ...initialState.appFolderPaths, customModFolders: [{ id: "custom-1", path: "C:\\mods" }] },
    });
    openWindow();
    showCategory("optionsCategoryTroubleshooting");
    await act(async () => {
      fireEvent.click(button("openMainLog") as HTMLElement);
    });
    expect(screen.getByRole("alert")).toHaveTextContent("no log here");

    showCategory("optionsCategoryFolders");
    await act(async () => {
      fireEvent.click(button("update") as HTMLElement);
    });
    expect(button("updating")).toBeDisabled();

    showCategory("optionsCategoryTroubleshooting");
    expect(screen.getByRole("alert")).toHaveTextContent("no log here");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    openWindow();
    showCategory("optionsCategoryFolders");
    expect(button("updating")).toBeDisabled();
  });
});
