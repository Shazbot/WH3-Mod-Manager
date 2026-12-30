import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer, { setFromConfig } from "../src/appSlice";
import { startGameOptions } from "../src/appControl/modSelection";
import OptionsMenu from "../src/components/OptionsMenu";
import Sidebar from "../src/components/Sidebar";
import GameLogTab from "../src/components/gameLog/GameLogTab";
import { selectConfigSavePayload } from "../src/config/configSavePayload";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import en from "../locales/en/translation.json";
import { configWith } from "./configFixture";

vi.mock("react-select", () => ({ default: () => <div /> }));
vi.mock("react-select/creatable", () => ({ default: () => <div /> }));

const localized = en as unknown as Record<string, string>;
const options = [
  ["isNativeLoggingEnabled", "nativeLogging", "nativeLoggingTooltip"],
  ["isGameOptimizationsEnabled", "optimizeGame", "optimizeGameTooltip"],
  ["isLowDetailAssetsEnabled", "lowDetailAssets", "lowDetailAssetsTooltip"],
] as const;

const startGame = vi.fn();

beforeEach(() => {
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

describe("game optimization, native logging and low-detail asset options", () => {
  it("offers Troy's five launch options and keeps the two auto-start modes exclusive", () => {
    renderWith(<OptionsMenu />, { currentGame: "troy" });
    fireEvent.click(screen.getByRole("button", { name: new RegExp(localized.options, "i") }));
    fireEvent.click(screen.getByRole("tab", { name: localized.optionsCategoryLaunch }));
    const option = (name: string) => screen.getByRole("checkbox", { name });
    expect(option(en.lowDetailAssets)).toHaveAccessibleDescription(en.lowDetailAssetsTooltipTroy);
    expect(option(en.enableScriptLogging)).toHaveAccessibleDescription(en.enableScriptLoggingTroy);
    expect(option(en.skipIntroMovies)).toBeEnabled();
    expect(screen.queryByRole("checkbox", { name: en.nativeLogging })).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox", { name: en.optimizeGame })).not.toBeInTheDocument();
    const battle = option(en.autoStartCustomBattles);
    const campaign = option(en.autoStartNewCampaign);
    expect(campaign).toHaveAccessibleDescription(`${en.autoStartNewCampaign1} ${en.autoStartNewCampaign2Troy}`);
    fireEvent.click(battle);
    expect(battle).toBeChecked();
    fireEvent.click(campaign);
    expect(campaign).toBeChecked();
    expect(battle).not.toBeChecked();
  });

  it("are toggled from the Play button menu, described for keyboard users, and sent with the launch", () => {
    const store = renderWith(<Sidebar />);
    const play = document.getElementById("playGame") as HTMLButtonElement;
    fireEvent.contextMenu(play);
    const menu = screen.getByRole("menu");

    for (const [key, label, description] of options) {
      const item = within(menu).getByRole("menuitemcheckbox", { name: localized[label] });
      expect(item).toHaveAttribute("aria-checked", "false");
      expect(item).toHaveAccessibleDescription(localized[description]);
      fireEvent.click(item);
      expect(store.getState().app[key]).toBe(true);
      expect(item).toHaveAttribute("aria-checked", "true");
    }

    fireEvent.click(play);
    expect(startGame.mock.calls[0][2]).toMatchObject(Object.fromEntries(options.map(([key]) => [key, true])));
  });

  it("show a tooltip when a menu item gets keyboard focus, above the menu", async () => {
    renderWith(<Sidebar />);
    fireEvent.contextMenu(document.getElementById("playGame") as HTMLButtonElement);
    const item = screen.getByRole("menuitemcheckbox", { name: localized.lowDetailAssets });
    const matches = item.matches.bind(item);
    // jsdom does not track focus-visible, which the tooltip asks for.
    item.matches = (selector: string) => selector === ":focus-visible" || matches(selector);
    fireEvent.focus(item);
    const tooltip = (await screen.findAllByRole("tooltip")).find((element) =>
      element.textContent?.includes(localized.lowDetailAssetsTooltip),
    );
    expect(tooltip).toBeDefined();
    expect(tooltip).toHaveClass("z-300");
    expect(screen.getByRole("menu")).toHaveClass("z-250");
  });

  it("are toggled from the Options window, with the tooltip text visible", () => {
    const store = renderWith(<OptionsMenu />);
    fireEvent.click(screen.getByRole("button", { name: new RegExp(localized.options, "i") }));
    fireEvent.click(screen.getByRole("tab", { name: localized.optionsCategoryLaunch }));

    for (const [key, label, description] of options) {
      const checkbox = screen.getByRole("checkbox", { name: localized[label] });
      expect(checkbox).not.toBeChecked();
      expect(checkbox).toHaveAccessibleDescription(localized[description]);
      // the tooltip text is shown as help under the label
      expect(screen.getByText(localized[description])).toBeVisible();
      fireEvent.click(checkbox);
      expect(store.getState().app[key]).toBe(true);
    }
  });

  const subKeys = ["isLowDetailModAssetsEnabled", "isLowDetailSkipDataModsEnabled"] as const;
  const subLabels = ["lowDetailModAssets", "lowDetailSkipDataMods"] as const;

  it("show the low-detail sub-options in the Play button menu, disabled but kept while the main option is off", () => {
    const store = renderWith(<Sidebar />);
    const play = document.getElementById("playGame") as HTMLButtonElement;
    fireEvent.contextMenu(play);
    const menu = screen.getByRole("menu");
    const item = (label: string) => within(menu).getByRole("menuitemcheckbox", { name: new RegExp(localized[label]) });

    for (const label of subLabels) {
      expect(item(label)).toHaveAttribute("aria-disabled", "true");
      expect(item(label)).toHaveAttribute("aria-checked", "true");
      expect(item(label)).toHaveTextContent(localized.lowDetailSubOptionRequires);
      fireEvent.click(item(label));
    }
    expect(subKeys.map((key) => store.getState().app[key])).toEqual([true, true]);

    fireEvent.click(item("lowDetailAssets"));
    for (const label of subLabels) expect(item(label)).not.toHaveAttribute("aria-disabled");
    fireEvent.click(item("lowDetailModAssets"));
    // the second option also protects game assets, so it stays usable without the first
    expect(item("lowDetailSkipDataMods")).not.toHaveAttribute("aria-disabled");
    fireEvent.click(item("lowDetailSkipDataMods"));
    expect(subKeys.map((key) => store.getState().app[key])).toEqual([false, false]);

    fireEvent.click(play);
    expect(startGame.mock.calls.at(-1)![2]).toMatchObject({
      isLowDetailAssetsEnabled: true,
      isLowDetailModAssetsEnabled: false,
      isLowDetailSkipDataModsEnabled: false,
    });
  });

  it("show the low-detail sub-options in the Options window", () => {
    const store = renderWith(<OptionsMenu />);
    fireEvent.click(screen.getByRole("button", { name: new RegExp(localized.options, "i") }));
    fireEvent.click(screen.getByRole("tab", { name: localized.optionsCategoryLaunch }));
    const box = (label: string) => screen.getByRole("checkbox", { name: new RegExp(localized[label]) });

    for (const label of subLabels) {
      expect(box(label)).toBeDisabled();
      expect(box(label)).toBeChecked();
    }
    fireEvent.click(box("lowDetailAssets"));
    fireEvent.click(box("lowDetailModAssets"));
    expect(box("lowDetailSkipDataMods")).toBeEnabled();
    fireEvent.click(box("lowDetailSkipDataMods"));
    expect(subKeys.map((key) => store.getState().app[key])).toEqual([false, false]);
  });

  it("have low-detail sub-options that are on by default, saved, restored and overridable", () => {
    const store = renderWith(null);
    const read = () => subKeys.map((key) => store.getState().app[key]);
    const saved = { currentPreset: { name: "", mods: [] }, presets: [] };
    store.dispatch(setFromConfig(configWith(saved)));
    expect(read()).toEqual([true, true]);
    const off = { isLowDetailModAssetsEnabled: false, isLowDetailSkipDataModsEnabled: false };
    store.dispatch(setFromConfig(configWith({ ...saved, ...off })));
    expect(read()).toEqual([false, false]);
    expect(selectConfigSavePayload(store.getState().app).config).toMatchObject(off);
    expect(startGameOptions(store.getState().app)).toMatchObject(off);
    expect(
      startGameOptions(store.getState().app, { lowDetailModAssets: true, lowDetailSkipDataMods: true }),
    ).toMatchObject({ isLowDetailModAssetsEnabled: true, isLowDetailSkipDataModsEnabled: true });
  });

  it("are not offered for a game without them", () => {
    renderWith(<Sidebar />, { currentGame: "wh2" });
    fireEvent.contextMenu(document.getElementById("playGame") as HTMLButtonElement);
    for (const label of [...options.map(([, label]) => label), ...subLabels])
      expect(screen.queryByText(localized[label])).not.toBeInTheDocument();
  });

  it("are saved, restored, off in older configs, and overridable by app control", () => {
    const store = renderWith(null);
    const read = () => options.map(([key]) => store.getState().app[key]);
    const saved = { currentPreset: { name: "", mods: [] }, presets: [] };
    store.dispatch(setFromConfig(configWith(saved)));
    expect(read()).toEqual([false, false, false]);
    expect(store.getState().app.disabledGameOptimizations).toEqual([]);

    const enabled = Object.fromEntries(options.map(([key]) => [key, true]));
    store.dispatch(setFromConfig(configWith({ ...saved, ...enabled })));
    expect(read()).toEqual([true, true, true]);
    expect(selectConfigSavePayload(store.getState().app).config).toMatchObject(enabled);

    expect(startGameOptions(store.getState().app)).toMatchObject(enabled);
    expect(
      startGameOptions(store.getState().app, {
        optimizeGame: false,
        nativeLogging: false,
        lowDetailAssets: false,
      }),
    ).toMatchObject(Object.fromEntries(options.map(([key]) => [key, false])));
  });

  it("hide the Script Logs tab notice while native logging turns logging on", () => {
    renderWith(<GameLogTab />, { isNativeLoggingEnabled: true });
    expect(screen.queryByText(/Script logging is off/)).not.toBeInTheDocument();
  });

  it("keep the Script Logs tab notice otherwise", () => {
    renderWith(<GameLogTab />);
    expect(screen.getByText(/Script logging is off/)).toBeInTheDocument();
  });
});
