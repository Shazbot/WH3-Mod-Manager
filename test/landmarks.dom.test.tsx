import React, { createRef, useState } from "react";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import LandmarkCard from "../src/components/esfMap/LandmarkCard";
import LandmarksFilters from "../src/components/esfMap/LandmarksFilters";
import LandmarksLayer from "../src/components/esfMap/LandmarksLayer";
import { useLandmarks } from "../src/components/esfMap/useLandmarks";
import localizationContext from "../src/localizationContext";
import enTranslation from "../locales/en/translation.json";
import type {
  BuildingsCatalog,
  BuildingsTile,
  LandmarkAudience,
  LandmarkCounts,
  LandmarkLevel,
  LandmarkVersion,
} from "../src/buildingsData/types";

const tile = (chainKey: string, level: number): BuildingsTile =>
  ({
    chainKey,
    levelKey: `${chainKey}_${level}`,
    title: `${chainKey} level ${level}`,
    romanNumeral: "I".repeat(level),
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

const version = (title: string, culture: string, entries: LandmarkAudience["entries"], isEveryone = false) =>
  ({ title, variant: { culture, subculture: "", faction: "" }, audience: { isEveryone, entries } }) as LandmarkVersion;
const faction = (name: string) => ({ kind: "faction" as const, key: name, localizedName: `Faction ${name}` });
const levels: Record<string, LandmarkLevel> = {
  port_1: { versions: [version("port level 1", "emp", [])], hasOtherVersions: false, isSpecific: false },
  port_2: { versions: [version("port level 2", "emp", [], true)], hasOtherVersions: false, isSpecific: false },
  tower_3: {
    versions: [
      version("tower level 3", "emp", [
        { kind: "culture", key: "emp", localizedName: "Empire" },
        ...["A", "B", "C", "D"].map(faction),
      ]),
      version("araby tower level 3", "arb", [faction("Araby")]),
    ],
    hasOtherVersions: true,
    isSpecific: false,
  },
  gate_1: {
    versions: [version("gate", "emp", [faction("A")]), version("gate", "arb", [faction("Araby")])],
    hasOtherVersions: false,
    isSpecific: false,
  },
  old_gate_1: { versions: [version("gate", "chs", [faction("C")])], hasOtherVersions: false, isSpecific: false },
};
const markers = [
  {
    region: "region_a",
    x: 10,
    y: 10,
    tiles: [tile("port", 1), tile("port", 2), tile("tower", 3), tile("gate", 1), tile("old_gate", 1)],
    levels,
  },
  { region: "region_b", x: 50, y: 50, tiles: [tile("mine", 1)], levels: {} },
];

/** The layer with the map's part of pinning: a selected region is pinned until it is closed. */
const Harness = ({
  scrollerRef,
  onSelect,
}: {
  scrollerRef: React.RefObject<HTMLDivElement | null>;
  onSelect: (region: string) => void;
}) => {
  const [pinnedRegion, setPinnedRegion] = useState<string>();
  const [cardSlot, setCardSlot] = useState<HTMLDivElement | null>(null);
  const [listSlot, setListSlot] = useState<HTMLDivElement | null>(null);
  return (
    <>
      <LandmarksLayer
        markers={markers}
        iconUrl="icon.png"
        width={100}
        height={100}
        scrollerRef={scrollerRef}
        onSelect={(region) => {
          onSelect(region);
          setPinnedRegion(region);
        }}
        pinnedRegion={pinnedRegion}
        onUnpin={() => setPinnedRegion(undefined)}
        cardSlot={cardSlot}
        listSlot={listSlot}
      />
      <div ref={setCardSlot} data-testid="card-slot" />
      <div ref={setListSlot} data-testid="list-slot" />
    </>
  );
};

const renderLayer = () => {
  const onSelect = vi.fn();
  const scrollerRef = createRef<HTMLDivElement>();
  const rendered = render(
    <div ref={scrollerRef}>
      <Harness scrollerRef={scrollerRef} onSelect={onSelect} />
    </div>,
  );
  return { ...rendered, onSelect, scroller: scrollerRef.current! };
};

const icon = (region: string) => screen.getByRole("button", { name: region });
// Without layout the card's icon counts as out of view, so it is looked for as hidden too.
const card = () => screen.queryByRole("tooltip", { hidden: true });
const cardSlot = () => screen.getByTestId("card-slot");
const listSlot = () => screen.getByTestId("list-slot");
/** The levels of the open card that are not hidden behind the shown one. */
const shownLevels = (within: HTMLElement = card()!) =>
  [...within.querySelectorAll('[aria-hidden="false"]')].map((cell) => cell.querySelector(".text-base")?.textContent);
const shownText = () => card()!.querySelector<HTMLElement>('[aria-hidden="false"]')!;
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
    expect(card()!.querySelector(".pointer-events-auto")).toBeNull();
    wait(699);
    expect(card()!.querySelector(".pointer-events-auto")).toBeNull();
    wait(1);
    expect(card()!.querySelectorAll(".pointer-events-auto")).toHaveLength(2);
    // the space around the list and the card stays the map's
    expect(card()).toHaveClass("pointer-events-none");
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
    expect(shownLevels()).toEqual(["port level 2"]);
    fireEvent.click(screen.getByRole("button", { name: "tower level 3" }));
    expect(shownLevels()).toEqual(["tower level 3"]);
    fireEvent.click(screen.getByRole("button", { name: "port level 2" }));
    fireEvent.click(screen.getByRole("button", { name: "I" }));
    expect(shownLevels()).toEqual(["port level 1"]);
  });

  it("switches for a mouse that rests on a building, not for one passing over", () => {
    renderLayer();
    openLockedCard();
    const tower = screen.getByRole("button", { name: "tower level 3" });
    fireEvent.mouseEnter(tower);
    wait(249);
    fireEvent.mouseLeave(tower, { relatedTarget: card() });
    wait(500);
    expect(shownLevels()).toEqual(["port level 2"]);
    fireEvent.mouseEnter(tower);
    wait(250);
    expect(shownLevels()).toEqual(["tower level 3"]);
  });

  it("says who gets the shown building", () => {
    renderLayer();
    openLockedCard();
    expect(card()).toHaveTextContent("Available to: All factions");
    fireEvent.click(screen.getByRole("button", { name: "I" }));
    expect(card()!.querySelector('[aria-hidden="false"]')).toHaveTextContent("Available to: No faction");
    fireEvent.click(screen.getByRole("button", { name: "tower level 3" }));
    const shown = card()!.querySelector('[aria-hidden="false"]');
    expect(shown).toHaveTextContent("Available to: Empire (all factions), Faction A, Faction B, Faction C +1 more");
    expect(shown).toHaveTextContent("Factions outside the filter get a different version.");
  });

  it("lists buildings of one name once, with a button for each version", () => {
    renderLayer();
    openLockedCard();
    expect(screen.queryByRole("group", { name: "Versions" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "gate" })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "gate" }));
    expect(shownText()).toHaveTextContent("Available to: Faction A");
    fireEvent.click(screen.getByRole("button", { name: "Faction Araby" }));
    expect(shownText()).toHaveTextContent("Available to: Faction Araby");
    // another chain of the same name is one of the versions
    fireEvent.click(screen.getByRole("button", { name: "Faction C" }));
    expect(shownText()).toHaveTextContent("chain: old_gate");
    // a version of another name is a building of its own
    fireEvent.click(screen.getByRole("button", { name: "araby tower level 3" }));
    expect(shownLevels()).toEqual(["araby tower level 3"]);
  });

  it("keeps the version when switching to a building that has it", () => {
    renderLayer();
    openLockedCard();
    fireEvent.click(screen.getByRole("button", { name: "araby tower level 3" }));
    fireEvent.click(screen.getByRole("button", { name: "gate" }));
    expect(shownText()).toHaveTextContent("Available to: Faction Araby");
  });

  it("searches a long list by building and by who gets it", () => {
    const names = Array.from({ length: 9 }, (_, index) => `b${index}`);
    const rendered = render(
      <LandmarkCard
        anchor={document.body}
        tiles={names.map((name) => tile(name, 1))}
        levels={Object.fromEntries(
          names.map((name) => [
            `${name}_1`,
            {
              versions: [version(`${name} hall`, "", [faction(`of ${name}`)])],
              hasOtherVersions: false,
              isSpecific: false,
            },
          ]),
        )}
        selection={{}}
        onSelect={vi.fn()}
        isLocked
        lockRun={0}
        onPointerEnter={vi.fn()}
        onPointerLeave={vi.fn()}
      />,
    );
    const rows = () => rendered.getAllByRole("button").map((row) => row.getAttribute("aria-label"));
    const search = rendered.getByRole("textbox", { name: "Search buildings" });
    expect(rows()).toHaveLength(9);
    fireEvent.change(search, { target: { value: "b3 HALL" } });
    expect(rows()).toEqual(["b3 hall"]);
    fireEvent.change(search, { target: { value: "faction of b5" } });
    expect(rows()).toEqual(["b5 hall"]);
  });

  it("docks a clicked region's card and list, which stay while the map moves", () => {
    const { scroller } = renderLayer();
    openLockedCard();
    fireEvent.click(icon("region_a"));
    fireEvent.mouseLeave(icon("region_a"));
    expect(card()).toBeNull();
    fireEvent.wheel(scroller);
    fireEvent.scroll(scroller);
    fireEvent.pointerDown(scroller);
    wait(5000);
    expect(shownLevels(cardSlot())).toEqual(["port level 2"]);
    expect(cardSlot().querySelector('[role="group"][aria-label="Landmarks"]')).not.toBeNull();
    expect(listSlot()).toContainElement(screen.getByRole("button", { name: "tower level 3" }));
    expect(cardSlot()).not.toContainElement(screen.getByRole("button", { name: "tower level 3" }));
    // its own icon opens nothing
    fireEvent.mouseEnter(icon("region_a"));
    wait(1000);
    expect(card()).toBeNull();
  });

  it("switches the docked card from the docked list and closes both with X", () => {
    renderLayer();
    fireEvent.click(icon("region_a"));
    fireEvent.click(screen.getByRole("button", { name: "tower level 3" }));
    expect(shownLevels(cardSlot())).toEqual(["tower level 3"]);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(cardSlot()).toBeEmptyDOMElement();
    expect(listSlot()).toBeEmptyDOMElement();
  });

  it("keeps the docked card while another region is hovered", () => {
    renderLayer();
    fireEvent.click(icon("region_a"));
    fireEvent.click(screen.getByRole("button", { name: "tower level 3" }));
    fireEvent.mouseEnter(icon("region_b"));
    wait(250);
    expect(shownLevels()).toEqual(["mine level 1"]);
    expect(shownLevels(cardSlot())).toEqual(["tower level 3"]);
    expect(listSlot()).not.toBeEmptyDOMElement();
    fireEvent.mouseLeave(icon("region_b"));
    wait(150);
    expect(card()).toBeNull();
    expect(shownLevels(cardSlot())).toEqual(["tower level 3"]);
  });

  it("closes the hovered card on the first Escape and the docked one on the next", () => {
    renderLayer();
    fireEvent.click(icon("region_a"));
    fireEvent.mouseEnter(icon("region_b"));
    wait(250);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(card()).toBeNull();
    expect(shownLevels(cardSlot())).toEqual(["port level 2"]);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(cardSlot()).toBeEmptyDOMElement();
    expect(listSlot()).toBeEmptyDOMElement();
  });

  it("docks no list for a region with one building", () => {
    renderLayer();
    fireEvent.click(icon("region_b"));
    expect(shownLevels(cardSlot())).toEqual(["mine level 1"]);
    expect(listSlot()).toBeEmptyDOMElement();
  });

  it("keeps one card open and has no building row for a single level", () => {
    renderLayer();
    openLockedCard();
    fireEvent.mouseEnter(icon("region_b"));
    wait(250);
    expect(screen.getAllByRole("tooltip", { hidden: true })).toHaveLength(1);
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
  const renderFilters = (
    filters: { culture?: string; subculture?: string; faction?: string },
    specific: { onlySpecific?: boolean; specificCount?: number; totalCount?: number; counts?: LandmarkCounts } = {},
  ) => {
    const onChange = vi.fn();
    const onOnlySpecificChange = vi.fn();
    render(
      <localizationContext.Provider value={enTranslation}>
        <LandmarksFilters
          catalog={catalog}
          filters={{ includeSettlementsAndPorts: true, ...filters }}
          isLoading={false}
          error={undefined}
          isEmpty={false}
          onChange={onChange}
          onlySpecific={specific.onlySpecific ?? false}
          specificCount={specific.specificCount}
          onOnlySpecificChange={onOnlySpecificChange}
          totalCount={specific.totalCount}
          counts={specific.counts}
        />
      </localizationContext.Provider>,
    );
    return Object.assign(onChange, { onOnlySpecificChange });
  };
  const openMenu = (label: string) =>
    fireEvent.keyDown(screen.getByLabelText(label, { selector: "input" }), { key: "ArrowDown", code: "ArrowDown" });

  it("narrows the factions by the culture", () => {
    renderFilters({ culture: "emp" });
    openMenu("Faction");
    expect(screen.getByText("Reikland")).toBeInTheDocument();
    expect(screen.queryByText("Skulls")).toBeNull();
  });

  it("shows in each row how many landmarks need exactly that, and how many it gets", () => {
    renderFilters(
      {},
      {
        counts: { cultures: { emp: { own: 7, total: 66 }, kho: { own: 0, total: 41 } }, subcultures: {}, factions: {} },
      },
    );
    openMenu("Culture");
    expect(screen.getAllByRole("option").map((row) => row.textContent)).toEqual([
      "(none)",
      "Empireemp7 / 66",
      "Khornekho0 / 41",
    ]);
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

  it("counts what is specific to the faction, whether it is on or off", () => {
    const off = renderFilters({ faction: "emp_f" }, { specificCount: 3 });
    fireEvent.click(screen.getByRole("checkbox", { name: "Only specific to this faction (3)" }));
    expect(off.onOnlySpecificChange).toHaveBeenCalledWith(true);
    expect(off).not.toHaveBeenCalled();
    cleanup();
    const on = renderFilters({ faction: "emp_f" }, { onlySpecific: true, specificCount: 0 });
    const checkbox = screen.getByRole("checkbox", { name: "Only specific to this faction (0)" });
    expect(checkbox).toBeChecked();
    fireEvent.click(checkbox);
    expect(on.onOnlySpecificChange).toHaveBeenCalledWith(false);
  });

  it("shows how many landmarks there are, once known", () => {
    renderFilters({ faction: "emp_f" }, { onlySpecific: true, specificCount: 3, totalCount: 12 });
    expect(screen.getByText("Landmarks: 12")).toBeInTheDocument();
    cleanup();
    renderFilters({});
    expect(screen.getByText("Landmarks: –")).toBeInTheDocument();
  });

  it("names the subculture when no faction is picked", () => {
    renderFilters({ subculture: "emp_sub" }, { specificCount: 2 });
    expect(screen.getByRole("checkbox", { name: "Only specific to this subculture (2)" })).toBeEnabled();
  });

  it("is disabled without a faction or subculture, keeping its state", () => {
    renderFilters({ culture: "emp" }, { onlySpecific: true });
    const checkbox = screen.getByRole("checkbox", { name: "Only specific to this faction" });
    expect(checkbox).toBeDisabled();
    expect(checkbox).toBeChecked();
  });
});

describe("useLandmarks", () => {
  it("filters the answer to what is specific without asking again", async () => {
    const getBuildingsLandmarks = vi.fn().mockResolvedValue({
      success: true,
      regions: [
        {
          region: "region_a",
          tiles: [tile("own", 1), tile("own", 2), tile("shared", 1)],
          levels: { own_1: { isSpecific: true }, own_2: { isSpecific: true }, shared_1: { isSpecific: false } },
        },
        { region: "region_b", tiles: [tile("other", 1)], levels: { other_1: { isSpecific: false } } },
      ],
    });
    window.api = {
      getBuildingsCatalog: vi.fn().mockResolvedValue({ success: true, catalog }),
      getBuildingsLandmarks,
    } as unknown as typeof window.api;
    const mods = { current: [] };
    const { result } = renderHook(() => useLandmarks(true, "mods", mods, "main"));
    await waitFor(() => expect(result.current.regions).toHaveLength(2));
    expect(result.current.specificCount).toBeUndefined();
    expect(result.current.totalCount).toBe(3);

    act(() => result.current.setFilters({ includeSettlementsAndPorts: true, faction: "emp_f" }));
    await waitFor(() => expect(result.current.specificCount).toBe(1));
    expect(result.current.regions).toHaveLength(2);
    const requests = getBuildingsLandmarks.mock.calls.length;
    const { viewKey } = result.current;

    act(() => result.current.setOnlySpecific(true));
    expect(result.current.totalCount).toBe(3);
    expect(result.current.regions!.map((entry) => [entry.region, entry.tiles.map((t) => t.levelKey)])).toEqual([
      ["region_a", ["own_1", "own_2"]],
    ]);
    expect(result.current.specificCount).toBe(1);
    expect(result.current.viewKey).not.toBe(viewKey);
    expect(getBuildingsLandmarks).toHaveBeenCalledTimes(requests);
  });
});
