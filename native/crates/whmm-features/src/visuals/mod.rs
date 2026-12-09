//! The Visuals tab's unit list (S3a): a port of the table and loc build of `getVisualsUnitsData`
//! (`src/ipcMainListeners.ts`, `src/visuals/cache.ts`), as pure functions over per-pack contributions.
//!
//! Priority, as in the TypeScript: the database half merges `[db.pack, ...mods in reverse load order]` low to high (so
//! the FIRST sorted mod wins), and the origin label belongs to the first of `[...mods in reverse order, db.pack]` that
//! defines the unit. File resolution (a different feature) is the opposite and is not part of this module.
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use whmm_core::collation;
use whmm_core::js::{is_js_whitespace, lower};

use crate::input::{Accessor, LocEntries, PackTables, TableSpec};

pub mod dependencies;
pub mod faction_mask;
pub mod files;
pub mod tw_anim_bin;
pub mod tw_anim_skeleton;
pub mod variant_mesh;

/// The tables the unit list reads, and the columns it needs from each.
pub const TABLES: &[TableSpec] = &[
    TableSpec { name: "land_units_tables", columns: &["key"] },
    TableSpec { name: "main_units_tables", columns: &["unit", "land_unit", "caste"] },
    TableSpec { name: "units_custom_battle_permissions_tables", columns: &["unit", "faction"] },
    TableSpec { name: "unit_variants_tables", columns: &["unit", "faction", "variant", "name", "unit_card"] },
    TableSpec { name: "factions_tables", columns: &["key", "subculture"] },
    TableSpec { name: "cultures_subcultures_tables", columns: &["subculture", "culture"] },
    TableSpec {
        name: "variants_tables",
        columns: &[
            "variant_name",
            "variant_filename",
            "tech_folder",
            "low_poly_filename",
            "mount_scale",
            "scale",
            "scale_variation",
            "super_low_poly_filename",
        ],
    },
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VariantDetails {
    pub tech_folder: String,
    pub variant_filename: String,
    pub low_poly_filename: String,
    pub mount_scale: String,
    pub scale: String,
    pub scale_variation: String,
    pub super_low_poly_filename: String,
}

/// One `unit_variants_tables` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnitVariantRow {
    pub unit: String,
    pub faction: String,
    pub variant: String,
    pub name: String,
    pub unit_card: String,
}

/// What one pack contributes (`VisualsTableContribution`). Lists keep file and row order; duplicates are resolved by
/// the merge.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TableContribution {
    /// `(variant name, details)`; `details.variant_filename` is the `variants` entry.
    pub variants: Vec<(String, VariantDetails)>,
    pub unit_variants: Vec<UnitVariantRow>,
    pub land_units: Vec<String>,
    /// `(land unit, caste)`.
    pub main_units: Vec<(String, String)>,
    /// `(main unit, land unit)`.
    pub main_unit_links: Vec<(String, String)>,
    /// `(main unit, faction)`.
    pub unit_permissions: Vec<(String, String)>,
    /// `(faction, subculture)`.
    pub factions: Vec<(String, String)>,
    /// `(subculture, culture)`.
    pub cultures_subcultures: Vec<(String, String)>,
}

/// `createVisualsTableContribution`: the exact field mapping, rows with an empty key skipped.
pub fn extract_contribution(tables: &PackTables) -> TableContribution {
    let mut out = TableContribution::default();
    for table in tables.files("variants_tables") {
        let a = Accessor::new(
            table,
            &[
                "variant_name",
                "variant_filename",
                "tech_folder",
                "low_poly_filename",
                "mount_scale",
                "scale",
                "scale_variation",
                "super_low_poly_filename",
            ],
        );
        for row in 0..table.row_count {
            let name = a.get(0, row);
            if name.is_empty() {
                continue;
            }
            out.variants.push((
                name.to_string(),
                VariantDetails {
                    tech_folder: a.get(2, row).to_string(),
                    variant_filename: a.get(1, row).to_string(),
                    low_poly_filename: a.get(3, row).to_string(),
                    mount_scale: a.get(4, row).to_string(),
                    scale: a.get(5, row).to_string(),
                    scale_variation: a.get(6, row).to_string(),
                    super_low_poly_filename: a.get(7, row).to_string(),
                },
            ));
        }
    }
    for table in tables.files("unit_variants_tables") {
        let a = Accessor::new(table, &["unit", "faction", "variant", "name", "unit_card"]);
        for row in 0..table.row_count {
            let unit = a.get(0, row);
            if unit.is_empty() {
                continue;
            }
            out.unit_variants.push(UnitVariantRow {
                unit: unit.to_string(),
                faction: a.get(1, row).to_string(),
                variant: a.get(2, row).to_string(),
                name: a.get(3, row).to_string(),
                unit_card: a.get(4, row).to_string(),
            });
        }
    }
    for table in tables.files("main_units_tables") {
        let a = Accessor::new(table, &["unit", "land_unit", "caste"]);
        for row in 0..table.row_count {
            let land_unit = a.get(1, row);
            if land_unit.is_empty() {
                continue;
            }
            let unit = a.get(0, row);
            if !unit.is_empty() {
                out.main_unit_links.push((unit.to_string(), land_unit.to_string()));
            }
            out.main_units.push((land_unit.to_string(), a.get(2, row).to_string()));
        }
    }
    for table in tables.files("units_custom_battle_permissions_tables") {
        let a = Accessor::new(table, &["unit", "faction"]);
        for row in 0..table.row_count {
            let (unit, faction) = (a.get(0, row), a.get(1, row));
            if !unit.is_empty() && !faction.is_empty() {
                out.unit_permissions.push((unit.to_string(), faction.to_string()));
            }
        }
    }
    for table in tables.files("factions_tables") {
        let a = Accessor::new(table, &["key", "subculture"]);
        for row in 0..table.row_count {
            let key = a.get(0, row);
            if !key.is_empty() {
                out.factions.push((key.to_string(), a.get(1, row).to_string()));
            }
        }
    }
    for table in tables.files("cultures_subcultures_tables") {
        let a = Accessor::new(table, &["subculture", "culture"]);
        for row in 0..table.row_count {
            let subculture = a.get(0, row);
            if !subculture.is_empty() {
                out.cultures_subcultures.push((subculture.to_string(), a.get(1, row).to_string()));
            }
        }
    }
    for table in tables.files("land_units_tables") {
        let a = Accessor::new(table, &["key"]);
        for row in 0..table.row_count {
            let key = a.get(0, row);
            if !key.is_empty() {
                out.land_units.push(key.to_string());
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Merge

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VariantRow {
    pub faction: String,
    pub variant_name: String,
    pub name: String,
    pub unit_card: String,
}

/// A string set that remembers insertion order (a JavaScript `Set`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct OrderedSet {
    items: Vec<String>,
    seen: HashSet<String>,
}

impl OrderedSet {
    pub fn insert(&mut self, value: &str) {
        if self.seen.insert(value.to_string()) {
            self.items.push(value.to_string());
        }
    }
    pub fn contains(&self, value: &str) -> bool {
        self.seen.contains(value)
    }
    pub fn iter(&self) -> impl Iterator<Item = &String> {
        self.items.iter()
    }
    pub fn len(&self) -> usize {
        self.items.len()
    }
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// `VisualsMergedTableData`.
#[derive(Debug, Default)]
pub struct Merged {
    pub variant_details_by_name: HashMap<String, VariantDetails>,
    pub unit_to_variant_rows: HashMap<String, Vec<VariantRow>>,
    pub land_unit_keys: OrderedSet,
    /// Index into the `origin_order` the merge was given.
    pub unit_key_to_origin: HashMap<String, usize>,
    pub unit_key_to_caste: HashMap<String, String>,
    pub main_unit_to_land_unit: HashMap<String, String>,
    /// Map insertion order of the first appearance of each unit; the set keeps insertion order too.
    pub permission_order: Vec<String>,
    pub unit_to_permission_factions: HashMap<String, OrderedSet>,
    pub faction_to_subculture: HashMap<String, String>,
    pub subculture_to_culture: HashMap<String, String>,
}

/// `mergeVisualsTableContributions`. `table_order` is low to high priority; `origin_order` highest to lowest (the first
/// pack that defines a unit owns it), and the merge reports the position in that list.
pub fn merge_table_contributions(table_order: &[&TableContribution], origin_order: &[&TableContribution]) -> Merged {
    let mut merged = Merged::default();
    for contribution in table_order {
        for (variant_name, details) in &contribution.variants {
            merged.variant_details_by_name.insert(variant_name.clone(), details.clone());
        }
        for row in &contribution.unit_variants {
            let rows = merged.unit_to_variant_rows.entry(row.unit.clone()).or_default();
            let next = VariantRow {
                faction: row.faction.clone(),
                variant_name: row.variant.clone(),
                name: row.name.clone(),
                unit_card: row.unit_card.clone(),
            };
            match rows.iter().position(|existing| existing.faction == row.faction) {
                Some(index) => rows[index] = next,
                None => rows.push(next),
            }
        }
        for (land_unit, caste) in &contribution.main_units {
            merged.unit_key_to_caste.insert(land_unit.clone(), caste.clone());
        }
        for (unit, land_unit) in &contribution.main_unit_links {
            merged.main_unit_to_land_unit.insert(unit.clone(), land_unit.clone());
        }
        for (unit, faction) in &contribution.unit_permissions {
            if !merged.unit_to_permission_factions.contains_key(unit) {
                merged.permission_order.push(unit.clone());
            }
            merged.unit_to_permission_factions.entry(unit.clone()).or_default().insert(faction);
        }
        for (faction, subculture) in &contribution.factions {
            merged.faction_to_subculture.insert(faction.clone(), subculture.clone());
        }
        for (subculture, culture) in &contribution.cultures_subcultures {
            merged.subculture_to_culture.insert(subculture.clone(), culture.clone());
        }
        for unit in &contribution.land_units {
            merged.land_unit_keys.insert(unit);
        }
    }
    for (position, contribution) in origin_order.iter().enumerate() {
        for unit in &contribution.land_units {
            merged.unit_key_to_origin.entry(unit.clone()).or_insert(position);
        }
    }
    merged
}

/// `mergeVisualsLocContributions`: later lists override earlier ones.
pub fn merge_loc_contributions<'a>(contributions: impl IntoIterator<Item = &'a LocEntries>) -> HashMap<String, String> {
    let mut merged = HashMap::new();
    for entries in contributions {
        for (key, value) in entries {
            merged.insert(key.clone(), value.clone());
        }
    }
    merged
}

// ---------------------------------------------------------------------------------------------------------------
// Loc resolution

/// `{{tr:KEY}}` replacement (`resolveTextReplacements`). `get` is the loc lookup (`undefined` is `None`).
pub fn resolve_text_replacements(text: Option<&str>, get: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let text = text.filter(|t| !t.is_empty())?;
    // No `{{tr:` (any ASCII case): the scan below copies every character.
    if !text.as_bytes().windows(5).any(|w| w.eq_ignore_ascii_case(b"{{tr:")) {
        return Some(text.to_string());
    }
    let is_terminator = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let matches_open = |at: usize| {
        chars.len() >= at + 5
            && chars[at] == '{'
            && chars[at + 1] == '{'
            && chars[at + 2].eq_ignore_ascii_case(&'t')
            && chars[at + 3].eq_ignore_ascii_case(&'r')
            && chars[at + 4] == ':'
    };
    'scan: while i < chars.len() {
        if matches_open(i) {
            let mut j = i + 5;
            while j < chars.len() {
                if chars[j] == '}' && j + 1 < chars.len() && chars[j + 1] == '}' {
                    let capture: String = chars[i + 5..j].iter().collect();
                    out.push_str(&replacement_for(&capture, get));
                    i = j + 2;
                    continue 'scan;
                }
                if is_terminator(chars[j]) {
                    break;
                }
                j += 1;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    Some(out)
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

fn replacement_for(capture: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let mut replacement =
        non_empty(get(&format!("ui_text_replacements_localised_text_{capture}"))).or_else(|| non_empty(get(capture)));
    if let Some(text) = replacement.as_deref().filter(|t| t.starts_with("{{tr:")) {
        // /^{{tr:(.*?)}}$/i : the whole text, no line terminator inside the capture
        let chars: Vec<char> = text.chars().collect();
        let nested = (chars.len() >= 7 && chars[chars.len() - 2] == '}' && chars[chars.len() - 1] == '}')
            .then(|| chars[5..chars.len() - 2].iter().collect::<String>())
            .filter(|inner| !inner.chars().any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')))
            .filter(|inner| !inner.is_empty());
        if let Some(key) = nested {
            replacement = non_empty(get(&format!("ui_text_replacements_localised_text_{key}")))
                .or_else(|| non_empty(get(&key)))
                .or(replacement);
        }
    }
    non_empty(replacement).unwrap_or_else(|| capture.to_string())
}

/// `getLocalizedName` (mods first, then the game) and `resolveVisualsLoc`, memoised per key.
pub struct LocResolver<'a> {
    mods: &'a HashMap<String, String>,
    vanilla: &'a dyn Fn(&str) -> Option<String>,
    cache: RefCell<HashMap<String, Option<String>>>,
}

impl<'a> LocResolver<'a> {
    pub fn new(mods: &'a HashMap<String, String>, vanilla: &'a dyn Fn(&str) -> Option<String>) -> Self {
        LocResolver { mods, vanilla, cache: RefCell::new(HashMap::new()) }
    }

    /// `modLocalizedNames.get(id) ?? vanillaLoc(id)`.
    pub fn localized(&self, key: &str) -> Option<String> {
        if let Some(hit) = self.cache.borrow().get(key) {
            return hit.clone();
        }
        let value = self.mods.get(key).cloned().or_else(|| (self.vanilla)(key));
        self.cache.borrow_mut().insert(key.to_string(), value.clone());
        value
    }

    /// `resolveVisualsLoc`: `resolveTextReplacements(localized) || localized`.
    pub fn resolve(&self, key: &str) -> Option<String> {
        let localized = self.localized(key);
        match resolve_text_replacements(localized.as_deref(), &|k| self.localized(k)) {
            Some(resolved) if !resolved.is_empty() => Some(resolved),
            _ => localized,
        }
    }

    /// `resolveVisualsLoc(key) || ""`.
    pub fn resolve_or_empty(&self, key: &str) -> String {
        self.resolve(key).unwrap_or_default()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Units

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct Culture {
    pub key: String,
    pub name: String,
}

/// One record of the unit list, in the key order of the TypeScript object (`undefined` fields are omitted).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualsUnit {
    pub unit_key: String,
    pub faction: String,
    pub localized_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_mesh_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_variant_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit_card: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant_details: Option<VariantDetails>,
    pub available_factions: Vec<String>,
    pub origin_pack_path: String,
    pub origin_label: String,
    pub culture_key: String,
    pub culture_name: String,
    pub cultures: Vec<Culture>,
    pub caste: String,
}

/// A mod in `sortByNameAndLoadOrder` order with its display label.
#[derive(Debug, Clone)]
pub struct ModInput {
    pub path: String,
    pub label: String,
}

/// What [`build_units`] merges.
pub struct UnitsInput<'a> {
    pub db_pack_path: &'a str,
    /// Sorted mods (`sortedEnabledMods`).
    pub mods: &'a [ModInput],
    pub db: &'a TableContribution,
    /// One per entry of `mods`.
    pub mod_tables: &'a [&'a TableContribution],
    /// One per entry of `mods`.
    pub mod_locs: &'a [&'a LocEntries],
    pub vanilla_loc: &'a dyn Fn(&str) -> Option<String>,
}

pub(crate) fn js_trim(text: &str) -> &str {
    let is_space = |c: char| u16::try_from(c as u32).is_ok_and(is_js_whitespace);
    text.trim_matches(is_space)
}

pub fn normalize_pack_file_path(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut previous_separator = false;
    for c in value.chars() {
        let c = if c == '/' { '\\' } else { c };
        if c == '\\' {
            if previous_separator {
                continue;
            }
            previous_separator = true;
        } else {
            previous_separator = false;
        }
        out.push(c);
    }
    js_trim(out.trim_start_matches('\\')).to_string()
}

/// `toVariantMeshDefinitionPath`.
pub fn to_variant_mesh_definition_path(value: &str) -> String {
    let mut path = normalize_pack_file_path(value);
    if path.is_empty() {
        return path;
    }
    if !lower(&path).ends_with(".variantmeshdefinition") {
        path.push_str(".variantmeshdefinition");
    }
    let lowered = lower(&path);
    if !lowered.starts_with("variantmeshes\\") {
        path = format!("variantmeshes\\variantmeshdefinitions\\{path}");
    } else if !lowered.starts_with("variantmeshes\\variantmeshdefinitions\\") {
        let base = path.rsplit('\\').next().filter(|b| !b.is_empty()).unwrap_or(&path).to_string();
        path = format!("variantmeshes\\variantmeshdefinitions\\{base}");
    }
    normalize_pack_file_path(&path)
}

fn some_non_empty(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// The unit list of `getVisualsUnitsData`, sorted.
pub fn build_units(input: &UnitsInput<'_>) -> Vec<VisualsUnit> {
    // dbPriorityMods = sortedEnabledMods reversed
    let reversed: Vec<usize> = (0..input.mods.len()).rev().collect();
    let table_order: Vec<&TableContribution> =
        std::iter::once(input.db).chain(reversed.iter().map(|&i| input.mod_tables[i])).collect();
    let origin_order: Vec<&TableContribution> =
        reversed.iter().map(|&i| input.mod_tables[i]).chain(std::iter::once(input.db)).collect();
    let merged = merge_table_contributions(&table_order, &origin_order);
    let mod_locs = merge_loc_contributions(reversed.iter().map(|&i| input.mod_locs[i]));
    let loc = LocResolver::new(&mod_locs, input.vanilla_loc);

    let mut land_unit_to_subcultures: HashMap<String, Vec<String>> = HashMap::new();
    let mut land_unit_to_factions: HashMap<String, OrderedSet> = HashMap::new();
    for unit in &merged.permission_order {
        let factions = &merged.unit_to_permission_factions[unit];
        let land_unit = match merged.main_unit_to_land_unit.get(unit).filter(|v| !v.is_empty()) {
            Some(land_unit) => land_unit.clone(),
            None if merged.land_unit_keys.contains(unit) => unit.clone(),
            None => continue,
        };
        let available = land_unit_to_factions.entry(land_unit.clone()).or_default();
        let mut subcultures = OrderedSet::default();
        for faction in factions.iter() {
            available.insert(faction);
            if let Some(subculture) = merged.faction_to_subculture.get(faction).filter(|s| !s.is_empty()) {
                subcultures.insert(subculture);
            }
        }
        if !subcultures.is_empty() {
            land_unit_to_subcultures.insert(land_unit, subcultures.iter().cloned().collect());
        }
    }
    let sorted_factions = |unit: &str| -> Vec<String> {
        let mut factions: Vec<String> = land_unit_to_factions.get(unit).map(|s| s.iter().cloned().collect()).unwrap_or_default();
        factions.sort_by(|a, b| collation::compare(a, b));
        factions
    };

    let culture_metadata = |unit: &str, faction: &str| -> (String, String, Vec<Culture>) {
        let variant_subculture = merged.faction_to_subculture.get(faction).cloned().unwrap_or_default();
        let subcultures: Vec<String> = if !variant_subculture.is_empty() {
            vec![variant_subculture]
        } else {
            land_unit_to_subcultures.get(unit).cloned().unwrap_or_default()
        };
        let cultures: Vec<Culture> = subcultures
            .iter()
            .map(|subculture| {
                let parent = merged.subculture_to_culture.get(subculture).cloned().unwrap_or_default();
                let key = if !subculture.is_empty() {
                    subculture.clone()
                } else if !parent.is_empty() {
                    parent.clone()
                } else {
                    "__unassigned".to_string()
                };
                let name = non_empty(loc.resolve(&format!("cultures_subcultures_name_{subculture}")))
                    .or_else(|| non_empty(loc.resolve(&format!("cultures_name_{parent}"))))
                    .or_else(|| some_non_empty(subculture))
                    .or_else(|| some_non_empty(&parent))
                    .unwrap_or_else(|| "Unassigned".to_string());
                Culture { key, name }
            })
            .collect();
        match cultures.first() {
            Some(first) => (first.key.clone(), first.name.clone(), cultures.clone()),
            None => {
                let unassigned = Culture { key: "__unassigned".to_string(), name: "Unassigned".to_string() };
                (unassigned.key.clone(), unassigned.name.clone(), vec![unassigned])
            }
        }
    };

    let mod_label = |path: &str| -> String {
        input
            .mods
            .iter()
            .find(|m| m.path == path)
            .map(|m| m.label.clone())
            .filter(|l| !l.is_empty())
            .unwrap_or_else(|| file_name(path))
    };

    let mut units: Vec<VisualsUnit> = Vec::new();
    for unit_key in merged.land_unit_keys.iter() {
        let localized_name = non_empty(loc.resolve(&format!("land_units_onscreen_name_{unit_key}"))).unwrap_or_else(|| unit_key.clone());
        // origin_order is [mods reversed..., db]; an unknown origin falls back to the db pack
        let origin_path: String = match merged.unit_key_to_origin.get(unit_key) {
            Some(&position) if position < reversed.len() => input.mods[reversed[position]].path.clone(),
            _ => input.db_pack_path.to_string(),
        };
        let origin_label = if origin_path == input.db_pack_path { "Vanilla".to_string() } else { mod_label(&origin_path) };
        let caste = merged.unit_key_to_caste.get(unit_key).cloned().unwrap_or_default();
        let available_factions = sorted_factions(unit_key);
        let rows = merged.unit_to_variant_rows.get(unit_key).filter(|rows| !rows.is_empty());
        let Some(rows) = rows else {
            let (culture_key, culture_name, cultures) = culture_metadata(unit_key, "");
            units.push(VisualsUnit {
                unit_key: unit_key.clone(),
                faction: String::new(),
                localized_name,
                variant_name: None,
                variant_mesh_path: None,
                unit_variant_name: None,
                unit_card: None,
                variant_details: None,
                available_factions,
                origin_pack_path: origin_path,
                origin_label,
                culture_key,
                culture_name,
                cultures,
                caste,
            });
            continue;
        };
        for row in rows {
            let details = (!row.variant_name.is_empty()).then(|| merged.variant_details_by_name.get(&row.variant_name)).flatten();
            let variant_mesh_path = details
                .map(|d| d.variant_filename.as_str())
                .filter(|filename| !js_trim(filename).is_empty())
                .map(to_variant_mesh_definition_path);
            let (culture_key, culture_name, cultures) = culture_metadata(unit_key, &row.faction);
            units.push(VisualsUnit {
                unit_key: unit_key.clone(),
                faction: row.faction.clone(),
                localized_name: localized_name.clone(),
                variant_name: some_non_empty(&row.variant_name),
                variant_mesh_path,
                unit_variant_name: some_non_empty(&row.name),
                unit_card: some_non_empty(&row.unit_card),
                variant_details: details.cloned(),
                available_factions: available_factions.clone(),
                origin_pack_path: origin_path.clone(),
                origin_label: origin_label.clone(),
                culture_key,
                culture_name,
                cultures,
                caste: caste.clone(),
            });
        }
    }
    units.sort_by(|a, b| {
        collation::compare(&a.localized_name, &b.localized_name)
            .then_with(|| collation::compare(&a.unit_key, &b.unit_key))
            .then_with(|| collation::compare(&a.faction, &b.faction))
    });
    units
}

/// `nodePath.basename` for Windows style paths.
fn file_name(path: &str) -> String {
    let trimmed = path.trim_end_matches(['\\', '/']);
    trimmed.rsplit(['\\', '/']).next().unwrap_or(trimmed).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn no_vanilla(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn text_replacements() {
        let mods = loc(&[
            ("ui_text_replacements_localised_text_a", "Alpha"),
            ("b", "Beta"),
            ("ui_text_replacements_localised_text_c", "{{tr:a}}"),
            ("e", ""),
        ]);
        let lookup = LocResolver::new(&mods, &no_vanilla);
        let get = |k: &str| lookup.localized(k);
        assert_eq!(resolve_text_replacements(Some("x {{tr:a}} y"), &get).as_deref(), Some("x Alpha y"));
        assert_eq!(resolve_text_replacements(Some("{{TR:b}}!"), &get).as_deref(), Some("Beta!"));
        // nested one level
        assert_eq!(resolve_text_replacements(Some("{{tr:c}}"), &get).as_deref(), Some("Alpha"));
        // missing falls back to the key text; an empty loc is falsy too
        assert_eq!(resolve_text_replacements(Some("{{tr:zz}}{{tr:e}}"), &get).as_deref(), Some("zze"));
        // a line terminator inside the capture breaks the match
        assert_eq!(resolve_text_replacements(Some("{{tr:a\n}}"), &get).as_deref(), Some("{{tr:a\n}}"));
        // lazy: the first closing braces end it
        assert_eq!(resolve_text_replacements(Some("{{tr:a}}}}"), &get).as_deref(), Some("Alpha}}"));
        assert_eq!(resolve_text_replacements(Some(""), &get), None);
        assert_eq!(resolve_text_replacements(None, &get), None);
    }

    #[test]
    fn loc_precedence_and_empty_values() {
        let mods = loc(&[("k", "mod")]);
        let vanilla = |k: &str| match k {
            "k" => Some("vanilla".to_string()),
            "v" => Some("only vanilla".to_string()),
            "empty" => Some(String::new()),
            _ => None,
        };
        let resolver = LocResolver::new(&mods, &vanilla);
        assert_eq!(resolver.resolve("k").as_deref(), Some("mod"));
        assert_eq!(resolver.resolve("v").as_deref(), Some("only vanilla"));
        assert_eq!(resolver.resolve("empty").as_deref(), Some(""));
        assert_eq!(resolver.resolve("none"), None);
    }

    #[test]
    fn variant_mesh_paths() {
        assert_eq!(to_variant_mesh_definition_path("a/b"), "variantmeshes\\variantmeshdefinitions\\a\\b.variantmeshdefinition");
        assert_eq!(
            to_variant_mesh_definition_path("variantmeshes\\variantmeshdefinitions\\x.variantmeshdefinition"),
            "variantmeshes\\variantmeshdefinitions\\x.variantmeshdefinition"
        );
        assert_eq!(
            to_variant_mesh_definition_path("\\\\variantmeshes\\other\\y"),
            "variantmeshes\\variantmeshdefinitions\\y.variantmeshdefinition"
        );
        assert_eq!(to_variant_mesh_definition_path("  "), "");
    }

    fn contribution(units: &[&str]) -> TableContribution {
        TableContribution { land_units: units.iter().map(|u| u.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn merge_rules() {
        let variant = |name: &str, file: &str| {
            (
                name.to_string(),
                VariantDetails {
                    tech_folder: String::new(),
                    variant_filename: file.to_string(),
                    low_poly_filename: String::new(),
                    mount_scale: String::new(),
                    scale: String::new(),
                    scale_variation: String::new(),
                    super_low_poly_filename: String::new(),
                },
            )
        };
        let row = |unit: &str, faction: &str, variant: &str| UnitVariantRow {
            unit: unit.into(),
            faction: faction.into(),
            variant: variant.into(),
            name: String::new(),
            unit_card: String::new(),
        };
        let mut low = contribution(&["a", "b"]);
        low.variants = vec![variant("v1", "low")];
        low.unit_variants = vec![row("a", "f1", "x1"), row("a", "f2", "x2")];
        low.unit_permissions = vec![("a".into(), "f1".into())];
        low.main_units = vec![("a".into(), "low_caste".into())];
        let mut high = contribution(&["c", "a"]);
        high.variants = vec![variant("v1", "high")];
        // same faction replaces in place, another one appends
        high.unit_variants = vec![row("a", "f1", "y1"), row("a", "f3", "y3")];
        high.unit_permissions = vec![("a".into(), "f9".into())];
        high.main_units = vec![("a".into(), "high_caste".into())];
        let merged = merge_table_contributions(&[&low, &high], &[&high, &low]);
        assert_eq!(merged.variant_details_by_name["v1"].variant_filename, "high");
        let rows: Vec<_> = merged.unit_to_variant_rows["a"].iter().map(|r| (r.faction.as_str(), r.variant_name.as_str())).collect();
        assert_eq!(rows, vec![("f1", "y1"), ("f2", "x2"), ("f3", "y3")]);
        assert_eq!(merged.unit_to_permission_factions["a"].iter().cloned().collect::<Vec<_>>(), vec!["f1", "f9"]);
        assert_eq!(merged.unit_key_to_caste["a"], "high_caste");
        assert_eq!(merged.land_unit_keys.iter().cloned().collect::<Vec<_>>(), vec!["a", "b", "c"]);
        // origin: first of the origin order that defines the unit
        assert_eq!(merged.unit_key_to_origin["a"], 0);
        assert_eq!(merged.unit_key_to_origin["b"], 1);
    }

    /// The case of the retired `test/visualsCache.node.test.ts` ("preserves table, origin, and localization override
    /// priority"), on the Rust merge.
    #[test]
    fn table_origin_and_loc_priority() {
        let details = |file: &str| VariantDetails {
            tech_folder: String::new(),
            variant_filename: file.to_string(),
            low_poly_filename: String::new(),
            mount_scale: String::new(),
            scale: String::new(),
            scale_variation: String::new(),
            super_low_poly_filename: String::new(),
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        let unit_row = |unit: &str, faction: &str, variant: &str| UnitVariantRow {
            unit: unit.into(),
            faction: faction.into(),
            variant: variant.into(),
            name: String::new(),
            unit_card: String::new(),
        };
        let vanilla = TableContribution {
            variants: vec![("shared_variant".into(), details("vanilla.variantmeshdefinition"))],
            unit_variants: vec![unit_row("shared_unit", "faction", "shared_variant")],
            land_units: vec!["shared_unit".into(), "vanilla_only".into()],
            main_units: vec![pair("shared_unit", "melee_infantry")],
            main_unit_links: vec![pair("shared_main", "shared_unit")],
            unit_permissions: vec![pair("shared_main", "faction")],
            factions: vec![pair("faction", "emp_subculture")],
            cultures_subcultures: vec![pair("emp_subculture", "human")],
        };
        let modded = TableContribution {
            variants: vec![("shared_variant".into(), details("mod.variantmeshdefinition"))],
            unit_variants: vec![unit_row("shared_unit", "faction", "shared_variant")],
            land_units: vec!["shared_unit".into(), "mod_only".into()],
            main_units: vec![pair("shared_unit", "lord")],
            main_unit_links: vec![pair("shared_main", "shared_unit")],
            unit_permissions: vec![pair("shared_main", "mod_faction")],
            factions: vec![pair("faction", "chaos_subculture"), pair("mod_faction", "chaos_subculture")],
            cultures_subcultures: vec![pair("chaos_subculture", "chaos")],
        };
        let merged = merge_table_contributions(&[&vanilla, &modded], &[&modded, &vanilla]);
        assert_eq!(merged.variant_details_by_name["shared_variant"].variant_filename, "mod.variantmeshdefinition");
        assert_eq!(merged.unit_key_to_origin["shared_unit"], 0);
        assert_eq!(merged.unit_key_to_origin["vanilla_only"], 1);
        assert_eq!(merged.land_unit_keys.iter().cloned().collect::<Vec<_>>(), vec!["shared_unit", "vanilla_only", "mod_only"]);
        assert_eq!(merged.unit_key_to_caste["shared_unit"], "lord");
        assert_eq!(merged.main_unit_to_land_unit["shared_main"], "shared_unit");
        assert_eq!(merged.unit_to_permission_factions["shared_main"].iter().cloned().collect::<Vec<_>>(), vec!["faction", "mod_faction"]);
        assert_eq!(merged.faction_to_subculture["faction"], "chaos_subculture");
        assert_eq!(merged.subculture_to_culture["chaos_subculture"], "chaos");
        let first: LocEntries = vec![("land_units_onscreen_name_shared_unit".into(), "Vanilla Name".into())];
        let second: LocEntries = vec![("land_units_onscreen_name_shared_unit".into(), "Mod Name".into())];
        assert_eq!(merge_loc_contributions([&first, &second])["land_units_onscreen_name_shared_unit"], "Mod Name");
    }

    #[test]
    fn build_orders_mods_and_labels_origin() {
        let db = contribution(&["unit_a"]);
        let mod_first = contribution(&["unit_a", "unit_b"]);
        let mod_second = contribution(&["unit_b"]);
        let mods = vec![
            ModInput { path: "m1.pack".into(), label: "First".into() },
            ModInput { path: "m2.pack".into(), label: "Second".into() },
        ];
        let empty = LocEntries::new();
        let locs: Vec<&LocEntries> = vec![&empty, &empty];
        let tables: Vec<&TableContribution> = vec![&mod_first, &mod_second];
        let vanilla = |k: &str| (k == "land_units_onscreen_name_unit_a").then(|| "A Name".to_string());
        let units = build_units(&UnitsInput {
            db_pack_path: "db.pack",
            mods: &mods,
            db: &db,
            mod_tables: &tables,
            mod_locs: &locs,
            vanilla_loc: &vanilla,
        });
        assert_eq!(units.len(), 2);
        assert_eq!(units[0].localized_name, "A Name");
        // origin: the first of [...mods in reverse order, db] defining the unit owns it (the last sorted mod first),
        // while the tables prefer the first sorted mod; both are kept as in the TypeScript
        assert_eq!(units[0].origin_label, "First");
        assert_eq!(units[1].localized_name, "unit_b");
        assert_eq!(units[1].origin_label, "Second");
        assert_eq!(units[1].culture_key, "__unassigned");
    }
}
