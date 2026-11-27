//! The Buildings tables and loc keys of one pack source (`readBuildingsSourceFromPacks`): per table the table files in
//! order as [`Chunk`]s (all columns, `schemaRowToRecord` text, each chunk tagged with the pack it came from) and the loc
//! entries the builder can need, recorded from the pack's own loc lookup so the loc tries are never kept. [`merge`] is
//! `mergeBuildingsSources` plus the startpos rows `buildBuildingsSessionData` appends after it.
use super::js_trim;
use super::types::BuildingsCloneSourcePackPaths;
use super::JsRecord;
use crate::ancillaries::extract::record_with_replacements;
use crate::input::{PackTables, TableSpec, ALL_COLUMNS};
use crate::unit_viewer::extract::{Chunk, Row};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

pub const BUILDINGS_TABLES: [&str; 50] = [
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

/// The key columns per table (`BUILDINGS_TABLE_KEY_COLUMNS`), in `BUILDINGS_TABLES` order.
pub const KEY_COLUMNS: [&[&str]; 50] = [
    &["key"],
    &["key"],
    &["level_name"],
    &["building", "culture", "subculture", "faction"],
    &["key"],
    &["key"],
    &["building_chain", "building_level", "building_set"],
    &["key"],
    &["chain", "set", "super_chain"],
    &["key"],
    &["key"],
    &["key"],
    &["id"],
    &["chain", "chain_set", "slot_template", "super_chain"],
    &["id"],
    &["force_type"],
    &["campaign", "region", "slot_template", "slot_type"],
    &["region", "campaign"],
    &["settlement_id", "region"],
    &["campaign", "faction", "region", "slot_set"],
    &["settlement_id"],
    &["type"],
    &["province", "region"],
    &["key"],
    &["id"],
    &["building_chain", "id"],
    &["id"],
    &["building_chain", "level"],
    &["from", "to"],
    &["from"],
    &["building", "effect"],
    &["effect"],
    &["key"],
    &["building_chain", "settlement_type"],
    &["id"],
    &["unit_group"],
    &["id"],
    &["key"],
    &["unit"],
    &["key"],
    &["faction", "unit"],
    &["building_chain", "building_instance", "building_or_building_range_start_inclusive", "building_range_end_inclusive", "building_super_chain", "cai_construction_system_category", "cai_construction_system_category_group", "campaign", "culture", "faction", "sub_culture"],
    &["existing_building_chain_key", "existing_building_level_inclusive_end", "existing_building_level_inclusive_start", "potential_buiding_chain_key", "potential_building_level_inclusive_end", "potential_building_level_inclusive_start", "synergy_policy_key", "existing_building_instance", "existing_building_super_chain", "potential_building_instance", "potential_building_super_chain", "synergy_scope_key"],
    &["key"],
    &["key"],
    &["subculture"],
    &["key"],
    &["campaign_name"],
    &["building_chain", "ownership_content_pack"],
    &["building_level", "ownership_content_pack"],
];

pub const BUILDINGS_TABLE_SPECS: [TableSpec; 50] = [
    TableSpec { name: BUILDINGS_TABLES[0], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[1], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[2], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[3], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[4], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[5], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[6], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[7], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[8], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[9], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[10], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[11], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[12], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[13], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[14], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[15], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[16], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[17], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[18], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[19], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[20], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[21], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[22], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[23], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[24], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[25], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[26], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[27], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[28], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[29], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[30], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[31], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[32], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[33], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[34], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[35], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[36], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[37], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[38], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[39], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[40], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[41], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[42], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[43], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[44], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[45], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[46], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[47], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[48], columns: ALL_COLUMNS },
    TableSpec { name: BUILDINGS_TABLES[49], columns: ALL_COLUMNS },
];


/// The index of a Buildings table by name.
pub fn table_index(name: &str) -> Option<usize> {
    BUILDINGS_TABLES.iter().position(|t| *t == name)
}

/// The table the startpos region slot templates are appended to.
pub const START_POS_SLOT_TEMPLATES: &str = "start_pos_region_slot_templates_tables";

/// Loc key prefixes a mod's own loc entries are scanned for (`BUILDING_LOC_PREFIXES`).
pub const BUILDING_LOC_PREFIXES: [&str; 16] = [
    "building_chains_encyclopedia_name_",
    "building_chains_chain_tooltip_",
    "building_culture_variants_name_",
    "building_short_description_texts_short_description_",
    "building_description_texts_description_",
    "building_sets_onscreen_name_",
    "land_units_onscreen_name_",
    "campaigns_onscreen_name_",
    "regions_onscreen_",
    "cultures_name_",
    "cultures_subcultures_name_",
    "factions_screen_name_",
    "settlement_types_name_",
    "settlement_climate_types_ui_name_",
    "effects_description_",
    "ui_text_replacements_localised_text_",
];

/// `buildVariantNameLocKey`: `building_culture_variants_name_` + the four key columns with no separator.
pub fn variant_name_loc_key(building: &str, culture: &str, subculture: &str, faction: &str) -> String {
    format!("building_culture_variants_name_{building}{culture}{subculture}{faction}")
}

/// `variantLocKey`.
pub fn variant_loc_key(building: &str, culture: &str, subculture: &str, faction: &str) -> String {
    format!("{building}|{culture}|{subculture}|{faction}")
}

/// What one source (the vanilla packs, or one mod) contributes: its table files and the loc entries it consumed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Source {
    pub tables: Vec<Vec<Chunk>>,
    pub localizations: BTreeMap<String, String>,
}

impl Default for Source {
    fn default() -> Self {
        Source { tables: vec![Vec::new(); BUILDINGS_TABLES.len()], localizations: BTreeMap::new() }
    }
}

type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

impl Source {
    /// Whether the table lists match the tables and every chunk is consistent (a damaged cache file is a miss).
    pub fn is_valid(&self) -> bool {
        self.tables.len() == BUILDINGS_TABLES.len()
            && self.tables.iter().flatten().all(|c| c.cols.len() == c.data.len() && c.data.iter().all(|d| d.len() == c.rows))
    }

    /// Appends the table files of one pack. `origin` is the pack path (the clone source of its rows). Zero row files
    /// are dropped.
    pub fn apply_pack(&mut self, mut tables: PackTables, origin: &str) {
        for (index, spec) in BUILDINGS_TABLE_SPECS.iter().enumerate() {
            let Some(files) = tables.tables.remove(spec.name) else { continue };
            for file in files {
                if file.row_count == 0 {
                    continue;
                }
                let (cols, data): (Vec<String>, Vec<Vec<String>>) = file.columns.into_iter().unzip();
                self.tables[index].push(Chunk { cols, data, rows: file.row_count, origin: Some(origin.to_string()) });
            }
        }
    }

    /// The rows of a table in file order.
    pub fn rows(&self, table: &str) -> impl Iterator<Item = Row<'_>> + '_ {
        let index = table_index(table).expect("a Buildings table");
        self.tables[index].iter().flat_map(|chunk| (0..chunk.rows).map(move |row| Row { chunk, row }))
    }

    /// Records the loc entries this source's own rows can need (`record`, `recordWithReplacements`), each with the
    /// `{{tr:..}}` replacement keys its text names. `get` is this source's loc lookup (a mod: its own texts only, empty
    /// ones included; vanilla: the vanilla loc). A mod's whole own loc table (`own_entries`, `getEntries()`: empty
    /// texts dropped) is then scanned for the panel's key prefixes (a translation-only mod works): each such entry is
    /// walked for replacements and stored.
    pub fn capture(&mut self, get: GetLoc<'_>, own_entries: Option<&[(String, String)]>) {
        let mut loc = std::mem::take(&mut self.localizations);
        {
            let mut rec = |key: String| record_with_replacements(get, &mut loc, &key);
            let trimmed = |row: &Row<'_>, col: &str| js_trim(row.s(col)).to_string();
            for row in self.rows("building_chains_tables") {
                let key = trimmed(&row, "key");
                if key.is_empty() {
                    continue;
                }
                rec(format!("building_chains_encyclopedia_name_{key}"));
                rec(format!("building_chains_chain_tooltip_{key}"));
            }
            for row in self.rows("building_culture_variants_tables") {
                let building = trimmed(&row, "building");
                if building.is_empty() {
                    continue;
                }
                let (culture, subculture, faction) = (trimmed(&row, "culture"), trimmed(&row, "subculture"), trimmed(&row, "faction"));
                rec(variant_name_loc_key(&building, &culture, &subculture, &faction));
                let short = trimmed(&row, "short_description");
                if !short.is_empty() {
                    rec(format!("building_short_description_texts_short_description_{short}"));
                }
                let description = trimmed(&row, "description");
                if !description.is_empty() {
                    rec(format!("building_description_texts_description_{description}"));
                }
            }
            for (table, column, prefix) in [
                ("building_sets_tables", "key", "building_sets_onscreen_name_"),
            ] {
                for row in self.rows(table) {
                    let key = trimmed(&row, column);
                    if !key.is_empty() {
                        rec(format!("{prefix}{key}"));
                    }
                }
            }
            for row in self.rows("main_units_tables") {
                let (unit, land_unit) = (trimmed(&row, "unit"), trimmed(&row, "land_unit"));
                if !land_unit.is_empty() {
                    rec(format!("land_units_onscreen_name_{land_unit}"));
                }
                if !unit.is_empty() {
                    rec(format!("land_units_onscreen_name_{unit}"));
                }
            }
            for (table, column, prefix) in [
                ("campaigns_tables", "campaign_name", "campaigns_onscreen_name_"),
                ("regions_tables", "key", "regions_onscreen_"),
                ("cultures_tables", "key", "cultures_name_"),
                ("cultures_subcultures_tables", "subculture", "cultures_subcultures_name_"),
                ("factions_tables", "key", "factions_screen_name_"),
                ("settlement_types_tables", "key", "settlement_types_name_"),
                ("settlement_climate_types_tables", "type", "settlement_climate_types_ui_name_"),
                ("effects_tables", "effect", "effects_description_"),
                // A used effect the effects table has no row for is still localised by the build.
                ("building_effects_junction_tables", "effect", "effects_description_"),
            ] {
                for row in self.rows(table) {
                    let key = trimmed(&row, column);
                    if !key.is_empty() {
                        rec(format!("{prefix}{key}"));
                    }
                }
            }
        }
        for (key, value) in own_entries.unwrap_or(&[]) {
            if BUILDING_LOC_PREFIXES.iter().any(|prefix| key.starts_with(prefix)) {
                record_with_replacements(get, &mut loc, key);
                loc.insert(key.clone(), value.clone());
            }
        }
        self.localizations = loc;
    }
}

/// The merged sources: vanilla rows then each mod's (the order the caller lists them, the last row of a key wins), the
/// captured texts (a later source replaces an earlier one) and the pack that last defined each clone-source row.
#[derive(Debug, Clone, Default)]
pub struct Merged {
    pub tables: Vec<Vec<Chunk>>,
    pub localizations: HashMap<String, String>,
    pub clone_source_pack_paths: BuildingsCloneSourcePackPaths,
}

impl Default for BuildingsCloneSourcePackPaths {
    fn default() -> Self {
        BuildingsCloneSourcePackPaths { levels: JsRecord::new(), culture_variants: JsRecord::new(), sets: JsRecord::new() }
    }
}

/// `mergeBuildingsSources`, then the startpos rows appended to the slot template table (`buildBuildingsSessionData`):
/// `startpos_rows` are DB shaped rows (column to text); consecutive rows with the same columns share one chunk.
pub fn merge(vanilla: Source, mods: Vec<Source>, startpos_rows: &[BTreeMap<String, String>]) -> Merged {
    let mut tables = vanilla.tables;
    let mut localizations: HashMap<String, String> = vanilla.localizations.into_iter().collect();
    for source in mods {
        for (index, chunks) in source.tables.into_iter().enumerate() {
            tables[index].extend(chunks);
        }
        localizations.extend(source.localizations);
    }
    let clone_source_pack_paths = clone_source_paths(&tables);
    if let Some(slot_table) = table_index(START_POS_SLOT_TEMPLATES) {
        let mut at = 0;
        while at < startpos_rows.len() {
            let cols: Vec<&String> = startpos_rows[at].keys().collect();
            let mut end = at + 1;
            while end < startpos_rows.len() && startpos_rows[end].keys().eq(cols.iter().copied()) {
                end += 1;
            }
            let group = &startpos_rows[at..end];
            let data: Vec<Vec<String>> = cols.iter().map(|c| group.iter().map(|r| r[*c].clone()).collect()).collect();
            tables[slot_table].push(Chunk { cols: cols.iter().map(|c| (*c).clone()).collect(), data, rows: group.len(), origin: None });
            at = end;
        }
    }
    Merged { tables, localizations, clone_source_pack_paths }
}

/// The pack that holds each level, culture variant and set row last (`cloneSourcePackPaths`).
pub fn clone_source_paths(tables: &[Vec<Chunk>]) -> BuildingsCloneSourcePackPaths {
    let mut out = BuildingsCloneSourcePackPaths::default();
    let trimmed = |row: &Row<'_>, col: &str| js_trim(row.s(col)).to_string();
    for (table, record) in [
        ("building_levels_tables", 0),
        ("building_culture_variants_tables", 1),
        ("building_sets_tables", 2),
    ] {
        let Some(index) = table_index(table) else { continue };
        for chunk in &tables[index] {
            let Some(origin) = &chunk.origin else { continue };
            for r in 0..chunk.rows {
                let row = Row { chunk, row: r };
                match record {
                    0 => {
                        let key = trimmed(&row, "level_name");
                        if !key.is_empty() {
                            out.levels.insert(&key, origin.clone());
                        }
                    }
                    1 => {
                        let building = trimmed(&row, "building");
                        if !building.is_empty() {
                            let key = variant_loc_key(&building, &trimmed(&row, "culture"), &trimmed(&row, "subculture"), &trimmed(&row, "faction"));
                            out.culture_variants.insert(&key, origin.clone());
                        }
                    }
                    _ => {
                        let key = trimmed(&row, "key");
                        if !key.is_empty() {
                            out.sets.insert(&key, origin.clone());
                        }
                    }
                }
            }
        }
    }
    out
}
