import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import localizationContext from "../src/localizationContext";
import GameSwitcher from "../src/components/GameSwitcher";

const previousApi = window.api;

const renderSwitcher = (getInstalledGames: () => Promise<string[]>) => {
  const api = { getInstalledGames: vi.fn(getInstalledGames), requestGameChange: vi.fn() };
  window.api = api as unknown as NonNullable<Window["api"]>;
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: { app: { ...initialState, currentGame: "wh3" as const } },
  });
  render(
    <Provider store={store}>
      <localizationContext.Provider value={{}}>
        <GameSwitcher />
      </localizationContext.Provider>
    </Provider>,
  );
  return api;
};

const switcher = () => screen.getByRole("button", { name: "Switch game: Warhammer 3" });

describe("game switcher", () => {
  afterEach(() => {
    window.api = previousApi;
  });

  it("splits found and missing games and requests the clicked one", async () => {
    const api = renderSwitcher(async () => ["wh2"]);
    fireEvent.click(switcher());
    expect(screen.getByText("Looking for games...")).toBeInTheDocument();
    expect(screen.queryByText("Not found: click to locate")).not.toBeInTheDocument();

    expect(await screen.findByText("Not found: click to locate")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Warhammer 3" })).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByRole("button", { name: "Warhammer 2" }));
    expect(api.requestGameChange).toHaveBeenCalledWith("wh2", expect.anything());
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("closes on Escape and on the current game without switching", () => {
    const api = renderSwitcher(() => new Promise(() => undefined));
    fireEvent.click(switcher());
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(switcher()).toHaveFocus();

    fireEvent.click(switcher());
    fireEvent.click(screen.getByRole("button", { name: "Warhammer 3" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(api.requestGameChange).not.toHaveBeenCalled();
  });

  it("keeps every game selectable when the lookup fails", async () => {
    vi.spyOn(console, "error").mockImplementation(() => undefined);
    renderSwitcher(async () => Promise.reject(new Error("no")));
    fireEvent.click(switcher());
    expect(await screen.findByText("Could not check which games are installed.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Troy" })).toBeInTheDocument();
  });
});
