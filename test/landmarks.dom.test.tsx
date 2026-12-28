import React, { createRef } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import LandmarksFilters from "../src/components/esfMap/LandmarksFilters";
import LandmarksLayer from "../src/components/esfMap/LandmarksLayer";
import localizationContext from "../src/localizationContext";
import enTranslation from "../locales/en/translation.json";
import type { BuildingsCatalog, BuildingsTile } from "../src/buildingsData/types";

const tile = (chainKey: string, level: number): BuildingsTile =>
  ({
    chainKey,
    levelKey: `${chainKey}_${level}`,
    title: `${chainKey} level ${level}`,
    romanNumeral: "I",
    level,
    createTime: 0,
    createCost: 0,
    upkeepCost: 0,
    foodCost: 0,
    developmentPointCost: 0,
    effects: [],
    garrison: [],
    recruitable: [],
    variantCount: 1,
  }) as unknown as BuildingsTile;

const markers = [
  { region: "region_a", x: 10, y: 10, tiles: [tile("port", 1), tile("port", 2), tile("tower", 3)] },
  { region: "region_b", x: 50, y: 50, tiles: [tile("mine", 1)] },
];

const renderLayer = () => {
  const onSelect = vi.fn();
  const scrollerRef = createRef<HTMLDivElement>();
  const rendered = render(
    <div ref={scrollerRef}>
      <LandmarksLayer
        markers={markers}
        iconUrl="icon.png"
        width={100}
        height={100}
        scrollerRef={scrollerRef}
        onSelect={onSelect}
      />
    </div>,
  );
  return { ...rendered, onSelect, scroller: scrollerRef.current! };
};

const icon = (region: string) => screen.getByRole("button", { name: region });
const card = () => screen.queryByRole("tooltip");
const wait = (ms: number) => act(() => vi.advanceTimersByTime(ms));
/** Hovers region_a's icon until its card is up and stuck. */
const openLockedCard = () => {
  fireEvent.mouseEnter(icon("region_a"));
  wait(250);
  wait(700);
};

describe("LandmarksLayer", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("selects the region whose icon is clicked", () => {
    const { onSelect } = renderLayer();
    fireEvent.click(icon("region_b"));
    expect(onSelect).toHaveBeenCalledWith("region_b");
  });

  it("opens after the appear delay and lets the mouse in once it has stuck", () => {
    renderLayer();
    fireEvent.mouseEnter(icon("region_a"));
    wait(249);
    expect(card()).toBeNull();
    wait(1);
    expect(card()).toHaveClass("pointer-events-none");
    wait(699);
    expect(card()).toHaveClass("pointer-events-none");
    wait(1);
    expect(card()).not.toHaveClass("pointer-events-none");
  });

  it("does not open for a mouse that only passes over", () => {
    renderLayer();
    fireEvent.mouseEnter(icon("region_a"));
    wait(100);
    fireEvent.mouseLeave(icon("region_a"));
    wait(1000);
    expect(card()).toBeNull();
  });

  it("hides an unlocked card soon after the mouse leaves the icon", () => {
    renderLayer();
    fireEvent.mouseEnter(icon("region_a"));
    wait(250);
    fireEvent.mouseLeave(icon("region_a"));
    wait(149);
    expect(card()).not.toBeNull();
    wait(1);
    expect(card()).toBeNull();
  });

  it("gives a locked card longer to be reached, keeps it under the mouse and hides it after it leaves", () => {
    renderLayer();
    openLockedCard();
    fireEvent.mouseLeave(icon("region_a"));
    wait(299);
    fireEvent.mouseEnter(card()!);
    wait(1000);
    expect(card()).not.toBeNull();
    fireEvent.mouseLeave(card()!);
    wait(149);
    expect(card()).not.toBeNull();
    wait(1);
    expect(card()).toBeNull();
  });

  it("starts on the highest level of the first chain and switches with the building row", () => {
    renderLayer();
    openLockedCard();
    expect(card()).toHaveTextContent("port level 2");
    fireEvent.mouseEnter(screen.getByRole("button", { name: "tower level 3" }));
    expect(card()).toHaveTextContent("tower_3");
    expect(card()).not.toHaveTextContent("port_2");
  });

  it("keeps one card open and has no building row for a single level", () => {
    renderLayer();
    openLockedCard();
    fireEvent.mouseEnter(icon("region_b"));
    wait(250);
    expect(screen.getAllByRole("tooltip")).toHaveLength(1);
    expect(card()).toHaveTextContent("mine level 1");
    expect(screen.queryByRole("button", { name: "mine level 1" })).toBeNull();
  });

  it("closes on a wheel, a scroll, a press on the map and Escape", () => {
    const { scroller } = renderLayer();
    for (const close of [
      () => fireEvent.wheel(scroller),
      () => fireEvent.scroll(scroller),
      () => fireEvent.pointerDown(scroller),
      () => fireEvent.keyDown(window, { key: "Escape" }),
    ]) {
      openLockedCard();
      expect(card()).not.toBeNull();
      close();
      expect(card()).toBeNull();
    }
  });

  it("drags the map by an icon without selecting its region", () => {
    const { onSelect, scroller } = renderLayer();
    const button = icon("region_a");
    button.setPointerCapture = vi.fn();
    openLockedCard();
    // jsdom has no PointerEvent, and the event Testing Library makes instead carries no coordinates.
    const pointer = (type: string, x: number, y: number) =>
      fireEvent(button, new MouseEvent(type, { bubbles: true, button: 0, clientX: x, clientY: y }));
    pointer("pointerdown", 100, 100);
    pointer("pointermove", 80, 90);
    pointer("pointerup", 80, 90);
    fireEvent.click(button);
    expect(scroller.scrollLeft).toBe(20);
    expect(scroller.scrollTop).toBe(10);
    expect(card()).toBeNull();
    expect(onSelect).not.toHaveBeenCalled();
  });
});

const catalog = {
  cultures: [
    { key: "kho", localizedName: "Khorne" },
    { key: "emp", localizedName: "Empire" },
  ],
  subcultures: [
    { key: "kho_sub", localizedName: "Khornates", culture: "kho" },
    { key: "emp_sub", localizedName: "Empire folk", culture: "emp" },
  ],
  factions: [
    { key: "kho_f", localizedName: "Skulls", subculture: "kho_sub", culture: "kho", militaryGroup: "" },
    { key: "emp_f", localizedName: "Reikland", subculture: "emp_sub", culture: "emp", militaryGroup: "" },
  ],
} as unknown as BuildingsCatalog;

describe("LandmarksFilters", () => {
  const renderFilters = (filters: { culture?: string; subculture?: string; faction?: string }) => {
    const onChange = vi.fn();
    render(
      <localizationContext.Provider value={enTranslation}>
        <LandmarksFilters
          catalog={catalog}
          filters={{ includeSettlementsAndPorts: true, ...filters }}
          isLoading={false}
          error={undefined}
          isEmpty={false}
          onChange={onChange}
        />
      </localizationContext.Provider>,
    );
    return onChange;
  };
  const openMenu = (label: string) =>
    fireEvent.keyDown(screen.getByLabelText(label, { selector: "input" }), { key: "ArrowDown", code: "ArrowDown" });

  it("narrows the factions by the culture", () => {
    renderFilters({ culture: "emp" });
    openMenu("Faction");
    expect(screen.getByText("Reikland")).toBeInTheDocument();
    expect(screen.queryByText("Skulls")).toBeNull();
  });

  it("clears the subculture and faction when the culture changes", () => {
    const onChange = renderFilters({ culture: "emp", subculture: "emp_sub", faction: "emp_f" });
    openMenu("Culture");
    fireEvent.click(screen.getByText("Khorne"));
    expect(onChange).toHaveBeenCalledWith({
      includeSettlementsAndPorts: true,
      culture: "kho",
      subculture: undefined,
      faction: undefined,
    });
  });

  it("turns settlements and ports off", () => {
    const onChange = renderFilters({});
    fireEvent.click(screen.getByRole("checkbox", { name: "Settlements and ports" }));
    expect(onChange).toHaveBeenCalledWith({ includeSettlementsAndPorts: false });
  });
});
