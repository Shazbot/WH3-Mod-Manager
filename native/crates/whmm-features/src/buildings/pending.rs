//! Pending rows of the Buildings tab (`edits.ts`, `validate.ts` and `applyPendingBuildingsRows` of
//! `ipcMainListeners.ts`): the rows the user added or edited are folded into a derived copy of the data (the model is
//! never touched), loc rows override texts, and the rows are checked against the base data.
use super::assemble::{build_data, Tables};
use super::extract::{table_index, KEY_COLUMNS};
use super::js_trim;
use super::types::BuiltBuildingsData;
use crate::skills::JsObject;
use crate::unit_viewer::extract::Chunk;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// The pseudo-table loc rows ride in.
pub const LOC_TABLE: &str = "__loc__";

/// One pending row (`BuildingsNewRow` without its table and group).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsPendingRow {
    pub id: String,
    /// Column to value, in the order of the JSON read. From the renderer that is sorted by column: Tauri reads the invoke
    /// body into a `serde_json::Value`. Nothing depends on the order.
    pub values: JsObject<String>,
    /// `addBuilding`, `shiftBuildingLevel`, `moveBuilding`, ...; the two moves skip the "overrides existing" issue.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// The pending rows by table (`newRowsByTable`). Rows keep their order; tables are in the order of the JSON read, which
/// from the renderer is sorted (see `values`).
pub type BuildingsPendingRows = JsObject<Vec<BuildingsPendingRow>>;

impl BuildingsPendingRow {
    fn value(&self, column: &str) -> &str {
        self.values.0.iter().rev().find(|(c, _)| c == column).map_or("", |(_, v)| v.as_str())
    }
}

fn rows_in<'a>(pending: &'a BuildingsPendingRows, table: &str) -> &'a [BuildingsPendingRow] {
    pending.0.iter().find(|(t, _)| t == table).map_or(&[], |(_, rows)| rows.as_slice())
}

/// The base data with the pending rows folded in (`applyPendingBuildingsRows`), or `None` when the base data applies as
/// it is: no rows, or only `start_pos_*` rows (immutable). Rows are appended after the base rows as one single row
/// chunk each (so only the fields they carry exist) and the whole data is built again, so `dedupe` keeps them; loc rows
/// `{key (trimmed), text ?? ""}` override the captured texts even when empty. The caller sets the frame and the clone
/// source pack paths from the base data.
pub fn apply_pending(
    tables: &Tables<'_>,
    localizations: &HashMap<String, String>,
    pending: &BuildingsPendingRows,
) -> Option<BuiltBuildingsData> {
    let applicable = pending.0.iter().any(|(table, _)| table == LOC_TABLE || !table.starts_with("start_pos_"));
    if !applicable {
        return None;
    }
    let mut pending_loc: HashMap<String, String> = HashMap::new();
    for row in rows_in(pending, LOC_TABLE) {
        let key = js_trim(row.value("key"));
        if !key.is_empty() {
            pending_loc.insert(key.to_string(), row.value("text").to_string());
        }
    }
    let mut chunks: Vec<(usize, Chunk)> = Vec::new();
    for (table, rows) in &pending.0 {
        if table == LOC_TABLE || table.starts_with("start_pos_") {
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
    Some(build_data(&all, &get))
}

// ---------------------------------------------------------------------------------------------------------------
// Validation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BuildingsRowIssueKind {
    MissingKey,
    DuplicateKey,
    OverridesExisting,
    DanglingReference,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BuildingsRowIssue {
    pub row_id: String,
    pub table: String,
    pub column: String,
    pub kind: BuildingsRowIssueKind,
    pub message: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Universe {
    Chain,
    Level,
    Set,
    Instance,
}

impl Universe {
    fn name(self) -> &'static str {
        match self {
            Universe::Chain => "chain",
            Universe::Level => "level",
            Universe::Set => "set",
            Universe::Instance => "instance",
        }
    }
}

/// `REFERENCE_COLUMNS`, in the TypeScript's property order.
fn reference_columns(table: &str) -> &'static [(&'static str, Universe)] {
    match table {
        "building_levels_tables" => &[("chain", Universe::Chain), ("building_instance_key", Universe::Instance)],
        "building_culture_variants_tables" => &[("building", Universe::Level)],
        "building_set_to_building_junctions_tables" => {
            &[("building_chain", Universe::Chain), ("building_level", Universe::Level), ("building_set", Universe::Set)]
        }
        "building_upgrades_junction_tables" => &[("from", Universe::Level), ("to", Universe::Level)],
        "building_effects_junction_tables" => &[("building", Universe::Level)],
        "building_units_allowed_tables" => &[("building", Universe::Level)],
        "building_level_armed_citizenry_junctions_tables" => &[("building_level", Universe::Level)],
        "settlement_type_to_building_chains_junctions_tables" => &[("building_chain", Universe::Chain)],
        "slot_template_permitted_building_chains_tables" => &[("chain", Universe::Chain)],
        _ => &[],
    }
}

/// `IDENTITY_TABLES`: tables that name a thing on a single column.
fn identity_universe(table: &str) -> Option<Universe> {
    match table {
        "building_levels_tables" => Some(Universe::Level),
        "building_chains_tables" => Some(Universe::Chain),
        "building_sets_tables" => Some(Universe::Set),
        "building_instances_tables" => Some(Universe::Instance),
        _ => None,
    }
}

/// `validateNewRows`, against the base data (every pending row exists in the derived data by construction).
pub fn validate_rows(base: &BuiltBuildingsData, pending: &BuildingsPendingRows) -> Vec<BuildingsRowIssue> {
    let mut issues: Vec<BuildingsRowIssue> = Vec::new();
    let pending_keys = |table: &str, column: &str| -> Vec<String> {
        rows_in(pending, table).iter().map(|r| r.value(column).to_string()).filter(|v| !v.is_empty()).collect()
    };
    let base_has = |universe: Universe, key: &str| match universe {
        Universe::Chain => base.chains.contains_key(key),
        Universe::Level => base.levels_by_key.contains_key(key),
        Universe::Set => base.sets.contains_key(key),
        Universe::Instance => base.instances.contains_key(key),
    };
    let pending_set = |universe: Universe| -> HashSet<String> {
        match universe {
            Universe::Chain => pending_keys("building_chains_tables", "key"),
            Universe::Level => pending_keys("building_levels_tables", "level_name"),
            Universe::Set => pending_keys("building_sets_tables", "key"),
            Universe::Instance => pending_keys("building_instances_tables", "key"),
        }
        .into_iter()
        .collect()
    };
    let pending_sets: HashMap<Universe, HashSet<String>> =
        [Universe::Chain, Universe::Level, Universe::Set, Universe::Instance].into_iter().map(|u| (u, pending_set(u))).collect();
    // Pending rows count as definitions: a building added in this session is a legitimate upgrade target.
    let known = |universe: Universe, key: &str| base_has(universe, key) || pending_sets[&universe].contains(key);

    for (table, rows) in &pending.0 {
        let key_columns: &[&str] =
            if table == LOC_TABLE { &["key"] } else { table_index(table).map_or(&[][..], |i| KEY_COLUMNS[i]) };
        let references = reference_columns(table);
        let identity = identity_universe(table);
        let identity_column = (identity.is_some() || table == LOC_TABLE).then(|| key_columns[0]);
        let mut seen: HashSet<String> = HashSet::new();

        for row in rows {
            let issue = |column: &str, kind: BuildingsRowIssueKind, message: String| BuildingsRowIssue {
                row_id: row.id.clone(),
                table: table.clone(),
                column: column.to_string(),
                kind,
                message,
            };
            if let Some(column) = identity_column {
                if row.value(column).is_empty() {
                    issues.push(issue(column, BuildingsRowIssueKind::MissingKey, format!("{column} is empty; it is what names this row.")));
                }
            }
            if !key_columns.is_empty() {
                let key = key_columns.iter().map(|c| row.value(c)).collect::<Vec<_>>().join("|");
                if !seen.insert(key) {
                    issues.push(issue(
                        key_columns[0],
                        BuildingsRowIssueKind::DuplicateKey,
                        "Same key as another new row; only the last one survives.".to_string(),
                    ));
                }
            }
            if let (Some(universe), Some(column)) = (identity, identity_column) {
                let value = row.value(column);
                let moved = matches!(row.origin.as_deref(), Some("shiftBuildingLevel" | "moveBuilding"));
                if !moved && !value.is_empty() && base_has(universe, value) {
                    issues.push(issue(
                        column,
                        BuildingsRowIssueKind::OverridesExisting,
                        format!("{value} already exists; this row replaces it rather than adding one."),
                    ));
                }
            }
            for (column, universe) in references {
                let value = row.value(column);
                if value.is_empty() {
                    continue;
                }
                if !known(*universe, value) {
                    issues.push(issue(
                        column,
                        BuildingsRowIssueKind::DanglingReference,
                        format!("No {} named {value}.", universe.name()),
                    ));
                }
            }
        }
    }
    issues
}
