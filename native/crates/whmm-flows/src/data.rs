//! `FlowData`: the payload the real node actions pass along. Plain JSON payloads (PackFiles, Text, ...) stay `Json`;
//! tables and column selections are typed (`tables.rs`). Serialisation is the TypeScript object, key for key.
use std::sync::Arc;

use serde::ser::SerializeMap;
use serde::{Serialize, Serializer};

use crate::changed::{ChangedData, SourceTable};
use crate::json::Json;
use crate::model::{FlowPayload, TableSelectionParts};
use crate::tables::{PackedTable, RowCell, TableEntry};

/// `DBColumnSelectionTableValues`.
#[derive(Clone, Debug)]
pub struct ColumnTable {
    pub table_name: String,
    pub file_name: String,
    pub source_name: String,
    pub source_path: String,
    pub source_table: SourceTable,
    pub selected_columns: Vec<String>,
    /// `{col, data}` cells.
    pub data: Vec<(String, String)>,
}

/// `DBColumnSelectionNodeData`.
#[derive(Clone, Debug)]
pub struct ColumnSelectionData {
    pub columns: Vec<ColumnTable>,
    pub source_tables: Vec<Arc<TableEntry>>,
    pub selected_column_count: usize,
}

/// `DBTablesNodeData`.
#[derive(Debug)]
pub struct TableSelectionData {
    pub tables: Vec<Arc<TableEntry>>,
    /// The `sourceFiles` entries as they came in (PackFiles entries).
    pub source_files: Vec<Json>,
}

/// A row an Index Table / Lookup node keeps, with the table it came from (a decoded cell is named and read through
/// its own table).
#[derive(Debug)]
pub struct JoinRow {
    pub table: Arc<PackedTable>,
    pub cells: Vec<RowCell>,
}

impl Serialize for JoinRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let cells = self.table.synth_row(&self.cells);
        s.collect_seq(cells.iter().map(|cell| &cell.0))
    }
}

/// `IndexedTableData`. `indexMap` is a JS `Map`: it is written as `{"$map": [[key, rows], ...]}` in insertion order
/// (what the parity harness turns a `Map` into; `JSON.stringify` of the TypeScript payload gives `{}`).
#[derive(Debug)]
pub struct IndexedData {
    pub index_columns: Vec<String>,
    pub index_map: Vec<(String, Vec<Arc<JoinRow>>)>,
    pub source_table: Arc<TableEntry>,
    pub table_name: String,
}

struct MapSer<'a>(&'a [(String, Vec<Arc<JoinRow>>)]);

impl Serialize for MapSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(1))?;
        map.serialize_entry("$map", &self.0.iter().map(|(key, rows)| (key, rows.iter().map(|row| &**row).collect::<Vec<_>>())).collect::<Vec<_>>())?;
        map.end()
    }
}

/// `NestedRow`.
#[derive(Debug)]
pub struct NestedRow {
    pub source_row: Arc<JoinRow>,
    pub lookup_matches: Vec<Arc<JoinRow>>,
}

impl Serialize for NestedRow {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(Some(2))?;
        map.serialize_entry("sourceRow", &*self.source_row)?;
        map.serialize_entry("lookupMatches", &self.lookup_matches.iter().map(|row| &**row).collect::<Vec<_>>())?;
        map.end()
    }
}

/// `NestedTableSelection`.
#[derive(Debug)]
pub struct NestedData {
    pub rows: Vec<NestedRow>,
    pub source_table: Arc<TableEntry>,
    pub lookup_table: Arc<TableEntry>,
}

#[derive(Clone, Debug)]
pub enum FlowData {
    /// `IndexedTable`.
    Indexed(Arc<IndexedData>),
    /// `NestedTableSelection`.
    Nested(Arc<NestedData>),
    Json(Json),
    Tables(Arc<TableSelectionData>),
    /// One table entry (an element of a table list).
    Table(Arc<TableEntry>),
    Columns(Arc<ColumnSelectionData>),
    /// A multi-output node's `data`: handle id to payload, in JS property order (`multifilter`).
    Multi(Arc<Vec<(String, FlowData)>>),
    /// `ChangedColumnSelection`.
    Changed(Arc<ChangedData>),
}

impl From<Json> for FlowData {
    fn from(value: Json) -> Self {
        FlowData::Json(value)
    }
}

impl FlowData {
    pub fn as_json(&self) -> Option<&Json> {
        match self {
            FlowData::Json(json) => Some(json),
            _ => None,
        }
    }
}

#[derive(Serialize)]
struct SourceFile<'a> {
    name: &'a str,
    path: &'a str,
}

#[derive(Serialize)]
struct CellData<'a> {
    col: &'a str,
    data: &'a str,
}

/// `{type:"ColumnSelection", columns, sourceTables, selectedColumnCount}`.
pub(crate) struct ColumnSelectionSer<'a>(pub &'a ColumnSelectionData);

impl Serialize for ColumnSelectionSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let data = self.0;
        let mut map = s.serialize_map(Some(4))?;
        map.serialize_entry("type", "ColumnSelection")?;
        let columns: Vec<ColumnTableSer<'_>> = data.columns.iter().map(ColumnTableSer).collect();
        map.serialize_entry("columns", &columns)?;
        map.serialize_entry("sourceTables", &data.source_tables.iter().map(|entry| &**entry).collect::<Vec<_>>())?;
        map.serialize_entry("selectedColumnCount", &data.selected_column_count)?;
        map.end()
    }
}

struct ColumnTableSer<'a>(&'a ColumnTable);

impl Serialize for ColumnTableSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let column = self.0;
        let mut map = s.serialize_map(Some(6))?;
        map.serialize_entry("tableName", &column.table_name)?;
        map.serialize_entry("fileName", &column.file_name)?;
        map.serialize_entry("sourcePack", &SourceFile { name: &column.source_name, path: &column.source_path })?;
        map.serialize_entry("sourceTable", &column.source_table)?;
        map.serialize_entry("selectedColumns", &column.selected_columns)?;
        let cells: Vec<CellData<'_>> = column.data.iter().map(|(col, data)| CellData { col, data }).collect();
        map.serialize_entry("data", &cells)?;
        map.end()
    }
}

impl Serialize for FlowData {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            FlowData::Json(json) => json.serialize(s),
            FlowData::Table(entry) => entry.serialize(s),
            FlowData::Tables(data) => {
                let mut map = s.serialize_map(Some(4))?;
                map.serialize_entry("type", "TableSelection")?;
                map.serialize_entry("tables", &data.tables.iter().map(|entry| &**entry).collect::<Vec<_>>())?;
                map.serialize_entry("sourceFiles", &data.source_files)?;
                map.serialize_entry("tableCount", &data.tables.len())?;
                map.end()
            }
            FlowData::Changed(data) => {
                let mut map = s.serialize_map(Some(4))?;
                map.serialize_entry("type", "ChangedColumnSelection")?;
                map.serialize_entry("adjustedInputData", &ColumnSelectionSer(&data.adjusted))?;
                map.serialize_entry("appliedFormula", &data.applied_formula)?;
                map.serialize_entry("originalData", &ColumnSelectionSer(&data.original))?;
                map.end()
            }
            FlowData::Multi(entries) => {
                let mut map = s.serialize_map(Some(entries.len()))?;
                for (key, value) in entries.iter() {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
            FlowData::Columns(data) => ColumnSelectionSer(data).serialize(s),
            FlowData::Indexed(data) => {
                let mut map = s.serialize_map(Some(5))?;
                map.serialize_entry("type", "IndexedTable")?;
                map.serialize_entry("indexColumns", &data.index_columns)?;
                map.serialize_entry("indexMap", &MapSer(&data.index_map))?;
                map.serialize_entry("sourceTable", &*data.source_table)?;
                map.serialize_entry("tableName", &data.table_name)?;
                map.end()
            }
            FlowData::Nested(data) => {
                let mut map = s.serialize_map(Some(4))?;
                map.serialize_entry("type", "NestedTableSelection")?;
                map.serialize_entry("rows", &data.rows)?;
                map.serialize_entry("sourceTable", &*data.source_table)?;
                map.serialize_entry("lookupTable", &*data.lookup_table)?;
                map.end()
            }
        }
    }
}

impl FlowPayload for FlowData {
    fn type_tag(&self) -> Option<&str> {
        match self {
            FlowData::Json(json) => json.type_tag(),
            FlowData::Tables(_) => Some("TableSelection"),
            FlowData::Columns(_) => Some("ColumnSelection"),
            FlowData::Changed(_) => Some("ChangedColumnSelection"),
            FlowData::Indexed(_) => Some("IndexedTable"),
            FlowData::Nested(_) => Some("NestedTableSelection"),
            FlowData::Table(_) | FlowData::Multi(_) => None,
        }
    }

    fn handle_output(&self, handle: &str) -> Option<Option<Self>> {
        match self {
            FlowData::Json(json) => json.handle_output(handle).map(|found| found.map(FlowData::Json)),
            FlowData::Multi(entries) => Some(entries.iter().find(|(key, _)| key == handle).map(|(_, value)| value.clone())),
            _ => None,
        }
    }

    fn is_truthy(&self) -> bool {
        self.as_json().is_none_or(Json::is_truthy)
    }

    fn table_selection_parts(&self) -> Option<TableSelectionParts<Self>> {
        match self {
            FlowData::Tables(data) => Some(TableSelectionParts {
                tables: data.tables.iter().cloned().map(FlowData::Table).collect(),
                source_files: data
                    .source_files
                    .iter()
                    .map(|file| (file.get("path").and_then(Json::as_str).map(str::to_string), FlowData::Json(file.clone())))
                    .collect(),
            }),
            FlowData::Json(json) => json.table_selection_parts().map(|parts| TableSelectionParts {
                tables: parts.tables.into_iter().map(FlowData::Json).collect(),
                source_files: parts.source_files.into_iter().map(|(path, file)| (path, FlowData::Json(file))).collect(),
            }),
            _ => None,
        }
    }

    fn build_table_selection(tables: Vec<Self>, source_files: Vec<Self>) -> Self {
        if tables.iter().all(|table| matches!(table, FlowData::Table(_))) && source_files.iter().all(|file| matches!(file, FlowData::Json(_))) {
            return FlowData::Tables(Arc::new(TableSelectionData {
                tables: tables.into_iter().filter_map(|table| if let FlowData::Table(entry) = table { Some(entry) } else { None }).collect(),
                source_files: source_files.into_iter().filter_map(|file| if let FlowData::Json(json) = file { Some(json) } else { None }).collect(),
            }));
        }
        let to_json = |items: Vec<Self>| items.iter().map(FlowPayload::to_node_data_json).collect::<Vec<_>>();
        FlowData::Json(<Json as FlowPayload>::build_table_selection(to_json(tables), to_json(source_files)))
    }

    fn to_node_data_json(&self) -> Json {
        match self {
            FlowData::Json(json) => json.clone(),
            other => serde_json::to_string(other).ok().and_then(|text| Json::parse(&text).ok()).unwrap_or(Json::Null),
        }
    }
}
