//! The collision checks, ported from `packFileCollisions.ts`, `packTableCollisions.ts`, `uniqueDBTableIndices.ts`
//! and `scriptFileListenerNames.ts`, with the same iteration orders and output order.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use whmm_core::db::{DbVersion, Schema};

use crate::collation;
use crate::keys::{collision_key_text, resolve_key_value};
use crate::model::{LoadedTable, PackData};
use crate::paths::get_db_version;
use crate::result::*;

/// `gameToTablesWithNumericIds.wh3`: table -> the field whose values must be unique across mods.
pub const WH3_NUMERIC_ID_TABLES: &[(&str, &str)] = &[
    ("warscape_animated_lod_tables", "key"),
    ("culture_settlement_occupation_options_tables", "id"),
    ("campaign_post_battle_captive_options_tables", "id"),
    ("technologies_tables", "unique_index"),
    ("building_units_allowed_tables", "key"),
    ("mercenary_pool_to_groups_junctions_tables", "key"),
    ("faction_set_items_tables", "id"),
    ("campaign_character_arts_tables", "id"),
    ("cdir_events_mission_option_junctions_tables", "id"),
    ("cdir_events_mission_payloads_tables", "id"),
    ("cdir_events_incident_option_junctions_tables", "id"),
    ("cdir_events_incident_payloads_tables", "id"),
    ("cdir_events_dilemma_option_junctions_tables", "id"),
    ("cdir_events_dilemma_payloads_tables", "id"),
    ("army_special_abilities_tables", "unique_id"),
    ("unit_special_abilities_tables", "unique_id"),
    ("campaign_building_level_factorial_effect_junctions_tables", "key"),
    ("campaign_agent_subtype_factorial_effect_junctions_tables", "key"),
    ("armed_citizenry_units_to_unit_groups_junctions_tables", "id"),
    ("building_level_armed_citizenry_junctions_tables", "id"),
    ("slot_set_items_tables", "id"),
    ("names_tables", "id"),
    ("ritual_payload_spawn_mercenaries_tables", "id"),
    ("units_custom_battle_types_tables", "id"),
    ("building_chain_availabilities_tables", "id"),
    ("campaign_group_post_battle_casualty_resources_tables", "id"),
];

pub fn numeric_id_field(table: &str) -> Option<&'static str> {
    WH3_NUMERIC_ID_TABLES.iter().find(|(t, _)| *t == table).map(|(_, f)| *f)
}

/// Progress reporter handed to the checks.
pub trait Report: Sync {
    fn progress(&self, current_index: usize, max_index: usize, first: &str, second: &str, kind: CheckType);
    fn cancelled(&self) -> bool;
}

fn is_reserved(name: &str) -> bool {
    name.ends_with(".rpfm_reserved")
}

/// A name -> position map that remembers insertion order (a JS `Map`).
struct OrderedIndex<V> {
    index: HashMap<String, usize>,
    entries: Vec<(String, V)>,
}

impl<V: Default> OrderedIndex<V> {
    fn new() -> Self {
        Self { index: HashMap::new(), entries: Vec::new() }
    }
    fn entry(&mut self, key: &str) -> &mut V {
        let i = match self.index.get(key) {
            Some(&i) => i,
            None => {
                self.entries.push((key.to_string(), V::default()));
                self.index.insert(key.to_string(), self.entries.len() - 1);
                self.entries.len() - 1
            }
        };
        &mut self.entries[i].1
    }
}

// ---------------------------------------------------------------------------------------------------------------
// packFileCollisions

pub fn find_pack_file_collisions(packs: &[PackData], report: &dyn Report) -> Vec<PackFileCollision> {
    // file name -> [(pack index, sizes of the files with that name)] in first-seen order.
    let mut occurrences: OrderedIndex<Vec<(usize, Vec<u32>)>> = OrderedIndex::new();
    for (i, pack) in packs.iter().enumerate() {
        if !pack.is_vanilla {
            for file in &pack.files {
                if is_reserved(&file.name) {
                    continue;
                }
                let by_pack = occurrences.entry(&file.name);
                match by_pack.last_mut() {
                    Some((p, sizes)) if *p == i => sizes.push(file.file_size),
                    _ => by_pack.push((i, vec![file.file_size])),
                }
            }
        }
        report.progress(i, packs.len().saturating_sub(1), &pack.name, "", CheckType::Files);
    }
    let mut conflicts = Vec::new();
    for (file_name, by_pack) in &occurrences.entries {
        for first in 0..by_pack.len() {
            let (first_index, first_sizes) = &by_pack[first];
            let first_pack = &packs[*first_index];
            for (second_index, second_sizes) in &by_pack[first + 1..] {
                let second_pack = &packs[*second_index];
                if first_index == second_index || first_pack.name == second_pack.name {
                    continue;
                }
                let pairs = first_sizes.len().min(second_sizes.len());
                for k in 0..pairs {
                    let same = first_sizes[k] == second_sizes[k];
                    for (a, b) in [(first_pack, second_pack), (second_pack, first_pack)] {
                        conflicts.push(PackFileCollision {
                            first_pack_name: a.name.clone(),
                            second_pack_name: b.name.clone(),
                            file_name: file_name.clone(),
                            are_same_size: same,
                        });
                    }
                }
            }
        }
    }
    conflicts
}

// ---------------------------------------------------------------------------------------------------------------
// packTableCollisions

struct TableOccurrence {
    pack_index: usize,
    table: Arc<LoadedTable>,
    key_field: Arc<str>,
}

#[derive(Default)]
struct KeyMap {
    index: HashMap<String, usize>,
    entries: Vec<(String, Vec<TableOccurrence>)>,
}

fn key_field_of(version: &DbVersion) -> Option<&str> {
    let mut keys = version.fields.iter().filter(|f| f.is_key);
    let first = keys.next()?;
    if keys.next().is_some() {
        return None;
    }
    Some(first.name.as_str())
}

pub fn find_pack_table_collisions(packs: &[PackData], schema: &Schema, report: &dyn Report) -> Vec<PackTableCollision> {
    report.progress(0, packs.len().saturating_sub(1), "", "", CheckType::TableKeys);
    let mut tables: OrderedIndex<KeyMap> = OrderedIndex::new();
    for (i, pack) in packs.iter().enumerate() {
        if !pack.is_vanilla {
            for table in &pack.tables {
                if is_reserved(&table.file_name) {
                    continue;
                }
                let Some(version) = get_db_version(schema, &table.db_name, table.version) else { continue };
                let Some(key_field) = key_field_of(version) else { continue };
                let key_columns: Vec<usize> =
                    version.fields.iter().enumerate().filter(|(_, f)| f.is_key).map(|(c, _)| c).collect();
                // `new Set` of the key text of every key cell (including those of a trailing partial row), in order.
                let mut seen: HashSet<String> = HashSet::new();
                let mut values: Vec<String> = Vec::new();
                let width = version.fields.len();
                let mut visit = |cell: &whmm_core::db::CellValue| {
                    let value = collision_key_text(cell);
                    if seen.insert(value.clone()) {
                        values.push(value);
                    }
                };
                for row in &table.rows {
                    for &c in &key_columns {
                        if let Some(cell) = row.get(c) {
                            visit(cell);
                        }
                    }
                }
                for &c in &key_columns {
                    if c < table.tail.len() && table.tail.len() <= width {
                        visit(&table.tail[c]);
                    }
                }
                let key_map = tables.entry(&table.db_name);
                let key_field: Arc<str> = Arc::from(key_field);
                for value in values {
                    let slot = match key_map.index.get(&value) {
                        Some(&s) => s,
                        None => {
                            key_map.entries.push((value.clone(), Vec::new()));
                            key_map.index.insert(value, key_map.entries.len() - 1);
                            key_map.entries.len() - 1
                        }
                    };
                    key_map.entries[slot].1.push(TableOccurrence { pack_index: i, table: table.clone(), key_field: key_field.clone() });
                }
            }
        }
        report.progress(i, packs.len().saturating_sub(1), &pack.name, "", CheckType::TableKeys);
    }

    let mut emitted: HashSet<(String, String, String, String, String, String)> = HashSet::new();
    let mut out = Vec::new();
    let mut append = |first: &TableOccurrence, second: &TableOccurrence, key: &str, value: &str| {
        let first_pack = &packs[first.pack_index];
        let second_pack = &packs[second.pack_index];
        let id = (
            first_pack.name.clone(),
            second_pack.name.clone(),
            first.table.file_name.clone(),
            second.table.file_name.clone(),
            key.to_string(),
            value.to_string(),
        );
        if !emitted.insert(id) {
            return;
        }
        out.push(PackTableCollision {
            first_pack_name: first_pack.name.clone(),
            second_pack_name: second_pack.name.clone(),
            file_name: first.table.file_name.clone(),
            second_file_name: second.table.file_name.clone(),
            key: key.to_string(),
            value: value.to_string(),
        });
    };
    for (_, key_map) in &tables.entries {
        for (value, occurrences) in &key_map.entries {
            for a in 0..occurrences.len() {
                let first = &occurrences[a];
                for second in &occurrences[a + 1..] {
                    if first.pack_index == second.pack_index || packs[first.pack_index].name == packs[second.pack_index].name {
                        continue;
                    }
                    append(first, second, &first.key_field, value);
                    append(second, first, &first.key_field, value);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// uniqueIdsCollisions

struct UniqueEntry {
    value: String,
    table: Arc<LoadedTable>,
    row: usize,
    pack_file_name: String,
}

type UniqueTables = Vec<(String, Vec<UniqueEntry>)>;

/// `packToTablesWithUniqueIds`: pack name -> table name -> entries, both in insertion order.
#[derive(Default)]
pub struct UniqueIdRegistry {
    packs: HashMap<String, usize>,
    entries: Vec<(String, UniqueTables)>,
}

impl UniqueIdRegistry {
    /// `appendToUniqueIdKeysRegistry` for every table of the pack (WH3 only; the caller checks the game).
    pub fn add_pack(&mut self, pack: &PackData, schema: &Schema) {
        for table in &pack.tables {
            let Some(field_name) = numeric_id_field(&table.db_name) else { continue };
            let Some(version) = get_db_version(schema, &table.db_name, table.version) else { continue };
            let Some(field_index) = version.fields.iter().position(|f| f.name == field_name) else { continue };
            let field_type = &version.fields[field_index].field_type;
            let width = version.fields.len();
            if width == 0 {
                continue;
            }
            // `chunkSchemaIntoRows`: only complete rows of the layout.
            let usable_rows = if table.rows.first().is_none_or(|r| r.len() == width) { table.rows.len() } else { 0 };
            if usable_rows == 0 {
                continue;
            }
            let pack_slot = match self.packs.get(&pack.name) {
                Some(&s) => s,
                None => {
                    self.entries.push((pack.name.clone(), Vec::new()));
                    self.packs.insert(pack.name.clone(), self.entries.len() - 1);
                    self.entries.len() - 1
                }
            };
            let tables = &mut self.entries[pack_slot].1;
            let table_slot = match tables.iter().position(|(n, _)| *n == table.db_name) {
                Some(s) => s,
                None => {
                    tables.push((table.db_name.clone(), Vec::new()));
                    tables.len() - 1
                }
            };
            for (r, row) in table.rows.iter().enumerate().take(usable_rows) {
                tables[table_slot].1.push(UniqueEntry {
                    value: resolve_key_value(field_type, &row[field_index]),
                    table: table.clone(),
                    row: r,
                    pack_file_name: table.subname.clone(),
                });
            }
        }
    }
}

fn unique_id(entry: &UniqueEntry, pack_name: &str, schema: &Schema) -> UniqueId {
    let table_row = match get_db_version(schema, &entry.table.db_name, entry.table.version) {
        Some(version) => version
            .fields
            .iter()
            .zip(&entry.table.rows[entry.row])
            .map(|(field, cell)| resolve_key_value(&field.field_type, cell))
            .collect(),
        None => Vec::new(),
    };
    UniqueId {
        value: entry.value.clone(),
        pack_file_name: entry.pack_file_name.clone(),
        table_row,
        pack_name: pack_name.to_string(),
    }
}

/// `binary-search` (the npm package): index of *a* match, or the bitwise complement of the insertion point.
fn binary_search<T>(haystack: &[T], cmp: impl Fn(&T) -> Ordering) -> isize {
    let (mut low, mut high) = (0isize, haystack.len() as isize - 1);
    while low <= high {
        let mid = low + ((high - low) >> 1);
        match cmp(&haystack[mid as usize]) {
            Ordering::Less => low = mid + 1,
            Ordering::Greater => high = mid - 1,
            Ordering::Equal => return mid,
        }
    }
    !low
}

/// Pack names of a registry sorted with the collator, stable.
fn sorted_pack_names(names: impl Iterator<Item = String>) -> Vec<String> {
    let mut names: Vec<String> = names.collect();
    names.sort_by(|a, b| collation::compare(a, b));
    names
}

pub fn process_unique_ids(registry: &mut UniqueIdRegistry, schema: &Schema) -> OrderedMap<Vec<UniqueIdsCollision>> {
    let names = sorted_pack_names(registry.entries.iter().map(|(n, _)| n.clone()));
    let slot_of: HashMap<&str, usize> = registry.packs.iter().map(|(n, &s)| (n.as_str(), s)).collect();
    // Sort every table's entries first (stable, collator order of the value).
    for (_, tables) in registry.entries.iter_mut() {
        for (_, entries) in tables.iter_mut() {
            entries.sort_by(|a, b| collation::compare(&a.value, &b.value));
        }
    }
    let mut collisions: Vec<(String, Vec<UniqueIdsCollision>)> = Vec::new();
    let mut slot: HashMap<String, usize> = HashMap::new();
    let mut ensure = |name: &str, collisions: &mut Vec<(String, Vec<UniqueIdsCollision>)>| -> usize {
        *slot.entry(name.to_string()).or_insert_with(|| {
            collisions.push((name.to_string(), Vec::new()));
            collisions.len() - 1
        })
    };
    // `find` dedupe: same-pack collisions compare the file too, cross-pack ones the second pack.
    let mut same_pack_seen: HashSet<(usize, String, String, String)> = HashSet::new();
    let mut cross_seen: HashSet<(usize, String, String, String)> = HashSet::new();

    for (one, pack_name) in names.iter().enumerate() {
        let one_slot = ensure(pack_name, &mut collisions);
        let tables = &registry.entries[slot_of[pack_name.as_str()]].1;
        for (table_name, key_values) in tables {
            let field_name = numeric_id_field(table_name).unwrap_or("").to_string();
            // `processDuplicateKeysInSameTable`
            if !(pack_name == "db.pack" && table_name == "technologies_tables") {
                for i in 0..key_values.len().saturating_sub(1) {
                    if key_values[i].value == key_values[i + 1].value {
                        let key = (one_slot, table_name.clone(), key_values[i].value.clone(), key_values[i].pack_file_name.clone());
                        if same_pack_seen.insert(key) {
                            collisions[one_slot].1.push(UniqueIdsCollision {
                                table_name: table_name.clone(),
                                field_name: field_name.clone(),
                                value: unique_id(&key_values[i], pack_name, schema),
                                value_two: unique_id(&key_values[i + 1], pack_name, schema),
                                first_pack_name: pack_name.clone(),
                                second_pack_name: None,
                            });
                        }
                    }
                }
            }
            for two_name in names.iter().skip(one + 1) {
                let two_slot = ensure(two_name, &mut collisions);
                let Some(other_values) = registry.entries[slot_of[two_name.as_str()]]
                    .1
                    .iter()
                    .find(|(n, _)| n == table_name)
                    .map(|(_, v)| v)
                else {
                    continue;
                };
                let (search, search_pack, other, other_pack) = if key_values.len() < other_values.len() {
                    (key_values, pack_name, other_values, two_name)
                } else {
                    (other_values, two_name, key_values, pack_name)
                };
                for i in 0..search.len() {
                    if i + 1 < search.len() && search[i].value == search[i + 1].value {
                        continue;
                    }
                    let found = binary_search(other, |o| collation::compare(&o.value, &search[i].value));
                    if found > -1 {
                        let key = (one_slot, table_name.clone(), search[i].value.clone(), two_name.clone());
                        if cross_seen.insert(key) {
                            let collision = UniqueIdsCollision {
                                table_name: table_name.clone(),
                                field_name: field_name.clone(),
                                value: unique_id(&search[i], search_pack, schema),
                                value_two: unique_id(&other[found as usize], other_pack, schema),
                                first_pack_name: pack_name.clone(),
                                second_pack_name: Some(two_name.clone()),
                            };
                            collisions[one_slot].1.push(collision.clone());
                            collisions[two_slot].1.push(collision);
                        }
                    }
                }
            }
        }
    }
    OrderedMap(collisions)
}

// ---------------------------------------------------------------------------------------------------------------
// scriptListenerCollisions

type ListenerFiles = Vec<(String, Vec<ScriptListener>)>;

/// `packToScriptFilesWithListeners`: pack name -> file name -> listeners in match order.
#[derive(Default)]
pub struct ListenerRegistry {
    packs: HashMap<String, usize>,
    entries: Vec<(String, ListenerFiles)>,
    pub removed: HashSet<String>,
}

impl ListenerRegistry {
    pub fn add(&mut self, pack_name: &str, files: Vec<(String, Vec<ScriptListener>)>) {
        if files.is_empty() {
            return;
        }
        let slot = match self.packs.get(pack_name) {
            Some(&s) => s,
            None => {
                self.entries.push((pack_name.to_string(), Vec::new()));
                self.packs.insert(pack_name.to_string(), self.entries.len() - 1);
                self.entries.len() - 1
            }
        };
        for (file, listeners) in files {
            match self.entries[slot].1.iter_mut().find(|(f, _)| *f == file) {
                Some((_, existing)) => existing.extend(listeners),
                None => self.entries[slot].1.push((file, listeners)),
            }
        }
    }
}

/// Port of `processPackToScriptFilesWithListeners`, **including its quirks**: the lists are never sorted before the
/// binary search, `valueTwo` is the element at the loop index rather than the one found, and the `find` that should
/// de-duplicate compares objects by reference so it never matches.
pub fn process_listeners(registry: &ListenerRegistry) -> OrderedMap<Vec<ScriptListenerCollision>> {
    let names = sorted_pack_names(registry.entries.iter().map(|(n, _)| n.clone()));
    let slot_of: HashMap<&str, usize> = registry.packs.iter().map(|(n, &s)| (n.as_str(), s)).collect();
    let mut collisions: Vec<(String, Vec<ScriptListenerCollision>)> = Vec::new();
    let mut slot: HashMap<String, usize> = HashMap::new();
    let mut ensure = |name: &str, collisions: &mut Vec<(String, Vec<ScriptListenerCollision>)>| -> usize {
        *slot.entry(name.to_string()).or_insert_with(|| {
            collisions.push((name.to_string(), Vec::new()));
            collisions.len() - 1
        })
    };
    for (one, pack_name) in names.iter().enumerate() {
        let one_slot = ensure(pack_name, &mut collisions);
        for (file_name, listeners) in &registry.entries[slot_of[pack_name.as_str()]].1 {
            for i in 0..listeners.len().saturating_sub(1) {
                if listeners[i].value == listeners[i + 1].value {
                    collisions[one_slot].1.push(ScriptListenerCollision {
                        pack_file_name: file_name.clone(),
                        value: listeners[i].clone(),
                        value_two: listeners[i + 1].clone(),
                        first_pack_name: pack_name.clone(),
                        second_pack_name: None,
                        has_remove_listener: registry.removed.contains(&listeners[i].value),
                    });
                }
            }
            for two_name in names.iter().skip(one + 1) {
                let two_slot = ensure(two_name, &mut collisions);
                let Some(other_listeners) = registry.entries[slot_of[two_name.as_str()]]
                    .1
                    .iter()
                    .find(|(f, _)| f == file_name)
                    .map(|(_, l)| l)
                else {
                    continue;
                };
                let (search, other) = if listeners.len() < other_listeners.len() {
                    (listeners, other_listeners)
                } else {
                    (other_listeners, listeners)
                };
                for i in 0..search.len() {
                    if i + 1 < search.len() && search[i].value == search[i + 1].value {
                        continue;
                    }
                    let found = binary_search(other, |o| collation::compare(&o.value, &search[i].value));
                    if found > -1 {
                        let collision = ScriptListenerCollision {
                            pack_file_name: file_name.clone(),
                            value: search[i].clone(),
                            value_two: other[i].clone(),
                            first_pack_name: pack_name.clone(),
                            second_pack_name: Some(two_name.clone()),
                            has_remove_listener: registry.removed.contains(&search[i].value),
                        };
                        collisions[one_slot].1.push(collision.clone());
                        collisions[two_slot].1.push(collision);
                    }
                }
            }
        }
    }
    OrderedMap(collisions)
}
