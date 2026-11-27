/**
 * What is left of the buildings data module after the build moved to the backend (S3d-2): the table list and key
 * columns the edit state dedupes by, and the loc key spellings. The built data itself comes from the Rust backend
 * (`native/crates/whmm-features/src/buildings`).
 */
/** Explicit corrections for legacy vanilla rows whose generic DB relationships are too broad. */
export const HIDDEN_BUILDING_CHAIN_PREFIX = "wh_main_horde_";

export const BUILDINGS_TABLES = [
  "building_superchains_tables",
  "building_chains_tables",
  "building_levels_tables",
  "building_culture_variants_tables",
  "building_instances_tables",
  "building_sets_tables",
  "building_set_to_building_junctions_tables",
  "building_chain_sets_tables",
  "building_chain_set_items_tables",
  "slot_templates_tables",
  "slot_types_tables",
  "slot_sets_tables",
  "slot_set_items_tables",
  "slot_template_permitted_building_chains_tables",
  "slot_template_to_building_superchain_junctions_tables",
  "military_force_type_horde_details_tables",
  "start_pos_region_slot_templates_tables",
  "start_pos_regions_tables",
  "start_pos_settlements_tables",
  "start_pos_region_foreign_slots_tables",
  "campaign_map_settlements_tables",
  "settlement_climate_types_tables",
  "region_to_province_junctions_tables",
  "provinces_tables",
  "building_chain_availability_set_ids_tables",
  "building_chain_availability_sets_tables",
  "building_chain_availabilities_tables",
  "campaign_building_chain_slot_unlocks_tables",
  "building_upgrades_junction_tables",
  "building_downgrade_junctions_tables",
  "building_effects_junction_tables",
  "effects_tables",
  "settlement_types_tables",
  "settlement_type_to_building_chains_junctions_tables",
  "building_level_armed_citizenry_junctions_tables",
  "armed_citizenry_unit_groups_tables",
  "armed_citizenry_units_to_unit_groups_junctions_tables",
  "building_units_allowed_tables",
  "main_units_tables",
  "land_units_tables",
  "unit_variants_tables",
  "cai_construction_system_building_values_tables",
  "cai_construction_system_synergies_tables",
  "regions_tables",
  "cultures_tables",
  "cultures_subcultures_tables",
  "factions_tables",
  "campaigns_tables",
  "building_chain_ownership_content_pack_junctions_tables",
  "building_level_ownership_content_pack_junctions_tables",
] as const;

/**
 * The columns that make up each table's identity, in schema order.
 *
 * Rows arrive vanilla-first then mods in load order, so a later row with the same identity has to
 * *replace* an earlier one. Keying on the first column alone would collapse whole tables:
 * `building_culture_variants` has four key columns, and every variant of one building shares the
 * first. The start-position slot-template table is the one exception: its rows are reconstructed
 * from ESF without the schema's per-instance index column. `test/buildingsData.node.test.ts` asserts
 * this against the shipped schema.
 */
export const BUILDINGS_TABLE_KEY_COLUMNS: Record<string, string[]> = {
  building_superchains_tables: ["key"],
  building_chains_tables: ["key"],
  building_levels_tables: ["level_name"],
  building_culture_variants_tables: ["building", "culture", "subculture", "faction"],
  building_instances_tables: ["key"],
  building_sets_tables: ["key"],
  building_set_to_building_junctions_tables: ["building_chain", "building_level", "building_set"],
  building_chain_sets_tables: ["key"],
  building_chain_set_items_tables: ["chain", "set", "super_chain"],
  slot_templates_tables: ["key"],
  slot_types_tables: ["key"],
  slot_sets_tables: ["key"],
  slot_set_items_tables: ["id"],
  slot_template_permitted_building_chains_tables: ["chain", "chain_set", "slot_template", "super_chain"],
  slot_template_to_building_superchain_junctions_tables: ["id"],
  military_force_type_horde_details_tables: ["force_type"],
  // This table is reconstructed from REGION_SLOT records in startpos.esf. The ESF's first value is
  // the per-instance index/key and is deliberately not part of the DB-shaped row.
  start_pos_region_slot_templates_tables: ["campaign", "region", "slot_template", "slot_type"],
  start_pos_regions_tables: ["region", "campaign"],
  start_pos_settlements_tables: ["settlement_id", "region"],
  start_pos_region_foreign_slots_tables: ["campaign", "faction", "region", "slot_set"],
  campaign_map_settlements_tables: ["settlement_id"],
  settlement_climate_types_tables: ["type"],
  region_to_province_junctions_tables: ["province", "region"],
  provinces_tables: ["key"],
  building_chain_availability_set_ids_tables: ["id"],
  building_chain_availability_sets_tables: ["building_chain", "id"],
  building_chain_availabilities_tables: ["id"],
  campaign_building_chain_slot_unlocks_tables: ["building_chain", "level"],
  building_upgrades_junction_tables: ["from", "to"],
  building_downgrade_junctions_tables: ["from"],
  building_effects_junction_tables: ["building", "effect"],
  effects_tables: ["effect"],
  settlement_types_tables: ["key"],
  settlement_type_to_building_chains_junctions_tables: ["building_chain", "settlement_type"],
  building_level_armed_citizenry_junctions_tables: ["id"],
  armed_citizenry_unit_groups_tables: ["unit_group"],
  armed_citizenry_units_to_unit_groups_junctions_tables: ["id"],
  building_units_allowed_tables: ["key"],
  main_units_tables: ["unit"],
  land_units_tables: ["key"],
  unit_variants_tables: ["faction", "unit"],
  cai_construction_system_building_values_tables: [
    "building_chain",
    "building_instance",
    "building_or_building_range_start_inclusive",
    "building_range_end_inclusive",
    "building_super_chain",
    "cai_construction_system_category",
    "cai_construction_system_category_group",
    "campaign",
    "culture",
    "faction",
    "sub_culture",
  ],
  cai_construction_system_synergies_tables: [
    "existing_building_chain_key",
    "existing_building_level_inclusive_end",
    "existing_building_level_inclusive_start",
    "potential_buiding_chain_key",
    "potential_building_level_inclusive_end",
    "potential_building_level_inclusive_start",
    "synergy_policy_key",
    "existing_building_instance",
    "existing_building_super_chain",
    "potential_building_instance",
    "potential_building_super_chain",
    "synergy_scope_key",
  ],
  regions_tables: ["key"],
  cultures_tables: ["key"],
  cultures_subcultures_tables: ["subculture"],
  factions_tables: ["key"],
  campaigns_tables: ["campaign_name"],
  building_chain_ownership_content_pack_junctions_tables: ["building_chain", "ownership_content_pack"],
  building_level_ownership_content_pack_junctions_tables: ["building_level", "ownership_content_pack"],
};

/**
 * Collapses rows by their composite key, keeping the last one.
 *
 * `getTableRowData` visits vanilla first and then mods in load order, so "last wins" is exactly the
 * game's own override behaviour.
 */
export const dedupeRowsByKey = (
  tableName: string,
  rows: Array<Record<string, string>> | undefined,
): Array<Record<string, string>> => {
  if (!rows || rows.length === 0) return [];
  const keyColumns = BUILDINGS_TABLE_KEY_COLUMNS[tableName];
  if (!keyColumns || keyColumns.length === 0) return rows;
  const byKey = new Map<string, Record<string, string>>();
  for (const row of rows) {
    byKey.set(keyColumns.map((column) => row[column] ?? "").join("|"), row);
  }
  return [...byKey.values()];
};

export const variantLocKey = (building: string, culture: string, subculture: string, faction: string) =>
  `${building}|${culture}|${subculture}|${faction}`;

/**
 * The loc key for a culture variant's name.
 *
 * `building_culture_variants_tables` declares `localised_key_order` `[building, culture, subculture,
 * faction]` and `buildLocKey` concatenates those values with no separator, so an Empire-only variant
 * of `wh_main_emp_barracks` is `building_culture_variants_name_wh_main_emp_barrackswh_main_emp_empire`.
 */
export const buildVariantNameLocKey = (building: string, culture: string, subculture: string, faction: string) =>
  `building_culture_variants_name_${building}${culture}${subculture}${faction}`;
