import { describe, expect, it } from "vitest";

import {
  ControlError,
  describePreset,
  describePresets,
  planSelection,
  resolveMods,
  startGameOptions,
} from "../src/appControl/modSelection";
import initialState from "../src/initialAppState";

const createMod = (name: string, overrides: Partial<Mod> = {}): Mod => ({
  humanName: `${name} display`,
  name,
  path: `C:/mods/${name}`,
  imgPath: "",
  workshopId: `id_${name}`,
  isEnabled: false,
  modDirectory: "",
  isInData: false,
  loadOrder: undefined,
  author: "",
  isDeleted: false,
  isMovie: false,
  size: 0,
  isSymbolicLink: false,
  categories: [],
  tags: [],
  ...overrides,
});

const createState = (mods: Mod[], overrides: Partial<AppState> = {}): AppState => ({
  ...initialState,
  currentPreset: { ...initialState.currentPreset, mods },
  allMods: mods,
  presets: [],
  alwaysEnabledModNames: [],
  ...overrides,
});

describe("app control mod selection", () => {
  const mods = [
    createMod("alpha.pack", { isEnabled: true }),
    createMod("beta.pack"),
    createMod("gamma.pack", { workshopId: "12345" }),
  ];

  it("matches pack names with or without .pack, Workshop IDs, and display names", () => {
    expect(resolveMods(mods, ["ALPHA", "beta.pack", "12345", "beta.pack display"]).map((mod) => mod.name)).toEqual([
      "alpha.pack",
      "beta.pack",
      "gamma.pack",
      "beta.pack",
    ]);
  });

  it("reports every unmatched or ambiguous identifier", () => {
    const duplicated = [
      ...mods,
      createMod("delta.pack", { humanName: "Shared" }),
      createMod("epsilon.pack", { humanName: "Shared" }),
    ];
    expect(() => resolveMods(duplicated, ["missing", "shared"])).toThrow(ControlError);
    try {
      resolveMods(duplicated, ["missing", "shared"]);
    } catch (error) {
      expect((error as ControlError).details).toEqual({
        missing: ["missing"],
        ambiguous: [{ identifier: "shared", matches: ["delta.pack", "epsilon.pack"] }],
      });
    }
  });

  it("enables exactly the requested mods without touching the original state", () => {
    const state = createState(mods);
    const plan = planSelection(state, { only: ["beta", "gamma"] });
    expect(plan.enabledMods.sort()).toEqual(["beta.pack", "gamma.pack"]);
    expect(plan.changed).toEqual({ enabled: ["beta.pack", "gamma.pack"], disabled: ["alpha.pack"], loadOrder: false });
    expect(state.currentPreset.mods.find((mod) => mod.name === "alpha.pack")?.isEnabled).toBe(true);
  });

  it("keeps always-enabled mods on and warns when asked to disable them", () => {
    const state = createState(mods, { alwaysEnabledModNames: ["alpha.pack"] });
    const plan = planSelection(state, { disable: ["alpha"] });
    expect(plan.enabledMods).toEqual(["alpha.pack"]);
    expect(plan.warnings).toEqual(["alpha.pack is always enabled, so it stays enabled."]);
  });

  it("applies a preset before enable and disable changes", () => {
    const state = createState(mods, {
      presets: [{ name: "Campaign", mods: [{ name: "beta.pack" }] as SavedPreset["mods"] }],
    });
    const plan = planSelection(state, { preset: "Campaign", enable: ["gamma"] });
    expect(plan.enabledMods.sort()).toEqual(["beta.pack", "gamma.pack"]);
  });

  it("enables ordered mods, loads them first, and clears other manual positions", () => {
    const state = createState([
      createMod("alpha.pack", { isEnabled: true }),
      createMod("beta.pack"),
      createMod("delta.pack", { isEnabled: true, loadOrder: 0 }),
      createMod("gamma.pack"),
      createMod("zeta.pack", { isEnabled: true }),
    ]);
    const plan = planSelection(state, { order: ["gamma", "zeta.pack", "alpha"] });
    expect(plan.enabledMods).toEqual(["gamma.pack", "zeta.pack", "alpha.pack", "delta.pack"]);
    expect(plan.changed).toEqual({ enabled: ["gamma.pack"], disabled: [], loadOrder: true });
    const loadOrders = Object.fromEntries(plan.nextState.currentPreset.mods.map((mod) => [mod.name, mod.loadOrder]));
    expect(loadOrders).toEqual({
      "alpha.pack": 2,
      "beta.pack": undefined,
      "delta.pack": undefined,
      "gamma.pack": 0,
      "zeta.pack": 1,
    });
  });

  it("reports an unchanged load order when the order already matches", () => {
    const state = createState([
      createMod("alpha.pack", { isEnabled: true }),
      createMod("beta.pack", { isEnabled: true }),
    ]);
    expect(planSelection(state, { order: ["alpha", "beta"] }).changed.loadOrder).toBe(false);
    expect(planSelection(state, { order: ["beta"] }).enabledMods).toEqual(["beta.pack", "alpha.pack"]);
  });

  it("applies the order after only, so the ordered mods stay enabled", () => {
    const state = createState(mods);
    const plan = planSelection(state, { only: ["beta"], order: ["gamma", "beta"] });
    expect(plan.enabledMods).toEqual(["gamma.pack", "beta.pack"]);
  });

  it("rejects repeated ordered mods and ordered mods that are also disabled", () => {
    const state = createState(mods);
    expect(() => planSelection(state, { order: ["beta", "beta.pack"] })).toThrow("listed more than once");
    expect(() => planSelection(state, { order: ["beta"], disable: ["beta"] })).toThrow("both enabled and disabled");
  });

  it("rejects unknown presets and mods named in both enable and disable", () => {
    const state = createState(mods);
    expect(() => planSelection(state, { preset: "Nope" })).toThrow("Unknown preset: Nope");
    expect(() => planSelection(state, { enable: ["beta"], disable: ["beta.pack"] })).toThrow(
      "both enabled and disabled",
    );
  });

  it("turns off the saved auto-start option when a launch turns on the other one", () => {
    const battleState = createState(mods, { isAutoStartCustomBattleEnabled: true });
    expect(startGameOptions(battleState, { autoStartNewCampaign: true })).toMatchObject({
      isAutoStartCustomBattleEnabled: false,
      isAutoStartNewCampaignEnabled: true,
    });
    expect(startGameOptions(battleState)).toMatchObject({
      isAutoStartCustomBattleEnabled: true,
      isAutoStartNewCampaignEnabled: false,
    });
    const campaignState = createState(mods, { isAutoStartNewCampaignEnabled: true });
    expect(startGameOptions(campaignState, { autoStartCustomBattle: true })).toMatchObject({
      isAutoStartCustomBattleEnabled: true,
      isAutoStartNewCampaignEnabled: false,
    });
  });

  it("maps the luaSocket launch override and defaults it to off", () => {
    const state = createState(mods);
    expect(startGameOptions(state, { luaSocket: true }).isLuaSocketEnabled).toBe(true);
    expect(startGameOptions(state).isLuaSocketEnabled).toBe(false);
  });

  describe("preset queries", () => {
    const presetMods = [
      createMod("alpha.pack", { humanName: "Alpha", author: "Ann", categories: ["gameplay"], isInData: true }),
      createMod("beta.pack"),
      createMod("core.pack"),
    ];
    const presets = [
      {
        name: "Campaign",
        version: 3,
        mods: [
          { name: "beta.pack", loadOrder: 0 },
          { name: "alpha.pack" },
          { name: "off.pack", isEnabled: false },
          { name: "gone.pack" },
        ],
      },
      { name: "Empty", mods: [] },
    ];
    const state = createState(presetMods, {
      presets,
      alwaysEnabledModNames: ["core.pack"],
      lastSelectedPreset: presets[0],
    });

    it("summarizes each preset with counts and the last selected one", () => {
      expect(describePresets(state)).toEqual({
        game: "wh3",
        presets: [
          { name: "Campaign", version: 3, modCount: 4, enabledCount: 3, missingCount: 2, isLastSelected: true },
          { name: "Empty", modCount: 0, enabledCount: 0, missingCount: 0, isLastSelected: false },
        ],
      });
    });

    it("describes entries in preset order with paths for installed mods only", () => {
      const detail = describePreset(state, "Campaign");
      expect(detail).toMatchObject({ name: "Campaign", version: 3, isLastSelected: true });
      expect(detail.enabledMods).toEqual(expect.arrayContaining(["alpha.pack", "beta.pack", "core.pack"]));
      expect(detail.enabledMods[0]).toBe("beta.pack");
      expect(detail.mods.map((mod) => mod.name)).toEqual(["beta.pack", "alpha.pack", "off.pack", "gone.pack"]);
      const [beta, alpha, off, gone] = detail.mods;
      expect(beta).toMatchObject({
        isInstalled: true,
        hasManualLoadOrder: true,
        path: "C:/mods/beta.pack",
        loadOrder: 0,
      });
      expect(alpha).toMatchObject({
        isEnabled: true,
        path: "C:/mods/alpha.pack",
        humanName: "Alpha",
        author: "Ann",
        categories: ["gameplay"],
        isInData: true,
        hasManualLoadOrder: false,
      });
      expect(alpha.loadOrder).toBe(detail.enabledMods.indexOf("alpha.pack"));
      expect(off).toMatchObject({ isEnabled: false, isInstalled: false });
      expect(gone).toMatchObject({ isEnabled: true, isInstalled: false });
      expect(gone).not.toHaveProperty("path");
    });

    it("rejects an unknown preset", () => {
      expect(() => describePreset(state, "Nope")).toThrow("Unknown preset: Nope");
    });
  });
});
