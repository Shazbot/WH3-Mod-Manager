import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appReducer, { setFilter } from "../src/appSlice";
import initialState from "../src/initialAppState";
import ModRows from "../src/components/ModRows";
import LocalizationContext from "../src/localizationContext";

vi.mock("../src/components/ModDropdown", () => ({
  default: () => null,
}));

// react-virtualized renders nothing at the zero width jsdom reports, so only AutoSizer is replaced.
vi.mock("react-virtualized", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react-virtualized")>();
  return {
    ...actual,
    AutoSizer: ({ children }: { children: (size: { width: number; height: number }) => React.ReactNode }) =>
      children({ width: 800, height: 600 }),
  };
});

const createMod = (name: string, isEnabled: boolean): Mod => ({
  name: `${name}.pack`,
  humanName: `${name} human name`,
  path: `/mods/${name}.pack`,
  imgPath: "",
  workshopId: name,
  isEnabled,
  modDirectory: "/mods",
  isInData: true,
  author: "someone",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: [],
  reqModIdToName: [],
});

const renderList = (isDualModListLayoutEnabled: boolean) => {
  const testStore = configureStore({
    reducer: { app: appReducer },
    preloadedState: {
      app: {
        ...initialState,
        currentTab: "mods" as MainWindowTab,
        isDualModListLayoutEnabled,
        areThumbnailsEnabled: false,
        currentPreset: {
          name: "",
          mods: [createMod("alpha", false), createMod("beta", true), createMod("gamma", true)],
        },
      },
    },
  });
  const scrollRef = React.createRef<HTMLDivElement>();
  render(
    <Provider store={testStore}>
      <LocalizationContext.Provider value={{}}>
        <div ref={scrollRef} id="mod-rows-scroll">
          <ModRows scrollElement={scrollRef} />
        </div>
      </LocalizationContext.Provider>
    </Provider>,
  );

  return {
    filter: (value: string) => act(async () => void testStore.dispatch(setFilter(value))),
    getEnabled: () =>
      testStore
        .getState()
        .app.currentPreset.mods.filter((mod) => mod.isEnabled)
        .map((mod) => mod.name),
    getFilter: () => testStore.getState().app.filter,
  };
};

const getStrip = () => document.getElementById("modFilterStrip");
const getById = (id: string) => document.getElementById(id) as HTMLElement;

describe("filtered mod list", () => {
  beforeEach(() => {
    window.api = { ...window.api, getCustomizableMods: vi.fn() } as unknown as NonNullable<Window["api"]>;
  });

  afterEach(cleanup);

  it("says what the filter shows and hides only while there is one", async () => {
    const list = renderList(false);
    expect(getStrip()).toBeNull();

    await list.filter("beta");

    expect(getStrip()).toHaveTextContent('Showing 1 of 3 mods matching "beta" · 1 enabled mod hidden');
    expect(Array.from(document.querySelectorAll("mark"), (mark) => mark.textContent)).toContain("beta");

    fireEvent.click(within(getStrip() as HTMLElement).getByRole("button", { name: "Clear" }));

    await waitFor(() => expect(getStrip()).toBeNull());
    expect(document.querySelector("mark")).toBeNull();
    expect(list.getFilter()).toBe("");
  });

  it("offers to clear a filter that matches nothing", async () => {
    const list = renderList(false);
    await list.filter("zzz");

    const message = await waitFor(() => within(document.body).getByText('No mods match "zzz"'));
    fireEvent.click(within(message.parentElement as HTMLElement).getByRole("button", { name: "Clear filter" }));

    expect(list.getFilter()).toBe("");
  });

  it("says when the other pane has the matches", async () => {
    const list = renderList(true);
    await waitFor(() => expect(getById("disabledModsPaneScroll")).toBeInTheDocument());

    await list.filter("beta");

    const left = getById("disabledModsPaneScroll");
    expect(left).toHaveTextContent('No mods match "beta"');
    expect(left).toHaveTextContent("1 match in Enabled Mods");
    expect(getById("enabledModsPaneScroll")).not.toHaveTextContent("No mods match");
  });

  it("enables or disables only the shown mods", async () => {
    const list = renderList(true);
    await waitFor(() => expect(getById("disabledModsPaneCaption")).toBeInTheDocument());

    await list.filter("beta");
    const caption = getById("disabledModsPaneCaption");
    expect(caption.title).toBe("Right click to enable or disable the 1 shown mod");

    fireEvent.contextMenu(caption);
    expect(list.getEnabled()).toEqual(["gamma.pack"]);

    fireEvent.contextMenu(caption);
    expect(list.getEnabled()).toEqual(["beta.pack", "gamma.pack"]);

    await list.filter("zzz");
    fireEvent.contextMenu(caption);
    expect(list.getEnabled()).toEqual(["beta.pack", "gamma.pack"]);
  });

  it("says the filter is paused during load order placement", async () => {
    const list = renderList(true);
    await waitFor(() => expect(getById("enabledModsPaneScroll")).toHaveTextContent("beta human name"));
    await list.filter("beta");

    fireEvent.click(getById("load-order-icon-beta.pack"));

    await waitFor(() => expect(getStrip()).toHaveTextContent("Filter paused while placing"));
    expect(document.querySelector("mark")).toBeNull();
  });
});
