import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, cleanup, fireEvent, render, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import ModRows from "../src/components/ModRows";
import LocalizationContext from "../src/localizationContext";
import { SortingType } from "../src/utility/modRowSorting";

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

const mod: Mod = {
  name: "alpha.pack",
  humanName: "alpha human name",
  path: "/mods/alpha.pack",
  imgPath: "",
  workshopId: "alpha",
  isEnabled: false,
  modDirectory: "/mods",
  isInData: true,
  author: "alpha author",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: [],
  reqModIdToName: [],
};

/** jsdom stamps events with Date.now(), so moving it is what spaces the focus and the presses apart. */
let now = 1_000_000;
const wait = (ms: number) => {
  now += ms;
};

const renderList = async (isDualModListLayoutEnabled: boolean) => {
  const testStore = configureStore({
    reducer: { app: appReducer },
    preloadedState: {
      app: {
        ...initialState,
        currentTab: "mods" as MainWindowTab,
        isDualModListLayoutEnabled,
        areThumbnailsEnabled: false,
        modRowsSortingType: SortingType.Ordered,
        currentPreset: { name: "", mods: [mod] },
      },
    },
  });
  const scrollRef = React.createRef<HTMLDivElement>();
  const utils = render(
    <Provider store={testStore}>
      <LocalizationContext.Provider value={{}}>
        <div ref={scrollRef} id="mod-rows-scroll">
          <ModRows scrollElement={scrollRef} />
        </div>
      </LocalizationContext.Provider>
    </Provider>,
  );
  await waitFor(() => expect(utils.queryByText("alpha human name")).toBeInTheDocument());

  return {
    /** The row's name label, looked up each time because toggling moves the row between the panes. */
    name: () => within(utils.container).getByText("alpha human name"),
    isEnabled: () => testStore.getState().app.currentPreset.mods[0].isEnabled,
  };
};

// jsdom has no PointerEvent constructor to carry the button, so a MouseEvent of the same type is used.
const press = (target: Element, button = 0) =>
  fireEvent(target, new MouseEvent("pointerdown", { bubbles: true, button }));
const release = (target: Element, detail = 1) => act(async () => void fireEvent.click(target, { detail }));
const click = async (target: Element) => {
  press(target);
  await release(target);
};

describe.each([
  ["dual layout", true],
  ["wide list", false],
])("activation click guard, %s", (_name, isDual) => {
  beforeEach(() => {
    now = 1_000_000;
    vi.spyOn(Date, "now").mockImplementation(() => now);
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    window.api = { ...window.api, getCustomizableMods: vi.fn() } as unknown as NonNullable<Window["api"]>;
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("cancels the press that follows the focus, and lets the next one through", async () => {
    const list = await renderList(isDual);

    fireEvent.focus(window);
    wait(20);
    await click(list.name());
    expect(list.isEnabled()).toBe(false);

    wait(500);
    await click(list.name());
    expect(list.isEnabled()).toBe(true);
  });

  it("cancels a press that arrives before the focus", async () => {
    const list = await renderList(isDual);

    press(list.name());
    fireEvent.focus(window);
    await release(list.name());
    expect(list.isEnabled()).toBe(false);

    wait(500);
    await click(list.name());
    expect(list.isEnabled()).toBe(true);
  });

  it("cancels an activation press however long it is held", async () => {
    const list = await renderList(isDual);

    fireEvent.focus(window);
    press(list.name());
    wait(5000);
    await release(list.name());

    expect(list.isEnabled()).toBe(false);
  });

  it("does not block the keyboard, even after a cancelled press that never clicked", async () => {
    const list = await renderList(isDual);

    press(list.name());
    // What Space on the checkbox dispatches: a click with no pointer press and no click count.
    await act(async () => void fireEvent.click(document.querySelector("input[type='checkbox']") as HTMLElement));

    expect(list.isEnabled()).toBe(true);
  });

  it("toggles on the first press of a window that was focused all along", async () => {
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const list = await renderList(isDual);

    await click(list.name());

    expect(list.isEnabled()).toBe(true);
  });

  it("swallows the double-click whose first click was cancelled", async () => {
    const list = await renderList(isDual);
    const onDoubleClick = vi.fn();
    document.body.addEventListener("dblclick", onDoubleClick);

    fireEvent.focus(window);
    await click(list.name());
    wait(200);
    press(list.name());
    fireEvent.doubleClick(list.name(), { detail: 2 });
    expect(onDoubleClick).not.toHaveBeenCalled();

    wait(1000);
    await click(list.name());
    fireEvent.doubleClick(list.name(), { detail: 2 });
    expect(onDoubleClick).toHaveBeenCalledOnce();

    document.body.removeEventListener("dblclick", onDoubleClick);
  });
});
