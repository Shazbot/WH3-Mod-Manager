import { describe, expect, it } from "vitest";

import appData from "../../src/appData";
import { buildAppConfig } from "../../src/config/buildAppConfig";
import { CONFIG_VERSION, emptyGameConfig, migrateAppConfig } from "../../src/config/migrateAppConfig";
import { supportedGames } from "../../src/supportedGames";

const createLegacyMod = (name: string, isEnabled: boolean, extra: Partial<Mod> = {}) =>
  ({
    name,
    humanName: `Human ${name}`,
    path: `/mods/${name}`,
    imgPath: `/mods/${name}.png`,
    workshopId: `id-${name}`,
    isEnabled,
    modDirectory: "/mods",
    isInData: false,
    loadOrder: undefined,
    author: "Author",
    isDeleted: false,
    isMovie: false,
    size: 4096,
    isSymbolicLink: false,
    tags: ["tag"],
    ...extra,
  }) as Mod;

const createLegacyConfig = () => ({
  currentGame: "wh3",
  isFeaturesForModdersEnabled: true,
  gameToCurrentPreset: {
    wh3: {
      name: "",
      version: 2,
      mods: [
        createLegacyMod("alpha.pack", true, { loadOrder: 0, categories: ["ui"] }),
        createLegacyMod("beta.pack", false),
        createLegacyMod("gamma.pack", true, { loadOrder: 1 }),
      ],
    },
  },
  gameToPresets: {
    wh3: [
      {
        name: "My Preset",
        version: 2,
        mods: [createLegacyMod("alpha.pack", true, { loadOrder: 0 }), createLegacyMod("beta.pack", false)],
      },
      {
        name: "On App Start",
        version: 2,
        mods: [createLegacyMod("alpha.pack", true), createLegacyMod("beta.pack", false)],
      },
    ],
  },
  alwaysEnabledMods: [createLegacyMod("alpha.pack", true), createLegacyMod("alpha.pack", true)],
  hiddenMods: [createLegacyMod("beta.pack", false)],
});

describe("migrateAppConfig", () => {
  it("defaults and validates optimizer options in older configs", () => {
    const defaults = migrateAppConfig(createLegacyConfig());
    expect(defaults.workshopOptimizerOptions).toMatchObject({ buildAtlases: false, reportDiagnostics: false });
    const customized = migrateAppConfig({
      ...createLegacyConfig(),
      workshopOptimizerOptions: { buildAtlases: true, armyScope: "invalid" } as never,
    });
    expect(customized.workshopOptimizerOptions).toMatchObject({ buildAtlases: true, armyScope: "subculture" });
  });
  it("loads and saves configs that still carry mod merging leftovers, and needs none of them", () => {
    const leftovers = [{ path: "/mods/a.pack", lastChanged: 1, humanName: "A", name: "a.pack" }];
    const clean = migrateAppConfig(createLegacyConfig());
    // An old (pre-version-3) config whose mods carry the removed field migrates the same as one without it.
    const legacy = createLegacyConfig();
    for (const mod of legacy.gameToCurrentPreset.wh3.mods)
      (mod as Mod & { mergedModsData?: unknown }).mergedModsData = leftovers;
    legacy.gameToPresets.wh3[0].mods[0] = createLegacyMod("alpha.pack", true, {
      loadOrder: 0,
      mergedModsData: leftovers,
    } as Partial<Mod>);
    const migrated = migrateAppConfig(legacy);
    expect(migrated).toEqual(clean);
    expect(JSON.stringify(migrated)).not.toContain("mergedModsData");
    // A current-version config that has unknown merge fields anywhere loads, keeps what it needs and is saveable.
    const current = {
      ...clean,
      newMergedPacks: [{ path: "/data/merged-01-01-2024-00-00-00.pack", creationTime: 1 }],
      games: {
        ...clean.games,
        wh3: {
          ...clean.games.wh3,
          currentPreset: {
            ...clean.games.wh3.currentPreset,
            mods: clean.games.wh3.currentPreset.mods.map((entry) => ({ ...entry, mergedModsData: leftovers })),
          },
        },
      },
    };
    expect(CONFIG_VERSION).toBe(3);
    const loaded = migrateAppConfig(current);
    expect(loaded.configVersion).toBe(3);
    expect(loaded.games.wh3.currentPreset.mods.map((entry) => entry.name)).toEqual([
      "alpha.pack",
      "beta.pack",
      "gamma.pack",
    ]);
    expect(() => JSON.stringify(loaded)).not.toThrow();
    appData.currentGame = "wh3";
    appData.gameToConfig = Object.fromEntries(
      supportedGames.map((game) => [game, emptyGameConfig()]),
    ) as typeof appData.gameToConfig;
    const { games: _games, ...appOptions } = loaded;
    const payload = {
      currentGame: "wh3",
      config: { ...appOptions, ...loaded.games.wh3, currentGame: "wh3" },
    } as unknown as ConfigSavePayload;
    const saved = buildAppConfig(payload);
    expect(saved.games.wh3.currentPreset.mods.map((entry) => entry.name)).toEqual([
      "alpha.pack",
      "beta.pack",
      "gamma.pack",
    ]);
    expect(saved.configVersion).toBe(3);
    expect(() => JSON.stringify(saved)).not.toThrow();
  });

  it("turns full Mod records into name/enabled/loadOrder entries", () => {
    const config = migrateAppConfig(createLegacyConfig());

    expect(config.configVersion).toBe(CONFIG_VERSION);
    // a saved user preset keeps only the mods it enables
    expect(config.games.wh3.presets[0]).toEqual({
      name: "My Preset",
      version: 2,
      mods: [{ name: "alpha.pack", loadOrder: 0 }],
    });
    // the current preset is a snapshot, so disabled mods and their position survive
    expect(config.games.wh3.currentPreset.mods).toEqual([
      { name: "alpha.pack", loadOrder: 0 },
      { name: "beta.pack", isEnabled: false },
      { name: "gamma.pack", loadOrder: 1 },
    ]);
  });

  it("keeps disabled mods in the auto-generated snapshot presets", () => {
    const config = migrateAppConfig(createLegacyConfig());

    const onAppStart = config.games.wh3.presets.find((preset) => preset.name === "On App Start");
    expect(onAppStart?.mods).toEqual([{ name: "alpha.pack" }, { name: "beta.pack", isEnabled: false }]);
  });

  it("lifts per-mod data out of the presets into one map per game", () => {
    const config = migrateAppConfig(createLegacyConfig());

    expect(config.games.wh3.modUserData["alpha.pack"]).toEqual({
      categories: ["ui"],
      humanName: "Human alpha.pack",
      author: "Author",
    });
    // things a disk scan recomputes are not stored at all
    expect(JSON.stringify(config)).not.toContain("/mods/alpha.pack.png");
  });

  it("reduces always-enabled and hidden mods to deduped name lists", () => {
    const config = migrateAppConfig(createLegacyConfig());

    expect(config.alwaysEnabledModNames).toEqual(["alpha.pack"]);
    expect(config.hiddenModNames).toEqual(["beta.pack"]);
  });

  it("recovers the real order of a preset saved before array order meant anything", () => {
    const config = migrateAppConfig({
      currentGame: "wh3",
      gameToPresets: {
        wh3: [
          {
            name: "Legacy",
            // no version: array order is meaningless, the load order pins are authoritative
            mods: [
              createLegacyMod("gamma.pack", true, { loadOrder: 2 }),
              createLegacyMod("alpha.pack", true, { loadOrder: 0 }),
              createLegacyMod("beta.pack", true, { loadOrder: 1 }),
            ],
          },
        ],
      },
    });

    const preset = config.games.wh3.presets[0];
    expect(preset.version).toBe(2);
    expect(preset.mods.map((entry) => entry.name)).toEqual(["alpha.pack", "beta.pack", "gamma.pack"]);
  });

  it("folds the pre-multi-game wh3-only fields into the per-game containers", () => {
    const config = migrateAppConfig({
      currentGame: "wh3",
      currentPreset: { name: "", version: 2, mods: [createLegacyMod("alpha.pack", true)] },
      presets: [{ name: "Old", version: 2, mods: [createLegacyMod("alpha.pack", true)] }],
      appFolderPaths: { gamePath: "C:/wh3", contentFolder: "C:/content", dataFolder: "C:/wh3/data" },
    });

    expect(config.games.wh3.currentPreset.mods).toEqual([{ name: "alpha.pack" }]);
    expect(config.games.wh3.presets.map((preset) => preset.name)).toEqual(["Old"]);
    expect(config.gameFolderPaths.wh3.gamePath).toBe("C:/wh3");
    expect(config.gameFolderPaths.wh3.contentFolder).toBe("C:/content");
  });

  it("fills in every supported game and the option defaults", () => {
    const config = migrateAppConfig({});

    expect(config.currentGame).toBe("wh3");
    expect(config.isVisualsSortByCultureEnabled).toBe(true);
    expect(config.isVisualsHideDuplicatesEnabled).toBe(true);
    expect(config.visualsSplitOrientation).toBeUndefined();
    expect(config.visualsSplitRatio).toBe(0.5);
    expect(config.visualsTreeSplitRatio).toBe(0.7);
    expect(config.unitViewerMode).toBe("visualize");
    expect(config.unitViewerShowWireframe).toBe(true);
    expect(config.unitViewerUnsyncedAnimations).toBe(true);
    expect(config.unitViewerShowUnitCard).toBe(true);
    expect(config.hideRepeatedKeyPrefixes).toBe(true);
    expect(config.modListWidth).toBe("default");
    expect(config.recentPackPaths).toEqual([]);
    expect(config.games.rome2).toEqual({
      currentPreset: { name: "", mods: [], version: 2 },
      presets: [],
      modUserData: {},
      // Load order rules are per game, so an untouched game starts with none of each kind.
      loadOrderRules: [],
      disabledModLoadOrderRules: [],
      loadOrderRuleDisabledPacks: [],
    });
    expect(config.gameFolderPaths.rome2.modSourceOrder).toEqual(["data", "workshop"]);
    expect(config.alwaysEnabledModNames).toEqual([]);
  });

  it("restores a valid mod list width and defaults invalid values", () => {
    expect(migrateAppConfig({ modListWidth: "wide" }).modListWidth).toBe("wide");
    expect(migrateAppConfig({ configVersion: CONFIG_VERSION, modListWidth: "unexpected" }).modListWidth).toBe(
      "default",
    );
  });

  it("filters vanilla and duplicate recent viewer packs while migrating", () => {
    const config = migrateAppConfig({
      configVersion: CONFIG_VERSION,
      currentGame: "wh3",
      recentPackPaths: ["/mods/db.pack", "C:\\Mods\\Example.pack", "c:/mods/example.pack"],
    });

    expect(config.recentPackPaths).toEqual(["C:\\Mods\\Example.pack"]);
  });

  it("preserves the Visuals culture sort option", () => {
    const config = migrateAppConfig({
      ...createLegacyConfig(),
      isVisualsSortByCultureEnabled: true,
      isVisualsHideDuplicatesEnabled: false,
    });

    expect(config.isVisualsSortByCultureEnabled).toBe(true);
    expect(config.isVisualsHideDuplicatesEnabled).toBe(false);
  });

  it("keeps a valid Visuals split orientation and drops junk", () => {
    const base = createLegacyConfig();
    expect(migrateAppConfig({ ...base, visualsSplitOrientation: "rows" }).visualsSplitOrientation).toBe("rows");
    expect(migrateAppConfig({ ...base, visualsSplitOrientation: "columns" }).visualsSplitOrientation).toBe("columns");
    expect(
      migrateAppConfig({ ...base, visualsSplitOrientation: "diagonal" as never }).visualsSplitOrientation,
    ).toBeUndefined();
  });

  it("clamps the Visuals split ratio and defaults junk to half", () => {
    const base = createLegacyConfig();
    expect(migrateAppConfig({ ...base, visualsSplitRatio: 0.3 }).visualsSplitRatio).toBe(0.3);
    expect(migrateAppConfig({ ...base, visualsSplitRatio: 2 }).visualsSplitRatio).toBe(0.85);
    expect(migrateAppConfig({ ...base, visualsSplitRatio: "wide" as never }).visualsSplitRatio).toBe(0.5);
  });

  it("clamps the Visuals tree split ratio and defaults junk to 0.7", () => {
    const base = createLegacyConfig();
    expect(migrateAppConfig({ ...base, visualsTreeSplitRatio: 0.6 }).visualsTreeSplitRatio).toBe(0.6);
    expect(migrateAppConfig({ ...base, visualsTreeSplitRatio: 0 }).visualsTreeSplitRatio).toBe(0.15);
    expect(migrateAppConfig({ ...base, visualsTreeSplitRatio: "wide" as never }).visualsTreeSplitRatio).toBe(0.7);
  });

  it("preserves the Unit Viewer mode", () => {
    const config = migrateAppConfig({
      ...createLegacyConfig(),
      unitViewerMode: "compare",
    });

    expect(config.unitViewerMode).toBe("compare");
  });

  it("preserves the Unit Viewer wireframe option", () => {
    const config = migrateAppConfig({
      ...createLegacyConfig(),
      unitViewerShowWireframe: false,
    });

    expect(config.unitViewerShowWireframe).toBe(false);
  });

  it("preserves the Unit Viewer unsynced animations option", () => {
    const config = migrateAppConfig({
      ...createLegacyConfig(),
      unitViewerUnsyncedAnimations: false,
    });

    expect(config.unitViewerUnsyncedAnimations).toBe(false);
  });

  it("preserves the Unit Viewer card option", () => {
    const config = migrateAppConfig({
      ...createLegacyConfig(),
      unitViewerShowUnitCard: false,
    });

    expect(config.unitViewerShowUnitCard).toBe(false);
  });

  it("is idempotent and leaves an already-migrated config alone", () => {
    const once = migrateAppConfig(createLegacyConfig());
    const twice = migrateAppConfig(once);

    expect(twice).toEqual(once);
  });

  it("rejects a config that isn't an object", () => {
    expect(() => migrateAppConfig(null)).toThrow();
    expect(() => migrateAppConfig("nonsense")).toThrow();
  });
});
