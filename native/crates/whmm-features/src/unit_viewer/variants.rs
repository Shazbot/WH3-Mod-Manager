//! What each mod does to one unit: the unit built from vanilla, from vanilla plus one mod, and from vanilla plus the mods
//! applied so far. Building the whole model per combination is too slow, so the tables are first cut down to the rows the
//! unit can reach: the closure of [`LINKS`] over EVERY version of every row, plus the small global tables whole. Table,
//! chunk and row order and the origins are kept, so [`build`] on the slice gives the unit the full build gives.
use super::assemble::{build, Built, Constants, GetLoc, UnitModel, VisualPart};
use super::extract::{table_index, Chunk, RawUnits, Row, UNIT_VIEWER_TABLES};
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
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
    /// Whether a mod's change behind this link lists the unit as changed ([`mod_changes`]): [`STATS`] or
    /// [`IGNORED`] (looks, custom battle permissions and mounts, factions, UI grouping).
    stats: bool,
}

const STATS: bool = true;
const IGNORED: bool = false;

const fn needs(from: &'static str, column: &'static str, to: &'static str, key: &'static str, stats: bool) -> Link {
    Link { from, column, to, key, required: true, lower: false, stats }
}

const fn has(from: &'static str, column: &'static str, to: &'static str, key: &'static str, stats: bool) -> Link {
    Link { from, column, to, key, required: false, lower: false, stats }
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
    needs(MAIN_UNITS, "land_unit", LAND, "key", STATS),
    has(MAIN_UNITS, "ui_unit_group_land", UI_GROUPINGS, "key", IGNORED),
    has(UI_GROUPINGS, "parent_group", "ui_unit_group_parents_tables", "key", IGNORED),
    has(MAIN_UNITS, "unit", GROUP_UNITS, "unit", STATS),
    has(MAIN_UNITS, "unit", PERMISSIONS, "unit", IGNORED),
    has(MAIN_UNITS, "unit", "units_custom_battle_mounts_tables", "mounted_unit", IGNORED),
    has(PERMISSIONS, "faction", "factions_tables", "key", IGNORED),
    needs(LAND, "man_entity", ENTITIES, "key", STATS),
    needs(LAND, "mount", MOUNTS, "key", STATS),
    needs(MOUNTS, "entity", ENTITIES, "key", STATS),
    needs(LAND, "engine", ENGINES, "key", STATS),
    needs(ENGINES, "battle_entity", ENTITIES, "key", STATS),
    needs(LAND, "articulated_record", "land_unit_articulated_vehicles_tables", "key", STATS),
    needs("land_unit_articulated_vehicles_tables", "articulated_entity", ENTITIES, "key", STATS),
    needs(LAND, "armour", "unit_armour_types_tables", "key", STATS),
    needs(LAND, "shield", "unit_shield_types_tables", "key", STATS),
    needs(LAND, "primary_melee_weapon", "melee_weapons_tables", "key", STATS),
    needs(LAND, "primary_missile_weapon", MISSILE_WEAPONS, "key", STATS),
    needs(ENGINES, "missile_weapon", MISSILE_WEAPONS, "key", STATS),
    needs(MISSILE_WEAPONS, "default_projectile", PROJECTILES, "key", STATS),
    needs(PROJECTILES, "explosion_type", "projectiles_explosions_tables", "key", STATS),
    needs(LAND, "attribute_group", "unit_attributes_to_groups_junctions_tables", "attribute_group", STATS),
    needs(LAND, "ground_stat_effect_group", "ground_type_to_stat_effects_tables", "affected_group", STATS),
    has(LAND, "key", DIRECT_ABILITIES, "land_unit", STATS),
    has(LAND, "key", GROUP_UNITS, "unit", STATS),
    needs(GROUP_UNITS, "ability_group", GROUP_ABILITIES, "special_ability_groups", STATS),
    needs(DIRECT_ABILITIES, "ability", ABILITIES, "key", STATS),
    needs(DIRECT_ABILITIES, "ability", SPECIAL_ABILITIES, "key", STATS),
    has(DIRECT_ABILITIES, "ability", PHASE_JUNCTIONS, "special_ability", STATS),
    has(DIRECT_ABILITIES, "ability", UI_EFFECT_JUNCTIONS, "ability", STATS),
    needs(GROUP_ABILITIES, "unit_special_abilities", ABILITIES, "key", STATS),
    needs(GROUP_ABILITIES, "unit_special_abilities", SPECIAL_ABILITIES, "key", STATS),
    has(GROUP_ABILITIES, "unit_special_abilities", PHASE_JUNCTIONS, "special_ability", STATS),
    has(GROUP_ABILITIES, "unit_special_abilities", UI_EFFECT_JUNCTIONS, "ability", STATS),
    needs(PHASE_JUNCTIONS, "phase", PHASES, "id", STATS),
    has(PHASE_JUNCTIONS, "phase", PHASE_EFFECTS, "phase", STATS),
    needs(UI_EFFECT_JUNCTIONS, "effect", UI_EFFECTS, "key", STATS),
    has(LAND, "key", UNIT_VARIANTS, "unit", IGNORED),
    has(LAND, "key", "unit_variants_colours_tables", "unit_variant", IGNORED),
    has(UNIT_VARIANTS, "variant", VARIANTS, "variant_name", IGNORED),
    has(MOUNTS, "variant", VARIANTS, "variant_name", IGNORED),
    has(ENGINES, "variant", VARIANTS, "variant_name", IGNORED),
    Link { from: ENGINES, column: "model", to: "warscape_animated_lod_tables", key: "animated", required: false, lower: true, stats: IGNORED },
    has(LAND, "key", PERSONALITY_JUNCTIONS, "land_unit", IGNORED),
    has(PERSONALITY_JUNCTIONS, "battle_personality", PERSONALITIES, "key", IGNORED),
    has(PERSONALITIES, "variant", VARIANTS, "variant_name", IGNORED),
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

/// Who added a unit and who else changes it, by mod path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModChange {
    /// The first mod with the unit, when vanilla has none.
    pub added_by: Option<String>,
    /// The other mods with a changed row the unit can reach, in application order.
    pub modified_by: Vec<String>,
}

/// The columns of a chunk in name order, so that tables with their columns in another order compare equal.
fn by_name(chunk: &Chunk) -> Vec<usize> {
    let mut columns: Vec<usize> = (0..chunk.cols.len()).collect();
    columns.sort_unstable_by_key(|&c| &chunk.cols[c]);
    columns
}

/// A row's values by column name (`columns` from [`by_name`]); an absent column reads like an empty one.
fn row_values<'a>(chunk: &'a Chunk, columns: &[usize], row: usize) -> Vec<(&'a str, &'a str)> {
    let values = columns.iter().map(|&c| (chunk.cols[c].as_str(), chunk.data[c][row].as_str()));
    values.filter(|(_, value)| !value.is_empty()).collect()
}

fn folded(value: &str, fold: bool) -> Cow<'_, str> {
    if fold {
        Cow::Owned(lower(value))
    } else {
        Cow::Borrowed(value)
    }
}

/// What the mods (`mods`: their paths in application order) add and change, per unit key. A mod row that some vanilla
/// row of its table equals changes nothing. Goes backwards from the changed rows along the [`STATS`] links to the
/// `main_units` rows, so it reaches the units whose [`walk`] over every row version reaches those rows.
pub fn mod_changes(raw: &RawUnits, mods: &[&str]) -> HashMap<String, ModChange> {
    let mut changes: HashMap<String, ModChange> = HashMap::new();
    if raw.tables.iter().flatten().all(|c| c.origin.is_none()) {
        return changes;
    }
    let main = table_index(MAIN_UNITS);
    let links: Vec<(usize, usize, &Link)> =
        LINKS.iter().filter(|l| l.stats).map(|l| (table_index(l.from), table_index(l.to), l)).collect();
    let mod_at: HashMap<&str, usize> = mods.iter().enumerate().map(|(at, path)| (*path, at)).collect();

    // The changed rows of each mod, as (table, row).
    let mut changed: Vec<Vec<(usize, At)>> = vec![Vec::new(); mods.len()];
    let tables: BTreeSet<usize> = std::iter::once(main).chain(links.iter().flat_map(|l| [l.0, l.1])).collect();
    for table in tables {
        let chunks = &raw.tables[table];
        if chunks.iter().all(|c| c.origin.is_none()) {
            continue;
        }
        let mut vanilla: HashSet<Vec<(&str, &str)>> = HashSet::new();
        for chunk in chunks.iter().filter(|c| c.origin.is_none()) {
            let columns = by_name(chunk);
            vanilla.extend((0..chunk.rows).map(|row| row_values(chunk, &columns, row)));
        }
        for (chunk_at, chunk) in chunks.iter().enumerate() {
            let Some(&owner) = chunk.origin.as_deref().and_then(|path| mod_at.get(path)) else { continue };
            let columns = by_name(chunk);
            let rows = (0..chunk.rows).filter(|&row| !vanilla.contains(&row_values(chunk, &columns, row)));
            changed[owner].extend(rows.map(|row| (table, (chunk_at, row))));
        }
    }

    // Per link: the value in `column` to the rows of `from` holding it.
    let referrers: Vec<HashMap<Cow<'_, str>, Vec<At>>> = links
        .iter()
        .map(|&(from, _, link)| {
            let mut map: HashMap<Cow<'_, str>, Vec<At>> = HashMap::new();
            for (chunk_at, chunk) in raw.tables[from].iter().enumerate() {
                let Some(column) = chunk.cols.iter().position(|c| c == link.column) else { continue };
                for (row, value) in chunk.data[column].iter().enumerate() {
                    if !value.is_empty() {
                        map.entry(folded(value, link.lower)).or_default().push((chunk_at, row));
                    }
                }
            }
            map
        })
        .collect();

    let mut vanilla_units: HashSet<&str> = HashSet::new();
    for chunk in &raw.tables[main] {
        for row in 0..chunk.rows {
            let unit = Row { chunk, row }.s("unit");
            // Chunks are vanilla first, then the mods in application order.
            match &chunk.origin {
                None => {
                    vanilla_units.insert(unit);
                }
                Some(path) if !unit.is_empty() && !vanilla_units.contains(unit) => {
                    changes.entry(unit.to_string()).or_default().added_by.get_or_insert_with(|| path.clone());
                }
                Some(_) => {}
            }
        }
    }

    for (&path, mut queue) in mods.iter().zip(changed) {
        let mut seen: HashSet<(usize, At)> = queue.iter().copied().collect();
        let mut units: HashSet<&str> = HashSet::new();
        while let Some((table, (chunk, row))) = queue.pop() {
            let row = Row { chunk: &raw.tables[table][chunk], row };
            if table == main {
                units.insert(row.s("unit"));
                continue;
            }
            for (&(from, to, link), referrers) in links.iter().zip(&referrers) {
                let value = row.s(link.key);
                if to != table || value.is_empty() {
                    continue;
                }
                for &at in referrers.get(&folded(value, link.lower)).into_iter().flatten() {
                    if seen.insert((from, at)) {
                        queue.push((from, at));
                    }
                }
            }
        }
        for unit in units.into_iter().filter(|u| !u.is_empty()) {
            let change = changes.entry(unit.to_string()).or_default();
            if change.added_by.as_deref() != Some(path) {
                change.modified_by.push(path.to_string());
            }
        }
    }
    changes
}

/// Fills [`CatalogUnit::added_by`] and [`CatalogUnit::modified_by`] of a full build.
///
/// [`CatalogUnit::added_by`]: super::assemble::CatalogUnit::added_by
/// [`CatalogUnit::modified_by`]: super::assemble::CatalogUnit::modified_by
pub fn mark_mod_changes(built: &mut Built, raw: &RawUnits, mods: &[&str]) {
    let changes = mod_changes(raw, mods);
    for unit in built.groups.iter_mut().flat_map(|group| &mut group.units) {
        if let Some(change) = changes.get(&unit.key) {
            unit.added_by = change.added_by.clone();
            unit.modified_by = change.modified_by.clone();
        }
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

/// The models a unit is drawn with.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", rename = "UnitViewerLook")]
pub struct Look {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub variant_mesh_path: Option<String>,
    pub visual_parts: Vec<VisualPart>,
}

impl Look {
    fn of(built: &mut Built, unit_key: &str) -> Option<Look> {
        let unit = built.units.get_mut(*built.unit_index.get(unit_key)?)?;
        Some(Look {
            variant_mesh_path: unit.variant_mesh_path.clone(),
            visual_parts: std::mem::take(&mut unit.visual_parts),
        })
    }

    /// Every variant mesh the parts are drawn with.
    pub fn roots(&self) -> impl Iterator<Item = &str> {
        self.visual_parts.iter().flat_map(|part| {
            std::iter::once(part.variant_mesh_path.as_str())
                .chain(part.engine_riders.iter().flatten().map(|rider| rider.variant_mesh_path.as_str()))
        })
    }

    /// Whether the models differ. Unit sizes (counts) and animations don't change how a unit looks.
    pub fn differs(&self, other: &Look) -> bool {
        let key = |look: &Look| {
            let parts: Vec<VisualPart> = look
                .visual_parts
                .iter()
                .map(|part| {
                    let mut part = part.clone();
                    part.count = None;
                    part.animation_table = None;
                    part.tech_anim_paths = None;
                    for rider in part.engine_riders.iter_mut().flatten() {
                        rider.animation_table = None;
                    }
                    part
                })
                .collect();
            serde_json::to_string(&parts).unwrap_or_default()
        };
        key(self) != key(other)
    }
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

    /// The looks of every unit, from vanilla and from all mods. Only keys in both are of existing units.
    pub fn looks(&self) -> (HashMap<String, Look>, HashMap<String, Look>) {
        let all = |raw: &RawUnits| {
            let mut built = build(raw, &|_| None, &HashMap::new());
            let keys: Vec<String> = built.unit_index.keys().cloned().collect();
            keys.into_iter().filter_map(|key| Look::of(&mut built, &key).map(|look| (key, look))).collect()
        };
        let vanilla = all(&filtered(&self.raw, &|_| false));
        (vanilla, all(&self.raw))
    }

    /// The mods with rows the unit can reach, in application order.
    pub fn row_mods(&self, unit_key: &str) -> Vec<&str> {
        let slice = self.slice(unit_key);
        let owners: HashSet<&str> = slice.tables.iter().flatten().filter_map(|c| c.origin.as_deref()).collect();
        self.mods.iter().map(|(path, _)| path.as_str()).filter(|path| owners.contains(path)).collect()
    }

    /// The unit's look with each of [`row_mods`](Self::row_mods) alone.
    pub fn looks_alone(&self, unit_key: &str) -> Vec<(&str, Option<Look>)> {
        let slice = self.slice(unit_key);
        let owners: HashSet<&str> = slice.tables.iter().flatten().filter_map(|c| c.origin.as_deref()).collect();
        self.mods
            .iter()
            .map(|(path, _)| path.as_str())
            .filter(|path| owners.contains(path))
            .map(|path| {
                let mut built = build(&filtered(&slice, &|other| other == path), &|_| None, &HashMap::new());
                (path, Look::of(&mut built, unit_key))
            })
            .collect()
    }

    /// The unit's look with the rows of vanilla and `mods` only; `None` when they give no such unit.
    pub fn look_with(&self, unit_key: &str, mods: &[&str]) -> Option<Look> {
        let slice = self.slice(unit_key);
        let mut built = build(&filtered(&slice, &|path| mods.contains(&path)), &|_| None, &HashMap::new());
        Look::of(&mut built, unit_key)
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
