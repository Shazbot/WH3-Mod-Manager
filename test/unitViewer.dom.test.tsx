import React from "react";
import { configureStore } from "@reduxjs/toolkit";
import { Provider } from "react-redux";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import appReducer, { setCurrentGameNaive, setMods } from "../src/appSlice";
import initialState from "../src/initialAppState";
import UnitViewerTab from "../src/components/UnitViewerTab";
import type {
  UnitViewerCatalogGroup,
  UnitViewerConstants,
  UnitViewerUiGroup,
  UnitViewerUnitModel,
} from "../src/unitViewer/types";
import fixtureData from "./fixtures/unitViewerDomFixtures.json";
import { assetUrl, unitAssetUrl } from "../src/assetUrls";

/**
 * The catalogs the viewer receives, frozen from the retired TypeScript builder (`buildUnitViewerData`, S3c) on small
 * hand-made tables: `built` (two units with abilities, an attribute and stat icons), `variantBuilt` (a custom battle
 * mount name), `orderBuilt` (lord and commander ordering) and `largeBuilt` (120 units). The Rust builder's output has
 * the same shape.
 */
const fromFixture = (name: "built" | "variantBuilt" | "orderBuilt" | "largeBuilt") => {
  const fixture = (
    fixtureData as unknown as Record<
      string,
      {
        groups: UnitViewerCatalogGroup[];
        unitGroups: UnitViewerUiGroup[];
        constants: UnitViewerConstants;
        units: Record<string, UnitViewerUnitModel>;
      }
    >
  )[name];
  return { ...fixture, units: new Map(Object.entries(fixture.units)) };
};

/** Icons reach the renderer as asset protocol URLs now, so the fixtures are URLs too. */
const iconUrl = (name: string) => assetUrl("icon", `1/${encodeURIComponent(`ui\\icons\\${name}.png`)}`);

const { previewModel } = vi.hoisted(() => ({ previewModel: vi.fn(() => null) }));
vi.mock("../src/components/VisualsModelPreview", () => ({ default: previewModel }));

vi.mock("react-virtualized", () => ({
  AutoSizer: ({ children }: { children: (size: { width: number; height: number }) => React.ReactNode }) =>
    children({ width: 320, height: 600 }),
  List: ({
    rowCount,
    rowRenderer,
  }: {
    rowCount: number;
    rowRenderer: (props: { index: number; key: string; style: React.CSSProperties }) => React.ReactNode;
  }) => <div>{Array.from({ length: rowCount }, (_, index) => rowRenderer({ index, key: `${index}`, style: {} }))}</div>,
}));

const built = fromFixture("built");

const renderViewer = (mods: Mod[] = []) => {
  const store = configureStore({
    reducer: { app: appReducer },
    preloadedState: {
      app: {
        ...initialState,
        currentGame: "wh3" as const,
        currentPreset: { ...initialState.currentPreset, mods },
      },
    },
  });
  return {
    ...render(
      <Provider store={store}>
        <UnitViewerTab />
      </Provider>,
    ),
    store,
  };
};

const createEnabledMod = (): Mod => ({
  humanName: "Example",
  name: "example.pack",
  path: "/game/data/example.pack",
  imgPath: "",
  workshopId: "123",
  isEnabled: true,
  modDirectory: "/game/data",
  isInData: true,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: ["mod"],
});

describe("Unit Viewer UI", () => {
  beforeEach(() => {
    window.api = {
      ...window.api,
      getUnitViewerCatalog: vi.fn().mockResolvedValue({
        success: true,
        sessionId: "session",
        groups: built.groups,
        unitGroups: built.unitGroups,
        constants: built.constants,
        statIcons: {
          "ui\\skins\\default\\icon_stat_health.png": iconUrl("health"),
          "ui\\skins\\default\\icon_stat_melee_attack.png": iconUrl("melee-attack"),
        },
      }),
      getUnitViewerDetails: vi.fn().mockImplementation(async (_sessionId: string, unitKey: string) => ({
        success: true,
        unit: built.units.get(unitKey),
        icons:
          unitKey === "unit_a"
            ? {
                "ui\\battle ui\\ability_icons\\ability_icon.png": iconUrl("ability"),
                "ui\\battle ui\\ability_icons\\attribute_a.png": iconUrl("attribute"),
              }
            : {},
      })),
      prewarmUnitViewerAssets: vi.fn().mockImplementation(async (_sessionId: string, assetPaths: string[]) => ({
        success: true,
        resolved: assetPaths,
      })),
    } as NonNullable<Window["api"]>;
  });

  it("survives switching to another game and back while mounted", async () => {
    const { store } = renderViewer();
    await screen.findByText("Culture");

    // The non-WH3 message used to return before two hooks, so switching games threw a hook-order error.
    act(() => {
      store.dispatch(setCurrentGameNaive("wh2"));
    });
    expect(screen.getByText("Unit Viewer is available only for Warhammer 3.")).toBeTruthy();

    act(() => {
      store.dispatch(setCurrentGameNaive("wh3"));
    });
    expect(screen.queryByText("Unit Viewer is available only for Warhammer 3.")).toBeNull();
  });

  it("filters the unit list to vanilla or an enabled mod", async () => {
    const mod = createEnabledMod();
    const emptyMod = { ...mod, humanName: "Empty", name: "empty.pack", path: "/game/data/empty.pack" };
    const groups = built.groups.map((group) => ({
      ...group,
      units: group.units.map((unit) => ({
        ...unit,
        originPackPath: unit.key === "unit_b" ? mod.path : undefined,
      })),
    }));
    window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
      success: true,
      sessionId: "session",
      groups,
      unitGroups: built.unitGroups,
      constants: built.constants,
      statIcons: {},
    });

    renderViewer([mod, emptyMod]);
    await screen.findByText("Culture");
    const modFilter = screen.getByLabelText("Filter by mod");
    expect(modFilter).toHaveValue("all");
    expect(within(modFilter).getByRole("option", { name: "All" })).toBeInTheDocument();
    expect(within(modFilter).getByRole("option", { name: "Vanilla" })).toBeInTheDocument();
    expect(within(modFilter).getByRole("option", { name: "Example" })).toBeInTheDocument();
    expect(within(modFilter).queryByRole("option", { name: "Empty" })).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("Culture"));
    expect(screen.getByRole("button", { name: "Alpha" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Beta" })).toBeInTheDocument();

    fireEvent.change(modFilter, { target: { value: "vanilla" } });
    expect(screen.getByRole("button", { name: "Alpha" })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Beta" })).not.toBeInTheDocument();

    fireEvent.change(modFilter, { target: { value: mod.path } });
    expect(screen.queryByRole("button", { name: "Alpha" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Beta" })).toBeInTheDocument();
  });

  it("filters the By mod list by what the mods add and change", async () => {
    const mod = createEnabledMod();
    const weapons = { ...mod, humanName: "Weapons", name: "weapons.pack", path: "/game/data/weapons.pack" };
    const groups = built.groups.map((group) => {
      const alpha = group.units.find((unit) => unit.key === "unit_a")!;
      const beta = group.units.find((unit) => unit.key === "unit_b")!;
      return {
        ...group,
        units: [
          { ...alpha, modifiedBy: [weapons.path] },
          { ...beta, originPackPath: mod.path, addedBy: mod.path },
          { ...alpha, key: "unit_c", name: "Gamma" },
        ],
      };
    });
    window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
      success: true,
      sessionId: "session",
      groups,
      unitGroups: built.unitGroups,
      constants: built.constants,
      statIcons: {},
    });
    const listed = () => ["Alpha", "Beta", "Gamma"].filter((name) => screen.queryByRole("button", { name }) !== null);

    renderViewer([mod, weapons]);
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    const modFilter = screen.getByLabelText("Filter by mod");
    // other modes: no change dropdown, and a mod that only changes units indirectly is not offered
    expect(screen.queryByLabelText("Units")).not.toBeInTheDocument();
    expect(within(modFilter).queryByRole("option", { name: "Weapons" })).not.toBeInTheDocument();
    expect(listed()).toEqual(["Alpha", "Beta", "Gamma"]);

    fireEvent.click(screen.getByRole("tab", { name: "By mod" }));
    const change = screen.getByLabelText("Units");
    const choose = (value: string) => fireEvent.change(change, { target: { value } });
    const pick = (value: string) => fireEvent.change(modFilter, { target: { value } });
    expect(change).toHaveValue("modifiedAndNew");
    expect(listed()).toEqual(["Alpha", "Beta"]);
    choose("modified");
    expect(listed()).toEqual(["Alpha"]);
    choose("new");
    expect(listed()).toEqual(["Beta"]);
    choose("all");
    expect(listed()).toEqual(["Alpha", "Beta", "Gamma"]);

    pick(weapons.path);
    expect(listed()).toEqual(["Alpha"]);
    choose("modifiedAndNew");
    expect(listed()).toEqual(["Alpha"]);
    choose("new");
    expect(listed()).toEqual([]);
    expect(screen.getByText("No units match these filters.")).toBeInTheDocument();
    pick(mod.path);
    expect(listed()).toEqual(["Beta"]);
    choose("modified");
    expect(listed()).toEqual([]);

    pick("vanilla");
    expect(change).toBeDisabled();
    expect(listed()).toEqual(["Alpha", "Gamma"]);

    // leaving By mod drops the indirect mod and the change filter
    pick(weapons.path);
    choose("new");
    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    expect(modFilter).toHaveValue("all");
    expect(listed()).toEqual(["Alpha", "Beta", "Gamma"]);
  });

  it("selects multiple units without duplicates and exposes the shared comparison controls", async () => {
    renderViewer();
    await screen.findByText("Culture");
    expect(screen.queryByRole("button", { name: "Alpha" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    expect(screen.getByTitle("Lord")).toHaveTextContent("L");
    expect(screen.getByTitle("Hero")).toHaveTextContent("H");
    const rosterButtons = screen.getAllByRole("button").filter((button) => button.title.startsWith("unit_"));
    expect(rosterButtons.map((button) => button.getAttribute("aria-label"))).toEqual(["Beta", "Alpha"]);

    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    expect(screen.getByText(/1 selected/)).toBeInTheDocument();
    await waitFor(() => expect(window.api?.getUnitViewerDetails).toHaveBeenCalledWith("session", "unit_a"));

    fireEvent.click(screen.getByRole("button", { name: "Beta" }));
    expect(screen.getByText(/2 selected/)).toBeInTheDocument();
    const comparison = screen.getByLabelText("Comparison");
    expect(comparison).toHaveValue("first");
    expect(within(comparison).getByRole("option", { name: "Compare to Alpha" })).toBeInTheDocument();
    expect(within(comparison).getByRole("option", { name: "Compare to Beta" })).toBeInTheDocument();
    expect(within(comparison).getByRole("option", { name: "Compare to left position" })).toBeInTheDocument();

    fireEvent.change(comparison, { target: { value: "left" } });
    expect(comparison).toHaveValue("left");

    fireEvent.click(await screen.findByRole("button", { name: "Move Beta left" }));
    const cards = document.querySelectorAll("article");
    expect(within(cards[0] as HTMLElement).getByText("Beta")).toBeInTheDocument();
    expect(within(cards[1] as HTMLElement).getByText("Alpha")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Unit Size"), { target: { value: "small" } });
    fireEvent.change(screen.getByLabelText("Rank"), { target: { value: "3" } });
    fireEvent.change(screen.getByLabelText("Vigour"), { target: { value: "threshold_tired" } });
    expect(screen.getByLabelText("Unit Size")).toHaveValue("small");
    expect(screen.getByLabelText("Rank")).toHaveValue("3");
    expect(screen.getByLabelText("Vigour")).toHaveValue("threshold_tired");

    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    expect(screen.getByText(/1 selected/)).toBeInTheDocument();
  });

  it("limits selection to one unit in visualize mode", async () => {
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    fireEvent.click(screen.getByRole("button", { name: "Beta" }));
    expect(screen.getByText(/2 selected/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Visualize" }));
    expect(screen.getByText(/1 selected/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Comparison")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Beta" }));
    expect(screen.getByText(/1 selected/)).toBeInTheDocument();
  });

  it("shows the wireframe option only in visualize mode and persists its choice", async () => {
    const { store } = renderViewer();
    await screen.findByText("Culture");

    const checkbox = screen.getByRole("checkbox", { name: "Show wireframe" });
    expect(checkbox).toBeChecked();
    fireEvent.click(checkbox);
    expect(checkbox).not.toBeChecked();
    expect(store.getState().app.unitViewerShowWireframe).toBe(false);

    const unsyncedAnimationsCheckbox = screen.getByRole("checkbox", { name: "Unsynced Anims" });
    expect(unsyncedAnimationsCheckbox).toBeChecked();
    fireEvent.click(unsyncedAnimationsCheckbox);
    expect(unsyncedAnimationsCheckbox).not.toBeChecked();
    expect(store.getState().app.unitViewerUnsyncedAnimations).toBe(false);

    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    expect(screen.queryByRole("checkbox", { name: "Show wireframe" })).not.toBeInTheDocument();
    expect(screen.queryByRole("checkbox", { name: "Unsynced Anims" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Visualize" }));
    expect(screen.getByRole("checkbox", { name: "Show wireframe" })).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: "Unsynced Anims" })).not.toBeChecked();
  });

  it("hides the unit card in visualize mode and persists its choice", async () => {
    const { store } = renderViewer();
    await screen.findByText("Culture");

    const cardCheckbox = screen.getByRole("checkbox", { name: "Show unit card" });
    expect(cardCheckbox).toBeChecked();
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    await waitFor(() => expect(document.querySelector("article")).toBeInTheDocument());

    fireEvent.click(cardCheckbox);
    expect(cardCheckbox).not.toBeChecked();
    expect(store.getState().app.unitViewerShowUnitCard).toBe(false);
    expect(document.querySelector("article")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    expect(screen.queryByRole("checkbox", { name: "Show unit card" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("tab", { name: "Visualize" }));
    expect(screen.getByRole("checkbox", { name: "Show unit card" })).not.toBeChecked();
  });

  it("does not render the model preview in compare mode", async () => {
    window.api!.getUnitViewerDetails = vi.fn().mockResolvedValue({
      success: true,
      unit: { ...built.units.get("unit_a")!, variantMeshPath: "variant.unit.variantmeshdefinition" },
      icons: {},
    });

    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

    await screen.findByText("Alpha");
    expect(screen.queryByRole("region", { name: "Unit render preview" })).not.toBeInTheDocument();
  });

  it("uses the configured Pegasus rider and mount animation bins in combined and individual views", async () => {
    const riderPath = "variantmeshes\\variantmeshdefinitions\\brt_royal_knights.variantmeshdefinition";
    const mountPath = "variantmeshes\\variantmeshdefinitions\\brt_royal_pegasus.variantmeshdefinition";
    window.api!.getUnitViewerDetails = vi.fn().mockResolvedValue({
      success: true,
      unit: {
        ...built.units.get("unit_a")!,
        variantMeshPath: riderPath,
        mountEntity: { flySpeed: 10 },
        visualParts: [
          {
            role: "rider",
            label: "Rider",
            variantMeshPath: riderPath,
            animationTable: "hu1_bretonnian_hr1_royal_pegasus_lancer",
          },
          { role: "mount", label: "Mount", variantMeshPath: mountPath, animationTable: "hr1_pegasus" },
        ],
      },
      icons: {},
    });

    renderViewer();
    fireEvent.click(await screen.findByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
    await waitFor(() =>
      expect(previewModel).toHaveBeenLastCalledWith(
        expect.objectContaining({
          assetPath: riderPath,
          primaryAnimationTable: "hu1_bretonnian_hr1_royal_pegasus_lancer",
          animationProfile: "riderFlying",
          companionModels: [
            expect.objectContaining({
              assetPath: mountPath,
              animationTable: "hr1_pegasus",
              animationProfile: "flying",
            }),
          ],
        }),
        undefined,
      ),
    );

    fireEvent.change(screen.getByLabelText("Preview view"), { target: { value: "mount" } });
    await waitFor(() =>
      expect(previewModel).toHaveBeenLastCalledWith(
        expect.objectContaining({
          assetPath: mountPath,
          primaryAnimationTable: "hr1_pegasus",
          animationProfile: "flying",
        }),
        undefined,
      ),
    );

    fireEvent.change(screen.getByLabelText("Preview view"), { target: { value: "rider" } });
    await waitFor(() =>
      expect(previewModel).toHaveBeenLastCalledWith(
        expect.objectContaining({
          assetPath: riderPath,
          primaryAnimationTable: "hu1_bretonnian_hr1_royal_pegasus_lancer",
          animationProfile: "riderFlying",
        }),
        undefined,
      ),
    );
  });

  it("hides missile weapon sections when a unit has no missile weapons", async () => {
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

    const card = await waitFor(() => {
      const article = document.querySelector("article");
      expect(article).toBeInTheDocument();
      return article as HTMLElement;
    });
    expect(within(card).queryByRole("heading", { name: "Missile Weapon" })).not.toBeInTheDocument();
    expect(within(card).queryByRole("heading", { name: "Secondary Missile" })).not.toBeInTheDocument();
  });

  it("shows a custom battle mount name in the unit list and beneath the unit key", async () => {
    const variantBuilt = fromFixture("variantBuilt");
    window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
      success: true,
      sessionId: "session",
      groups: variantBuilt.groups,
      unitGroups: variantBuilt.unitGroups,
      constants: variantBuilt.constants,
      statIcons: {},
    });
    window.api!.getUnitViewerDetails = vi.fn().mockResolvedValue({
      success: true,
      unit: variantBuilt.units.get("unit_a"),
      icons: {},
    });

    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    const variantButton = screen.getByRole("button", { name: "Alpha (On Horseback)" });
    expect(variantButton).toHaveTextContent("Alpha");
    expect(variantButton).toHaveTextContent("(On Horseback)");

    fireEvent.click(variantButton);
    const card = await waitFor(() => {
      const article = document.querySelector("article");
      expect(article).toBeInTheDocument();
      return article as HTMLElement;
    });
    expect(within(card).getByText("On Horseback")).toBeInTheDocument();
  });

  it("browses unit cards grouped by roster category and adds them to the comparison", async () => {
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("tab", { name: "Compare" }));

    fireEvent.click(screen.getByRole("button", { name: "Browse unit cards by category" }));
    const browser = await screen.findByRole("dialog", { name: "Unit card browser" });
    expect(within(browser).getByLabelText("Subculture")).toHaveValue("culture");
    expect(
      within(browser)
        .getAllByRole("heading", { level: 3 })
        .map((heading) => heading.textContent),
    ).toEqual(["Lords1", "Heroes1"]);

    const addBeta = within(browser).getByRole("button", { name: "Add Beta to comparison" });
    // The card is addressed rather than fetched: the asset protocol serves it out of the session.
    await waitFor(() =>
      expect(addBeta.querySelector("img")).toHaveAttribute(
        "src",
        unitAssetUrl("session", "ui\\units\\icons\\unit_b.png"),
      ),
    );
    // One read for the whole subculture, which is all the batching that is left.
    expect(window.api?.prewarmUnitViewerAssets).toHaveBeenCalledTimes(1);
    expect(window.api?.prewarmUnitViewerAssets).toHaveBeenCalledWith("session", [
      "ui\\units\\icons\\unit_b.png",
      "ui\\units\\icons\\unit_a.png",
    ]);

    fireEvent.click(addBeta);
    expect(within(browser).getByText(/1 selected/)).toBeInTheDocument();
    expect(within(browser).getByRole("button", { name: "Remove Beta from comparison" })).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    await waitFor(() => expect(window.api?.getUnitViewerDetails).toHaveBeenCalledWith("session", "unit_b"));

    fireEvent.change(within(browser).getByLabelText("Search unit cards"), { target: { value: "alpha" } });
    expect(within(browser).queryByRole("button", { name: /Beta/ })).not.toBeInTheDocument();
    fireEvent.click(within(browser).getByRole("button", { name: "Add Alpha to comparison" }));
    expect(within(browser).getByText(/2 selected/)).toBeInTheDocument();
    // Searching and selecting reuse the subculture that was already read.
    expect(window.api?.prewarmUnitViewerAssets).toHaveBeenCalledTimes(1);

    fireEvent.click(within(browser).getByRole("button", { name: "Close unit card browser" }));
    expect(screen.queryByRole("dialog", { name: "Unit card browser" })).not.toBeInTheDocument();
    const cards = await waitFor(() => {
      const articles = document.querySelectorAll("article");
      expect(articles).toHaveLength(2);
      return articles;
    });
    expect(within(cards[0] as HTMLElement).getByText("Beta")).toBeInTheDocument();
    expect(within(cards[1] as HTMLElement).getByText("Alpha")).toBeInTheDocument();
  });

  it("does not rebuild the catalog when Redux replaces the mods array with equivalent mods", async () => {
    const { store } = renderViewer();
    await screen.findByText("Culture");
    expect(window.api?.getUnitViewerCatalog).toHaveBeenCalledTimes(1);

    const mod = createEnabledMod();
    act(() => {
      store.dispatch(setMods([mod]));
    });
    await waitFor(() => expect(window.api?.getUnitViewerCatalog).toHaveBeenCalledTimes(2));

    // Pack reading hands Redux a fresh array of equal mods; that must not restart the load.
    act(() => {
      store.dispatch(setMods([{ ...mod }]));
    });
    act(() => {
      store.dispatch(setMods([{ ...mod }]));
    });
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(window.api?.getUnitViewerCatalog).toHaveBeenCalledTimes(2);
  });

  it("requests card art in panel order rather than roster order", async () => {
    // Roster order sorts lords first; panel order follows the roster sections, so the commander
    // section comes first even though its unit is not a lord.

    const orderBuilt = fromFixture("orderBuilt");
    expect(orderBuilt.groups[0].units.map((unit) => unit.key)).toEqual(["unit_lord_infantry", "unit_plain_commander"]);
    window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
      success: true,
      sessionId: "session",
      groups: orderBuilt.groups,
      unitGroups: orderBuilt.unitGroups,
      constants: orderBuilt.constants,
      statIcons: {},
    });

    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("button", { name: "Browse unit cards by category" }));
    await screen.findByRole("dialog", { name: "Unit card browser" });

    await waitFor(() => expect(window.api?.prewarmUnitViewerAssets).toHaveBeenCalledTimes(1));
    expect(vi.mocked(window.api!.prewarmUnitViewerAssets).mock.calls[0][1]).toEqual([
      "ui\\units\\icons\\unit_plain_commander.png",
      "ui\\units\\icons\\unit_lord_infantry.png",
    ]);
  });

  it("reads a large subculture in one pass and draws every card from its own URL", async () => {
    const unitCount = 120;

    const largeBuilt = fromFixture("largeBuilt");
    window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
      success: true,
      sessionId: "session",
      groups: largeBuilt.groups,
      unitGroups: largeBuilt.unitGroups,
      constants: largeBuilt.constants,
      statIcons: {},
    });

    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("button", { name: "Browse unit cards by category" }));
    await screen.findByRole("dialog", { name: "Unit card browser" });

    // The whole subculture is read once, and no card travels through IPC.
    await waitFor(() => expect(window.api?.prewarmUnitViewerAssets).toHaveBeenCalledTimes(1));
    expect(vi.mocked(window.api!.prewarmUnitViewerAssets).mock.calls[0][1]).toHaveLength(unitCount);
    await waitFor(() => expect(document.querySelectorAll("img")).toHaveLength(unitCount));
    expect(document.querySelector("img")).toHaveAttribute(
      "src",
      unitAssetUrl("session", "ui\\units\\icons\\unit_0.png"),
    );
  });

  it("closes the unit card browser on Escape", async () => {
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("button", { name: "Browse unit cards by category" }));
    await screen.findByRole("dialog", { name: "Unit card browser" });
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByRole("dialog", { name: "Unit card browser" })).not.toBeInTheDocument();
  });

  it("renders attribute icons and unclipped viewport tooltips for abilities without special rows", async () => {
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

    const abilityButton = await screen.findByRole("button", { name: "Test Ability" });
    const attribute = await screen.findByText("Test Attribute");
    const attributeIcon = attribute.parentElement?.querySelector("img");
    expect(attributeIcon).toHaveAttribute("src", iconUrl("attribute"));
    const healthIcon = screen.getByText("Health").parentElement?.querySelector("img");
    expect(healthIcon).toHaveAttribute("src", iconUrl("health"));

    fireEvent.mouseEnter(abilityButton);
    const tooltip = await screen.findByRole("tooltip");
    expect(within(tooltip).getByText("Ability description")).toBeInTheDocument();
    const meleeAttackEffect = within(tooltip).getByText(/Melee Attack: \+25%/);
    expect(meleeAttackEffect).toBeInTheDocument();
    expect(within(tooltip).getByText(/Vigour per second: -10%/)).toBeInTheDocument();
    expect(within(tooltip).getByText(/Test active effect/)).toBeInTheDocument();
    expect(meleeAttackEffect.querySelector("img")).toHaveAttribute("src", iconUrl("melee-attack"));
    expect(tooltip).toHaveClass("fixed");
    expect(tooltip.closest("article")).toBeNull();
  });

  it("rebuilds an expired main-process session and retries selected units", async () => {
    const getCatalog = vi
      .fn()
      .mockResolvedValueOnce({
        success: true,
        sessionId: "expired-session",
        groups: built.groups,
        constants: built.constants,
        statIcons: {},
      })
      .mockResolvedValue({
        success: true,
        sessionId: "replacement-session",
        groups: built.groups,
        constants: built.constants,
        statIcons: {},
      });
    const getDetails = vi
      .fn()
      .mockImplementation(async (session: string, unitKey: string) =>
        session === "expired-session"
          ? { success: false, error: "Unit Viewer session expired" }
          : { success: true, unit: built.units.get(unitKey), icons: {} },
      );
    window.api!.getUnitViewerCatalog = getCatalog;
    window.api!.getUnitViewerDetails = getDetails;

    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

    await waitFor(() => expect(getCatalog).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(getDetails).toHaveBeenCalledWith("replacement-session", "unit_a"));
    expect(screen.queryByText("Unit Viewer session expired")).not.toBeInTheDocument();
    expect(await screen.findByText("Test Attribute")).toBeInTheDocument();
  });

  const unitA = built.units.get("unit_a")!;
  const variantOf = (changes?: Partial<UnitViewerUnitModel>) => ({
    constants: built.constants,
    unit: changes && { ...unitA, ...changes },
  });
  const openAlpha = async () => {
    await screen.findByText("Culture");
    fireEvent.click(screen.getByText("Culture"));
    fireEvent.click(screen.getByRole("button", { name: "Alpha" }));
  };

  it("tags the stats and attributes the mods changed while Modded stats is on", async () => {
    const mod = createEnabledMod();
    const attributes = [...unitA.attributes, { key: "new", name: "New Attribute", description: "", iconPath: "" }];
    const changed = { armour: 25, attributes };
    window.api!.getUnitViewerDetails = vi
      .fn()
      .mockResolvedValue({ success: true, unit: { ...unitA, ...changed }, icons: {} });
    window.api!.getUnitViewerModVariants = vi.fn().mockResolvedValue({
      success: true,
      vanilla: variantOf({}),
      mods: [{ path: mod.path, alone: variantOf(changed), step: variantOf(changed) }],
      icons: {},
    });
    const { store } = renderViewer([mod]);
    await openAlpha();

    const checkbox = screen.getByRole("checkbox", { name: "Modded stats" });
    expect(checkbox).not.toBeChecked();
    expect(window.api!.getUnitViewerModVariants).not.toHaveBeenCalled();
    fireEvent.click(checkbox);
    expect(store.getState().app.unitViewerShowModdedStats).toBe(true);

    const row = await screen.findByTitle("Example: 0 -> 25");
    expect(row).toHaveTextContent("Armour");
    expect(row).toHaveTextContent("Example");
    expect(row).toHaveTextContent("25(+25)");
    expect(screen.getByText("New Attribute").parentElement).toHaveTextContent("Example");
    expect(screen.getByText("Test Attribute").parentElement).not.toHaveTextContent("Example");

    fireEvent.click(screen.getByRole("checkbox", { name: "Show unit card" }));
    expect(screen.queryByRole("checkbox", { name: "Modded stats" })).not.toBeInTheDocument();
  });

  it("shows vanilla and one card per changing mod in By mod mode", async () => {
    const mod = createEnabledMod();
    const second = { ...mod, humanName: "Second", name: "second.pack", path: "/game/data/second.pack" };
    window.api!.getUnitViewerModVariants = vi.fn().mockResolvedValue({
      success: true,
      vanilla: variantOf({}),
      // application order: the mod list shows the reverse
      mods: [
        { path: second.path, alone: variantOf(), step: variantOf({}) },
        {
          path: mod.path,
          alone: { ...variantOf({ armour: 30 }), missingData: true },
          step: variantOf({ armour: 30 }),
        },
      ],
      icons: {},
    });
    previewModel.mockClear();
    renderViewer([mod, second]);
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("tab", { name: "By mod" }));
    // the catalog marks no unit as changed
    fireEvent.change(screen.getByLabelText("Units"), { target: { value: "all" } });
    await openAlpha();

    expect(await screen.findByRole("alert")).toHaveTextContent("missing with this mod alone");
    const cards = document.querySelectorAll("article");
    expect(cards).toHaveLength(2);
    expect(cards[0]).toHaveTextContent("Vanilla");
    expect(cards[1]).toHaveTextContent("Example");
    expect(cards[1]).toHaveTextContent("30(+30)");
    expect(screen.getByText("This unit does not exist with this mod alone.")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Remove Alpha/ })).not.toBeInTheDocument();
    expect(previewModel).not.toHaveBeenCalled();
  });

  it("says so in By mod mode when no mod changes the unit, and recovers an expired session", async () => {
    window.api!.getUnitViewerModVariants = vi
      .fn()
      .mockResolvedValueOnce({ success: false, error: "Unit Viewer session expired" })
      .mockResolvedValue({ success: true, vanilla: variantOf({}), mods: [], icons: {} });
    renderViewer();
    await screen.findByText("Culture");
    fireEvent.click(screen.getByRole("tab", { name: "By mod" }));
    // the catalog marks no unit as changed
    fireEvent.change(screen.getByLabelText("Units"), { target: { value: "all" } });
    await openAlpha();

    expect(await screen.findByText("No enabled mod changes this unit.")).toBeInTheDocument();
    expect(window.api!.getUnitViewerCatalog).toHaveBeenCalledTimes(2);
  });
  describe("Visualize by mod", () => {
    const first = createEnabledMod();
    const second = { ...first, humanName: "Second", name: "second.pack", path: "/game/data/second.pack" };
    const part = (name: string) => ({ role: "crew", label: "Crew", variantMeshPath: `${name}.variantmeshdefinition` });
    const side = (name: string) => ({ sessionId: `session-${name}`, visualParts: [part(name)] });

    const setUp = (changes: Record<string, string[]>) => {
      const groups = built.groups.map((group) => ({
        ...group,
        units: [
          ...group.units,
          { ...group.units.find((unit) => unit.key === "unit_a")!, key: "unit_c", name: "Gamma", addedBy: first.path },
        ],
      }));
      window.api!.getUnitViewerCatalog = vi.fn().mockResolvedValue({
        success: true,
        sessionId: "session",
        groups,
        unitGroups: built.unitGroups,
        constants: built.constants,
        statIcons: {},
      });
      window.api!.getUnitViewerLookChanges = vi.fn().mockResolvedValue({ success: true, units: changes });
      window.api!.getUnitViewerLookSides = vi.fn().mockResolvedValue({
        success: true,
        vanilla: side("vanilla"),
        final: side("final"),
        mods:
          (changes.unit_a?.length ?? 0) > 1
            ? changes.unit_a.map((path) => ({ path, ...side(path === first.path ? "first" : "second") }))
            : [],
      });
    };
    const open = async () => {
      previewModel.mockClear();
      renderViewer([first, second]);
      await screen.findByText("Culture");
      fireEvent.click(screen.getByRole("tab", { name: "Visualize by mod" }));
      await waitFor(() => expect(window.api!.getUnitViewerLookChanges).toHaveBeenCalledWith("session"));
      // the list is empty while no unit's look changed
      const culture = screen.queryByText("Culture");
      if (culture) fireEvent.click(culture);
    };
    /** The props the preview of a side was last rendered with. */
    const preview = (syncSide: string) =>
      previewModel.mock.calls
        .map((call) => (call as unknown as [Record<string, unknown>])[0])
        .filter((props) => props.syncSide === syncSide)
        .at(-1)!;

    it("lists existing units with changed looks, or all of them, or one mod's", async () => {
      setUp({ unit_a: [second.path] });
      await open();

      expect(screen.getByRole("button", { name: "Alpha" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Beta" })).not.toBeInTheDocument();
      fireEvent.change(screen.getByLabelText("Units"), { target: { value: "all" } });
      expect(screen.getByRole("button", { name: "Beta" })).toBeInTheDocument();
      // a unit a mod adds has no vanilla model
      expect(screen.queryByRole("button", { name: "Gamma" })).not.toBeInTheDocument();
      const modFilter = screen.getByLabelText("Filter by mod");
      expect(within(modFilter).queryByRole("option", { name: "Example" })).not.toBeInTheDocument();
      expect(within(modFilter).queryByRole("option", { name: "Vanilla" })).not.toBeInTheDocument();
      fireEvent.change(modFilter, { target: { value: second.path } });
      expect(screen.getByRole("button", { name: "Alpha" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Beta" })).not.toBeInTheDocument();
    });

    it("gives each side its own packs and session, and loads the right one after the left", async () => {
      setUp({ unit_a: [second.path] });
      await open();
      fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

      await waitFor(() => expect(preview("modded")).toBeTruthy());
      expect(preview("vanilla")).toMatchObject({
        assetPath: "vanilla.variantmeshdefinition",
        variantMeshSessionId: "session-vanilla",
        mods: [],
        isActive: true,
      });
      expect(preview("modded")).toMatchObject({
        assetPath: "final.variantmeshdefinition",
        variantMeshSessionId: "session-final",
        isActive: false,
      });
      expect((preview("modded").mods as Mod[]).map((mod) => mod.path)).toEqual([first.path, second.path]);
      expect(preview("vanilla").enablePainting).toBeUndefined();
      expect(window.api!.getUnitViewerLookSides).toHaveBeenCalledWith("session", "unit_a", []);
      // called when the left side is shown or has failed
      act(() => (preview("vanilla").onSettled as () => void)());
      expect(preview("modded").isActive).toBe(true);
      // only one mod changes it
      expect(screen.queryByLabelText("Right side")).not.toBeInTheDocument();
    });

    it("offers each mod alone when more than one changes the look", async () => {
      setUp({ unit_a: [first.path, second.path] });
      await open();
      fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

      const choice = await screen.findByLabelText("Right side");
      expect(choice).toHaveValue("final");
      expect(window.api!.getUnitViewerLookSides).toHaveBeenLastCalledWith("session", "unit_a", [
        first.path,
        second.path,
      ]);
      fireEvent.change(choice, { target: { value: first.path } });
      expect(preview("modded")).toMatchObject({ variantMeshSessionId: "session-first" });
      expect((preview("modded").mods as Mod[]).map((mod) => mod.path)).toEqual([first.path]);
    });

    it("keeps one side when the other has no model, and says when nothing differs", async () => {
      setUp({});
      window.api!.getUnitViewerLookSides = vi.fn().mockResolvedValue({
        success: true,
        vanilla: side("vanilla"),
        final: { sessionId: "session-final", visualParts: [] },
        mods: [],
      });
      await open();
      fireEvent.change(await screen.findByLabelText("Units"), { target: { value: "all" } });
      fireEvent.click(await screen.findByText("Culture"));
      fireEvent.click(screen.getByRole("button", { name: "Alpha" }));

      expect(await screen.findByText("This unit has no model.")).toBeInTheDocument();
      expect(preview("vanilla")).toBeTruthy();
      expect(screen.getByText("The enabled mods don't change how this unit looks.")).toBeInTheDocument();
    });

    it("lists every existing unit with a note when the scan fails", async () => {
      setUp({});
      window.api!.getUnitViewerLookChanges = vi.fn().mockResolvedValue({ success: false, error: "no" });
      await open();

      expect(await screen.findByText(/Could not find the changed units/)).toBeInTheDocument();
      expect(screen.getByRole("button", { name: "Beta" })).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: "Gamma" })).not.toBeInTheDocument();
    });
  });
});
