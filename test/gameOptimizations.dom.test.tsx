import { readFileSync } from "node:fs";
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
import { gameOptimizations } from "../src/gameOptimizations";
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

const renderWith = (ui: React.ReactNode, state: Partial<AppState> = {}) => {
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: { ...initialState, currentGame: "wh3" as const, ...state } },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={localized}>{ui}</localizationContext.Provider>
    </Provider>,
  );
  return store;
};

const modal = () => screen.queryByRole("dialog", { name: localized.gameOptimizationsTitle });
const checkbox = (key: string) => screen.getByRole("checkbox", { name: localized[key] });
const openFromMenu = () => {
  fireEvent.contextMenu(document.getElementById("playGame") as HTMLButtonElement);
  fireEvent.click(screen.getByRole("menuitem", { name: localized.chooseGameOptimizations }));
};

describe("Choose optimizations", () => {
  it("has the same ids, in the same order, as the option pack writer", () => {
    const source = readFileSync("native/crates/whmm-backend/src/launch_packs.rs", "utf8");
    const table = /const GAME_OPTIMIZATIONS[^=]*=\s*\[([\s\S]*?)\n\];/.exec(source)?.[1] ?? "";
    const ids = [...table.matchAll(/\(\s*"(\w+)",\s*&\[/g)].map((match) => match[1]);
    expect(ids).toEqual(gameOptimizations.filter(({ offByDefault }) => !offByDefault).map(({ id }) => id));
  });

  it("has every text in every locale", () => {
    const keys = gameOptimizations.flatMap(({ label, description, gain, caveat, caveatTooltip, replacedBy }) => [
      label,
      description,
      gain,
      ...(caveat ? [caveat] : []),
      ...(caveatTooltip ? [caveatTooltip] : []),
      ...(replacedBy ? [replacedBy.note] : []),
    ]);
    for (const locale of ["de", "en", "es", "fr", "ja", "ko", "pl", "pt", "ru", "tr", "zh"]) {
      const texts = JSON.parse(readFileSync(`locales/${locale}/translation.json`, "utf8")) as Record<string, string>;
      expect(
        keys.filter((key) => !texts[key]),
        locale,
      ).toEqual([]);
    }
  });

  it("opens from the Play menu, outlives it, toggles, and enables all", () => {
    const store = renderWith(<Sidebar />);
    openFromMenu();
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    const dialog = modal() as HTMLElement;
    expect(within(dialog).getByText(localized.gameOptimizationsOff)).toBeInTheDocument();
    const enableAll = within(dialog).getByRole("button", { name: localized.gameOptimizationsEnableAll });
    expect(enableAll).toBeDisabled();

    const readAhead = checkbox("gameOptReadAhead");
    expect(readAhead).toBeChecked();
    expect(readAhead).toHaveAccessibleDescription(new RegExp(localized.gameOptReadAheadCaveat));
    fireEvent.click(readAhead);
    fireEvent.click(checkbox("gameOptFpCheck"));
    expect(readAhead).not.toBeChecked();
    expect(store.getState().app.disabledGameOptimizations).toEqual(["readAhead", "fpCheck"]);
    fireEvent.click(checkbox("gameOptFpCheck"));
    expect(store.getState().app.disabledGameOptimizations).toEqual(["readAhead"]);

    fireEvent.click(enableAll);
    expect(store.getState().app.disabledGameOptimizations).toEqual([]);
    expect(readAhead).toBeChecked();

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(modal()).not.toBeInTheDocument();
    expect(document.getElementById("playGame")).toHaveFocus();
  });

  it("keeps mimalloc off until it is turned on itself, then saves it and sends it with the launch", () => {
    const store = renderWith(<Sidebar />, { disabledGameOptimizations: ["readAhead"] });
    openFromMenu();
    const mimalloc = checkbox("gameOptMimalloc");
    expect(mimalloc).not.toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: localized.gameOptimizationsEnableAll }));
    expect(mimalloc).not.toBeChecked();
    fireEvent.click(mimalloc);
    expect(mimalloc).toBeChecked();
    expect(store.getState().app.disabledGameOptimizations).toEqual([]);
    expect(startGameOptions(store.getState().app).enabledGameOptimizations).toEqual(["mimalloc"]);

    const { config } = selectConfigSavePayload(store.getState().app);
    expect(config.enabledGameOptimizations).toEqual(["mimalloc"]);
    store.dispatch(setFromConfig(configWith({ ...config, enabledGameOptimizations: undefined })));
    expect(store.getState().app.enabledGameOptimizations).toEqual([]);
    store.dispatch(setFromConfig(configWith({ ...config })));
    expect(store.getState().app.enabledGameOptimizations).toEqual(["mimalloc"]);

    fireEvent.click(document.getElementById("playGame") as HTMLButtonElement);
    expect(startGame.mock.calls[0][2].enabledGameOptimizations).toEqual(["mimalloc"]);
  });

  it("shows what mimalloc replaces as off and unavailable, keeping the saved choice", () => {
    const store = renderWith(<Sidebar />);
    openFromMenu();
    const smallBlocks = checkbox("gameOptSmallBlocks");
    const note = new RegExp(localized.gameOptReplacedByMimalloc);
    expect(smallBlocks).toBeEnabled();
    expect(smallBlocks).toBeChecked();
    expect(smallBlocks).not.toHaveAccessibleDescription(note);

    fireEvent.click(checkbox("gameOptMimalloc"));
    expect(smallBlocks).toBeDisabled();
    expect(smallBlocks).not.toBeChecked();
    expect(smallBlocks).toHaveAccessibleDescription(note);
    expect(store.getState().app.disabledGameOptimizations).toEqual([]);

    fireEvent.click(checkbox("gameOptMimalloc"));
    expect(smallBlocks).toBeEnabled();
    expect(smallBlocks).toBeChecked();
    expect(smallBlocks).not.toHaveAccessibleDescription(note);
  });

  it("opens from the Options window, and Escape closes the dialog but not the window", () => {
    renderWith(<OptionsMenu />, { isGameOptimizationsEnabled: true });
    fireEvent.click(screen.getByRole("button", { name: new RegExp(localized.options, "i") }));
    fireEvent.click(screen.getByRole("tab", { name: localized.optionsCategoryLaunch }));
    const choose = screen.getByRole("button", { name: localized.chooseGameOptimizations });
    fireEvent.click(choose);
    const dialog = modal() as HTMLElement;
    expect(within(dialog).queryByText(localized.gameOptimizationsOff)).not.toBeInTheDocument();

    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(modal()).not.toBeInTheDocument();
    expect(choose).toBeInTheDocument();
    expect(choose).toHaveFocus();
  });

  it("is not offered for a game without it", () => {
    renderWith(<Sidebar />, { currentGame: "wh2" });
    fireEvent.contextMenu(document.getElementById("playGame") as HTMLButtonElement);
    expect(screen.queryByRole("menuitem", { name: localized.chooseGameOptimizations })).not.toBeInTheDocument();
  });

  it("is saved, restored, and sent with the launch", () => {
    const store = renderWith(null);
    const saved = { currentPreset: { name: "", mods: [] }, presets: [] };
    store.dispatch(setFromConfig(configWith({ ...saved, disabledGameOptimizations: ["poolFree"] })));
    expect(selectConfigSavePayload(store.getState().app).config.disabledGameOptimizations).toEqual(["poolFree"]);
    expect(startGameOptions(store.getState().app).disabledGameOptimizations).toEqual(["poolFree"]);

    renderWith(<Sidebar />, { disabledGameOptimizations: store.getState().app.disabledGameOptimizations });
    fireEvent.click(document.getElementById("playGame") as HTMLButtonElement);
    expect(startGame.mock.calls[0][2].disabledGameOptimizations).toEqual(["poolFree"]);
  });
});
