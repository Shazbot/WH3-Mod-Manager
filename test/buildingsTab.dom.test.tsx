import React from "react";
import { act, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import BuildingsTab from "../src/components/buildings/BuildingsTab";
import type { BuildingsCatalog } from "../src/buildingsData/types";

const appState = {
  currentGame: "wh3",
  currentPreset: { mods: [] },
  mapSelectedRegion: undefined,
  moddersPrefix: "me",
  isFeaturesForModdersEnabled: false,
  packsData: {},
  deepCloneTarget: undefined,
};

vi.mock("../src/hooks", () => ({
  useAppSelector: (selector: (state: { app: typeof appState }) => unknown) => selector({ app: appState }),
  useAppDispatch: () => vi.fn(),
}));

vi.mock("../src/components/buildings/BuildingsFilters", () => ({ default: () => <div /> }));

const catalog: BuildingsCatalog = {
  campaigns: [],
  regions: [],
  cultures: [],
  subcultures: [],
  factions: [],
  settlementTypes: [],
  foreignSlotTypes: [],
  units: [],
  unitGroups: [],
  unitGroupsByUnit: {},
  cultureVariantsByBuilding: {},
  buildingIcons: [],
  effects: [],
  effectScopes: [],
  chainKeys: [],
  dbPackPath: "",
  tableSchemas: {},
  moddersPrefix: "me",
  nextNumericIds: {},
};

const renderTab = (isFeaturesForModdersEnabled: boolean) => {
  appState.isFeaturesForModdersEnabled = isFeaturesForModdersEnabled;
  let rebuildListener: ((event: unknown, isRebuilding: boolean) => void) | undefined;
  window.api = {
    getBuildingsCatalog: vi.fn().mockResolvedValue({ success: true, catalog }),
    onBuildingsDataRebuild: (callback: (event: unknown, isRebuilding: boolean) => void) => {
      rebuildListener = callback;
      return () => undefined;
    },
  } as never;
  return { ...render(<BuildingsTab />), emitRebuild: (isRebuilding: boolean) => rebuildListener?.({}, isRebuilding) };
};

describe("BuildingsTab modder gate", () => {
  it("shows the editing sub-tab when modder features are enabled", async () => {
    renderTab(true);
    await waitFor(() => expect(screen.getByText("New rows")).toBeInTheDocument());
  });

  it("keeps the Buildings tab read-only without the option", async () => {
    renderTab(false);
    await waitFor(() => expect(window.api!.getBuildingsCatalog).toHaveBeenCalled());

    expect(screen.queryByText("New rows")).not.toBeInTheDocument();
    expect(screen.queryByText("Save to pack")).not.toBeInTheDocument();
  });

  it("shows a popup while the main process rebuilds Buildings data", async () => {
    const { emitRebuild } = renderTab(false);
    await waitFor(() => expect(window.api!.getBuildingsCatalog).toHaveBeenCalled());

    act(() => emitRebuild(true));
    expect(screen.getByRole("status")).toHaveTextContent("Rebuilding Buildings data");

    act(() => emitRebuild(false));
    expect(screen.queryByRole("status")).not.toBeInTheDocument();
  });

  it("fetches the catalog once with the settled pending rows and the board without the catalog", async () => {
    appState.isFeaturesForModdersEnabled = true;
    const loaded: BuildingsCatalog = {
      ...catalog,
      dbPackPath: "C:\\game\\data\\db.pack",
      campaigns: [{ key: "camp", localizedName: "Camp" }],
      regions: [{ key: "region_a", localizedName: "Region A", campaigns: ["camp"] }],
    };
    const getBuildingsCatalog = vi.fn().mockResolvedValue({ success: true, catalog: loaded });
    // The board answer has no catalog any more: it carries the view and the row issues only.
    const getBuildingsRegionView = vi.fn().mockResolvedValue({
      success: true,
      view: {
        query: {},
        bands: [],
        edges: [],
        slotTemplates: [],
        settlementTypeOptions: [],
        disabledLevels: [],
        existingBuildings: [],
      },
      rowIssues: [],
    });
    window.api = {
      getBuildingsCatalog,
      getBuildingsRegionView,
      onBuildingsDataRebuild: () => () => undefined,
    } as never;
    render(<BuildingsTab />);
    await waitFor(() => expect(getBuildingsRegionView).toHaveBeenCalled());
    expect(getBuildingsCatalog).toHaveBeenCalledTimes(1);
    expect(getBuildingsCatalog.mock.calls[0][1].order).toEqual([]);
    expect(getBuildingsRegionView.mock.calls[0][1]).toMatchObject({ campaign: "camp", region: "region_a" });
    expect(getBuildingsRegionView.mock.calls[0][2].order).toEqual([]);
    // nothing else asks for the catalog while the pending rows stay as they are
    await new Promise((resolve) => setTimeout(resolve, 400));
    expect(getBuildingsCatalog).toHaveBeenCalledTimes(1);
  });
});
