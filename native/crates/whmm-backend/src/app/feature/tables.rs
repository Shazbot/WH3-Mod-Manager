//! The vanilla table lists each feature reads and the `db\<table>\` prefixes the vanilla packs are chosen by
//! (`unitViewerTablePathPrefixes` and its siblings in `src/backend/*.ts`, `resolveTable` in `src/resolveTable.ts`).
//! `test/appFeatureTables.node.test.ts` compares every list with the TypeScript one it was copied from.
use crate::db_clone::refs::OrderedMap;

type ThatReference = OrderedMap<OrderedMap<(String, String)>>;

/// `SKILLS_TABLE_NAMES` (`src/backend/skills.ts`). `test/appFeatureTables.node.test.ts` compares this list with the TypeScript one.
pub const SKILLS_TABLE_NAMES: &[&str] = &[
    "effects_tables",
    "character_skill_node_sets_tables",
    "cultures_subcultures_tables",
    "factions_tables",
    "faction_agent_permitted_subtypes_tables",
    "character_skill_node_set_items_tables",
    "character_skill_node_links_tables",
    "character_skill_nodes_tables",
    "character_skills_tables",
    "character_skills_to_level_reached_criterias_tables",
    "ui_tagged_images_tables",
    "effect_bonus_value_unit_attribute_junctions_tables",
    "character_skill_nodes_skill_locks_tables",
    "character_skill_level_to_effects_junctions_tables",
    "effect_bonus_value_unit_ability_junctions_tables",
    "unit_abilities_tables",
    "unit_special_abilities_tables",
    "projectile_bombardments_tables",
    "projectiles_tables",
    "projectiles_explosions_tables",
    "battle_vortexs_tables",
    "special_ability_to_special_ability_phase_junctions_tables",
    "special_ability_phases_tables",
    "special_ability_phase_stat_effects_tables",
    "ui_unit_stats_tables",
    "_kv_unit_ability_scaling_rules_tables",
    "unit_abilities_to_additional_ui_effects_juncs_tables",
    "unit_abilities_additional_ui_effects_tables",
    "special_ability_to_auto_deactivate_flags_tables",
    "special_ability_groups_to_unit_abilities_junctions_tables",
    "special_ability_groups_tables",
];

/// `TECH_TABLE_NAMES` (`src/backend/tech.ts`). `test/appFeatureTables.node.test.ts` compares this list with the TypeScript one.
pub const TECH_TABLE_NAMES: &[&str] = &[
    "technology_node_sets_tables",
    "technology_nodes_tables",
    "technology_node_links_tables",
    "technology_ui_tabs_tables",
    "technology_ui_tabs_to_technology_nodes_junctions_tables",
    "technology_ui_groups_tables",
    "technology_ui_groups_to_technology_nodes_junctions_tables",
    "technologies_tables",
    "effects_tables",
    "technology_effects_junction_tables",
];

/// `UNIT_VIEWER_TABLE_NAMES` (`src/backend/unitViewer.ts`). `test/appFeatureTables.node.test.ts` compares this list with the TypeScript one.
pub const UNIT_VIEWER_TABLE_NAMES: &[&str] = &[
    "main_units_tables",
    "land_units_tables",
    "battle_entities_tables",
    "mounts_tables",
    "battlefield_engines_tables",
    "land_unit_articulated_vehicles_tables",
    "unit_armour_types_tables",
    "unit_shield_types_tables",
    "melee_weapons_tables",
    "missile_weapons_tables",
    "projectiles_tables",
    "projectiles_explosions_tables",
    "units_custom_battle_mounts_tables",
    "units_custom_battle_permissions_tables",
    "factions_tables",
    "agent_subtypes_tables",
    "agent_subtype_subculture_overrides_tables",
    "character_experience_skill_tiers_tables",
    "faction_agent_permitted_subtypes_tables",
    "unit_variants_tables",
    "unit_variants_colours_tables",
    "land_units_to_unit_abilites_junctions_tables",
    "unit_attributes_to_groups_junctions_tables",
    "special_ability_groups_to_units_junctions_tables",
    "special_ability_groups_to_unit_abilities_junctions_tables",
    "unit_abilities_tables",
    "unit_special_abilities_tables",
    "special_ability_to_special_ability_phase_junctions_tables",
    "special_ability_phases_tables",
    "special_ability_phase_stat_effects_tables",
    "unit_abilities_to_additional_ui_effects_juncs_tables",
    "unit_abilities_additional_ui_effects_tables",
    "unit_experience_bonuses_tables",
    "unit_stats_land_experience_bonuses_tables",
    "unit_fatigue_effects_tables",
    "unit_stat_to_size_scaling_values_tables",
    "ui_unit_stats_tables",
    "ui_unit_groupings_tables",
    "ui_unit_group_parents_tables",
    "ground_type_to_stat_effects_tables",
    "_kv_morale_tables",
    "variants_tables",
    "warscape_animated_lod_tables",
    "land_units_to_battle_personalities_junctions_tables",
    "battle_personalities_tables",
];

/// `ANCILLARIES_TABLE_NAMES` (`src/backend/ancillaries.ts`). `test/appFeatureTables.node.test.ts` compares this list with the TypeScript one.
pub const ANCILLARIES_TABLE_NAMES: &[&str] = &[
    "ancillaries_tables",
    "ancillary_info_tables",
    "ancillary_types_tables",
    "ancillary_uniqueness_groupings_tables",
    "ancillaries_categories_tables",
    "ancillaries_subcategories_tables",
    "ancillary_to_effects_tables",
    "effects_tables",
];

/// The Buildings tables. `test/appFeatureTables.node.test.ts` compares this list with the one in `whmm-features/src/buildings/extract.rs`.
pub const BUILDINGS_TABLES: &[&str] = &[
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
];

/// `resolveTable`: the table and every table its reference fields lead to, first seen first.
pub(crate) fn resolve_table(db_name: &str, that_reference: &ThatReference) -> Vec<String> {
    fn walk(db_name: &str, that_reference: &ThatReference, found: &mut Vec<String>) {
        let Some(fields) = that_reference.get(db_name) else { return };
        for (_field, (new_table, _key)) in fields.iter() {
            if found.iter().any(|known| known == new_table) {
                continue;
            }
            found.push(new_table.clone());
            walk(new_table, that_reference, found);
        }
    }
    let mut found = vec![db_name.to_owned()];
    walk(db_name, that_reference, &mut found);
    found
}

/// The prefixes of `tables`: with `that_reference` each table is resolved first (the Unit Viewer, Technology, Buildings
/// and Ancillaries), without it the tables themselves (Skills). Deduplicated, first seen first.
pub(crate) fn path_prefixes(tables: &[&str], that_reference: Option<&ThatReference>) -> Vec<String> {
    let mut prefixes: Vec<String> = Vec::new();
    for table in tables {
        let resolved = match that_reference {
            Some(that_reference) => resolve_table(table, that_reference),
            None => vec![(*table).to_owned()],
        };
        for name in resolved {
            let prefix = format!("db\\{name}\\");
            if !prefixes.contains(&prefix) {
                prefixes.push(prefix);
            }
        }
    }
    prefixes
}
