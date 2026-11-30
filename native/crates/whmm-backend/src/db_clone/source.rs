//! Source side of DB Clone: selected source rows, column values, forward rows and reverse references.
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::CellValue;
use whmm_core::pack::{PackEntry, PackGame};

use crate::backend::Shared;
use crate::error::CommandError;
use crate::pack_view::{JsTextOwned, TableData, ViewSchema};
use crate::packs::{parse_db_table_path, read_db_table, view_schema, OpenPack, ReverseRefIndexKey};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneReverseRefsArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub reverse_ref_column: String,
    pub target_columns: Vec<String>,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneReverseRef {
    pub target_column: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DbCloneForwardQuery {
    Row { #[specta(type = u32)] row: usize, #[specta(type = u32)] column: usize },
    Key {
        columns: Vec<String>,
        #[specta(type = String)]
        value: JsTextOwned,
        #[serde(default)]
        first_row_only: bool,
    },
}

impl<'de> Deserialize<'de> for DbCloneForwardQuery {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)] struct Kind { kind: String }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Row { row: usize, column: usize }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Key { columns: Vec<String>, value: JsTextOwned, #[serde(default)] first_row_only: bool }
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let kind: Kind = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
        Ok(match kind.kind.as_str() {
            "row" => {
                let row: Row = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
                Self::Row { row: row.row, column: row.column }
            }
            "key" => {
                // Parse from the original JSON text so lone UTF-16 surrogates remain valid JS cell values.
                let key: Key = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
                Self::Key { columns: key.columns, value: key.value, first_row_only: key.first_row_only }
            }
            _ => return Err(D::Error::custom(format!("Unknown DB clone forward query kind {}", kind.kind))),
        })
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRowsArgs {
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    /// Root-table subname, including the empty string that selects the first physical table file.
    pub subname: Option<String>,
    /// Pins a later lookup to the physical file returned by a previous request.
    pub file_name: Option<String>,
    pub query: DbCloneForwardQuery,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardCell {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRow {
    pub cells: Vec<DbCloneForwardCell>,
    #[specta(type = u32)]
    pub match_column_index: usize,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRows {
    pub pack_path: String,
    pub file_name: String,
    pub rows: Vec<DbCloneForwardRow>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSelection {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceRowsArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub selection: Vec<DbCloneSelection>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceCell {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceFile {
    pub file_name: String,
    pub version: Option<i32>,
    pub table_schema: String,
    pub rows: Vec<Vec<DbCloneSourceCell>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneColumnValuesArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub column_name: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneColumnValues {
    #[specta(type = Vec<String>)]
    pub values: Vec<JsTextOwned>,
}

fn resolved_units(value: &CellValue, data: &TableData, cell_start: usize) -> Vec<u16> {
    match crate::pack_view::resolved_key_value(value, Some((&data.buf, cell_start))) {
        crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect(),
        crate::pack_view::Resolved::Units(units) => units.to_vec(),
    }
}

fn db_clone_forward_rows_for_file(
    pack: &OpenPack,
    index: usize,
    entry: &PackEntry,
    table_name: &str,
    schema: &ViewSchema,
    query: &DbCloneForwardQuery,
) -> Option<DbCloneForwardRows> {
    let data = pack.table((index, schema.revision), || read_db_table(pack, index, table_name, schema));
    let parsed = data.table.as_ref()?;
    let version_index = data.parse_version?;
    let version = schema.tables.get(table_name)?.get(version_index)?;

    let selected: Vec<(usize, usize)> = match query {
        DbCloneForwardQuery::Row { row, column } => {
            if *row >= parsed.rows.len() || *column >= version.db.fields.len() { return None; }
            vec![(*row, *column)]
        }
        DbCloneForwardQuery::Key { columns, value, first_row_only } => {
            let wanted = &value.0;
            // Use the bounded per-file reverse index for the common single-column lookup.
            if columns.len() == 1 {
                let column_name = &columns[0];
                let Some(column_index) = version.db.fields.iter().rposition(|field| field.name == *column_name) else { return None };
                let index_rows = pack.reverse_rows(
                    ReverseRefIndexKey(index, schema.revision, column_name.clone()),
                    &data,
                    column_index,
                );
                index_rows.get(wanted).into_iter().flatten().map(|row| (*row, column_index))
                    .take(if *first_row_only { 1 } else { usize::MAX }).collect()
            } else {
                // Match the legacy row-major, then schema-column-major key fallback.
                let column_indexes: Vec<usize> = version.db.fields.iter().enumerate()
                    .filter_map(|(index, field)| columns.contains(&field.name).then_some(index)).collect();
                let mut matches = Vec::new();
                'rows: for (row_index, row) in parsed.rows.iter().enumerate() {
                    for column_index in &column_indexes {
                        let Some(cell) = row.get(*column_index) else { continue };
                        if resolved_units(&cell.value, &data, cell.range.start) == *wanted {
                            matches.push((row_index, *column_index));
                            if *first_row_only { break 'rows; }
                            break;
                        }
                    }
                }
                matches
            }
        }
    };
    if selected.is_empty() { return None; }

    let rows = selected.into_iter().filter_map(|(row_index, match_column_index)| {
        let parsed_row = parsed.rows.get(row_index)?;
        let cells = version.db.fields.iter().enumerate().filter_map(|(column_index, field)| {
            let cell = parsed_row.get(column_index)?;
            let reference = field.is_reference.as_ref().and_then(|reference| {
                (reference.len() >= 2).then(|| vec![format!("{}_tables", reference[0]), reference[1].clone()])
            });
            Some(DbCloneForwardCell {
                column_name: field.name.clone(),
                value: JsTextOwned(resolved_units(&cell.value, &data, cell.range.start)),
                reference,
            })
        }).collect();
        Some(DbCloneForwardRow { cells, match_column_index })
    }).collect::<Vec<_>>();
    (!rows.is_empty()).then(|| DbCloneForwardRows { pack_path: pack.path.clone(), file_name: entry.name.clone(), rows })
}

/// One cell of a source row: the column, its GUI-resolved text and the original encoded bytes.
pub(crate) struct SourceCell {
    pub column_name: String,
    pub value: JsTextOwned,
    pub bytes: Vec<u8>,
}

/// The selected rows of one physical table file and the position (in `ViewSchema::tables[table]`) of the schema
/// version they were parsed with.
pub(crate) struct SourceFile {
    pub file_name: String,
    pub version: Option<i32>,
    pub version_index: usize,
    pub rows: Vec<Vec<SourceCell>>,
}

/// Reads every selected source row in pack and physical-file order, keeping original encoded cell bytes.
pub(crate) fn source_rows(
    shared: &Shared,
    game: PackGame,
    pack_paths: &[String],
    schema_path: &str,
    table_name: &str,
    selection: &[(&str, &[u16])],
) -> Result<Vec<SourceFile>, CommandError> {
    let Some(first_path) = pack_paths.first() else { return Ok(Vec::new()) };
    // The caller already validates the selected pack; keeping this open strict preserves that error path.
    let first_pack = shared.packs.open(first_path, game)?;
    let schema = view_schema(schema_path)?;
    let Some(versions) = schema.tables.get(table_name) else { return Ok(Vec::new()) };
    let selected_by_name: HashMap<&str, HashSet<&[u16]>> = selection.iter().fold(HashMap::new(), |mut map, (column, value)| {
        map.entry(*column).or_default().insert(*value);
        map
    });
    let mut result = Vec::new();
    for (pack_position, path) in pack_paths.iter().enumerate() {
        let pack = if pack_position == 0 { first_pack.clone() } else {
            let Ok(pack) = shared.packs.open(path, game) else { continue };
            pack
        };
        for (index, entry) in pack.sorted() {
            let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
            if db_name != table_name { continue; }
            let data = pack.table((index, schema.revision), || read_db_table(&pack, index, db_name, &schema));
            let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
            let Some(version) = versions.get(version_index) else { continue };
            let rows = parsed.rows.iter().filter_map(|row| {
                let matches = version.db.fields.iter().enumerate().any(|(column, field)| {
                    let Some(wanted) = selected_by_name.get(field.name.as_str()) else { return false; };
                    row.get(column).is_some_and(|cell| wanted.contains(resolved_units(&cell.value, &data, cell.range.start).as_slice()))
                });
                if !matches { return None; }
                Some(version.db.fields.iter().enumerate().filter_map(|(column, field)| {
                    let cell = row.get(column)?;
                    let bytes = data.buf.get(cell.range.clone())?;
                    Some(SourceCell {
                        column_name: field.name.clone(),
                        value: JsTextOwned(resolved_units(&cell.value, &data, cell.range.start)),
                        bytes: bytes.to_vec(),
                    })
                }).collect::<Vec<_>>())
            }).collect::<Vec<_>>();
            if !rows.is_empty() {
                result.push(SourceFile {
                    file_name: entry.name.clone(), version: data.version, version_index, rows,
                });
            }
        }
    }
    Ok(result)
}

/// Reads unique GUI-resolved values from one column in pack and row encounter order.
pub(crate) fn column_values(
    shared: &Shared,
    game: PackGame,
    pack_paths: &[String],
    schema_path: &str,
    table_name: &str,
    column_name: &str,
) -> Result<Vec<JsTextOwned>, CommandError> {
    let Some(first_path) = pack_paths.first() else { return Ok(Vec::new()) };
    let first_pack = shared.packs.open(first_path, game)?;
    let schema = view_schema(schema_path)?;
    let Some(versions) = schema.tables.get(table_name) else { return Ok(Vec::new()) };
    let mut seen = HashSet::<Vec<u16>>::new();
    let mut result = Vec::new();
    for (pack_position, path) in pack_paths.iter().enumerate() {
        let pack = if pack_position == 0 { first_pack.clone() } else {
            let Ok(pack) = shared.packs.open(path, game) else { continue };
            pack
        };
        for (index, entry) in pack.sorted() {
            let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
            if db_name != table_name { continue; }
            let data = pack.table((index, schema.revision), || read_db_table(&pack, index, db_name, &schema));
            let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
            let Some(version) = versions.get(version_index) else { continue };
            let Some(column) = version.db.fields.iter().rposition(|field| field.name == column_name) else { continue };
            for row in &parsed.rows {
                let Some(cell) = row.get(column) else { continue };
                let value = resolved_units(&cell.value, &data, cell.range.start);
                if seen.insert(value.clone()) { result.push(JsTextOwned(value)); }
            }
        }
    }
    Ok(result)
}

/// Reads full partial-table rows and forward matches in sorted pack order, reusing pack-view tables and bounded
/// single-column row indexes. A successful key search is confined to the first file containing a match.
pub(crate) fn forward_rows(shared: &Shared, game: PackGame, args: &DbCloneForwardRowsArgs) -> Result<Option<DbCloneForwardRows>, CommandError> {
    let Some(first_path) = args.pack_paths.first() else { return Ok(None) };
    // A missing selected pack is an ordinary miss, matching DBClone's current empty-selection behavior.
    let first_pack = match shared.packs.open(first_path, game) {
        Ok(pack) => pack,
        Err(_) => return Ok(None),
    };
    let schema = view_schema(&args.schema_path)?;
    let Some(versions) = schema.tables.get(&args.table_name) else { return Ok(None) };
    if versions.is_empty() { return Ok(None); }

    let pinned = args.file_name.is_some() || args.subname.is_some();
    for (pack_position, path) in args.pack_paths.iter().enumerate() {
        let pack = if pack_position == 0 {
            first_pack.clone()
        } else {
            if pinned { break; }
            let Ok(pack) = shared.packs.open(path, game) else { continue };
            pack
        };
        let mut first_physical_file = true;
        for (index, entry) in pack.sorted() {
            let Some(("db", db_name, subname)) = parse_db_table_path(&entry.name) else { continue };
            if db_name != args.table_name { continue; }
            if let Some(file_name) = &args.file_name {
                if entry.name != *file_name { continue; }
            } else if let Some(root_subname) = &args.subname {
                if !root_subname.is_empty() && subname != root_subname { continue; }
                if root_subname.is_empty() && !first_physical_file { continue; }
            }
            first_physical_file = false;
            if let Some(result) = db_clone_forward_rows_for_file(&pack, index, entry, db_name, &schema, &args.query) {
                return Ok(Some(result));
            }
            if pinned { return Ok(None); }
        }
        if pinned { return Ok(None); }
    }
    Ok(None)
}

/// Finds reverse references in ordered packs using the same partial GUI parse and resolved cell values as pack view.
/// Parsed table files and reverse-column row indexes are cached by source stamp and schema revision.
pub(crate) fn reverse_refs(
    shared: &Shared,
    game: PackGame,
    pack_paths: &[String],
    schema_path: &str,
    table_name: &str,
    reverse_ref_column: &str,
    target_columns: &[String],
    value: &[u16],
) -> Result<Vec<DbCloneReverseRef>, CommandError> {
    let Some(packs) = open_reverse_packs(shared, game, pack_paths) else { return Ok(Vec::new()) };
    let schema = view_schema(schema_path)?;
    reverse_refs_in(&packs, &schema, table_name, reverse_ref_column, target_columns, value)
}

/// The packs of a reverse lookup in order: the selected pack must open (a missing one is an empty result, `None`),
/// the others are skipped when they cannot be opened. `db_clone_execute` opens them once per table and run.
pub(crate) fn open_reverse_packs(shared: &Shared, game: PackGame, pack_paths: &[String]) -> Option<Vec<Arc<OpenPack>>> {
    let selected = shared.packs.open(pack_paths.first()?, game).ok()?;
    let mut packs = vec![selected];
    for path in pack_paths.iter().skip(1) {
        if let Ok(pack) = shared.packs.open(path, game) { packs.push(pack); }
    }
    Some(packs)
}

pub(crate) fn reverse_refs_in(
    packs: &[Arc<OpenPack>],
    schema: &ViewSchema,
    table_name: &str,
    reverse_ref_column: &str,
    target_columns: &[String],
    value: &[u16],
) -> Result<Vec<DbCloneReverseRef>, CommandError> {
    let Some(versions) = schema.tables.get(table_name) else { return Ok(Vec::new()) };
    let target_units = value.to_vec();
    let mut result = Vec::new();
    let mut seen = HashSet::<(String, Vec<u16>)>::new();
    for pack in packs {
        for &index in pack.db_entries(table_name) {
            let db_name = table_name;
            let data = pack.table((index, schema.revision), || read_db_table(pack, index, db_name, schema));
            let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
            let Some(version) = versions.get(version_index) else { continue };
            // The GUI's amended schema map keeps the last duplicate field name.
            let field_index = |name: &str| version.db.fields.iter().rposition(|field| field.name == name);
            let Some(reverse_index) = field_index(reverse_ref_column) else { continue };
            let target_indexes: Vec<(String, usize)> = target_columns.iter()
                .filter_map(|name| field_index(name).map(|index| (name.clone(), index)))
                .collect();
            let reverse_rows = pack.reverse_rows(ReverseRefIndexKey(index, schema.revision, reverse_ref_column.to_string()), &data, reverse_index);
            for row_index in reverse_rows.get(&target_units).into_iter().flatten() {
                let Some(row) = parsed.rows.get(*row_index) else { continue };
                if target_indexes.is_empty() {
                    if seen.insert((reverse_ref_column.to_string(), target_units.clone())) {
                        result.push(DbCloneReverseRef { target_column: reverse_ref_column.to_string(), value: JsTextOwned(target_units.clone()) });
                    }
                } else {
                    for (column_name, column_index) in &target_indexes {
                        let Some(cell) = row.get(*column_index) else { continue };
                        let resolved = crate::pack_view::resolved_key_value(&cell.value, Some((&data.buf, cell.range.start)));
                        let units = match resolved {
                            crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect::<Vec<_>>(),
                            crate::pack_view::Resolved::Units(units) => units.to_vec(),
                        };
                        if seen.insert((column_name.clone(), units.clone())) {
                            result.push(DbCloneReverseRef { target_column: column_name.clone(), value: JsTextOwned(units) });
                        }
                    }
                }
            }
        }
    }
    Ok(result)
}
