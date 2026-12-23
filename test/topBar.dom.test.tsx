import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import appReducer from "../src/appSlice";
import initialState from "../src/initialAppState";
import TopBar from "../src/components/TopBar";

const renderTopBar = () =>
  render(
    <Provider store={configureStore({ reducer: { app: appReducer }, preloadedState: { app: initialState } })}>
      <TopBar />
    </Provider>,
  );

describe("title bar dragging", () => {
  afterEach(() => {
    delete window.whmmWindowControls;
  });

  it("drags the Tauri strip through the Tauri attribute only, with the buttons outside it", () => {
    window.whmmWindowControls = { minimize: () => {}, toggleMaximize: () => {}, close: () => {} };
    const { container } = renderTopBar();

    expect(container.querySelector(".electron-title-drag")).toBeNull();
    const region = container.querySelector("[data-tauri-drag-region]");
    expect(region).not.toBeNull();
    for (const name of ["Minimize", "Maximize or restore", "Close"])
      expect(region?.contains(screen.getByRole("button", { name }))).toBe(false);
  });

  it("keeps the CSS drag area in Electron", () => {
    const { container } = renderTopBar();

    expect(container.querySelectorAll(".electron-title-drag")).toHaveLength(2);
    expect(container.querySelector("[data-tauri-drag-region]")).toBeNull();
  });
});
