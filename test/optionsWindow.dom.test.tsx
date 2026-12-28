import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import OptionsMenu from "../src/components/OptionsMenu";
import { optionCategories, optionRegistry } from "../src/components/options/registry";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import en from "../locales/en/translation.json";
import de from "../locales/de/translation.json";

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

let actions: { type: string; payload?: unknown }[] = [];

const renderMenu = (state: Partial<AppState> = {}, strings: Record<string, string> = localized) => {
  actions = [];
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: { ...initialState, currentGame: "wh3" as const, ...state } },
    middleware: (getDefault) =>
      getDefault({ serializableCheck: false, immutableCheck: false }).concat(() => (next) => (action) => {
        actions.push(action as { type: string; payload?: unknown });
        return next(action);
      }),
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={strings}>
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
/** A row's short button, named after the row as well. */
const action = (actionKey: string, rowKey: string) =>
  screen.queryByRole("button", { name: `${localized[actionKey]} ${localized[rowKey]}` });
const searchBox = () => screen.getByRole("searchbox", { name: localized.optionsSearch });
const search = (value: string) => fireEvent.change(searchBox(), { target: { value } });
const checkbox = (key: string) => screen.queryByRole("checkbox", { name: localized[key] });
const choose = (rowKey: string, choice: "optionsEnabledMods" | "optionsAllMods") =>
  within(screen.getByRole("group", { name: localized[rowKey] })).getByRole("button", { name: localized[choice] });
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
      for (const key of ["forceReDownload", "forceResubscribe"]) {
        expect(!!screen.queryByRole("group", { name: localized[key] })).toBe(expected);
      }
      showCategory("optionsCategoryShare");
      for (const [actionKey, rowKey] of [
        ["optionsActionCreate", "createSteamCollection"],
        ["optionsActionImport", "importSteamCollection"],
      ])
        expect(!!action(actionKey, rowKey)).toBe(expected);
      expect(action("optionsActionOpen", "shareModLists")).toBeInTheDocument();
      cleanup();
    }
  });

  it("offers a game only its own launch options", () => {
    renderMenu({ currentGame: "attila" });
    openWindow();
    showCategory("optionsCategoryLaunch");
    expect(screen.getByRole("checkbox", { name: localized.enableScriptLogging })).toBeInTheDocument();
    for (const key of ["optimizeGame", "lowDetailAssets", "nativeLogging", "skipIntroMovies"]) {
      expect(screen.queryByRole("checkbox", { name: localized[key] })).not.toBeInTheDocument();
    }
  });

  it("has no launch category for a game without launch options", () => {
    renderMenu({ currentGame: "rome2" });
    openWindow();
    expect(screen.queryByRole("tab", { name: localized.optionsCategoryLaunch })).not.toBeInTheDocument();
    expect(tab("optionsCategoryModders")).toBeInTheDocument();
  });

  it("moves between categories with the arrow keys and remembers the last one", () => {
    renderMenu();
    openWindow();
    showCategory("optionsCategoryGeneral");
    fireEvent.keyDown(tab("optionsCategoryGeneral"), { key: "ArrowDown" });
    expect(tab("optionsCategoryModList")).toHaveFocus();
    expect(tab("optionsCategoryModList")).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(tab("optionsCategoryModList"), { key: "End" });
    expect(tab("about")).toHaveFocus();
    pressEscape();
    openWindow();
    expect(tab("about")).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("link", { name: "GitHub" })).toBeInTheDocument();
    expect(searchBox()).toHaveFocus();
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

  it("finds an option by search and toggles it, until a category is chosen", () => {
    const store = renderMenu();
    openWindow();
    expect(searchBox()).toHaveFocus();
    search("intro movies");
    expect(screen.getByRole("region", { name: localized.optionsSearch })).toBeInTheDocument();
    expect(screen.queryByRole("tabpanel")).not.toBeInTheDocument();
    for (const item of screen.getAllByRole("tab")) {
      expect(item).toHaveAttribute("aria-selected", "false");
      expect(item).not.toHaveAttribute("aria-controls");
    }
    expect(screen.getByRole("heading", { name: localized.optionsCategoryLaunch })).toBeInTheDocument();
    fireEvent.click(checkbox("skipIntroMovies") as HTMLElement);
    expect(store.getState().app.isSkipIntroMoviesEnabled).toBe(true);

    showCategory("optionsCategoryGeneral");
    expect(searchBox()).toHaveValue("");
    expect(screen.getByRole("tabpanel")).toBeInTheDocument();
    expect(checkbox("skipIntroMovies")).not.toBeInTheDocument();
  });

  it("searches section titles, category names and the labels inside grouped options", () => {
    renderMenu();
    openWindow();
    search(localized.extraColumns);
    expect(checkbox("modAuthorColumn")).toBeInTheDocument();
    search(localized.optionsCategoryShare);
    expect(action("optionsActionCopy", "copyModList")).toBeInTheDocument();
    search(localized.automaticWorkshopStagingDisabled + " " + localized.automaticallyCopyWorkshopModsOnStart);
    expect(screen.getByRole("radio", { name: localized.automaticallyCopyWorkshopModsOnStart })).toBeInTheDocument();
    search("merge compatible meshes");
    expect(screen.getByRole("radio", { name: localized.automaticallyCopyWorkshopModsOnStart })).toBeInTheDocument();
    search("zzzz");
    expect(screen.getByRole("status")).toHaveTextContent(localized.optionsNoResults);
  });

  it("lists every sub-option after its parent, and finds the two together", () => {
    for (const [index, option] of optionRegistry.entries()) {
      if (!option.parent) continue;
      const parent = optionRegistry.findIndex((other) => other.id === option.parent);
      expect(parent).toBeGreaterThanOrEqual(0);
      expect(parent).toBeLessThan(index);
      // Only the parent and its other sub-options come before it.
      for (const between of optionRegistry.slice(parent + 1, index)) expect(between.parent).toBeTruthy();
    }

    renderMenu({ isFeaturesForModdersEnabled: true });
    openWindow();
    search(localized.prefixForModders);
    expect(screen.getByRole("textbox", { name: localized.prefixForModders })).toBeInTheDocument();
    expect(checkbox("featuresForModders")).toBeInTheDocument();
    expect(checkbox("compressModsOnUpload")).not.toBeInTheDocument();
  });

  it("finds options by their English text while another language shows", () => {
    const german = de as unknown as Record<string, string>;
    renderMenu({}, german);
    fireEvent.click(screen.getByRole("button", { name: german.otherOptions }));
    const box = screen.getByRole("searchbox", { name: german.optionsSearch });
    for (const value of [localized.skipIntroMovies, german.skipIntroMovies]) {
      fireEvent.change(box, { target: { value } });
      expect(screen.getByRole("checkbox", { name: german.skipIntroMovies })).toBeInTheDocument();
    }
  });

  it("leaves options that are not offered out of the results", () => {
    renderMenu({ appFolderPaths: { ...initialState.appFolderPaths, store: "epic" } });
    openWindow();
    search(localized.forceReDownload);
    expect(screen.queryByRole("group", { name: localized.forceReDownload })).not.toBeInTheDocument();
    search(localized.prefixForModders);
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    cleanup();

    renderMenu({ currentGame: "attila" });
    openWindow();
    search(localized.optimizeGame);
    expect(checkbox("optimizeGame")).not.toBeInTheDocument();
  });

  it("clears the search on the first Escape and closes on the next, child dialogs first", () => {
    renderMenu({ isGameOptimizationsEnabled: true });
    openWindow();
    search(localized.optimizeGame);
    fireEvent.click(button("chooseGameOptimizations") as HTMLElement);
    const dialog = () => screen.queryByRole("dialog", { name: localized.gameOptimizationsTitle });

    pressEscape();
    expect(dialog()).not.toBeInTheDocument();
    expect(searchBox()).toHaveValue(localized.optimizeGame);

    pressEscape();
    expect(searchBox()).toHaveValue("");
    expect(searchBox()).toHaveFocus();
    expect(optionsWindow()).toBeInTheDocument();

    pressEscape();
    expect(optionsWindow()).not.toBeInTheDocument();
    expect(openButton()).toHaveFocus();
  });

  const mod = (name: string, extra: Partial<Mod> = {}) =>
    ({
      name,
      path: `C:\\content\\${name}`,
      workshopId: `id-${name}`,
      isEnabled: false,
      isInData: false,
      ...extra,
    }) as Mod;
  const enabled = mod("on.pack", { isEnabled: true });
  const disabled = mod("off.pack");
  const inData = mod("data.pack", { isEnabled: true, isInData: true });
  const mods = [enabled, disabled, inData];
  const withMods: Partial<AppState> = {
    allMods: mods,
    currentPreset: { ...initialState.currentPreset, mods },
    isAdmin: true,
  };

  it("acts on the enabled or all mods, with Shift-click taking all of them", () => {
    renderMenu(withMods);
    openWindow();
    showCategory("optionsCategoryFolders");
    const api = window.api as unknown as Record<string, ReturnType<typeof vi.fn>>;
    const run = (rowKey: string, spy: ReturnType<typeof vi.fn>) =>
      [
        () => fireEvent.click(choose(rowKey, "optionsEnabledMods")),
        () => fireEvent.click(choose(rowKey, "optionsEnabledMods"), { shiftKey: true }),
        () => fireEvent.click(choose(rowKey, "optionsAllMods")),
      ].map((click) => {
        spy.mockClear();
        click();
        return spy.mock.calls[0];
      });

    expect(run("forceReDownload", api.forceDownloadMods)).toEqual([
      [["id-on.pack"]],
      [["id-on.pack", "id-off.pack"]],
      [["id-on.pack", "id-off.pack"]],
    ]);
    expect(run("copyToData", api.copyToData)).toEqual([[[enabled.path, inData.path]], [], []]);

    actions = [];
    expect(run("createSymLinks", api.copyToDataAsSymbolicLink)).toEqual([[[enabled.path]], [], []]);
    expect(actions).toEqual([{ type: "app/queueDataModsToEnableByName", payload: ["on.pack"] }]);
  });

  it("asks before resubscribing to the enabled or all mods", () => {
    renderMenu(withMods);
    openWindow();
    showCategory("optionsCategoryFolders");
    const resubscribe = window.api!.forceResubscribeMods as ReturnType<typeof vi.fn>;
    for (const [choice, expected] of [
      ["optionsEnabledMods", [enabled]],
      ["optionsAllMods", [enabled, disabled]],
    ] as const) {
      resubscribe.mockClear();
      fireEvent.click(choose("forceResubscribe", choice));
      expect(resubscribe).not.toHaveBeenCalled();
      fireEvent.click(button("forceResubscribeContinue") as HTMLElement);
      expect(resubscribe.mock.calls).toEqual([[expected]]);
    }
  });

  it("copies the enabled or all mods to a new folder", async () => {
    stubs.selectDirectory = vi.fn(async () => "D:\\target");
    stubs.copyModsToNewCustomFolder = vi.fn(async () => ({ success: true, copied: [] }));
    renderMenu(withMods);
    openWindow();
    showCategory("optionsCategoryFolders");
    for (const [choice, options, expected] of [
      ["optionsEnabledMods", {}, [enabled, inData]],
      ["optionsEnabledMods", { shiftKey: true }, mods],
      ["optionsAllMods", {}, mods],
    ] as const) {
      (stubs.copyModsToNewCustomFolder as ReturnType<typeof vi.fn>).mockClear();
      await act(async () => {
        fireEvent.click(choose("copyModsToFolder", choice), options);
      });
      expect(stubs.copyModsToNewCustomFolder).toHaveBeenCalledWith({
        destinationPath: "D:\\target",
        modPaths: expected.map((copied) => copied.path),
        overwrite: false,
      });
    }
  });

  it("bisects with or without dependency checks", () => {
    renderMenu(withMods);
    openWindow();
    showCategory("optionsCategoryTroubleshooting");
    const bisected = () =>
      actions.filter((action) => action.type === "app/createBisectedModListPresets").at(-1)?.payload;
    const click = (key: string, options = {}) => fireEvent.click(button(key) as HTMLElement, options);

    click("optionsActionBisect");
    expect(bisected()).toEqual({ isRandom: false, ignoreDependencies: false });
    click("optionsActionBisectRandomly", { shiftKey: true });
    expect(bisected()).toEqual({ isRandom: true, ignoreDependencies: true });
    fireEvent.click(checkbox("optionsIgnoreDependencies") as HTMLElement);
    click("optionsActionBisect");
    expect(bisected()).toEqual({ isRandom: false, ignoreDependencies: true });
    click("optionsActionBisectRandomly");
    expect(bisected()).toEqual({ isRandom: true, ignoreDependencies: true });
  });

  it("copies a log path from its own button or by Shift-clicking the open button", async () => {
    const openDiagnosticPath = vi.fn(async () => ({ success: true, path: "C:\\log" }));
    stubs.openDiagnosticPath = openDiagnosticPath;
    renderMenu({ appFolderPaths: { ...initialState.appFolderPaths, gamePath: "C:\\game" } });
    openWindow();
    showCategory("optionsCategoryTroubleshooting");

    for (const [key, target] of [
      ["openMainLog", "appLogFile"],
      ["openLogsFolder", "appLogsFolder"],
      ["openLatestGameLog", "latestGameScriptLog"],
    ]) {
      const group = within(screen.getByRole("group", { name: localized[key] }));
      openDiagnosticPath.mockClear();
      await act(async () => {
        fireEvent.click(group.getByRole("button", { name: localized[key] }));
        fireEvent.click(group.getByRole("button", { name: localized[key] }), { shiftKey: true });
        fireEvent.click(group.getByRole("button", { name: localized.optionsCopyPath }));
      });
      expect(openDiagnosticPath.mock.calls).toEqual([
        [target, false],
        [target, true],
        [target, true],
      ]);
    }
  });
});
