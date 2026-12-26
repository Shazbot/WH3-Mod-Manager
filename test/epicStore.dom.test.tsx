import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { act, render, screen } from "@testing-library/react";
import { Provider } from "react-redux";
import { describe, expect, it, vi } from "vitest";

import appReducer, { setAppFolderPaths } from "../src/appSlice";
import GamePathsSetup from "../src/components/GamePathsSetup";
import ModDropdownOptions from "../src/components/ModDropdownOptions";
import { areGameFoldersConfigured, type GameFolderPaths } from "../src/gameFolderPaths";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import { getModFolderPathsBySourceId, normalizeModSourceOrder } from "../src/modSources";
import enTranslation from "../locales/en/translation.json";

vi.mock("../src/components/RenameModal", () => ({ default: () => null }));
vi.mock("flowbite-react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("flowbite-react")>()),
  Tooltip: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

const steam: GameFolderPaths = {
  gamePath: "C:\\steam\\wh3",
  dataFolder: "C:\\steam\\wh3\\data",
  contentFolder: "C:\\steam\\workshop",
  modSourceOrder: ["data", "workshop"],
};
const epic: GameFolderPaths = {
  store: "epic",
  gamePath: "C:\\epic\\Troy",
  dataFolder: "C:\\epic\\Troy\\data",
  contentFolder: "",
  modSourceOrder: ["data", "epicMods", "workshop"],
};

const mod: Mod = {
  name: "example.pack",
  humanName: "Example Mod",
  path: "C:\\steam\\workshop\\123\\example.pack",
  imgPath: "",
  workshopId: "123",
  isEnabled: true,
  modDirectory: "C:\\steam\\workshop\\123",
  isInData: false,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: [],
  reqModIdToName: [],
};

const createStore = () =>
  configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: { ...initialState, appFolderPaths: steam, allMods: [mod] } },
  });

describe("Epic Games Store", () => {
  it("is configured without a content folder, unlike Steam", () => {
    expect(areGameFoldersConfigured(epic)).toBe(true);
    expect(areGameFoldersConfigured({ ...steam, contentFolder: "" })).toBe(false);
    expect(areGameFoldersConfigured({ ...epic, dataFolder: "" })).toBe(false);
  });

  it("has its mods folder as an implicit source after Data", () => {
    expect(normalizeModSourceOrder({ store: "epic" }, false)).toEqual(["data", "epicMods", "workshop"]);
    expect(normalizeModSourceOrder({ modSourceOrder: ["data", "epicMods"] }, false)).toEqual(["data", "workshop"]);
    expect(getModFolderPathsBySourceId(epic).get("epicMods")).toBe("C:\\epic\\Troy\\mods");
    expect(getModFolderPathsBySourceId(steam).has("epicMods")).toBe(false);
  });

  it("keeps no content folder from the game left, and gets it back", () => {
    const store = createStore();
    store.dispatch(setAppFolderPaths(epic));
    expect(store.getState().app.appFolderPaths).toMatchObject({ store: "epic", contentFolder: "" });
    store.dispatch(setAppFolderPaths(steam));
    expect(store.getState().app.appFolderPaths.store).toBeUndefined();
    expect(store.getState().app.appFolderPaths.contentFolder).toBe(steam.contentFolder);
  });

  it("offers Steam actions only for a Steam game", () => {
    const store = createStore();
    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mod={mod} mods={[mod]} />
        </localizationContext.Provider>
      </Provider>,
    );
    expect(screen.getByText(enTranslation.forceResubscribe)).toBeInTheDocument();
    act(() => void store.dispatch(setAppFolderPaths(epic)));
    expect(screen.queryByText(enTranslation.forceResubscribe)).not.toBeInTheDocument();
    act(() => void store.dispatch(setAppFolderPaths(steam)));
    expect(screen.getByText(enTranslation.forceResubscribe)).toBeInTheDocument();
  });

  it("shows the store and no content folder in the folder dialog", () => {
    const store = createStore();
    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <GamePathsSetup isOpen={true} setIsOpen={() => {}} />
        </localizationContext.Provider>
      </Provider>,
    );
    expect(screen.getByDisplayValue(steam.contentFolder!)).toBeInTheDocument();
    act(() => void store.dispatch(setAppFolderPaths(epic)));
    expect(document.body.textContent).toContain("Epic Games Store");
    expect(document.body.textContent).toContain(enTranslation.epicNoContentFolder);
    expect(screen.queryByDisplayValue(steam.contentFolder!)).not.toBeInTheDocument();
    expect(document.body.textContent).not.toContain(enTranslation.selectContentFolder);
  });
});
