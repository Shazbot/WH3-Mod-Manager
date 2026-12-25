//! Pending rows (`edits.ts`, `validate.ts` and the pending handling of `ipcMainListeners.ts`): the rows the user added
//! or edited are folded into a derived copy of the data (the cached model is never touched), loc rows override texts,
//! effect rows are marked, and the rows are checked against the base data.
use super::assemble::*;
use super::extract::*;
use super::js_trim;
use crate::skills::JsObject;
use crate::unit_viewer::extract::Chunk;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The pseudo-table loc rows ride in.
pub const LOC_TABLE: &str = "__loc__";

/// One pending row (`AncillariesNewRow`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesPendingRow {
    pub id: String,
    /// Column to value, in the order of the JSON read. From the renderer that is sorted by column: Tauri reads the invoke
    /// body into a `serde_json::Value`. Nothing depends on the order.
    pub values: JsObject<String>,
    /// `newAncillary`, `editAncillary`, ...; only `editAncillary` matters (no "overrides existing" issue).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// The pending rows by table (`newRowsByTable`). Rows keep their order; tables are in the order of the JSON read, which
/// from the renderer is sorted (see `values`).
pub type AncillariesPendingRows = JsObject<Vec<AncillariesPendingRow>>;

impl AncillariesPendingRow {
    fn value(&self, column: &str) -> &str {
        self.values.0.iter().rev().find(|(c, _)| c == column).map_or("", |(_, v)| v.as_str())
    }
}

fn rows_in<'a>(pending: &'a AncillariesPendingRows, table: &str) -> &'a [AncillariesPendingRow] {
    pending.0.iter().find(|(t, _)| t == table).map_or(&[], |(_, rows)| rows.as_slice())
}

/// The base data with the pending rows folded in (`applyPendingAncillariesRows`), or `None` when there are none (the
/// base data applies as it is). Rows are appended after the base rows, so `dedupe` keeps them; loc rows override the
/// captured texts even with an empty text.
pub fn apply_pending(
    tables: &Tables<'_>,
    localizations: &HashMap<String, String>,
    origins: &HashMap<String, String>,
    pending: &AncillariesPendingRows,
) -> Option<AncillariesData> {
    if pending.0.is_empty() {
        return None;
    }
    let mut pending_loc: HashMap<String, String> = HashMap::new();
    for row in rows_in(pending, LOC_TABLE) {
        let key = js_trim(row.value("key"));
        if !key.is_empty() {
            pending_loc.insert(key.to_string(), row.value("text").to_string());
        }
    }
    // One single row chunk per pending row: rows carry only the fields they were given.
    let mut chunks: Vec<(usize, Chunk)> = Vec::new();
    for (table, rows) in &pending.0 {
        if table == LOC_TABLE {
            continue;
        }
        let Some(index) = table_index(table) else { continue };
        for row in rows {
            chunks.push((
                index,
                Chunk {
                    cols: row.values.0.iter().map(|(c, _)| c.clone()).collect(),
                    data: row.values.0.iter().map(|(_, v)| vec![v.clone()]).collect(),
                    rows: 1,
                    origin: None,
                },
            ));
        }
    }
    let mut all: Tables<'_> = tables.clone();
    for (index, chunk) in &chunks {
        all[*index].push(chunk);
    }
    let get = |key: &str| match pending_loc.get(key) {
        Some(text) => Some(text.clone()),
        None => localizations.get(key).cloned(),
    };
    Some(build_data(&all, &get, origins))
}

/// `markPendingEffects`: an effect row whose `ancillary|effect` pair a pending effect row names is a pending one (the
/// last such pending row of the pair gives the id).
pub fn mark_pending_effects(effects: &[AncillaryEffectRow], pending: Option<&AncillariesPendingRows>) -> Vec<AncillaryEffectRow> {
    let Some(pending) = pending else { return effects.to_vec() };
    let mut by_pair: HashMap<String, &str> = HashMap::new();
    for row in rows_in(pending, "ancillary_to_effects_tables") {
        by_pair.insert(format!("{}|{}", row.value("ancillary"), row.value("effect")), row.id.as_str());
    }
    effects
        .iter()
        .map(|effect| match by_pair.get(&format!("{}|{}", effect.ancillary, effect.effect_key)) {
            Some(id) => AncillaryEffectRow { is_pending: Some(true), pending_row_id: Some((*id).to_string()), ..effect.clone() },
            None => effect.clone(),
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Validation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum AncillariesRowIssueKind {
    MissingKey,
    DuplicateKey,
    OverridesExisting,
    DanglingReference,
    MissingInfoRow,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AncillariesRowIssue {
    pub row_id: String,
    pub table: String,
    pub column: String,
    pub kind: AncillariesRowIssueKind,
    pub message: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Universe {
    Ancillary,
    Category,
    Subcategory,
    Type,
    Effect,
    UniquenessGrouping,
}

impl Universe {
    fn name(self) -> &'static str {
        match self {
            Universe::Ancillary => "ancillary",
            Universe::Category => "category",
            Universe::Subcategory => "subcategory",
            Universe::Type => "type",
            Universe::Effect => "effect",
            Universe::UniquenessGrouping => "uniquenessGrouping",
        }
    }
}

fn reference_columns(table: &str) -> &'static [(&'static str, Universe)] {
    match table {
        "ancillaries_tables" => {
            &[("category", Universe::Category), ("subcategory", Universe::Subcategory), ("type", Universe::Type)]
        }
        "ancillary_to_effects_tables" => &[("ancillary", Universe::Ancillary), ("effect", Universe::Effect)],
        _ => &[],
    }
}

fn identity_universe(table: &str) -> Option<Universe> {
    match table {
        "ancillaries_tables" => Some(Universe::Ancillary),
        "ancillary_uniqueness_groupings_tables" => Some(Universe::UniquenessGrouping),
        "ancillaries_categories_tables" => Some(Universe::Category),
        "ancillaries_subcategories_tables" => Some(Universe::Subcategory),
        "ancillary_types_tables" => Some(Universe::Type),
        _ => None,
    }
}

/// `validateNewRows`, against the base data (every pending row exists in the derived data by construction).
pub fn validate_rows(base: &AncillariesData, pending: &AncillariesPendingRows) -> Vec<AncillariesRowIssue> {
    let mut issues: Vec<AncillariesRowIssue> = Vec::new();
    let pending_keys = |table: &str, column: &str| -> Vec<String> {
        rows_in(pending, table).iter().map(|r| r.value(column).to_string()).filter(|v| !v.is_empty()).collect()
    };
    let base_set = |universe: Universe| -> HashSet<String> {
        match universe {
            Universe::Ancillary => base.row_values_by_key.keys().cloned().collect(),
            Universe::Category => base.categories.iter().map(|r| r.key.clone()).collect(),
            Universe::Subcategory => base.subcategories.iter().map(|r| r.key.clone()).collect(),
            Universe::Type => base.type_keys.iter().cloned().collect(),
            Universe::Effect => base.effects.iter().map(|o| o.key.clone()).collect(),
            Universe::UniquenessGrouping => base.uniqueness_groupings.iter().map(|g| g.group_key.clone()).collect(),
        }
    };
    let pending_set = |universe: Universe| -> Vec<String> {
        match universe {
            Universe::Ancillary => pending_keys("ancillaries_tables", "key"),
            Universe::Category => pending_keys("ancillaries_categories_tables", "category"),
            Universe::Subcategory => pending_keys("ancillaries_subcategories_tables", "subcategory"),
            Universe::Type => pending_keys("ancillary_types_tables", "type"),
            Universe::Effect => pending_keys("effects_tables", "effect"),
            Universe::UniquenessGrouping => pending_keys("ancillary_uniqueness_groupings_tables", "group_key"),
        }
    };
    let mut base_universes: HashMap<Universe, HashSet<String>> = HashMap::new();
    let mut universes: HashMap<Universe, HashSet<String>> = HashMap::new();
    for universe in [
        Universe::Ancillary,
        Universe::Category,
        Universe::Subcategory,
        Universe::Type,
        Universe::Effect,
        Universe::UniquenessGrouping,
    ] {
        let base_keys = base_set(universe);
        let mut all = base_keys.clone();
        all.extend(pending_set(universe));
        base_universes.insert(universe, base_keys);
        universes.insert(universe, all);
    }
    let mut known_info_keys: HashSet<String> = base.info_keys.iter().cloned().collect();
    known_info_keys.extend(pending_keys("ancillary_info_tables", "ancillary"));

    for (table, rows) in &pending.0 {
        let key_columns: &[&str] =
            if table == LOC_TABLE { &["key"] } else { table_index(table).map_or(&[][..], |i| KEY_COLUMNS[i]) };
        let references = reference_columns(table);
        let identity = identity_universe(table);
        let identity_column = (identity.is_some() || table == LOC_TABLE).then(|| key_columns[0]);
        let mut seen: HashSet<String> = HashSet::new();

        for row in rows {
            let issue = |column: &str, kind: AncillariesRowIssueKind, message: String| AncillariesRowIssue {
                row_id: row.id.clone(),
                table: table.clone(),
                column: column.to_string(),
                kind,
                message,
            };
            if let Some(column) = identity_column {
                if row.value(column).is_empty() {
                    issues.push(issue(column, AncillariesRowIssueKind::MissingKey, format!("{column} is empty; it is what names this row.")));
                }
            }
            if !key_columns.is_empty() {
                let key = key_columns.iter().map(|c| row.value(c)).collect::<Vec<_>>().join("|");
                if !seen.insert(key) {
                    issues.push(issue(
                        key_columns[0],
                        AncillariesRowIssueKind::DuplicateKey,
                        "Same key as another new row; only the last one survives.".to_string(),
                    ));
                }
            }
            if let (Some(universe), Some(column)) = (identity, identity_column) {
                let value = row.value(column);
                if row.origin.as_deref() != Some("editAncillary") && !value.is_empty() && base_universes[&universe].contains(value) {
                    issues.push(issue(
                        column,
                        AncillariesRowIssueKind::OverridesExisting,
                        format!("{value} already exists; this row replaces it rather than adding one."),
                    ));
                }
            }
            if table == "ancillaries_tables" {
                let key = row.value("key");
                if !key.is_empty() && !known_info_keys.contains(key) {
                    issues.push(issue(
                        "key",
                        AncillariesRowIssueKind::MissingInfoRow,
                        format!("No ancillary_info_tables row for {key}; the game drops ancillaries without one."),
                    ));
                }
            }
            for (column, universe) in references {
                let value = row.value(column);
                if value.is_empty() {
                    continue;
                }
                if !universes[universe].contains(value) {
                    issues.push(issue(column, AncillariesRowIssueKind::DanglingReference, format!("No {} named {value}.", universe.name())));
                }
            }
        }
    }
    issues
}
