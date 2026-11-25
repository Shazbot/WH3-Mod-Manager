//! The Unit Viewer tables as the TypeScript build holds them: per table, the rows of every source table file in
//! order (vanilla files first, then each mod's, the mods in the order the caller lists them). A table file is kept as
//! a [`Chunk`] (column names once, values column major) so 45 tables of full row records stay small. The merge rules
//! live in `assemble` (`indexRows` keeps the first position and the LAST row, `groupRows` keeps every row).
use crate::input::{PackTables, TableSpec, ALL_COLUMNS};
use serde::{Deserialize, Serialize};

macro_rules! tables {
    ($($name:literal),* $(,)?) => {
        pub const UNIT_VIEWER_TABLES: &[TableSpec] = &[$(TableSpec { name: $name, columns: ALL_COLUMNS }),*];
    };
}

tables!(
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
);

/// Position of a table in [`UNIT_VIEWER_TABLES`].
pub fn table_index(name: &str) -> usize {
    UNIT_VIEWER_TABLES.iter().position(|t| t.name == name).unwrap_or_else(|| panic!("unknown unit viewer table {name}"))
}

/// One table file: column names, the values of each column (one per row), and the mod pack it came from (vanilla
/// chunks have none).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Chunk {
    pub cols: Vec<String>,
    pub data: Vec<Vec<String>>,
    pub rows: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// One row of a chunk. A column the table does not have reads as absent (`undefined` in the TypeScript).
#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    pub chunk: &'a Chunk,
    pub row: usize,
}

impl<'a> Row<'a> {
    /// The value of a column; `None` when the table has no such column.
    pub fn get(&self, name: &str) -> Option<&'a str> {
        let at = self.chunk.cols.iter().position(|c| c == name)?;
        self.chunk.data[at].get(self.row).map(String::as_str)
    }

    /// `asString(row[name])`: absent is `""`.
    pub fn s(&self, name: &str) -> &'a str {
        self.get(name).unwrap_or("")
    }
}

/// Every table of the build, in [`UNIT_VIEWER_TABLES`] order.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawUnits {
    pub tables: Vec<Vec<Chunk>>,
}

impl Default for RawUnits {
    fn default() -> Self {
        RawUnits { tables: vec![Vec::new(); UNIT_VIEWER_TABLES.len()] }
    }
}

impl RawUnits {
    /// Appends the table files of one pack (vanilla: `origin` `None`; a mod: its path). Zero row files are dropped.
    pub fn apply_pack(&mut self, mut tables: PackTables, origin: Option<&str>) {
        for (index, spec) in UNIT_VIEWER_TABLES.iter().enumerate() {
            let Some(files) = tables.tables.remove(spec.name) else { continue };
            for file in files {
                if file.row_count == 0 {
                    continue;
                }
                let (cols, data): (Vec<String>, Vec<Vec<String>>) = file.columns.into_iter().unzip();
                self.tables[index].push(Chunk { cols, data, rows: file.row_count, origin: origin.map(str::to_string) });
            }
        }
    }

    /// The rows of a table in merge order.
    pub fn rows<'a>(&'a self, table: &str) -> impl Iterator<Item = Row<'a>> + 'a {
        self.tables[table_index(table)].iter().flat_map(|chunk| (0..chunk.rows).map(move |row| Row { chunk, row }))
    }
}
