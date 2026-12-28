import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer, { setFromConfig } from "../src/appSlice";
import { startGameOptions } from "../src/appControl/modSelection";
import OptionsMenu from "../src/components/OptionsMenu";
import Sidebar from "../src/components/Sidebar";
import { selectConfigSavePayload } from "../src/config/configSavePayload";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import en from "../locales/en/translation.json";
import { configWith } from "./configFixture";

vi.mock("react-select", () => ({ default: () => <div /> }));
vi.mock("react-select/creatable", () => ({ default: () => <div /> }));

const localized = en as unknown as Record<string, string>;
const startGame = vi.fn();

beforeEach(() => {
  startGame.mockClear();
  // Every other call these components make is irrelevant here: subscriptions return an unsubscribe.
  const stubs: Record<string, unknown> = { startGame };
  window.api = new Proxy(stubs, {
    get: (target, key: string) =>
      (target[key] ??= key.startsWith("on") ? vi.fn(() => () => undefined) : vi.fn(async () => ({ logs: [] }))),
  }) as unknown as NonNullable<Window["api"]>;
});

const mod = (name: string, humanName: string, isEnabled: boolean) =>
  ({
    name,
    humanName,
    isEnabled,
    path: `C:/mods/${name}`,
    workshopId: name,
    categories: [],
    tags: [],
  }) as unknown as Mod;

const mods = [mod("a_off.pack", "Off", false), mod("b_on.pack", "Shiny Units", true)];

const renderWith = (ui: React.ReactNode, state: Partial<AppState> = {}) => {
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: {
      app: {
        ...initialState,
        currentGame: "wh3" as const,
        currentPreset: { ...initialState.currentPreset, mods },
        ...state,
      },
    },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={localized}>{ui}</localizationContext.Provider>
    </Provider>,
  );
  return store;
};

const modal = () => screen.queryByRole("dialog", { name: localized.lowDetailExclusionsTitle });

describe("low-detail excluded mods", () => {
  it("are chosen from the Play menu and sent with the launch", () => {
    const store = renderWith(<Sidebar />, { lowDetailExcludedMods: ["gone.pack"] });
    const play = document.getElementById("playGame") as HTMLButtonElement;
    fireEvent.contextMenu(play);
    fireEvent.click(screen.getByRole("menuitem", { name: `${localized.chooseLowDetailExclusions} (1)` }));
    const dialog = within(modal() as HTMLElement);
    expect(dialog.getByText(localized.lowDetailExclusionsOff)).toBeInTheDocument();
    // the excluded ones first, installed or not, then the enabled ones
    const boxes = dialog.getAllByRole("checkbox");
    expect(boxes.map((box) => box.closest("label")?.textContent)).toEqual([
      "gone.pack",
      "b_on.packShiny Units",
      "a_off.packOff",
    ]);
    fireEvent.click(boxes[0]);
    fireEvent.change(dialog.getByRole("textbox"), { target: { value: "shiny" } });
    expect(dialog.getAllByRole("checkbox")).toHaveLength(1);
    fireEvent.click(dialog.getByRole("checkbox"));
    expect(store.getState().app.lowDetailExcludedMods).toEqual(["b_on.pack"]);

    fireEvent.keyDown(modal() as HTMLElement, { key: "Escape" });
    expect(modal()).not.toBeInTheDocument();
    fireEvent.click(play);
    expect(startGame.mock.calls[0][2].lowDetailExcludedMods).toEqual(["b_on.pack"]);
  });

  it("are cleared from the Options window, which gets the focus back", () => {
    const store = renderWith(<OptionsMenu />, {
      isLowDetailAssetsEnabled: true,
      lowDetailExcludedMods: ["b_on.pack"],
    });
    fireEvent.click(screen.getByRole("button", { name: new RegExp(localized.options, "i") }));
    fireEvent.click(screen.getByRole("tab", { name: localized.optionsCategoryLaunch }));
    const choose = screen.getByRole("button", { name: `${localized.chooseLowDetailExclusions} (1)` });
    fireEvent.click(choose);
    const dialog = within(modal() as HTMLElement);
    expect(dialog.queryByText(localized.lowDetailExclusionsOff)).not.toBeInTheDocument();
    const clear = dialog.getByRole("button", { name: localized.lowDetailExclusionsClear });
    fireEvent.click(clear);
    expect(store.getState().app.lowDetailExcludedMods).toEqual([]);
    expect(clear).toBeDisabled();
    fireEvent.keyDown(modal() as HTMLElement, { key: "Escape" });
    expect(choose).toHaveFocus();
    expect(choose).toHaveTextContent(localized.chooseLowDetailExclusions);
  });

  it("are saved, restored, empty in older configs, and overridable by app control", () => {
    const store = renderWith(null);
    const saved = { currentPreset: { name: "", mods: [] }, presets: [] };
    store.dispatch(setFromConfig(configWith({ ...saved, lowDetailExcludedMods: ["a.pack"] })));
    expect(selectConfigSavePayload(store.getState().app).config.lowDetailExcludedMods).toEqual(["a.pack"]);
    expect(startGameOptions(store.getState().app).lowDetailExcludedMods).toEqual(["a.pack"]);
    store.dispatch(setFromConfig(configWith(saved)));
    expect(store.getState().app.lowDetailExcludedMods).toEqual([]);

    const state = { ...initialState, currentPreset: { ...initialState.currentPreset, mods } };
    expect(startGameOptions(state, { lowDetailExcludedMods: ["B_on"] }).lowDetailExcludedMods).toEqual(["b_on.pack"]);
    expect(() => startGameOptions(state, { lowDetailExcludedMods: ["nope"] })).toThrow("not found: nope");
  });
});
