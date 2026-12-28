import { describe, expect, it } from "vitest";

import appReducer, {
  setEnabledModsPaneSortingType,
  setFromConfig,
  setModListDensity,
  setModListWidth,
  toggleIsDualModListLayoutEnabled,
  toggleIsModListCategoryViewEnabled,
  toggleIsShowingDisabledModsLoadOrder,
  toggleIsSingleClickDisablePrevented,
} from "../src/appSlice";
import initialState from "../src/initialAppState";
import { configWith } from "./configFixture";
import { SortingType } from "../src/utility/modRowSorting";
import { selectConfigSavePayload, resetConfigSavePayloadCache } from "../src/config/configSavePayload";

describe("dual mod list layout option", () => {
  it("is on by default for a first run, so the All Mods tab opens with two panes", () => {
    expect(initialState.isDualModListLayoutEnabled).toBe(true);
  });

  it("toggles", () => {
    const off = appReducer(initialState, toggleIsDualModListLayoutEnabled());
    expect(off.isDualModListLayoutEnabled).toBe(false);
    expect(appReducer(off, toggleIsDualModListLayoutEnabled()).isDualModListLayoutEnabled).toBe(true);
  });

  it("is restored from the config, and stays off when the config predates it", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, isDualModListLayoutEnabled: true })),
    );
    expect(restored.isDualModListLayoutEnabled).toBe(true);

    // A config written before this option existed has no field; it must not read as enabled.
    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.isDualModListLayoutEnabled;
    const fromLegacy = appReducer(initialState, setFromConfig(configWith(legacyConfig)));
    expect(fromLegacy.isDualModListLayoutEnabled).toBe(false);
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    const payload = selectConfigSavePayload({ ...initialState, isDualModListLayoutEnabled: true });
    expect(payload.config.isDualModListLayoutEnabled).toBe(true);
  });
});

describe("disabled mods load order option", () => {
  it("is on by default", () => {
    expect(initialState.isShowingDisabledModsLoadOrder).toBe(true);
  });

  it("toggles", () => {
    const off = appReducer(initialState, toggleIsShowingDisabledModsLoadOrder());
    expect(off.isShowingDisabledModsLoadOrder).toBe(false);
    expect(appReducer(off, toggleIsShowingDisabledModsLoadOrder()).isShowingDisabledModsLoadOrder).toBe(true);
  });

  it("is restored from the config, and a config predating it keeps the on default", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, isShowingDisabledModsLoadOrder: false })),
    );
    expect(restored.isShowingDisabledModsLoadOrder).toBe(false);

    // Defaulting to on means the "?? state" idiom, not "!!" - the latter reads a missing key as off.
    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.isShowingDisabledModsLoadOrder;
    const fromLegacy = appReducer(initialState, setFromConfig(configWith(legacyConfig)));
    expect(fromLegacy.isShowingDisabledModsLoadOrder).toBe(true);
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    const payload = selectConfigSavePayload({ ...initialState, isShowingDisabledModsLoadOrder: false });
    expect(payload.config.isShowingDisabledModsLoadOrder).toBe(false);
  });
});

describe("prevent single-click disable option", () => {
  it("is off by default", () => {
    expect(initialState.isSingleClickDisablePrevented).toBe(false);
  });

  it("toggles", () => {
    const on = appReducer(initialState, toggleIsSingleClickDisablePrevented());
    expect(on.isSingleClickDisablePrevented).toBe(true);
    expect(appReducer(on, toggleIsSingleClickDisablePrevented()).isSingleClickDisablePrevented).toBe(false);
  });

  it("is restored from the config, and stays off when the config predates it", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, isSingleClickDisablePrevented: true })),
    );
    expect(restored.isSingleClickDisablePrevented).toBe(true);

    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.isSingleClickDisablePrevented;
    expect(appReducer(initialState, setFromConfig(configWith(legacyConfig))).isSingleClickDisablePrevented).toBe(false);
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    const payload = selectConfigSavePayload({ ...initialState, isSingleClickDisablePrevented: true });
    expect(payload.config.isSingleClickDisablePrevented).toBe(true);
  });
});

describe("mod list density option", () => {
  it("starts comfortable", () => {
    expect(initialState.modListDensity).toBe("comfortable");
  });

  it("is set to any of the three densities", () => {
    const roomy = appReducer(initialState, setModListDensity("roomy"));
    expect(roomy.modListDensity).toBe("roomy");
    expect(appReducer(roomy, setModListDensity("comfortable")).modListDensity).toBe("comfortable");
  });

  it("is restored from the config, and falls back to the default when the config predates it", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, modListDensity: "comfortable" })),
    );
    expect(restored.modListDensity).toBe("comfortable");

    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.modListDensity;
    expect(appReducer(initialState, setFromConfig(configWith(legacyConfig))).modListDensity).toBe("comfortable");
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    expect(selectConfigSavePayload({ ...initialState, modListDensity: "roomy" }).config.modListDensity).toBe("roomy");
  });
});

describe("mod list width option", () => {
  it("defaults to the pre-existing 1600px workspace", () => {
    expect(initialState.modListWidth).toBe("default");
  });

  it("sets and restores each width", () => {
    expect(appReducer(initialState, setModListWidth("wide")).modListWidth).toBe("wide");
    expect(appReducer(initialState, setModListWidth("full")).modListWidth).toBe("full");
    expect(
      appReducer(initialState, setFromConfig(configWith({ ...initialState, modListWidth: "wide" }))).modListWidth,
    ).toBe("wide");
  });

  it("uses Default for legacy or invalid config values", () => {
    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.modListWidth;
    expect(appReducer(initialState, setFromConfig(configWith(legacyConfig))).modListWidth).toBe("default");
    expect(
      appReducer(initialState, setFromConfig(configWith({ ...initialState, modListWidth: "invalid" as never })))
        .modListWidth,
    ).toBe("default");
  });

  it("is written to the config", () => {
    resetConfigSavePayloadCache();
    expect(selectConfigSavePayload({ ...initialState, modListWidth: "full" }).config.modListWidth).toBe("full");
  });
});

describe("mod list categories view option", () => {
  it("is off by default, so the dual layout opens on one flat list", () => {
    expect(initialState.isModListCategoryViewEnabled).toBe(false);
  });

  it("toggles", () => {
    const on = appReducer(initialState, toggleIsModListCategoryViewEnabled());
    expect(on.isModListCategoryViewEnabled).toBe(true);
    expect(appReducer(on, toggleIsModListCategoryViewEnabled()).isModListCategoryViewEnabled).toBe(false);
  });

  it("is restored from the config, and stays off when the config predates it", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, isModListCategoryViewEnabled: true })),
    );
    expect(restored.isModListCategoryViewEnabled).toBe(true);

    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.isModListCategoryViewEnabled;
    expect(appReducer(initialState, setFromConfig(configWith(legacyConfig))).isModListCategoryViewEnabled).toBe(false);
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    const payload = selectConfigSavePayload({ ...initialState, isModListCategoryViewEnabled: true });
    expect(payload.config.isModListCategoryViewEnabled).toBe(true);
  });
});

describe("the enabled pane's own sorting type", () => {
  it("starts on load order, like the list the other pane shares with the single layout", () => {
    expect(initialState.enabledModsPaneSortingType).toBe(SortingType.Ordered);
    expect(initialState.modRowsSortingType).toBe(SortingType.Ordered);
  });

  it("is set without touching the sorting type the other pane uses", () => {
    const sorted = appReducer(initialState, setEnabledModsPaneSortingType(SortingType.HumanName));
    expect(sorted.enabledModsPaneSortingType).toBe(SortingType.HumanName);
    expect(sorted.modRowsSortingType).toBe(SortingType.Ordered);
  });

  it("is restored from the config, and falls back to load order when the config predates it", () => {
    const restored = appReducer(
      initialState,
      setFromConfig(configWith({ ...initialState, enabledModsPaneSortingType: SortingType.Author })),
    );
    expect(restored.enabledModsPaneSortingType).toBe(SortingType.Author);

    const legacyConfig = { ...initialState } as Partial<AppState>;
    delete legacyConfig.enabledModsPaneSortingType;
    expect(appReducer(initialState, setFromConfig(configWith(legacyConfig))).enabledModsPaneSortingType).toBe(
      SortingType.Ordered,
    );
  });

  it("is written to the config, so it survives a restart", () => {
    resetConfigSavePayloadCache();
    const payload = selectConfigSavePayload({ ...initialState, enabledModsPaneSortingType: SortingType.LastUpdated });
    expect(payload.config.enabledModsPaneSortingType).toBe(SortingType.LastUpdated);
  });
});
