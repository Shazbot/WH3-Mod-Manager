//! `buildAncillariesData`, the merge of the sources (`mergeAncillariesSources`) and the loc helpers it uses. Sorts that
//! use `localeCompare` use the compat collation (`whmm_core::collation`); `.sort()` without a comparator is the UTF-16
//! order.
use super::extract::*;
use super::{js_trim, Num};
use crate::effects::{format_effect_localization, get_raw_effect_localization, js_number, strip_loc_img_tags};
use crate::skills::{js_round, JsObject};
use crate::unit_viewer::extract::{Chunk, Row};
use crate::visuals::resolve_text_replacements;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use whmm_core::collation;
use whmm_core::js::{cmp_utf16, number_to_string};

pub type GetLoc<'a> = &'a dyn Fn(&str) -> Option<String>;

// ---------------------------------------------------------------------------------------------------------------
// Merge

/// The merged sources: vanilla rows then each mod's (the order the caller lists them, the last row of a key wins), the
/// captured texts (a later source replaces an earlier one, an empty mod text included) and the pack that last defined
/// each ancillary (`originPackPathByAncillary`).
#[derive(Debug, Clone, Default)]
pub struct Merged {
    pub tables: Vec<Vec<Chunk>>,
    pub localizations: HashMap<String, String>,
    pub origins: HashMap<String, String>,
}

pub fn merge(vanilla: Source, mods: Vec<Source>) -> Merged {
    let mut tables = vanilla.tables;
    let mut localizations: HashMap<String, String> = vanilla.localizations.into_iter().collect();
    let mut origins: HashMap<String, String> = HashMap::new();
    for source in mods {
        for (index, chunks) in source.tables.into_iter().enumerate() {
            if index == T_ANCILLARIES {
                for chunk in &chunks {
                    let Some(path) = &chunk.origin else { continue };
                    for row in 0..chunk.rows {
                        let key = Row { chunk, row }.s("key");
                        let key = js_trim(key);
                        if !key.is_empty() {
                            origins.insert(key.to_string(), path.clone());
                        }
                    }
                }
            }
            tables[index].extend(chunks);
        }
        localizations.extend(source.localizations);
    }
    Merged { tables, localizations, origins }
}

// ---------------------------------------------------------------------------------------------------------------
// Output

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryCategoryRow {
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_name: Option<String>,
    pub sort_order: Num,
    pub localized_name: String,
    /// Set by the catalog to a `whmm://icon/...` URL when the icon was loaded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillarySubcategoryRow {
    pub key: String,
    pub localized_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryColor {
    pub r: Num,
    pub g: Num,
    pub b: Num,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryUniquenessGrouping {
    pub group_key: String,
    pub localized_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub uniqueness_min: Num,
    pub uniqueness_max: Num,
    pub color: AncillaryColor,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_state: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillaryEffectRow {
    pub ancillary: String,
    pub effect_key: String,
    pub scope: String,
    pub value: Num,
    pub localized_key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    pub is_positive_value_good: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_pending: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pending_row_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillarySummary {
    pub key: String,
    pub localized_name: String,
    pub category: String,
    pub subcategory: String,
    #[serde(rename = "type")]
    pub type_: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_pack_path: Option<String>,
    pub uniqueness_score: Num,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uniqueness_grouping: Option<AncillaryUniquenessGrouping>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesEffectOption {
    pub key: String,
    pub localized_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// The `effects_tables.icon` file name, before the folder prefix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub used_by_ancillaries: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preferred_scope: Option<String>,
}

/// `BuiltAncillariesData` (minus `effectMeta`, which only served the retired renderer-side rebuild).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesData {
    pub categories: Vec<AncillaryCategoryRow>,
    pub subcategories: Vec<AncillarySubcategoryRow>,
    pub uniqueness_groupings: Vec<AncillaryUniquenessGrouping>,
    pub ancillaries: Vec<AncillarySummary>,
    pub row_values_by_key: HashMap<String, JsObject<String>>,
    pub info_keys: Vec<String>,
    pub effects_by_ancillary: HashMap<String, Vec<AncillaryEffectRow>>,
    pub type_icons: JsObject<String>,
    pub type_keys: Vec<String>,
    pub effects: Vec<AncillariesEffectOption>,
    pub effect_scopes: Vec<String>,
}

// ---------------------------------------------------------------------------------------------------------------
// Helpers

pub fn ancillary_name_loc_key(key: &str) -> String {
    format!("ancillaries_onscreen_name_{key}")
}
pub fn ancillary_explanation_loc_key(key: &str) -> String {
    format!("ancillaries_explanation_text_{key}")
}
pub fn ancillary_colour_text_loc_key(key: &str) -> String {
    format!("ancillaries_colour_text_{key}")
}

/// `categoryIconPath`: `icon_name` is a bare name under `ui\skins\default\`.
pub fn category_icon_path(icon_name: &str) -> String {
    format!("ui\\skins\\default\\{icon_name}.png")
}

/// `effectIconPath`.
pub fn effect_icon_path(icon: &str) -> String {
    format!("ui\\campaign ui\\effect_bundles\\{icon}")
}

/// `normalizeIconPath`: forward slashes become backslashes.
pub fn normalize_type_icon(ui_icon: &str) -> String {
    ui_icon.replace('/', "\\")
}

fn str_<'a>(row: &Row<'a>, column: &str) -> &'a str {
    js_trim(row.s(column))
}

/// `num(row, column)`: `Number(cell)` when finite, else 0.
fn num(row: &Row<'_>, column: &str) -> f64 {
    match row.get(column).and_then(js_number) {
        Some(v) if v.is_finite() => v,
        _ => 0.0,
    }
}

fn boolean(row: &Row<'_>, column: &str, fallback: bool) -> bool {
    let value = str_(row, column).to_lowercase();
    if value.is_empty() {
        return fallback;
    }
    value == "true" || value == "1"
}

fn optional(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// `a - b || next`: the first non-zero, non-NaN difference decides.
fn diff(a: f64, b: f64) -> Ordering {
    let d = a - b;
    if d > 0.0 {
        Ordering::Greater
    } else if d < 0.0 {
        Ordering::Less
    } else {
        Ordering::Equal
    }
}

/// `resolveAncillaryText`: the text with `{{tr:..}}` resolved, or the raw text when that is empty.
pub fn resolve_ancillary_text(get: GetLoc<'_>, key: &str) -> Option<String> {
    let localized = get(key);
    match resolve_text_replacements(localized.as_deref(), get) {
        Some(resolved) if !resolved.is_empty() => Some(resolved),
        _ => localized,
    }
}

fn localize(get: GetLoc<'_>, key: &str) -> Option<String> {
    let text = resolve_ancillary_text(get, key).filter(|t| !t.is_empty())?;
    let stripped = strip_loc_img_tags(&text);
    (!stripped.is_empty()).then_some(stripped)
}

/// The text of a row's own cells as a record (column order).
pub fn row_record(row: &Row<'_>) -> JsObject<String> {
    JsObject(row.chunk.cols.iter().zip(&row.chunk.data).map(|(c, d)| (c.clone(), d[row.row].clone())).collect())
}

/// The table files per table (references), in merge order.
pub type Tables<'a> = Vec<Vec<&'a Chunk>>;

pub fn tables_of(chunks: &[Vec<Chunk>]) -> Tables<'_> {
    chunks.iter().map(|t| t.iter().collect()).collect()
}

/// `dedupeRowsByKey`: the first position of a key, the last row.
pub fn rows_of<'a>(tables: &Tables<'a>, table: usize) -> Vec<Row<'a>> {
    let keys = KEY_COLUMNS[table];
    let mut position: HashMap<String, usize> = HashMap::new();
    let mut out: Vec<Row<'a>> = Vec::new();
    for chunk in &tables[table] {
        for r in 0..chunk.rows {
            let row = Row { chunk: *chunk, row: r };
            let key = keys.iter().map(|c| row.s(c)).collect::<Vec<_>>().join("|");
            match position.get(&key) {
                Some(&i) => out[i] = row,
                None => {
                    position.insert(key, out.len());
                    out.push(row);
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------
// Build

pub fn build_data(tables: &Tables<'_>, get: GetLoc<'_>, origins: &HashMap<String, String>) -> AncillariesData {
    // --- categories and subcategories
    let mut categories: Vec<AncillaryCategoryRow> = Vec::new();
    for row in rows_of(tables, T_CATEGORIES) {
        let key = str_(&row, "category");
        if key.is_empty() {
            continue;
        }
        categories.push(AncillaryCategoryRow {
            key: key.to_string(),
            icon_name: optional(str_(&row, "icon_name")),
            sort_order: Num(num(&row, "sort_order")),
            localized_name: localize(get, &format!("ancillaries_categories_onscreen_name_{key}")).unwrap_or_else(|| key.to_string()),
            icon_url: None,
        });
    }
    categories.sort_by(|a, b| diff(a.sort_order.0, b.sort_order.0).then_with(|| collation::compare(&a.localized_name, &b.localized_name)));
    let category_order: HashMap<&str, usize> = categories.iter().enumerate().map(|(i, c)| (c.key.as_str(), i)).collect();

    let mut subcategories: Vec<AncillarySubcategoryRow> = Vec::new();
    for row in rows_of(tables, T_SUBCATEGORIES) {
        let key = str_(&row, "subcategory");
        if key.is_empty() {
            continue;
        }
        subcategories.push(AncillarySubcategoryRow {
            key: key.to_string(),
            localized_name: localize(get, &format!("ancillaries_subcategories_onscreen_name_{key}")).unwrap_or_else(|| key.to_string()),
        });
    }
    subcategories.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    // --- uniqueness groupings
    let mut groupings: Vec<AncillaryUniquenessGrouping> = Vec::new();
    for row in rows_of(tables, T_GROUPINGS) {
        let group_key = str_(&row, "group_key");
        if group_key.is_empty() {
            continue;
        }
        let clamp = |column: &str| Num(js_round(num(&row, column)).clamp(0.0, 255.0));
        groupings.push(AncillaryUniquenessGrouping {
            group_key: group_key.to_string(),
            localized_name: localize(get, &format!("ancillary_uniqueness_groupings_onscreen_name_{group_key}"))
                .unwrap_or_else(|| group_key.to_string()),
            description: localize(get, &format!("ancillary_uniqueness_groupings_description_{group_key}")),
            uniqueness_min: Num(num(&row, "uniqueness_min")),
            uniqueness_max: Num(num(&row, "uniqueness_max")),
            color: AncillaryColor { r: clamp("col_r"), g: clamp("col_g"), b: clamp("col_b") },
            ui_state: optional(str_(&row, "ui_state")),
        });
    }
    groupings.sort_by(|a, b| {
        diff(a.uniqueness_min.0, b.uniqueness_min.0)
            .then_with(|| diff(a.uniqueness_max.0, b.uniqueness_max.0))
            .then_with(|| collation::compare(&a.localized_name, &b.localized_name))
    });
    let grouping_for = |score: f64| groupings.iter().find(|g| score >= g.uniqueness_min.0 && score <= g.uniqueness_max.0).cloned();

    // --- types
    let mut type_icons = JsObject::<String>(Vec::new());
    let mut type_icon_of: HashMap<String, String> = HashMap::new();
    let mut type_keys: Vec<String> = Vec::new();
    for row in rows_of(tables, T_TYPES) {
        let type_ = str_(&row, "type");
        if type_.is_empty() {
            continue;
        }
        type_keys.push(type_.to_string());
        let ui_icon = str_(&row, "ui_icon");
        if !ui_icon.is_empty() {
            let icon = normalize_type_icon(ui_icon);
            match type_icons.0.iter_mut().find(|(k, _)| k == type_) {
                Some(entry) => entry.1 = icon.clone(),
                None => type_icons.0.push((type_.to_string(), icon.clone())),
            }
            type_icon_of.insert(type_.to_string(), icon);
        }
    }
    type_keys.sort_by(|a, b| cmp_utf16(a, b));

    // --- effects
    let mut effect_icons: HashMap<String, Option<String>> = HashMap::new();
    let mut effect_positive: HashMap<String, bool> = HashMap::new();
    for row in rows_of(tables, T_EFFECTS) {
        let effect = str_(&row, "effect");
        if effect.is_empty() {
            continue;
        }
        effect_icons.insert(effect.to_string(), optional(str_(&row, "icon")));
        effect_positive.insert(effect.to_string(), boolean(&row, "is_positive_value_good", true));
    }
    let icon_of = |effect: &str| effect_icons.get(effect).cloned().flatten();
    let positive_of = |effect: &str| effect_positive.get(effect).copied().unwrap_or(true);

    // Only effects some ancillary uses carry a description (`effectMeta`).
    let mut effect_description: HashMap<String, Option<String>> = HashMap::new();
    let mut scope_counts: HashMap<String, Vec<(String, u32)>> = HashMap::new();
    let mut effects_by_ancillary: HashMap<String, Vec<AncillaryEffectRow>> = HashMap::new();
    let mut effect_scopes: HashSet<String> = HashSet::new();
    for row in rows_of(tables, T_TO_EFFECTS) {
        let ancillary = str_(&row, "ancillary");
        let effect_key = str_(&row, "effect");
        if ancillary.is_empty() || effect_key.is_empty() {
            continue;
        }
        if !effect_description.contains_key(effect_key) {
            let description = get_raw_effect_localization(effect_key, get, false);
            effect_description.insert(effect_key.to_string(), (description != effect_key).then_some(description));
        }
        let scope = str_(&row, "effect_scope");
        if !scope.is_empty() {
            let counts = scope_counts.entry(effect_key.to_string()).or_default();
            match counts.iter_mut().find(|(s, _)| s == scope) {
                Some(entry) => entry.1 += 1,
                None => counts.push((scope.to_string(), 1)),
            }
        }
        let value = num(&row, "value");
        effects_by_ancillary.entry(ancillary.to_string()).or_default().push(AncillaryEffectRow {
            ancillary: ancillary.to_string(),
            effect_key: effect_key.to_string(),
            scope: scope.to_string(),
            value: Num(value),
            localized_key: format_effect_localization(effect_key, Some(&number_to_string(value)), get, false),
            icon: icon_of(effect_key),
            icon_url: None,
            is_positive_value_good: positive_of(effect_key),
            is_pending: None,
            pending_row_id: None,
        });
    }
    for rows in effects_by_ancillary.values_mut() {
        rows.sort_by(|a, b| collation::compare(&a.localized_key, &b.localized_key));
    }
    // The scopes the ancillary rows use (all of them, a row with an unnamed effect included).
    for row in rows_of(tables, T_TO_EFFECTS) {
        let scope = str_(&row, "effect_scope");
        if !scope.is_empty() {
            effect_scopes.insert(scope.to_string());
        }
    }
    let mut effect_scopes: Vec<String> = effect_scopes.into_iter().collect();
    effect_scopes.sort_by(|a, b| cmp_utf16(a, b));

    // Every effect in the game, flagged with whether an ancillary uses it.
    let mut effects: Vec<AncillariesEffectOption> = Vec::new();
    for row in rows_of(tables, T_EFFECTS) {
        let key = str_(&row, "effect");
        if key.is_empty() {
            continue;
        }
        let used_description = effect_description.get(key);
        let localized_name = match used_description.cloned().flatten().filter(|d| !d.is_empty()) {
            Some(description) => description,
            None => get_raw_effect_localization(key, get, false),
        };
        let preferred_scope = scope_counts.get(key).and_then(|counts| {
            counts
                .iter()
                .min_by(|a, b| b.1.cmp(&a.1).then_with(|| collation::compare(&a.0, &b.0)))
                .map(|(scope, _)| scope.clone())
        });
        effects.push(AncillariesEffectOption {
            key: key.to_string(),
            localized_name,
            icon_url: None,
            icon: icon_of(key),
            used_by_ancillaries: used_description.is_some(),
            preferred_scope,
        });
    }
    effects.sort_by(|a, b| collation::compare(&a.localized_name, &b.localized_name));

    // --- ancillaries
    let mut ancillaries: Vec<AncillarySummary> = Vec::new();
    let mut row_values_by_key: HashMap<String, JsObject<String>> = HashMap::new();
    for row in rows_of(tables, T_ANCILLARIES) {
        let key = str_(&row, "key");
        if key.is_empty() {
            continue;
        }
        row_values_by_key.insert(key.to_string(), row_record(&row));
        let type_ = str_(&row, "type");
        let score = num(&row, "uniqueness_score");
        ancillaries.push(AncillarySummary {
            key: key.to_string(),
            localized_name: localize(get, &ancillary_name_loc_key(key)).unwrap_or_else(|| key.to_string()),
            category: str_(&row, "category").to_string(),
            subcategory: str_(&row, "subcategory").to_string(),
            type_: type_.to_string(),
            icon_path: type_icon_of.get(type_).cloned(),
            icon_url: None,
            origin_pack_path: origins.get(key).cloned(),
            uniqueness_score: Num(score),
            uniqueness_grouping: grouping_for(score),
        });
    }
    ancillaries.sort_by(|a, b| {
        let order = |c: &str| category_order.get(c).copied().unwrap_or(usize::MAX);
        order(&a.category)
            .cmp(&order(&b.category))
            .then_with(|| collation::compare(&a.subcategory, &b.subcategory))
            .then_with(|| collation::compare(&a.localized_name, &b.localized_name))
    });

    let info_keys: Vec<String> =
        rows_of(tables, T_INFO).iter().map(|row| str_(row, "ancillary").to_string()).filter(|k| !k.is_empty()).collect();

    AncillariesData {
        categories,
        subcategories,
        uniqueness_groupings: groupings,
        ancillaries,
        row_values_by_key,
        info_keys,
        effects_by_ancillary,
        type_icons,
        type_keys,
        effects,
        effect_scopes,
    }
}
