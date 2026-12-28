import React from "react";
import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ModDropdown from "../src/components/ModDropdown";

vi.mock("../src/components/ModDropdownOptions", () => ({ default: () => null }));

const rect = (x: number, y: number, width: number, height: number): DOMRect => new DOMRect(x, y, width, height);

const mod = { name: "example.pack" } as Mod;
const menu = () => document.getElementById("modDropdown")!;

let menuWidth: number;
let menuHeight: number;

const viewport = (width: number, height: number) => {
  vi.stubGlobal("innerWidth", width);
  vi.stubGlobal("innerHeight", height);
};

const renderMenu = (x: number, y: number, referenceElement?: HTMLElement) =>
  render(<ModDropdown isOpen positionX={x} positionY={y} mod={mod} mods={[mod]} referenceElement={referenceElement} />);

describe("ModDropdown viewport positioning", () => {
  beforeEach(() => {
    menuWidth = 208;
    menuHeight = 240;
    viewport(800, 640);
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      return this.id === "modDropdown" ? rect(0, 0, menuWidth, menuHeight) : rect(0, 0, 0, 0);
    });
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("keeps a short menu at the pointer when it fits", () => {
    renderMenu(180, 90);
    expect(menu()).toHaveStyle({ left: "180px", top: "90px" });
  });

  it("flips a short menu above the pointer and keeps it inside the right edge", () => {
    renderMenu(730, 550);
    expect(menu()).toHaveStyle({ left: "584px", top: "310px" });
  });

  it("caps the menu to the usable area below the title bar and permits scrolling", () => {
    // jsdom does not calculate layout; the style contract is checked separately from positioning.
    menuHeight = 596;
    renderMenu(180, 400);
    expect(menu()).toHaveStyle({ maxHeight: "calc(100vh - 44px)", maxWidth: "calc(100vw - 16px)", top: "36px" });
    expect(menu()).toHaveClass("overflow-y-auto");
  });

  it("reclamps tracking when the source row moves beyond each viewport edge", () => {
    const reference = document.createElement("div");
    const measure = vi.fn().mockReturnValue(rect(680, 500, 60, 32));
    Object.defineProperty(reference, "getBoundingClientRect", { value: measure });
    const view = renderMenu(730, 550, reference);
    expect(menu()).toHaveStyle({ left: "584px", top: "310px" });

    measure.mockReturnValue(rect(600, 450, 60, 32));
    act(() => vi.advanceTimersByTime(20));
    expect(menu()).toHaveStyle({ left: "504px", top: "260px" });

    measure.mockReturnValue(rect(-200, -200, 60, 32));
    act(() => vi.advanceTimersByTime(20));
    expect(menu()).toHaveStyle({ left: "8px", top: "36px" });

    measure.mockReturnValue(rect(1200, 1400, 60, 32));
    act(() => vi.advanceTimersByTime(20));
    expect(menu()).toHaveStyle({ left: "584px", top: "392px" });

    view.unmount();
    const callCount = measure.mock.calls.length;
    act(() => vi.advanceTimersByTime(100));
    expect(measure).toHaveBeenCalledTimes(callCount);
  });

  it("reclamps on resize even without a reference row", () => {
    renderMenu(500, 350);
    expect(menu()).toHaveStyle({ left: "500px", top: "350px" });
    viewport(500, 400);
    fireEvent(window, new Event("resize"));
    expect(menu()).toHaveStyle({ left: "284px", top: "152px" });

    viewport(800, 640);
    fireEvent(window, new Event("resize"));
    expect(menu()).toHaveStyle({ left: "500px", top: "350px" });
  });

  it("does not track a hidden menu after closing, and calculates fresh on reopen", () => {
    const reference = document.createElement("div");
    const measure = vi.fn().mockReturnValue(rect(200, 200, 60, 32));
    Object.defineProperty(reference, "getBoundingClientRect", { value: measure });
    const view = renderMenu(220, 210, reference);
    menu().scrollTop = 120;
    view.rerender(
      <ModDropdown
        isOpen={false}
        positionX={220}
        positionY={210}
        mod={mod}
        mods={[mod]}
        referenceElement={reference}
      />,
    );
    expect(menu()).toHaveClass("hidden");
    const callCount = measure.mock.calls.length;
    act(() => vi.advanceTimersByTime(100));
    expect(measure).toHaveBeenCalledTimes(callCount);

    measure.mockReturnValue(rect(50, 100, 60, 32));
    view.rerender(
      <ModDropdown isOpen positionX={60} positionY={110} mod={mod} mods={[mod]} referenceElement={reference} />,
    );
    expect(menu()).toHaveStyle({ left: "60px", top: "110px" });
    expect(menu().scrollTop).toBe(0);
  });
});
