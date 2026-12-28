//! What each mod does to one unit: the unit built from vanilla, from vanilla plus one mod, and from vanilla plus the mods
//! applied so far. Building the whole model per combination is too slow, so the tables are first cut down to the rows the
//! unit can reach: the closure of [`LINKS`] over EVERY version of every row, plus the small global tables whole. Table,
//! chunk and row order and the origins are kept, so [`build`] on the slice gives the unit the full build gives.
use super::assemble::{build, Constants, GetLoc, UnitModel};
use super::extract::{table_index, Chunk, RawUnits, Row, UNIT_VIEWER_TABLES};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use whmm_core::js::lower;

const MAIN_UNITS: &str = "main_units_tables";

/// Kept whole: the constants of the stat calculation and the stat icons of ability bonuses.
const WHOLE_TABLES: &[&str] = &[
    "unit_experience_bonuses_tables",
    "unit_stats_land_experience_bonuses_tables",
    "unit_fatigue_effects_tables",
    "unit_stat_to_size_scaling_values_tables",
    "ui_unit_stats_tables",
    "_kv_morale_tables",
];

/// How [`build`] gets from a row of `from` to rows of `to`: the value of `column` is looked up in the `key` column.
struct Link {
    from: &'static str,
    column: &'static str,
    to: &'static str,
    key: &'static str,
    /// The row names its target, so a variant without it is missing data. The others are rows that add to a unit (or
    /// only change how it looks).
    required: bool,
    /// Compared without case.
    lower: bool,
}

const fn needs(from: &'static str, column: &'static str, to: &'static str, key: &'static str) -> Link {
    Link { from, column, to, key, required: true, lower: false }
}

const fn has(from: &'static str, column: &'static str, to: &'static str, key: &'static str) -> Link {
    Link { from, column, to, key, required: false, lower: false }
}

const LAND: &str = "land_units_tables";
const ENTITIES: &str = "battle_entities_tables";
const MOUNTS: &str = "mounts_tables";
const ENGINES: &str = "battlefield_engines_tables";
const DIRECT_ABILITIES: &str = "land_units_to_unit_abilites_junctions_tables";
const GROUP_UNITS: &str = "special_ability_groups_to_units_junctions_tables";
const GROUP_ABILITIES: &str = "special_ability_groups_to_unit_abilities_junctions_tables";
const ABILITIES: &str = "unit_abilities_tables";
const SPECIAL_ABILITIES: &str = "unit_special_abilities_tables";
const PHASE_JUNCTIONS: &str = "special_ability_to_special_ability_phase_junctions_tables";
const PHASES: &str = "special_ability_phases_tables";
const PHASE_EFFECTS: &str = "special_ability_phase_stat_effects_tables";
const UI_EFFECT_JUNCTIONS: &str = "unit_abilities_to_additional_ui_effects_juncs_tables";
const UI_EFFECTS: &str = "unit_abilities_additional_ui_effects_tables";
const MISSILE_WEAPONS: &str = "missile_weapons_tables";
const PROJECTILES: &str = "projectiles_tables";
const VARIANTS: &str = "variants_tables";
const UNIT_VARIANTS: &str = "unit_variants_tables";
const PERSONALITY_JUNCTIONS: &str = "land_units_to_battle_personalities_junctions_tables";
const PERSONALITIES: &str = "battle_personalities_tables";
const PERMISSIONS: &str = "units_custom_battle_permissions_tables";
const UI_GROUPINGS: &str = "ui_unit_groupings_tables";

const LINKS: &[Link] = &[
    needs(MAIN_UNITS, "land_unit", LAND, "key"),
    has(MAIN_UNITS, "ui_unit_group_land", UI_GROUPINGS, "key"),
    has(UI_GROUPINGS, "parent_group", "ui_unit_group_parents_tables", "key"),
    has(MAIN_UNITS, "unit", GROUP_UNITS, "unit"),
    has(MAIN_UNITS, "unit", PERMISSIONS, "unit"),
    has(MAIN_UNITS, "unit", "units_custom_battle_mounts_tables", "mounted_unit"),
    has(PERMISSIONS, "faction", "factions_tables", "key"),
    needs(LAND, "man_entity", ENTITIES, "key"),
    needs(LAND, "mount", MOUNTS, "key"),
    needs(MOUNTS, "entity", ENTITIES, "key"),
    needs(LAND, "engine", ENGINES, "key"),
    needs(ENGINES, "battle_entity", ENTITIES, "key"),
    needs(LAND, "articulated_record", "land_unit_articulated_vehicles_tables", "key"),
    needs("land_unit_articulated_vehicles_tables", "articulated_entity", ENTITIES, "key"),
    needs(LAND, "armour", "unit_armour_types_tables", "key"),
    needs(LAND, "shield", "unit_shield_types_tables", "key"),
    needs(LAND, "primary_melee_weapon", "melee_weapons_tables", "key"),
    needs(LAND, "primary_missile_weapon", MISSILE_WEAPONS, "key"),
    needs(ENGINES, "missile_weapon", MISSILE_WEAPONS, "key"),
    needs(MISSILE_WEAPONS, "default_projectile", PROJECTILES, "key"),
    needs(PROJECTILES, "explosion_type", "projectiles_explosions_tables", "key"),
    needs(LAND, "attribute_group", "unit_attributes_to_groups_junctions_tables", "attribute_group"),
    needs(LAND, "ground_stat_effect_group", "ground_type_to_stat_effects_tables", "affected_group"),
    has(LAND, "key", DIRECT_ABILITIES, "land_unit"),
    has(LAND, "key", GROUP_UNITS, "unit"),
    needs(GROUP_UNITS, "ability_group", GROUP_ABILITIES, "special_ability_groups"),
    needs(DIRECT_ABILITIES, "ability", ABILITIES, "key"),
    needs(DIRECT_ABILITIES, "ability", SPECIAL_ABILITIES, "key"),
    has(DIRECT_ABILITIES, "ability", PHASE_JUNCTIONS, "special_ability"),
    has(DIRECT_ABILITIES, "ability", UI_EFFECT_JUNCTIONS, "ability"),
    needs(GROUP_ABILITIES, "unit_special_abilities", ABILITIES, "key"),
    needs(GROUP_ABILITIES, "unit_special_abilities", SPECIAL_ABILITIES, "key"),
    has(GROUP_ABILITIES, "unit_special_abilities", PHASE_JUNCTIONS, "special_ability"),
    has(GROUP_ABILITIES, "unit_special_abilities", UI_EFFECT_JUNCTIONS, "ability"),
    needs(PHASE_JUNCTIONS, "phase", PHASES, "id"),
    has(PHASE_JUNCTIONS, "phase", PHASE_EFFECTS, "phase"),
    needs(UI_EFFECT_JUNCTIONS, "effect", UI_EFFECTS, "key"),
    has(LAND, "key", UNIT_VARIANTS, "unit"),
    has(LAND, "key", "unit_variants_colours_tables", "unit_variant"),
    has(UNIT_VARIANTS, "variant", VARIANTS, "variant_name"),
    has(MOUNTS, "variant", VARIANTS, "variant_name"),
    has(ENGINES, "variant", VARIANTS, "variant_name"),
    Link { from: ENGINES, column: "model", to: "warscape_animated_lod_tables", key: "animated", required: false, lower: true },
    has(LAND, "key", PERSONALITY_JUNCTIONS, "land_unit"),
    has(PERSONALITY_JUNCTIONS, "battle_personality", PERSONALITIES, "key"),
    has(PERSONALITIES, "variant", VARIANTS, "variant_name"),
];

/// The tables [`build`] reads by one key (a later row replaces an earlier one); the others keep every row.
const KEYED_TABLES: &[(&str, &str)] = &[
    (MAIN_UNITS, "unit"),
    (LAND, "key"),
    (ENTITIES, "key"),
    (MOUNTS, "key"),
    (ENGINES, "key"),
    ("land_unit_articulated_vehicles_tables", "key"),
    ("unit_armour_types_tables", "key"),
    ("unit_shield_types_tables", "key"),
    ("melee_weapons_tables", "key"),
    (MISSILE_WEAPONS, "key"),
    (PROJECTILES, "key"),
    ("projectiles_explosions_tables", "key"),
    (ABILITIES, "key"),
    (SPECIAL_ABILITIES, "key"),
    (PHASES, "id"),
    (UI_EFFECTS, "key"),
    (VARIANTS, "variant_name"),
    (PERSONALITIES, "key"),
    ("factions_tables", "key"),
    (UI_GROUPINGS, "key"),
    ("ui_unit_group_parents_tables", "key"),
];

/// A row as (chunk, row) of its table.
type At = (usize, usize);

/// For every link target: key value to the rows holding it, in table order.
struct Indexes(HashMap<(&'static str, &'static str), HashMap<String, Vec<At>>>);

impl Indexes {
    fn new(raw: &RawUnits) -> Indexes {
        let mut indexes = HashMap::new();
        let targets = std::iter::once((MAIN_UNITS, "unit", false)).chain(LINKS.iter().map(|l| (l.to, l.key, l.lower)));
        for (table, key, fold) in targets {
            indexes.entry((table, key)).or_insert_with(|| {
                let mut map: HashMap<String, Vec<At>> = HashMap::new();
                for (chunk_at, chunk) in raw.tables[table_index(table)].iter().enumerate() {
                    let Some(column) = chunk.cols.iter().position(|c| c == key) else { continue };
                    for (row, value) in chunk.data[column].iter().enumerate() {
                        if !value.is_empty() {
                            let value = if fold { lower(value) } else { value.clone() };
                            map.entry(value).or_default().push((chunk_at, row));
                        }
                    }
                }
                map
            });
        }
        Indexes(indexes)
    }

    fn rows(&self, table: &'static str, key: &'static str, value: &str) -> &[At] {
        self.0.get(&(table, key)).and_then(|m| m.get(value)).map_or(&[], Vec::as_slice)
    }
}

/// Follows [`LINKS`] from the unit's rows. `winners` follows only the rows [`build`] would read; `missing` hears of
/// every required link without a target.
fn walk(
    raw: &RawUnits,
    indexes: &Indexes,
    unit_key: &str,
    winners: bool,
    missing: &mut dyn FnMut(&Link, &str),
) -> Vec<BTreeSet<At>> {
    let mut selected: Vec<BTreeSet<At>> = vec![BTreeSet::new(); UNIT_VIEWER_TABLES.len()];
    let pick = |table: &str, key: &str, rows: &[At]| -> Vec<At> {
        if winners && KEYED_TABLES.contains(&(table, key)) {
            rows.last().copied().into_iter().collect()
        } else {
            rows.to_vec()
        }
    };
    let mut queue: Vec<(&'static str, At)> = Vec::new();
    for at in pick(MAIN_UNITS, "unit", indexes.rows(MAIN_UNITS, "unit", unit_key)) {
        selected[table_index(MAIN_UNITS)].insert(at);
        queue.push((MAIN_UNITS, at));
    }
    while let Some((table, (chunk, row))) = queue.pop() {
        let row = Row { chunk: &raw.tables[table_index(table)][chunk], row };
        for link in LINKS.iter().filter(|l| l.from == table) {
            let value = row.s(link.column);
            if value.is_empty() {
                continue;
            }
            let value = if link.lower { lower(value) } else { value.to_string() };
            let rows = indexes.rows(link.to, link.key, &value);
            if rows.is_empty() && link.required {
                missing(link, &value);
            }
            let target = table_index(link.to);
            for at in pick(link.to, link.key, rows) {
                if selected[target].insert(at) {
                    queue.push((link.to, at));
                }
            }
        }
    }
    selected
}

/// Every table cut down to the selected rows (the whole tables stay whole).
fn cut(raw: &RawUnits, selected: &[BTreeSet<At>]) -> RawUnits {
    let mut out = RawUnits::default();
    for (table, spec) in UNIT_VIEWER_TABLES.iter().enumerate() {
        if WHOLE_TABLES.contains(&spec.name) {
            out.tables[table] = raw.tables[table].clone();
            continue;
        }
        let mut rows = selected[table].iter().peekable();
        while let Some(&&(chunk_at, _)) = rows.peek() {
            let mut picked = Vec::new();
            while let Some(&(_, row)) = rows.next_if(|at| at.0 == chunk_at) {
                picked.push(row);
            }
            let chunk = &raw.tables[table][chunk_at];
            out.tables[table].push(Chunk {
                cols: chunk.cols.clone(),
                data: chunk.data.iter().map(|column| picked.iter().map(|&r| column[r].clone()).collect()).collect(),
                rows: picked.len(),
                origin: chunk.origin.clone(),
            });
        }
    }
    out
}

/// Vanilla plus the chunks of the mods `keep` names.
fn filtered(raw: &RawUnits, keep: &dyn Fn(&str) -> bool) -> RawUnits {
    RawUnits {
        tables: raw
            .tables
            .iter()
            .map(|chunks| chunks.iter().filter(|c| c.origin.as_deref().is_none_or(keep)).cloned().collect())
            .collect(),
    }
}

/// One way of putting the unit together.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerVariant")]
pub struct Variant {
    /// Absent when the unit does not exist with these packs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<UnitModel>,
    pub constants: Constants,
    /// The unit names rows these packs lack and another enabled mod has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub missing_data: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerModVariant")]
pub struct ModVariant {
    pub path: String,
    /// Vanilla plus this mod.
    pub alone: Variant,
    /// Vanilla plus this mod and every one applied before it.
    pub step: Variant,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerVariants")]
pub struct UnitVariants {
    pub vanilla: Variant,
    /// The mods with rows the unit can reach, in application order.
    pub mods: Vec<ModVariant>,
    /// The ability and attribute icons of every variant (deduplicated).
    #[serde(skip)]
    pub icon_paths: Vec<String>,
}

/// The tables of vanilla and the enabled mods, ready to be cut down per unit.
pub struct VariantSource {
    raw: RawUnits,
    indexes: Indexes,
    /// The mods with rows in the unit tables, in application order, and their texts.
    mods: Vec<(String, HashMap<String, String>)>,
}

impl VariantSource {
    /// `raw` is vanilla followed by the mods in application order; `mods` are those with rows in it.
    pub fn new(raw: RawUnits, mods: Vec<(String, HashMap<String, String>)>) -> VariantSource {
        let indexes = Indexes::new(&raw);
        VariantSource { raw, indexes, mods }
    }

    /// Every row of vanilla and the mods.
    pub fn raw(&self) -> &RawUnits {
        &self.raw
    }

    /// The rows of the tables the unit can reach.
    pub fn slice(&self, unit_key: &str) -> RawUnits {
        cut(&self.raw, &walk(&self.raw, &self.indexes, unit_key, false, &mut |_, _| {}))
    }

    /// `None` when the enabled packs give no such unit. `vanilla` answers the vanilla texts.
    pub fn variants(&self, unit_key: &str, vanilla: GetLoc<'_>) -> Option<UnitVariants> {
        let slice = self.slice(unit_key);
        let slice_indexes = Indexes::new(&slice);
        let owners: HashSet<&str> = slice.tables.iter().flatten().filter_map(|c| c.origin.as_deref()).collect();
        let candidates: Vec<usize> = (0..self.mods.len()).filter(|&i| owners.contains(self.mods[i].0.as_str())).collect();

        let mut icon_paths: Vec<String> = Vec::new();
        let mut seen_icons: HashSet<String> = HashSet::new();
        let mut variant = |packs: &[usize], detect_missing: bool| {
            let keep = |path: &str| packs.iter().any(|&i| self.mods[i].0 == path);
            let raw = filtered(&slice, &keep);
            // As in the full build: the last applied mod's text wins, and an empty one reads as missing.
            let get = |key: &str| {
                packs
                    .iter()
                    .rev()
                    .find_map(|&i| self.mods[i].1.get(key).cloned())
                    .or_else(|| vanilla(key).filter(|v| !v.is_empty()))
            };
            let mut built = build(&raw, &get, &HashMap::new());
            let at = built.unit_index.get(unit_key).copied();
            let unit = at.map(|at| {
                for path in &built.icon_paths[at] {
                    if seen_icons.insert(path.clone()) {
                        icon_paths.push(path.clone());
                    }
                }
                let mut unit = built.units.swap_remove(at);
                unit.painter_variant_context = None;
                unit.visual_parts = Vec::new();
                unit
            });
            let mut missing = false;
            if detect_missing {
                walk(&raw, &Indexes::new(&raw), unit_key, true, &mut |link, value| {
                    missing |= !slice_indexes.rows(link.to, link.key, value).is_empty();
                });
            }
            Variant { unit, constants: built.constants, missing_data: missing.then_some(true) }
        };

        let vanilla_variant = variant(&[], false);
        let mods: Vec<ModVariant> = candidates
            .iter()
            .enumerate()
            .map(|(n, &i)| ModVariant {
                path: self.mods[i].0.clone(),
                alone: variant(&[i], true),
                step: variant(&candidates[..=n], false),
            })
            .collect();
        mods.last().map_or(&vanilla_variant, |m| &m.step).unit.as_ref()?;
        Some(UnitVariants { vanilla: vanilla_variant, mods, icon_paths })
    }
}
