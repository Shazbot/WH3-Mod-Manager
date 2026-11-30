//! DB Clone rewrite rules: renames, reference propagation and row dedupe.
use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::error::CommandError;
use crate::pack_view::{JsText, JsTextOwned};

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

/// A source row as the rewriter sees it: the GUI-resolved text of each column.
pub(crate) trait CellRow {
    fn width(&self) -> usize;
    fn text(&self, column: usize) -> &[u16];
}

impl CellRow for Vec<JsTextOwned> {
    fn width(&self) -> usize { self.len() }
    fn text(&self, column: usize) -> &[u16] { &self[column].0 }
}

impl CellRow for Vec<super::source::SourceCell> {
    fn width(&self) -> usize { self.len() }
    fn text(&self, column: usize) -> &[u16] { &self[column].value.0 }
}

/// The renames of one pass, looked up by `(table, column, original)`; a repeated key keeps the last replacement.
pub(crate) struct RenameIndex<'a>(HashMap<(&'a str, &'a str, &'a [u16]), &'a JsTextOwned>);

impl<'a> RenameIndex<'a> {
    pub(crate) fn new(renames: &'a [DbCloneRename]) -> Self {
        Self(renames.iter().map(|rename| ((rename.table_name.as_str(), rename.column_name.as_str(), rename.original.0.as_slice()), &rename.replacement)).collect())
    }
}

/// The columns, references and identity columns of one table file.
pub(crate) struct FileShape<'a> {
    pub columns: Vec<&'a str>,
    /// `(referenced table, referenced column)` per column.
    pub references: Vec<Option<(&'a str, &'a str)>>,
    pub identity_columns: Vec<&'a str>,
}

/// Applies the renames to the rows of one file and marks each changed row's first appearance by its identity.
/// `seen` holds the identities of earlier files and passes and receives the new ones.
pub(crate) fn rewrite_file<R: CellRow>(
    table_name: &str,
    shape: &FileShape,
    rows: &[R],
    renames: &RenameIndex,
    seen: &mut HashSet<String>,
) -> Result<Vec<DbCloneRowRewrite>, CommandError> {
    let columns = &shape.columns;
    if shape.references.len() != columns.len() || rows.iter().any(|row| row.width() != columns.len()) {
        return Err(CommandError::invalid_args("DB Clone rewrite rows and references must match the column count"));
    }
    let mut keys = shape.identity_columns.clone();
    // JavaScript sorts column names by UTF-16 code units.
    keys.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
    keys.dedup();
    let mut identity_indexes: Vec<_> = keys.iter().filter_map(|key| columns.iter().position(|column| column == key)).collect();
    if identity_indexes.is_empty() { identity_indexes.extend(0..columns.len()); }

    let mut rewrites = Vec::new();
    for (row_index, row) in rows.iter().enumerate() {
        let mut changes = Vec::new();
        for (column_index, reference) in shape.references.iter().enumerate() {
            let Some((table, column)) = reference else { continue };
            if let Some(&replacement) = renames.0.get(&(*table, *column, row.text(column_index))) {
                changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: true });
            }
        }
        // Match both rules against the original row. Direct renames override reference changes.
        for (column_index, column) in columns.iter().enumerate() {
            if let Some(&replacement) = renames.0.get(&(table_name, *column, row.text(column_index))) {
                changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: false });
            }
        }
        if changes.is_empty() { continue; }
        let pairs: Vec<_> = identity_indexes.iter().map(|&index| (columns[index], JsText(row.text(index)))).collect();
        let identity = serde_json::to_string(&pairs).map_err(|error| CommandError::internal(error.to_string()))?;
        let source_identity = seen.insert(identity.clone()).then_some(identity);
        rewrites.push(DbCloneRowRewrite { row_index, changes, source_identity });
    }
    Ok(rewrites)
}

/// The wire form of [`rewrite_file`]: every file of one table, with one `seen` set across the files.
pub(crate) fn rewrite_rows(args: DbCloneRewriteRowsArgs) -> Result<Vec<Vec<DbCloneRowRewrite>>, CommandError> {
    let index = RenameIndex::new(&args.renames);
    let mut seen: HashSet<_> = args.seen_identities.iter().cloned().collect();
    args.files.iter().map(|file| {
        let shape = FileShape {
            columns: file.columns.iter().map(String::as_str).collect(),
            references: file.references.iter().map(|reference| reference.as_ref().map(|[table, column]| (table.as_str(), column.as_str()))).collect(),
            identity_columns: file.identity_columns.iter().map(String::as_str).collect(),
        };
        rewrite_file(&args.table_name, &shape, &file.rows, &index, &mut seen)
    }).collect()
}
