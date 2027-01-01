import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { Provider } from "react-redux";
import { describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import ModDropdownOptions from "../src/components/ModDropdownOptions";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import enTranslation from "../locales/en/translation.json";

vi.mock("../src/components/RenameModal", () => ({
  default: () => null,
}));

vi.mock("flowbite-react", () => ({
  Tooltip: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

vi.mock("../src/components/SidebarTooltip", () => ({
  default: ({ children }: { children: React.ReactNode }) => <>{children}</>,
}));

const createMod = (overrides: Partial<Mod>): Mod => ({
  name: "example.pack",
  humanName: "Example Mod",
  path: "/workshop/123/example.pack",
  imgPath: "",
  workshopId: "123",
  isEnabled: true,
  modDirectory: "/workshop/123",
  isInData: false,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: [],
  reqModIdToName: [],
  ...overrides,
});

describe("ModDropdownOptions", () => {
  it("removes the closed action list without unmounting its confirmation dialog", () => {
    const dataMod = createMod({ isInData: true, sourceKind: "data" });
    const store = configureStore({ reducer: { app: appReducer } });
    const content = (isOpen: boolean) => (
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mod={dataMod} mods={[dataMod]} isMenuOpen={isOpen} />
        </localizationContext.Provider>
      </Provider>
    );
    const view = render(content(true));
    fireEvent.click(screen.getByText(enTranslation.deleteMod));
    expect(screen.getByRole("dialog")).toBeVisible();

    view.rerender(content(false));
    expect(screen.queryByText(enTranslation.showInExplorer)).not.toBeInTheDocument();
    const dialog = screen.getByRole("dialog");
    expect(dialog).toBeVisible();
    fireEvent.click(within(dialog).getByRole("button", { name: enTranslation.cancel }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("resubscribes the matching Workshop mod when opened for a data copy", () => {
    const workshopMod = createMod({});
    const dataMod = createMod({
      path: "/game/data/example.pack",
      modDirectory: "/game/data",
      isInData: true,
      sourceId: "data",
      sourceKind: "data",
    });
    const forceResubscribeMods = vi.fn();
    window.api = {
      ...window.api,
      forceResubscribeMods,
    } as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          allMods: [dataMod, workshopMod],
        },
      },
    });

    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mod={dataMod} mods={[dataMod, workshopMod]} />
        </localizationContext.Provider>
      </Provider>,
    );

    fireEvent.click(screen.getByText(enTranslation.forceResubscribe));

    expect(forceResubscribeMods).toHaveBeenCalledWith([workshopMod]);
  });

  it("shows only actions valid for every selected mod and applies shared actions to all of them", () => {
    const dataMod = createMod({
      name: "data.pack",
      path: "/game/data/data.pack",
      isInData: true,
      sourceId: "data",
      sourceKind: "data",
    });
    const workshopMod = createMod({
      name: "workshop.pack",
      path: "/workshop/456/workshop.pack",
      workshopId: "456",
    });
    const openFolderInExplorer = vi.fn();
    window.api = {
      ...window.api,
      openFolderInExplorer,
    } as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          allMods: [dataMod, workshopMod],
        },
      },
    });

    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mods={[dataMod, workshopMod]} selectedMods={[dataMod, workshopMod]} />
        </localizationContext.Provider>
      </Provider>,
    );

    expect(screen.getByText(enTranslation.showInExplorer)).toBeInTheDocument();
    expect(screen.queryByText(enTranslation.goToWorkshopPage)).not.toBeInTheDocument();
    expect(screen.queryByText(enTranslation.renamePackedFiles)).not.toBeInTheDocument();
    expect(screen.queryByText(enTranslation.copyModToData)).not.toBeInTheDocument();
    expect(screen.queryByText(enTranslation.updateMod)).not.toBeInTheDocument();

    fireEvent.click(screen.getByText(enTranslation.showInExplorer));

    expect(openFolderInExplorer).toHaveBeenCalledTimes(2);
    expect(openFolderInExplorer).toHaveBeenNthCalledWith(1, dataMod.path);
    expect(openFolderInExplorer).toHaveBeenNthCalledWith(2, workshopMod.path);
  });

  it("opens every selected mod in the shared viewer or in a window of its own", () => {
    const first = createMod({ name: "first.pack", path: "/game/data/first.pack" });
    const second = createMod({ name: "second.pack", path: "/game/data/second.pack" });
    const requestOpenModInViewer = vi.fn();
    window.api = { ...window.api, requestOpenModInViewer } as NonNullable<Window["api"]>;
    const store = configureStore({ reducer: { app: appReducer } });
    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mods={[first, second]} selectedMods={[first, second]} />
        </localizationContext.Provider>
      </Provider>,
    );

    fireEvent.click(screen.getByText(enTranslation.openInViewer));
    expect(requestOpenModInViewer.mock.calls).toEqual([[first.path], [second.path]]);

    requestOpenModInViewer.mockClear();
    fireEvent.click(screen.getByText(enTranslation.openInViewerNewWindow));
    expect(requestOpenModInViewer.mock.calls).toEqual([
      [first.path, "new"],
      [second.path, "new"],
    ]);
  });

  it("compares a custom copy with its matching Workshop file byte-for-byte", async () => {
    const workshopMod = createMod({});
    const customMod = createMod({
      path: "/custom/example.pack",
      modDirectory: "/custom",
      sourceId: "custom-1",
      sourceKind: "custom",
    });
    const compareModsByteForByte = vi.fn().mockResolvedValue({ success: true, identical: true });
    window.api = {
      ...window.api,
      compareModsByteForByte,
    } as NonNullable<Window["api"]>;
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: {
        app: {
          ...initialState,
          allMods: [customMod, workshopMod],
        },
      },
    });

    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mod={customMod} mods={[customMod, workshopMod]} />
        </localizationContext.Provider>
      </Provider>,
    );

    fireEvent.click(screen.getByText(enTranslation.compareToWorkshop));

    await waitFor(() => expect(compareModsByteForByte).toHaveBeenCalledWith(customMod.path, workshopMod.path));
    expect(store.getState().app.toasts.at(-1)).toMatchObject({
      type: "success",
      messages: [enTranslation.modMatchesWorkshop],
    });
  });

  it("does not offer a Workshop comparison without a matching Workshop copy", () => {
    const dataMod = createMod({
      path: "/game/data/example.pack",
      modDirectory: "/game/data",
      isInData: true,
      sourceId: "data",
      sourceKind: "data",
    });
    const store = configureStore({
      reducer: { app: appReducer },
      preloadedState: { app: { ...initialState, allMods: [dataMod] } },
    });

    render(
      <Provider store={store}>
        <localizationContext.Provider value={enTranslation}>
          <ModDropdownOptions mod={dataMod} mods={[dataMod]} />
        </localizationContext.Provider>
      </Provider>,
    );

    expect(screen.queryByText(enTranslation.compareToWorkshop)).not.toBeInTheDocument();
  });
});
