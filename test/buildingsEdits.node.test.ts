import { describe, expect, it } from "vitest";

import {
  buildingsEditReducer,
  emptyBuildingsEditState,
  findKeyCollisions,
  LOC_TABLE,
  newRowsByTable,
  takeNumericId,
  type BuildingsEditState,
} from "../src/buildingsData/edits";
import {
  addBuildingChainRows,
  addBuildingLevelRows,
  canAddBuildingAbove,
  addGarrisonRows,
  addRecruitableUnitRows,
  canAddBuildingBelow,
  canMoveBuilding,
  canMoveBuildingChain,
  cloneCaiRows,
  disableBuildingRows,
  excludeFromSetRows,
  levelsToShiftForBuildingBelow,
  moveBuildingChainRows,
  moveBuildingRows,
} from "../src/buildingsData/editActions";
import type { BuildingsTableRows, BuildingsTile } from "../src/buildingsData/types";

const CAMPAIGN = "camp";
const REGION = "region_x";

const baseTables = (): BuildingsTableRows => ({
  building_chains_tables: [{ key: "chain_a", building_superchain: "super_a" }],
  building_levels_tables: [{ level_name: "a_1", chain: "chain_a", level: "0", visible_in_ui: "true" }],
  building_culture_variants_tables: [
    { building: "a_1", culture: "emp", subculture: "", faction: "", disables: "false" },
  ],
  building_sets_tables: [{ key: "set_one", sort_order: "1", show_in_ui: "true" }],
  building_set_to_building_junctions_tables: [
    { building_chain: "chain_a", building_level: "", building_set: "set_one", exclude: "false" },
  ],
  cultures_tables: [{ key: "emp" }],
  cultures_subcultures_tables: [{ subculture: "emp_sub", culture: "emp" }],
  factions_tables: [{ key: "emp_faction", subculture: "emp_sub" }],
  regions_tables: [{ key: REGION }],
  campaigns_tables: [{ campaign_name: CAMPAIGN }],
  start_pos_region_slot_templates_tables: [
    { campaign: CAMPAIGN, id: "1", region: REGION, slot_template: "tmpl", slot_type: "secondary" },
  ],
  slot_template_permitted_building_chains_tables: [
    { slot_template: "tmpl", chain: "chain_a", chain_set: "", super_chain: "", remove: "false" },
  ],
});

const withRows = (state: BuildingsEditState, rows: ReturnType<typeof addBuildingLevelRows>, groupId?: string) =>
  buildingsEditReducer(state, { type: "addRows", rows, groupId });


describe("buildingsEditReducer", () => {
  it("assigns one group id to every row of a single action", () => {
    const state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "addBuilding", values: { level_name: "x" } },
      { table: "building_culture_variants_tables", origin: "addBuilding", values: { building: "x" } },
    ]);
    const groups = new Set(Object.values(state.rowsById).map((row) => row.groupId));
    expect(groups.size).toBe(1);
    expect(state.order).toHaveLength(2);
  });

  it("edits a single cell without touching its neighbours", () => {
    let state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "addBuilding", values: { level_name: "x", create_cost: "100" } },
    ]);
    const id = state.order[0];
    state = buildingsEditReducer(state, { type: "setCell", id, column: "create_cost", value: "250" });
    expect(state.rowsById[id].values).toEqual({ level_name: "x", create_cost: "250" });
  });

  it("ignores an edit to a row that is gone", () => {
    const state = emptyBuildingsEditState();
    expect(buildingsEditReducer(state, { type: "setCell", id: "nope", column: "a", value: "b" })).toBe(state);
  });

  it("removes a whole group, which is how an added building is undone", () => {
    let state = withRows(
      emptyBuildingsEditState(),
      [
        { table: "building_levels_tables", origin: "addBuilding", values: { level_name: "x" } },
        { table: "building_culture_variants_tables", origin: "addBuilding", values: { building: "x" } },
      ],
      "group_one",
    );
    state = withRows(
      state,
      [{ table: "building_levels_tables", origin: "addBuilding", values: { level_name: "y" } }],
      "group_two",
    );

    state = buildingsEditReducer(state, { type: "removeGroup", groupId: "group_one" });
    expect(state.order).toHaveLength(1);
    expect(Object.values(state.rowsById)[0].values.level_name).toBe("y");
  });

  it("keeps insertion order when grouping by table", () => {
    let state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "addBuilding", values: { level_name: "first" } },
    ]);
    state = withRows(state, [
      { table: "building_levels_tables", origin: "addBuilding", values: { level_name: "second" } },
    ]);
    expect(newRowsByTable(state).building_levels_tables.map((row) => row.values.level_name)).toEqual([
      "first",
      "second",
    ]);
  });

  it("updates an existing keyed row when an action upserts it", () => {
    let state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "moveBuilding", values: { level_name: "a_1", level: "1" } },
    ]);
    const rowId = state.order[0];
    state = buildingsEditReducer(state, {
      type: "upsertRows",
      rows: [{ table: "building_levels_tables", origin: "moveBuilding", values: { level_name: "a_1", level: "2" } }],
    });

    expect(state.order).toEqual([rowId]);
    expect(state.rowsById[rowId].values).toEqual({ level_name: "a_1", level: "2" });
  });

  it("adds each new key once when an upsert action contains several rows", () => {
    const state = buildingsEditReducer(emptyBuildingsEditState(), {
      type: "upsertRows",
      rows: [
        { table: "building_levels_tables", origin: "moveBuilding", values: { level_name: "a_1", level: "1" } },
        { table: "building_levels_tables", origin: "moveBuilding", values: { level_name: "a_2", level: "2" } },
        { table: "building_levels_tables", origin: "moveBuilding", values: { level_name: "a_1", level: "3" } },
      ],
    });

    expect(state.order).toHaveLength(2);
    expect(state.rowsById[state.order[0]].values.level).toBe("3");
  });
});

describe("takeNumericId", () => {
  it("hands out consecutive ids from the seeded cursor", () => {
    const cursors = { building_units_allowed_tables: 41 };
    expect(takeNumericId(cursors, "building_units_allowed_tables")).toBe("41");
    expect(takeNumericId(cursors, "building_units_allowed_tables")).toBe("42");
    expect(cursors.building_units_allowed_tables).toBe(43);
  });

  it("starts at zero for a table it has never seen", () => {
    expect(takeNumericId({}, "whatever_tables")).toBe("0");
  });
});

describe("numeric-id cursor seeding", () => {
  it("seeds an empty edit session from the catalog", () => {
    const state = buildingsEditReducer(emptyBuildingsEditState(), {
      type: "seedNumericIdCursors",
      numericIdCursors: { building_units_allowed_tables: 42 },
    });
    expect(takeNumericId({ ...state.numericIdCursors }, "building_units_allowed_tables")).toBe("42");
  });

  it("does not renumber IDs after pending rows exist", () => {
    const pending = buildingsEditReducer(emptyBuildingsEditState({ building_units_allowed_tables: 42 }), {
      type: "addRows",
      rows: addRecruitableUnitRows(
        { levelKey: "a_1", unitKey: "spearmen" },
        {
          building_units_allowed_tables: 42,
        },
      ),
      numericIdCursors: { building_units_allowed_tables: 43 },
    });
    const refreshed = buildingsEditReducer(pending, {
      type: "seedNumericIdCursors",
      numericIdCursors: { building_units_allowed_tables: 100 },
    });
    expect(refreshed).toBe(pending);
    expect(refreshed.numericIdCursors.building_units_allowed_tables).toBe(43);
  });
});

describe("addBuildingLevelRows", () => {
  const input = {
    levelKey: "my_barracks_2",
    chainKey: "chain_a",
    level: 1,
    setKey: "set_one",
    culture: "emp",
    subculture: "",
    faction: "",
    title: "My Barracks",
    createTime: 2,
    createCost: 500,
    upkeepCost: 50,
    upgradeFromLevelKey: "a_1",
  };

  it("writes the level, the variant, the upgrade and the name loc", () => {
    const rows = addBuildingLevelRows(input, {});
    const tables = rows.map((row) => row.table);
    expect(tables).toContain("building_levels_tables");
    expect(tables).toContain("building_culture_variants_tables");
    expect(tables).toContain("building_upgrades_junction_tables");
    expect(tables).toContain(LOC_TABLE);
  });

  it("skips the set junction when the chain is already bound to that set", () => {
    const rows = addBuildingLevelRows({ ...input, isChainAlreadyInSet: true }, {});
    expect(rows.some((row) => row.table === "building_set_to_building_junctions_tables")).toBe(false);
  });

  it("writes the set junction when the chain is not bound to it", () => {
    const rows = addBuildingLevelRows({ ...input, setKey: "set_two" }, {});
    const junction = rows.find((row) => row.table === "building_set_to_building_junctions_tables");
    expect(junction?.values).toMatchObject({ building_chain: "chain_a", building_set: "set_two", exclude: "false" });
  });

  it("writes the upgrade from the existing building to the new one", () => {
    const rows = addBuildingLevelRows(input, {});
    const upgrade = rows.find((row) => row.table === "building_upgrades_junction_tables");
    expect(upgrade?.values).toEqual({ from: "a_1", to: "my_barracks_2" });
  });

  it("writes the reverse upgrade when adding a lower level", () => {
    const rows = addBuildingLevelRows({ ...input, upgradeFromLevelKey: undefined, upgradeToLevelKey: "a_2" }, {});
    expect(rows.find((row) => row.table === "building_upgrades_junction_tables")?.values).toEqual({
      from: "my_barracks_2",
      to: "a_2",
    });
  });

  it("inserts a lower level at the old level and shifts the existing row up", () => {
    const rows = addBuildingLevelRows(
      {
        ...input,
        levelKey: "my_barracks_1",
        level: 0,
        upgradeFromLevelKey: undefined,
        upgradeToLevelKey: "a_1",
        shiftedLevelRows: [
          {
            levelKey: "a_1",
            level: 0,
            values: { level_name: "a_1", chain: "chain_a", level: "0", create_time: "7" },
          },
        ],
      },
      {},
    );
    expect(
      rows
        .filter((row) => row.table === "building_levels_tables")
        .map((row) => ({ key: row.values.level_name, level: row.values.level })),
    ).toEqual([
      { key: "my_barracks_1", level: "0" },
      { key: "a_1", level: "1" },
    ]);
    expect(rows.find((row) => row.values.level_name === "a_1")?.values.create_time).toBe("7");
    expect(rows.find((row) => row.values.level_name === "a_1")?.origin).toBe("shiftBuildingLevel");
  });

  it("copies effects onto the new building, under the same group as everything else", () => {
    const rows = addBuildingLevelRows(
      {
        ...input,
        effects: [
          { effectKey: "eff_growth", scope: "building_to_building_own", value: 4 },
          { effectKey: "eff_order", scope: "region_to_region_own", value: -2 },
        ],
      },
      {},
    );
    const effects = rows.filter((row) => row.table === "building_effects_junction_tables");
    expect(effects).toHaveLength(2);
    expect(effects[0].values).toEqual({
      building: "my_barracks_2",
      effect: "eff_growth",
      effect_scope: "building_to_building_own",
      value: "4",
    });
    // Negative values survive: an effect that subtracts is as ordinary as one that adds.
    expect(effects[1].values.value).toBe("-2");
    expect(effects.every((row) => row.origin === "addBuilding")).toBe(true);
  });

  it("copies recruitment and garrison rows with fresh numeric ids", () => {
    const cursors = {
      building_units_allowed_tables: 41,
      building_level_armed_citizenry_junctions_tables: 73,
    };
    const rows = addBuildingLevelRows(
      {
        ...input,
        recruitableUnits: [{ unitKey: "spearmen", faction: "emp_faction", xp: 3 }, { unitKey: "archers" }],
        garrisonUnitGroups: ["group_a", "group_a", "group_b"],
      },
      cursors,
    );

    expect(rows.filter((row) => row.table === "building_units_allowed_tables").map((row) => row.values)).toEqual([
      {
        key: "41",
        building: "my_barracks_2",
        unit: "spearmen",
        XP: "3",
        faction: "emp_faction",
        enabled: "true",
      },
      {
        key: "42",
        building: "my_barracks_2",
        unit: "archers",
        XP: "0",
        faction: "",
        enabled: "true",
      },
    ]);
    expect(
      rows.filter((row) => row.table === "building_level_armed_citizenry_junctions_tables").map((row) => row.values),
    ).toEqual([
      { id: "73", building_level: "my_barracks_2", unit_group: "group_a" },
      { id: "74", building_level: "my_barracks_2", unit_group: "group_b" },
    ]);
    expect(cursors).toEqual({
      building_units_allowed_tables: 43,
      building_level_armed_citizenry_junctions_tables: 75,
    });
    expect(
      rows
        .filter(
          (row) =>
            row.table === "building_units_allowed_tables" ||
            row.table === "building_level_armed_citizenry_junctions_tables",
        )
        .every((row) => row.origin === "addBuilding"),
    ).toBe(true);
  });

  it("writes no effect rows when the copy is declined", () => {
    expect(addBuildingLevelRows(input, {}).some((row) => row.table === "building_effects_junction_tables")).toBe(false);
  });

  it("omits the upgrade row when nothing upgrades into it", () => {
    const rows = addBuildingLevelRows({ ...input, upgradeFromLevelKey: undefined }, {});
    expect(rows.some((row) => row.table === "building_upgrades_junction_tables")).toBe(false);
  });

  it("uses the loc key the variant's localised_key_order produces", () => {
    const rows = addBuildingLevelRows(input, {});
    const loc = rows.find((row) => row.table === LOC_TABLE);
    expect(loc?.values.key).toBe("building_culture_variants_name_my_barracks_2emp");
    expect(loc?.values.text).toBe("My Barracks");
  });

  it("only writes description locs when there are descriptions", () => {
    expect(addBuildingLevelRows(input, {}).filter((row) => row.table === LOC_TABLE)).toHaveLength(1);
    const withText = addBuildingLevelRows({ ...input, shortDescription: "short", longDescription: "long" }, {});
    expect(withText.filter((row) => row.table === LOC_TABLE)).toHaveLength(3);
  });
});

describe("canAddBuildingBelow", () => {
  const tile = { chainKey: "chain_a", level: 1, tierRow: 1 } as const;
  const view = (
    tiles: Array<{ chainKey: string; level: number; tierRow: number; levelRowValues?: Record<string, string> }>,
  ) => ({ bands: [{ columns: [{ chainKey: "chain_a", tiles }] }] }) as Parameters<typeof canAddBuildingBelow>[1];

  it("allows a lower board row when this is the chain's lowest row", () => {
    expect(canAddBuildingBelow(tile, view([{ chainKey: "chain_a", level: 1, tierRow: 1 }]))).toBe(true);
  });

  it("allows a level-0 secondary building whose primary requirement places it above row zero", () => {
    expect(
      canAddBuildingBelow(
        { chainKey: "chain_a", level: 0, tierRow: 4 },
        view([{ chainKey: "chain_a", level: 0, tierRow: 4 }]),
      ),
    ).toBe(true);
  });

  it("does not allow a level below tier zero", () => {
    expect(
      canAddBuildingBelow(
        { chainKey: "chain_a", level: 1, tierRow: 0 },
        view([{ chainKey: "chain_a", level: 1, tierRow: 0 }]),
      ),
    ).toBe(false);
    expect(
      canAddBuildingBelow(
        { chainKey: "chain_a", level: 0, tierRow: 0 },
        view([{ chainKey: "chain_a", level: 0, tierRow: 0 }]),
      ),
    ).toBe(false);
  });

  it("does not allow a lower row when any other building in the chain is below it", () => {
    expect(
      canAddBuildingBelow(
        tile,
        view([
          { chainKey: "chain_a", level: 0, tierRow: 0 },
          { chainKey: "chain_a", level: 1, tierRow: 1 },
        ]),
      ),
    ).toBe(false);
  });

  it("uses the primary requirement row rather than the database level", () => {
    expect(
      canAddBuildingBelow(
        { chainKey: "chain_a", level: 0, tierRow: 4 },
        view([
          { chainKey: "chain_a", level: 0, tierRow: 2 },
          { chainKey: "chain_a", level: 0, tierRow: 4 },
        ]),
      ),
    ).toBe(false);
  });

  it("ignores lower levels belonging to another chain", () => {
    expect(
      canAddBuildingBelow(
        tile,
        view([
          { chainKey: "chain_b", level: 0, tierRow: 0 },
          { chainKey: "chain_a", level: 1, tierRow: 1 },
        ]),
      ),
    ).toBe(true);
  });

  it("collects each existing level at and above the insertion point once", () => {
    expect(
      levelsToShiftForBuildingBelow(
        { chainKey: "chain_a", level: 0 },
        view([
          {
            chainKey: "chain_a",
            levelKey: "a_0",
            level: 0,
            tierRow: 4,
            levelRowValues: { level_name: "a_0", chain: "chain_a", level: "0" },
          },
          {
            chainKey: "chain_a",
            levelKey: "a_1",
            level: 1,
            tierRow: 5,
            levelRowValues: { level_name: "a_1", chain: "chain_a", level: "1" },
          },
          {
            chainKey: "chain_a",
            levelKey: "a_1",
            level: 1,
            tierRow: 5,
            levelRowValues: { level_name: "a_1", chain: "chain_a", level: "1" },
          },
          { chainKey: "chain_b", level: 0, tierRow: 4 },
        ]),
      ).map((row) => row.levelKey),
    ).toEqual(["a_1", "a_0"]);
  });
});

describe("canAddBuildingAbove", () => {
  const tile = { chainKey: "chain_a", tierRow: 1 } as const;
  const view = (tiles: Array<{ chainKey: string; tierRow: number }>) =>
    ({ bands: [{ columns: [{ chainKey: "chain_a", tiles }] }] }) as Parameters<typeof canAddBuildingAbove>[1];

  it("allows adding above the chain's highest row", () => {
    expect(canAddBuildingAbove(tile, view([{ chainKey: "chain_a", tierRow: 1 }]))).toBe(true);
  });

  it("does not allow adding above when the chain already has a higher building", () => {
    expect(
      canAddBuildingAbove(
        tile,
        view([
          { chainKey: "chain_a", tierRow: 1 },
          { chainKey: "chain_a", tierRow: 2 },
        ]),
      ),
    ).toBe(false);
  });

  it("ignores buildings below and buildings in another chain", () => {
    expect(
      canAddBuildingAbove(
        tile,
        view([
          { chainKey: "chain_a", tierRow: 0 },
          { chainKey: "chain_b", tierRow: 3 },
        ]),
      ),
    ).toBe(true);
  });
});

describe("building movement actions", () => {
  const tile = (levelKey: string, tierRow: number, requirement = tierRow + 1): BuildingsTile =>
    ({
      levelKey,
      chainKey: "chain_a",
      level: 0,
      tierRow,
      isSettlementOrPort: false,
      levelRowValues: {
        level_name: levelKey,
        chain: "chain_a",
        level: "0",
        primary_slot_building_building_level_requirement: `${requirement}`,
      },
    }) as BuildingsTile;
  const view = (tiles: BuildingsTile[]) =>
    ({ bands: [{ columns: [{ chainKey: "chain_a", tiles }] }] }) as Parameters<typeof canMoveBuilding>[1];

  it("moves one building to the adjacent empty row and preserves its other columns", () => {
    const rows = moveBuildingRows(tile("a_1", 2), "lower");
    expect(rows).toHaveLength(1);
    expect(rows[0].values).toMatchObject({
      level_name: "a_1",
      chain: "chain_a",
      level: "0",
      primary_slot_building_building_level_requirement: "2",
    });
  });

  it("does not offer a single-building move into an occupied row", () => {
    const selected = tile("a_2", 2);
    const other = tile("a_1", 1);
    expect(canMoveBuilding(selected, view([selected, other]), "lower")).toBe(false);
    expect(canMoveBuilding(selected, view([selected, other]), "higher")).toBe(true);
  });

  it("honours the bottom and five-requirement upper bounds", () => {
    const bottom = tile("a_1", 0, 0);
    const top = tile("a_5", 4, 5);
    expect(canMoveBuilding(bottom, view([bottom]), "lower")).toBe(false);
    expect(canMoveBuilding(top, view([top]), "higher")).toBe(false);
    expect(moveBuildingRows(top, "higher")).toEqual([]);
  });

  it("moves every distinct level in a chain while ignoring duplicate set bindings", () => {
    const first = tile("a_1", 1);
    const second = tile("a_2", 3, 4);
    const duplicateFirst = tile("a_1", 1);
    const chainView = view([first, second, duplicateFirst]);

    expect(canMoveBuildingChain(first, chainView, "higher")).toBe(true);
    expect(moveBuildingChainRows(first, chainView, "higher").map((row) => row.values)).toEqual([
      {
        level_name: "a_1",
        chain: "chain_a",
        level: "0",
        primary_slot_building_building_level_requirement: "3",
      },
      {
        level_name: "a_2",
        chain: "chain_a",
        level: "0",
        primary_slot_building_building_level_requirement: "5",
      },
    ]);
  });

  it("does not move primary or port chains with the secondary-tier requirement column", () => {
    const primary = { ...tile("settlement_1", 1), isSettlementOrPort: true };
    expect(canMoveBuilding(primary, view([primary]), "higher")).toBe(false);
    expect(moveBuildingRows(primary, "higher")).toEqual([]);
  });
});

describe("removal actions", () => {
  it("expresses removal as a disables variant for the exact culture tuple", () => {
    const rows = disableBuildingRows({
      levelKey: "a_1",
      culture: "emp",
      subculture: "emp_sub",
      faction: "emp_faction",
    });
    expect(rows[0].values).toMatchObject({
      building: "a_1",
      culture: "emp",
      subculture: "emp_sub",
      faction: "emp_faction",
      disables: "true",
    });
  });

  it("expresses band removal as an exclude junction", () => {
    expect(excludeFromSetRows({ chainKey: "chain_a", setKey: "set_one" })[0].values).toMatchObject({
      building_chain: "chain_a",
      building_set: "set_one",
      exclude: "true",
    });
  });
});

describe("numeric-id actions", () => {
  it("allocates a key for a recruitable unit", () => {
    const cursors = { building_units_allowed_tables: 7 };
    const rows = addRecruitableUnitRows({ levelKey: "a_1", unitKey: "spearmen" }, cursors);
    expect(rows[0].values).toMatchObject({ key: "7", building: "a_1", unit: "spearmen", enabled: "true" });
    expect(cursors.building_units_allowed_tables).toBe(8);
  });

  it("allocates an id for a garrison junction", () => {
    const cursors = { building_level_armed_citizenry_junctions_tables: 3 };
    expect(addGarrisonRows({ levelKey: "a_1", unitGroup: "group" }, cursors)[0].values.id).toBe("3");
  });
});

describe("findKeyCollisions", () => {
  it("flags a new row that would silently override a vanilla one", () => {
    const state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "manual", values: { level_name: "a_1", chain: "chain_a" } },
    ]);
    expect(findKeyCollisions(baseTables(), state)).toEqual([
      { id: state.order[0], table: "building_levels_tables", key: "a_1" },
    ]);
  });

  it("says nothing about a row with a fresh key", () => {
    const state = withRows(emptyBuildingsEditState(), [
      { table: "building_levels_tables", origin: "manual", values: { level_name: "brand_new", chain: "chain_a" } },
    ]);
    expect(findKeyCollisions(baseTables(), state)).toEqual([]);
  });

  it("uses the whole composite key, not just the first column", () => {
    const state = withRows(emptyBuildingsEditState(), [
      {
        table: "building_culture_variants_tables",
        origin: "manual",
        // Same building as vanilla but a different culture, so it is an addition, not an override.
        values: { building: "a_1", culture: "dwf", subculture: "", faction: "" },
      },
    ]);
    expect(findKeyCollisions(baseTables(), state)).toEqual([]);
  });
});

describe("cloneCaiRows", () => {
  const valuesRow = {
    building_chain: "chain_a",
    building_super_chain: "super_a",
    building_instance: "inst_a",
    building_or_building_range_start_inclusive: "a_1",
    building_range_end_inclusive: "a_2",
    cai_construction_system_category: "military",
    score_or_score_start_inclusive: "50",
  };

  const rowsByTable = { cai_construction_system_building_values_tables: [valuesRow] };

  it("rewrites only the columns that name the template chain", () => {
    const rows = cloneCaiRows({ fromChainKey: "chain_a", toChainKey: "chain_new", rowsByTable });
    expect(rows).toHaveLength(1);
    expect(rows[0].values).toMatchObject({
      building_chain: "chain_new",
      // Untouched, because no superchain or instance rewrite was asked for.
      building_super_chain: "super_a",
      building_instance: "inst_a",
      cai_construction_system_category: "military",
      score_or_score_start_inclusive: "50",
    });
  });

  it("rewrites the superchain, instance and level keys when told to", () => {
    const rows = cloneCaiRows({
      fromChainKey: "chain_a",
      toChainKey: "chain_new",
      rowsByTable,
      fromSuperChain: "super_a",
      toSuperChain: "super_new",
      fromInstanceKey: "inst_a",
      toInstanceKey: "inst_new",
      levelKeyMap: { a_1: "new_1", a_2: "new_2" },
    });
    expect(rows[0].values).toMatchObject({
      building_chain: "chain_new",
      building_super_chain: "super_new",
      building_instance: "inst_new",
      building_or_building_range_start_inclusive: "new_1",
      building_range_end_inclusive: "new_2",
    });
  });

  it("leaves a third chain a synergy names pointing where it pointed", () => {
    const rows = cloneCaiRows({
      fromChainKey: "chain_a",
      toChainKey: "chain_new",
      rowsByTable: {
        cai_construction_system_synergies_tables: [
          {
            existing_building_chain_key: "chain_a",
            potential_buiding_chain_key: "chain_other",
            synergy_policy_key: "encourage",
          },
        ],
      },
    });
    expect(rows[0].values).toEqual({
      existing_building_chain_key: "chain_new",
      potential_buiding_chain_key: "chain_other",
      synergy_policy_key: "encourage",
    });
  });

  it("drops a row that names the template nowhere, which would only override vanilla", () => {
    const rows = cloneCaiRows({
      fromChainKey: "chain_a",
      toChainKey: "chain_new",
      rowsByTable: {
        cai_construction_system_synergies_tables: [
          { existing_building_chain_key: "chain_x", potential_buiding_chain_key: "chain_y" },
        ],
      },
    });
    expect(rows).toEqual([]);
  });

  it("tags every row as a clone, so one action can be undone as a unit", () => {
    const rows = cloneCaiRows({ fromChainKey: "chain_a", toChainKey: "chain_new", rowsByTable });
    expect(rows.every((row) => row.origin === "clone")).toBe(true);
  });
});

describe("numeric id cursors", () => {
  it("carries advanced cursors onto the state, so two actions cannot allocate the same id", () => {
    let state = emptyBuildingsEditState({ building_units_allowed_tables: 7 });

    const firstCursors = { ...state.numericIdCursors };
    const first = addRecruitableUnitRows({ levelKey: "a_1", unitKey: "unit_one" }, firstCursors);
    state = buildingsEditReducer(state, { type: "addRows", rows: first, numericIdCursors: firstCursors });

    const secondCursors = { ...state.numericIdCursors };
    const second = addRecruitableUnitRows({ levelKey: "a_1", unitKey: "unit_two" }, secondCursors);
    state = buildingsEditReducer(state, { type: "addRows", rows: second, numericIdCursors: secondCursors });

    const keys = Object.values(state.rowsById)
      .filter((row) => row.table === "building_units_allowed_tables")
      .map((row) => row.values.key);
    expect(keys).toEqual(["7", "8"]);
  });

  it("leaves the cursors alone when an action allocated nothing", () => {
    const state = emptyBuildingsEditState({ building_units_allowed_tables: 7 });
    const next = buildingsEditReducer(state, {
      type: "addRows",
      rows: [{ table: "building_levels_tables", origin: "manual", values: { level_name: "x" } }],
    });
    expect(next.numericIdCursors).toEqual({ building_units_allowed_tables: 7 });
  });
});

describe("addBuildingChainRows", () => {
  const input = {
    chainKey: "custom_chain",
    superChain: "super_a",
    culture: "emp",
    subculture: "",
    faction: "",
    campaign: CAMPAIGN,
    slotTemplates: ["tmpl"],
  };

  it("writes the chain, the availability trio and a slot permission", () => {
    const tables = addBuildingChainRows(input, {}).map((row) => row.table);
    expect(tables).toEqual([
      "building_chains_tables",
      "building_chain_availability_set_ids_tables",
      "building_chain_availability_sets_tables",
      "building_chain_availabilities_tables",
      "slot_template_permitted_building_chains_tables",
    ]);
  });

  it("ties the availability rows together through one set id", () => {
    const rows = addBuildingChainRows(input, {});
    const setId = rows.find((row) => row.table === "building_chain_availability_set_ids_tables")!.values.id;
    expect(rows.find((row) => row.table === "building_chain_availability_sets_tables")!.values).toMatchObject({
      building_chain: "custom_chain",
      id: setId,
    });
    expect(rows.find((row) => row.table === "building_chain_availabilities_tables")!.values).toMatchObject({
      set_id: setId,
      culture: "emp",
    });
  });

  it("allocates the availability id from the cursor", () => {
    const cursors = { building_chain_availabilities_tables: 900 };
    const rows = addBuildingChainRows(input, cursors);
    expect(rows.find((row) => row.table === "building_chain_availabilities_tables")!.values.id).toBe("900");
    expect(cursors.building_chain_availabilities_tables).toBe(901);
  });

  it("writes one permission per slot template and dedupes repeats", () => {
    const rows = addBuildingChainRows({ ...input, slotTemplates: ["tmpl", "tmpl", "other"] }, {});
    const permissions = rows.filter((row) => row.table === "slot_template_permitted_building_chains_tables");
    expect(permissions.map((row) => row.values.slot_template)).toEqual(["tmpl", "other"]);
    expect(permissions[0].values).toMatchObject({ chain: "custom_chain", remove: "false" });
  });

  it("binds settlement types only when asked", () => {
    expect(
      addBuildingChainRows(input, {}).some(
        (row) => row.table === "settlement_type_to_building_chains_junctions_tables",
      ),
    ).toBe(false);
    const bound = addBuildingChainRows({ ...input, settlementTypes: ["capital"] }, {});
    expect(
      bound.find((row) => row.table === "settlement_type_to_building_chains_junctions_tables")!.values,
    ).toMatchObject({ building_chain: "custom_chain", settlement_type: "capital", exclude: "false" });
  });
});
