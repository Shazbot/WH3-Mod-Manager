import { beforeEach, describe, expect, it } from "vitest";

import { resetConfigSavePayloadCache, selectConfigSavePayload } from "../../src/config/configSavePayload";
import initialState from "../../src/initialAppState";
import { configWith } from "../configFixture";

const createMod = (name: string, overrides: Partial<Mod> = {}): Mod => ({
  name,
  humanName: "",
  path: `/mods/${name}`,
  imgPath: "",
  workshopId: "",
  isEnabled: true,
  modDirectory: "/mods",
  isInData: false,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 1,
  isSymbolicLink: false,
  tags: [],
  reqModIdToName: [],
  ...overrides,
});

describe("selectConfigSavePayload", () => {
  beforeEach(resetConfigSavePayloadCache);

  it("saves the global optimizer options", () => {
    const workshopOptimizerOptions = { ...initialState.workshopOptimizerOptions, buildAtlases: true };
    const payload = selectConfigSavePayload({ ...initialState, workshopOptimizerOptions } as AppState);
    expect(payload.config.workshopOptimizerOptions).toEqual(workshopOptimizerOptions);
  });

  it("includes the Visuals culture sort option in the saved config payload", () => {
    const payload = selectConfigSavePayload({
      ...initialState,
      isVisualsSortByCultureEnabled: true,
      isVisualsHideDuplicatesEnabled: false,
      visualsSplitOrientation: "rows",
      visualsSplitRatio: 0.3,
      visualsTreeSplitRatio: 0.6,
    } as AppState);

    expect(payload.config.isVisualsSortByCultureEnabled).toBe(true);
    expect(payload.config.isVisualsHideDuplicatesEnabled).toBe(false);
    expect(payload.config.visualsSplitOrientation).toBe("rows");
    expect(payload.config.visualsSplitRatio).toBe(0.3);
    expect(payload.config.visualsTreeSplitRatio).toBe(0.6);
  });

  it("includes the Unit Viewer mode in the saved config payload", () => {
    const payload = selectConfigSavePayload({ ...initialState, unitViewerMode: "visualize" } as AppState);

    expect(payload.config.unitViewerMode).toBe("visualize");
  });

  it("includes the Unit Viewer wireframe option in the saved config payload", () => {
    const payload = selectConfigSavePayload({ ...initialState, unitViewerShowWireframe: false } as AppState);

    expect(payload.config.unitViewerShowWireframe).toBe(false);
  });

  it("includes the Unit Viewer unsynced animations option in the saved config payload", () => {
    const payload = selectConfigSavePayload({ ...initialState, unitViewerUnsyncedAnimations: false } as AppState);

    expect(payload.config.unitViewerUnsyncedAnimations).toBe(false);
  });

  it("includes the Unit Viewer card option in the saved config payload", () => {
    const payload = selectConfigSavePayload({ ...initialState, unitViewerShowUnitCard: false } as AppState);

    expect(payload.config.unitViewerShowUnitCard).toBe(false);
  });

  it("includes the Unit Viewer modded stats option in the saved config payload", () => {
    const payload = selectConfigSavePayload({ ...initialState, unitViewerShowModdedStats: true } as AppState);

    expect(payload.config.unitViewerShowModdedStats).toBe(true);
  });

  it("includes both skills display options in the saved config payload", () => {
    const payload = selectConfigSavePayload({
      ...initialState,
      isShowingSkillNodeSetNames: true,
      isShowingSkillsRankPanel: true,
      isShowingSkillDbKeys: true,
      hideRepeatedKeyPrefixes: false,
    } as AppState);

    expect(payload.config.isShowingSkillNodeSetNames).toBe(true);
    expect(payload.config.isShowingSkillsRankPanel).toBe(true);
    expect(payload.config.isShowingSkillDbKeys).toBe(true);
    expect(payload.config.hideRepeatedKeyPrefixes).toBe(false);
  });

  it("includes recent viewer packs in the saved config payload", () => {
    const payload = selectConfigSavePayload({
      ...initialState,
      recentPackPaths: ["/mods/first.pack", "/mods/second.pack"],
    } as AppState);

    expect(payload.config.recentPackPaths).toEqual(["/mods/first.pack", "/mods/second.pack"]);
  });

  it("retains cached metadata for unavailable preset mods and fills blank live metadata", () => {
    const liveMod = createMod("live.pack", { categories: [] });
    const appState = {
      ...initialState,
      currentPreset: { name: "", version: 2, mods: [liveMod] },
      allMods: [liveMod],
      presets: [{ name: "Saved", version: 2, mods: [{ name: "missing.pack" }] }],
      dataFromConfig: configWith({
        modUserData: {
          "live.pack": {
            categories: ["old category"],
            humanName: "Cached Live Title",
            author: "Cached Author",
            reqModIdToName: [["42", "Dependency"]],
          },
          "missing.pack": {
            humanName: "Missing Mod Title",
            author: "Missing Author",
            reqModIdToName: [["99", "Missing Dependency"]],
          },
          "unreferenced.pack": { humanName: "Drop Me" },
        },
      }),
    } as AppState;

    const payload = selectConfigSavePayload(appState);

    expect(payload.config.modUserData["live.pack"]).toEqual({
      humanName: "Cached Live Title",
      author: "Cached Author",
      reqModIdToName: [["42", "Dependency"]],
    });
    expect(payload.config.modUserData["missing.pack"]).toEqual({
      humanName: "Missing Mod Title",
      author: "Missing Author",
      reqModIdToName: [["99", "Missing Dependency"]],
    });
    expect(payload.config.modUserData["unreferenced.pack"]).toBeUndefined();
  });

  it("keeps the latest metadata after a referenced mod disappears during the session", () => {
    const liveMod = createMod("live.pack", { humanName: "Fresh Title", author: "Fresh Author" });
    const populatedState = {
      ...initialState,
      currentPreset: { name: "", version: 2, mods: [liveMod] },
      allMods: [liveMod],
      presets: [{ name: "Saved", version: 2, mods: [{ name: "live.pack" }] }],
    } as AppState;
    selectConfigSavePayload(populatedState);

    const missingState = {
      ...populatedState,
      currentPreset: { name: "", version: 2, mods: [] },
      allMods: [],
    } as AppState;
    const payload = selectConfigSavePayload(missingState);

    expect(payload.config.modUserData["live.pack"]).toEqual({
      humanName: "Fresh Title",
      author: "Fresh Author",
    });
  });
});
