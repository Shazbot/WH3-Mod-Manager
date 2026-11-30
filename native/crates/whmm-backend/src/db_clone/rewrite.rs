//! DB Clone rewrite rules: renames, reference propagation and row dedupe.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::CommandError;
use crate::pack_view::JsTextOwned;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRename {
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub original: JsTextOwned,
    #[specta(type = String)]
    pub replacement: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRewriteRowsArgs {
    pub table_name: String,
    pub files: Vec<DbCloneRewriteFile>,
    pub renames: Vec<DbCloneRename>,
    pub seen_identities: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRewriteFile {
    pub columns: Vec<String>,
    pub references: Vec<Option<[String; 2]>>,
    pub identity_columns: Vec<String>,
    #[specta(type = Vec<Vec<String>>)]
    pub rows: Vec<Vec<JsTextOwned>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRowChange {
    #[specta(type = u32)]
    pub column_index: usize,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub propagated: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRowRewrite {
    #[specta(type = u32)]
    pub row_index: usize,
    pub changes: Vec<DbCloneRowChange>,
    /// A duplicate still carries changes for cross-pass propagation, but contributes no output row.
    pub source_identity: Option<String>,
}

/// Applies the renames to every file's rows and marks each changed row's first appearance by its identity.
pub(crate) fn rewrite_rows(args: DbCloneRewriteRowsArgs) -> Result<Vec<Vec<DbCloneRowRewrite>>, CommandError> {
    let renames: HashMap<_, _> = args.renames.iter().map(|rename| (
        (rename.table_name.as_str(), rename.column_name.as_str(), rename.original.0.as_slice()),
        &rename.replacement,
    )).collect();
    let mut seen: HashSet<_> = args.seen_identities.into_iter().collect();
    args.files.into_iter().map(|file| {
        if file.references.len() != file.columns.len() || file.rows.iter().any(|row| row.len() != file.columns.len()) {
            return Err(CommandError::invalid_args("DB Clone rewrite rows and references must match the column count"));
        }
        let mut keys = file.identity_columns;
        // JavaScript sorts column names by UTF-16 code units.
        keys.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
        keys.dedup();
        let mut identity_indexes: Vec<_> = keys.iter()
            .filter_map(|key| file.columns.iter().position(|column| column == key))
            .collect();
        if identity_indexes.is_empty() { identity_indexes.extend(0..file.columns.len()); }

        let mut rewrites = Vec::new();
        for (row_index, row) in file.rows.iter().enumerate() {
            let mut changes = Vec::new();
            for (column_index, (value, reference)) in row.iter().zip(&file.references).enumerate() {
                let Some([table, column]) = reference else { continue };
                if let Some(&replacement) = renames.get(&(table.as_str(), column.as_str(), value.0.as_slice())) {
                    changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: true });
                }
            }
            // Match both rules against the original row. Direct renames override reference changes.
            for (column_index, (value, column)) in row.iter().zip(&file.columns).enumerate() {
                if let Some(&replacement) = renames.get(&(args.table_name.as_str(), column.as_str(), value.0.as_slice())) {
                    changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: false });
                }
            }
            if changes.is_empty() { continue; }
            let pairs: Vec<_> = identity_indexes.iter().map(|&index| (&file.columns[index], &row[index])).collect();
            let identity = serde_json::to_string(&pairs).map_err(|error| CommandError::internal(error.to_string()))?;
            let source_identity = seen.insert(identity.clone()).then_some(identity);
            rewrites.push(DbCloneRowRewrite { row_index, changes, source_identity });
        }
        Ok(rewrites)
    }).collect()
}
