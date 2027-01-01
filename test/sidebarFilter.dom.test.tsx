import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import Sidebar from "../src/components/Sidebar";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";

vi.mock("react-select", () => ({ default: () => <div /> }));
vi.mock("react-select/creatable", () => ({ default: () => <div /> }));

beforeEach(() => {
  // Every call the sidebar makes is irrelevant here: subscriptions return an unsubscribe.
  const stubs: Record<string, unknown> = {};
  window.api = new Proxy(stubs, {
    get: (target, key: string) =>
      (target[key] ??= key.startsWith("on") ? vi.fn(() => () => undefined) : vi.fn(async () => ({ logs: [] }))),
  }) as unknown as NonNullable<Window["api"]>;
});

afterEach(cleanup);

const renderSidebar = () => {
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: initialState },
    middleware: (getDefault) => getDefault({ serializableCheck: false, immutableCheck: false }),
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={{}}>
        <Sidebar />
      </localizationContext.Provider>
    </Provider>,
  );
  const input = document.getElementById("filterInput") as HTMLInputElement;
  const type = (value: string) => fireEvent.change(input, { target: { value } });
  return { store, input, type };
};

const queryClearButton = () => screen.queryByRole("button", { name: "Clear filter" });

describe("sidebar mod filter", () => {
  it("has a clear button only while there is text, which gives the input its focus back", () => {
    const { store, input, type } = renderSidebar();
    expect(queryClearButton()).toBeNull();

    type("abc");
    fireEvent.click(queryClearButton() as HTMLElement);

    expect(store.getState().app.filter).toBe("");
    expect(input).toHaveFocus();
    expect(queryClearButton()).toBeNull();
  });

  it("clears on Escape, and lets Escape through once empty or while composing", () => {
    const { store, input, type } = renderSidebar();
    const onDocumentKeyDown = vi.fn();
    document.addEventListener("keydown", onDocumentKeyDown);

    type("abc");
    fireEvent.keyDown(input, { key: "Escape", isComposing: true });
    expect(store.getState().app.filter).toBe("abc");
    onDocumentKeyDown.mockClear();

    fireEvent.keyDown(input, { key: "Escape" });
    expect(store.getState().app.filter).toBe("");
    expect(onDocumentKeyDown).not.toHaveBeenCalled();

    fireEvent.keyDown(input, { key: "Escape" });
    expect(onDocumentKeyDown).toHaveBeenCalledOnce();

    document.removeEventListener("keydown", onDocumentKeyDown);
  });
});
