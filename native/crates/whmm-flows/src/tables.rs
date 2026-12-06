//! Typed tables (S7-1 step 2b): the Rust form of the TypeScript `PackedFile` a flow's table nodes pass around, read
//! the way `getTableFilesForPackAndTables` reads it, with `resolveEffectiveTableRows` and its taint provenance.
//!
//! **Shape mapping (what `includeNodeData` serialises).** A `PackedTable` becomes the `PackedFile` object after
//! `getPacksTableData`: `name`, `file_size`, `start_pos`, `is_compressed`, then `guid`, `version` and `dbPreamble`
//! (bytes, written as `{"$bytesHex": "..."}` for the harness normaliser) when the preamble was read, `schemaFields`
//! (the amended cells, row after row, each `{name, resolvedKeyValue, type, fields, isKey?}` exactly as the pack viewer
//! shows them: `whmm_core::db::cell_view`) once the table was amended, `tableSchema` (the schema version's own JSON from
//! the request) and `readOnly` / `parseError` for a partly read file. A `TableEntry` is the `DBTablesNodeTable`:
//! `name`, `fileName`, `sourceFile {name, path}`, `table`. The raw decompressed payload stays on the table
//! (`payload`) so a writer can copy a partial or undecodable table's bytes (S7-2); rows are cells with their byte
//! ranges into it.
//!
//! **For S7-2 (Save Changes):** a cell rewritten by Numeric Adjustment, Math Max/Ceil or Merge Changes keeps TypeScript's JS
//! number and its text (`changed.rs`, `Adjusted { resolved, val }`), not a typed `CellValue`. The save must encode `val`
//! as TS `typeToBuffer` does with a JS number in a cell of that column's type (audit B7/B8: `DataView` truncation and
//! `ToInt32` wrap for the integer types, the big-endian `ColourRGB`, `Number(v)` for booleans, the `BigInt` `RangeError`
//! for a non-integer in an `I64`).
//!
//! **Not ported (no observable difference):** `narrowFilesToPacksWithTables` (a pack without the table only adds
//! nothing) and the vanilla DB cache fill (a cache hit and a pack read give the same rows; the cache shape differs in
//! file-level fields only).
use std::collections::HashMap;
use std::sync::Arc;

use serde::ser::{SerializeMap, SerializeSeq};
use serde::{Serialize, Serializer};
use whmm_core::db::cell_view::{resolved_key_value, CellSer, Column, Resolved};
pub use whmm_core::db::Cell;
use whmm_core::db::{parse_db_table_gui_partial, read_preamble, DbVersion};
use whmm_core::js::{cmp_utf16, lower};
use whmm_core::pack::{PackGame, PackReader};
use whmm_core::vanilla_db_cache::reader::{ReadError, TypedColumn, TypedTable, VanillaDbCache, DEFAULT_DECODED_CACHE_BYTES};
use whmm_core::vanilla_pack_index::{query::packs_under_prefix, VanillaPackIndex as VanillaPackIndexFile};
use whmm_core::db::{CellValue, FieldType};

use crate::context::FlowContext;
use crate::json::Json;
use crate::taint::{data_whole, union_taint, DataTaint, PartialSource, TaintScope, TaintSet};

/// A schema version as the request carries it (`tableSchema` serialises the raw JSON) and as the codec reads it.
#[derive(Debug)]
pub struct SchemaVersion {
    pub json: Json,
    pub parsed: DbVersion,
}

/// `DBNameToDBVersions[game][table]`, in the request's order.
pub type SchemaVersions = Arc<Vec<Arc<SchemaVersion>>>;

/// The pack directory: `buildCompactPackIndex` (entries sorted by name, JS order) plus the open reader.
pub struct PackIndexEntry {
    pub name: String,
    pub path: String,
    /// The file the pack was opened from (`path` after the launch's pack substitution).
    pub read_path: String,
    pub file_len: u64,
    pub files: Vec<IndexedFile>,
    reader: PackReader,
    entry_of: Vec<usize>,
}

impl PackIndexEntry {
    /// The decompressed bytes of the entry called `name` (`readPackedFileBuffersFromIndex`).
    pub fn payload_of(&self, name: &str) -> Result<Vec<u8>, String> {
        // The files are sorted by name (JS order): a binary search, then back to the first of equal names.
        let mut position = self.files.binary_search_by(|file| cmp_utf16(&file.name, name)).map_err(|_| "raw payload is unavailable".to_string())?;
        while position > 0 && self.files[position - 1].name == name {
            position -= 1;
        }
        self.reader.read_payload(self.entry_of[position], whmm_core::pack::DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).map_err(|error| error.0)
    }
}

#[derive(Clone, Debug)]
pub struct IndexedFile {
    pub name: String,
    pub file_size: u32,
    pub start_pos: u64,
    pub is_compressed: bool,
}

/// The per-context read caches (a new context drops them: one context per mod, as in TypeScript).
#[derive(Default)]
pub struct TableCaches {
    schemas: HashMap<String, Option<SchemaVersions>>,
    pack_indexes: HashMap<String, Result<Arc<PackIndexEntry>, String>>,
    /// `tableFilesByPackAndTable`: `"<index.path>|<tableName>"`.
    table_files: HashMap<String, Vec<Arc<PackedTable>>>,
    /// The vanilla pack index: which vanilla pack wins each file path (`None`: no vanilla pack on disk).
    vanilla: Option<Option<Arc<VanillaIndex>>>,
    /// The open vanilla DB cache reader (`None`: none was passed, it did not open, or it was found corrupt).
    db_cache: Option<Option<Arc<VanillaDbCache>>>,
    /// The F2b cached vanilla pack index, when the request carries one.
    pack_index_file: Option<Option<Arc<VanillaPackIndexFile>>>,
}

/// `VanillaPackIndex`: the packs of `appData.allVanillaPackNames` that exist, lowest priority first, and for every
/// lowercased file path the pack that wins it (a later pack overwrites an earlier one).
#[derive(Debug)]
pub struct VanillaIndex {
    pub pack_names: Vec<String>,
    pub winner_by_path: HashMap<String, usize>,
}

impl std::fmt::Debug for TableCaches {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TableCaches({} indexes, {} table lists)", self.pack_indexes.len(), self.table_files.len())
    }
}

/// A cell a node built by hand (`{...cell, name}`, an aggregate column, ...): the JS object itself, in property order, so
/// a spread copy that only changes `name` keeps every other key where TypeScript has it. `name` and `resolvedKeyValue`
/// are what the readers use; `resolvedKeyValue` may be a number (Group By stores the number).
#[derive(Clone, Debug, PartialEq)]
pub struct SynthCell(pub Json);

impl SynthCell {
    pub fn name(&self) -> &str {
        self.0.get("name").and_then(Json::as_str).unwrap_or("")
    }

    /// `cell.resolvedKeyValue` as `String(...)` would give it.
    pub fn resolved_text(&self) -> String {
        self.0.get("resolvedKeyValue").map(Json::to_js_string).unwrap_or_default()
    }

    /// `{...cell, name}`: the same cell under another name, the key keeping its position.
    pub fn renamed(&self, name: &str) -> SynthCell {
        let mut json = self.0.clone();
        if let Json::Obj(object) = &mut json {
            object.insert("name", Json::Str(name.to_string()));
        }
        SynthCell(json)
    }
}

/// One cell of a row: a decoded cell (named by the schema column at its position) or a hand-built one (`SynthCell`).
/// A table's rows are all one kind: a node that builds a new schema makes every cell synthetic.
#[derive(Clone, Debug, PartialEq)]
pub enum RowCell {
    Typed(Cell),
    Synth(SynthCell),
}

/// `Cell`s wrapped as a row set.
pub fn typed_cells(rows: Vec<Vec<Cell>>) -> Vec<Vec<RowCell>> {
    rows.into_iter().map(|row| row.into_iter().map(RowCell::Typed).collect()).collect()
}

/// A `PackedFile` of a DB table.
#[derive(Debug)]
pub struct PackedTable {
    pub name: String,
    pub file_size: u32,
    pub start_pos: u64,
    pub is_compressed: bool,
    pub guid: Option<String>,
    pub version: Option<i32>,
    /// `dbPreamble`: the preamble bytes before the row count.
    pub db_preamble: Option<Vec<u8>>,
    pub read_only: bool,
    pub parse_error: Option<String>,
    pub table_schema: Option<Arc<SchemaVersion>>,
    /// `schemaFields` once amended: the complete rows.
    pub rows: Option<Vec<Vec<RowCell>>>,
    /// Cells `chunkSchemaIntoRows` dropped from the end of a hand-built `schemaFields` (fewer than a schema width):
    /// they are not a row for any reader but they are still in the serialised array.
    pub tail: Vec<SynthCell>,
    /// A table a node made up (`{name, schemaFields, tableSchema, file_size: 0, start_pos: 0}`): no `is_compressed`.
    pub hand_built: bool,
    /// The decompressed payload the cells' ranges point into.
    pub payload: Option<Arc<Vec<u8>>>,
    /// `buffer` of a raw file (`{name, file_size, start_pos: 0, buffer}`, what Pack File Operations hands on): no rows.
    pub raw: Option<Arc<Vec<u8>>>,
    /// `entryCount` (Deep Clone sets it on the tables it builds).
    pub entry_count: Option<usize>,
}

impl PackedTable {
    /// `isPartialFile`.
    pub fn is_partial(&self) -> bool {
        self.read_only || self.parse_error.is_some()
    }

    pub fn has_schema_rows(&self) -> bool {
        self.table_schema.is_some() && self.rows.is_some()
    }

    /// The same table with other rows (`cloneTableDataWithRows`).
    pub fn with_rows(&self, rows: Option<Vec<Vec<RowCell>>>) -> PackedTable {
        PackedTable {
            name: self.name.clone(),
            file_size: self.file_size,
            start_pos: self.start_pos,
            is_compressed: self.is_compressed,
            guid: self.guid.clone(),
            version: self.version,
            db_preamble: self.db_preamble.clone(),
            read_only: self.read_only,
            parse_error: self.parse_error.clone(),
            table_schema: self.table_schema.clone(),
            rows,
            tail: Vec::new(),
            hand_built: self.hand_built,
            payload: self.payload.clone(),
            raw: self.raw.clone(),
            entry_count: self.entry_count,
        }
    }

    pub(crate) fn columns(&self) -> Vec<Column> {
        self.table_schema
            .as_ref()
            .map(|schema| {
                schema
                    .parsed
                    .fields
                    .iter()
                    .map(|field| Column { name: field.name.clone(), ty: field.field_type.clone(), is_key: field.is_key })
                    .collect()
            })
            .unwrap_or_default()
    }

    /// `row[column].resolvedKeyValue` as text.
    pub fn resolved(&self, cell: &RowCell) -> String {
        match cell {
            RowCell::Synth(cell) => cell.resolved_text(),
            RowCell::Typed(cell) => {
                let raw = self.payload.as_ref().map(|payload| (payload.as_slice(), cell.range.start));
                match resolved_key_value(&cell.value, raw) {
                    Resolved::Text(text) => text,
                    Resolved::Units(units) => String::from_utf16_lossy(units),
                }
            }
        }
    }

    /// `cell.name` of the cell at `index` in its row: a decoded cell is named by the schema column at its position.
    pub fn cell_name<'a>(&'a self, index: usize, cell: &'a RowCell) -> &'a str {
        match cell {
            RowCell::Synth(cell) => cell.name(),
            RowCell::Typed(_) => self.column_name(index),
        }
    }

    /// `row.find(cell => cell.name === name)`.
    pub fn find_cell<'a>(&'a self, row: &'a [RowCell], name: &str) -> Option<&'a RowCell> {
        row.iter().enumerate().find(|(index, cell)| self.cell_name(*index, cell) == name).map(|(_, cell)| cell)
    }

    /// `{name, schemaFields, tableSchema, file_size: 0, start_pos: 0}`: a table Custom Rows Input or Read TSV made up.
    pub fn hand_built(name: String, schema: Option<Arc<SchemaVersion>>, cells: Vec<SynthCell>) -> PackedTable {
        let blank = PackedTable {
            name,
            file_size: 0,
            start_pos: 0,
            is_compressed: false,
            guid: None,
            version: None,
            db_preamble: None,
            read_only: false,
            parse_error: None,
            table_schema: None,
            rows: None,
            tail: Vec::new(),
            hand_built: true,
            payload: None,
            raw: None,
            entry_count: None,
        };
        blank.with_synthetic_cells(schema, cells)
    }

    /// A table whose `schemaFields` a node built by hand: `cells` flat, as TypeScript keeps them, read back through
    /// `chunkSchemaIntoRows` (rows of the schema's width; fewer cells than a row at the end are dropped from the rows
    /// but stay in what is serialised). `self` supplies everything but the schema and the cells.
    pub fn with_synthetic_cells(&self, schema: Option<Arc<SchemaVersion>>, cells: Vec<SynthCell>) -> PackedTable {
        let width = schema.as_ref().map_or(0, |schema| schema.parsed.fields.len());
        let mut rows: Vec<Vec<RowCell>> = Vec::new();
        let mut tail: Vec<SynthCell> = Vec::new();
        if let Some(row_count) = cells.len().checked_div(width) {
            let whole = row_count * width;
            for (index, cell) in cells.into_iter().enumerate() {
                if index >= whole {
                    tail.push(cell);
                } else if index.is_multiple_of(width) {
                    rows.push(vec![RowCell::Synth(cell)]);
                } else {
                    rows.last_mut().expect("a row was started").push(RowCell::Synth(cell));
                }
            }
        } else {
            tail = cells;
        }
        let mut table = self.with_rows(Some(rows));
        table.table_schema = schema;
        table.tail = tail;
        table
    }

    /// `row.findIndex(cell => cell.name === name)`.
    pub fn find_cell_index(&self, row: &[RowCell], name: &str) -> Option<usize> {
        row.iter().enumerate().find(|(index, cell)| self.cell_name(*index, cell) == name).map(|(index, _)| index)
    }

    /// `String(cell.resolvedKeyValue || "")`: what a join, an index or a group key is built from.
    pub fn key_text(&self, cell: &RowCell) -> String {
        match cell {
            RowCell::Synth(cell) => match cell.0.get("resolvedKeyValue") {
                Some(value) if value.is_truthy() => value.to_js_string(),
                _ => String::new(),
            },
            RowCell::Typed(_) => self.resolved(cell),
        }
    }

    /// The cell as the object TypeScript holds (for `{...cell, name}` copies): a decoded cell is written the way the
    /// pack viewer shows it, a hand-built one is itself.
    pub fn cell_synth(&self, columns: &[Column], index: usize, cell: &RowCell) -> SynthCell {
        match cell {
            RowCell::Synth(cell) => cell.clone(),
            RowCell::Typed(typed) => {
                let Some(column) = columns.get(index) else { return SynthCell(Json::Null) };
                let raw = self.payload.as_ref().map(|payload| (payload.as_slice(), typed.range.start));
                let text = serde_json::to_string(&CellSer { col: column, value: &typed.value, raw, tsv_export: false }).unwrap_or_default();
                SynthCell(Json::parse(&text).unwrap_or(Json::Null))
            }
        }
    }

    /// Every cell of a row as a hand-built one.
    pub fn synth_row(&self, row: &[RowCell]) -> Vec<SynthCell> {
        let columns = self.columns();
        row.iter().enumerate().map(|(index, cell)| self.cell_synth(&columns, index, cell)).collect()
    }

    /// The row count readers see (`getRowsForPackedFile(...).length`).
    pub fn row_count(&self) -> usize {
        self.rows.as_ref().map_or(0, Vec::len)
    }

    /// `getColumnIndexForPackedFile`.
    pub fn column_index(&self, column: &str) -> Option<usize> {
        self.table_schema.as_ref()?.parsed.fields.iter().position(|field| field.name == column)
    }

    pub fn column_name(&self, index: usize) -> &str {
        self.table_schema.as_ref().and_then(|schema| schema.parsed.fields.get(index)).map_or("", |field| field.name.as_str())
    }
}

struct SchemaFieldsSer<'a>(&'a PackedTable);

impl Serialize for SchemaFieldsSer<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let table = self.0;
        let columns = table.columns();
        let rows = table.rows.as_deref().unwrap_or(&[]);
        let mut seq = s.serialize_seq(None)?;
        for row in rows {
            for (index, cell) in row.iter().enumerate() {
                match cell {
                    RowCell::Typed(cell) => {
                        // A typed row pairs cell `i` with schema column `i`; a longer row has nothing to pair with.
                        let Some(column) = columns.get(index) else { continue };
                        let raw = table.payload.as_ref().map(|payload| (payload.as_slice(), cell.range.start));
                        seq.serialize_element(&CellSer { col: column, value: &cell.value, raw, tsv_export: false })?;
                    }
                    RowCell::Synth(cell) => seq.serialize_element(&cell.0)?,
                }
            }
        }
        for cell in &table.tail {
            seq.serialize_element(&cell.0)?;
        }
        seq.end()
    }
}

struct Bytes<'a>(&'a [u8]);

impl Serialize for Bytes<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let hex: String = self.0.iter().map(|byte| format!("{byte:02x}")).collect();
        let mut map = s.serialize_map(Some(1))?;
        map.serialize_entry("$bytesHex", &hex)?;
        map.end()
    }
}

impl Serialize for PackedTable {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("name", &self.name)?;
        map.serialize_entry("file_size", &self.file_size)?;
        map.serialize_entry("start_pos", &(self.start_pos as i64))?;
        if !self.hand_built {
            map.serialize_entry("is_compressed", &self.is_compressed)?;
        }
        if let Some(raw) = &self.raw {
            map.serialize_entry("buffer", &Bytes(raw))?;
        }
        if let Some(count) = self.entry_count {
            map.serialize_entry("entryCount", &count)?;
        }
        if let Some(guid) = &self.guid {
            map.serialize_entry("guid", guid)?;
        }
        if let Some(version) = self.version {
            map.serialize_entry("version", &version)?;
        }
        if let Some(preamble) = &self.db_preamble {
            map.serialize_entry("dbPreamble", &Bytes(preamble))?;
        }
        if self.rows.is_some() {
            map.serialize_entry("schemaFields", &SchemaFieldsSer(self))?;
        }
        if let Some(schema) = &self.table_schema {
            map.serialize_entry("tableSchema", &schema.json)?;
        }
        if self.read_only {
            map.serialize_entry("readOnly", &true)?;
        }
        if let Some(error) = &self.parse_error {
            map.serialize_entry("parseError", error)?;
        }
        map.end()
    }
}

/// `DBTablesNodeTable`.
#[derive(Debug)]
pub struct TableEntry {
    /// `"db\\<table>_tables"`.
    pub name: String,
    pub file_name: String,
    pub source_name: String,
    pub source_path: String,
    pub table: Arc<PackedTable>,
    /// An adjusted copy of `table` that shares its identity in TypeScript (`structuredClone` keeps a table reached
    /// from a column and from `sourceTables` as one object, so adjusting the column shows in `sourceTables` too).
    pub adjusted: Option<Arc<crate::changed::AdjTable>>,
    /// `outputFileName` and `replacesSourcePackPath` (raw files: Pack File Operations).
    pub output: Option<EntryOutput>,
}

/// The two keys a raw entry carries for Save Changes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct EntryOutput {
    pub file_name: Option<String>,
    pub replaces_source_pack_path: Option<String>,
    /// `outputPathPrefix` / `outputPathSuffix`: a non-db payload (a generated loc) names its own folder and extension.
    pub output_path_prefix: Option<String>,
    pub output_path_suffix: Option<String>,
}

impl Serialize for TableEntry {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        map.serialize_entry("name", &self.name)?;
        map.serialize_entry("fileName", &self.file_name)?;
        // A table a node made up has no source pack (`sourceFile: undefined`).
        if !(self.source_name.is_empty() && self.source_path.is_empty()) {
            map.serialize_entry("sourceFile", &SourceFile { name: &self.source_name, path: &self.source_path })?;
        }
        match &self.adjusted {
            Some(adjusted) => map.serialize_entry("table", &**adjusted)?,
            None => map.serialize_entry("table", &*self.table)?,
        }
        if let Some(output) = &self.output {
            if let Some(name) = &output.file_name {
                map.serialize_entry("outputFileName", name)?;
            }
            if let Some(path) = &output.replaces_source_pack_path {
                map.serialize_entry("replacesSourcePackPath", path)?;
            }
            if let Some(prefix) = &output.output_path_prefix {
                map.serialize_entry("outputPathPrefix", prefix)?;
            }
            if let Some(suffix) = &output.output_path_suffix {
                map.serialize_entry("outputPathSuffix", suffix)?;
            }
        }
        map.end()
    }
}

#[derive(Serialize)]
struct SourceFile<'a> {
    name: &'a str,
    path: &'a str,
}

// ---------------------------------------------------------------------------------------------------------------
// Reading

fn parse_db_path(name: &str) -> Option<&str> {
    for root in ["db", "unusedtables"] {
        let Some(rest) = name.strip_prefix(root).and_then(|rest| rest.strip_prefix('\\')) else { continue };
        let separator = rest.find('\\')?;
        if separator < 1 || rest[separator + 1..].is_empty() {
            return None;
        }
        return Some(&rest[..separator]);
    }
    None
}

fn schema_versions(ctx: &mut FlowContext, table: &str) -> Option<SchemaVersions> {
    if let Some(found) = ctx.caches.schemas.get(table) {
        return found.clone();
    }
    let versions = ctx.env.schemas.get(table).and_then(Json::as_arr).map(|list| {
        Arc::new(
            list.iter()
                .filter_map(|json| {
                    DbVersion::from_json(&json.to_json_string()).ok().map(|parsed| Arc::new(SchemaVersion { json: json.clone(), parsed }))
                })
                .collect::<Vec<_>>(),
        )
    });
    ctx.caches.schemas.insert(table.to_string(), versions.clone());
    versions
}

pub fn pack_index(ctx: &mut FlowContext, pack_path: &str) -> Result<Arc<PackIndexEntry>, String> {
    if let Some(found) = ctx.caches.pack_indexes.get(pack_path) {
        return found.clone();
    }
    let built = (|| {
        let game = PackGame::from_id(&ctx.env.app_data.current_game).ok_or_else(|| "Unknown game".to_string())?;
        let read_path = ctx.pack_path_substitutes.get(pack_path).map_or(pack_path, String::as_str);
        let reader = PackReader::open(read_path, game, whmm_core::pack::DEFAULT_MAX_INDEX_BYTES).map_err(|e| e.0)?;
        let index = reader.index();
        let mut order: Vec<usize> = (0..index.entries.len()).collect();
        // `buildCompactPackIndex`: sorted by name, JS order, stable.
        order.sort_by(|a, b| cmp_utf16(&index.entries[*a].name, &index.entries[*b].name));
        let files = order
            .iter()
            .map(|&i| {
                let entry = &index.entries[i];
                IndexedFile { name: entry.name.clone(), file_size: entry.file_size, start_pos: entry.start_pos, is_compressed: entry.is_compressed }
            })
            .collect();
        let name = pack_path.rsplit(['\\', '/']).next().unwrap_or(pack_path).to_string();
        Ok(Arc::new(PackIndexEntry { name, path: pack_path.to_string(), read_path: read_path.to_string(), file_len: index.file_size, files, entry_of: order, reader }))
    })();
    ctx.caches.pack_indexes.insert(pack_path.to_string(), built.clone());
    built
}

/// `resolveParsedDBVersion`: the version the reader parses a file with, or none.
fn resolve_parsed_version(versions: &SchemaVersions, packed: Option<i32>) -> Option<Arc<SchemaVersion>> {
    let found = versions
        .iter()
        .find(|candidate| Some(candidate.parsed.version) == packed)
        .or_else(|| versions.iter().find(|candidate| candidate.parsed.version == 0))?;
    if packed.is_some_and(|version| found.parsed.version < version) {
        return None;
    }
    Some(found.clone())
}

/// `readDBPackedFiles` for one file: the parse state (`guid`, `version`, `dbPreamble`, cells, `readOnly`, `parseError`).
fn blank_table(index: &PackIndexEntry, position: usize) -> PackedTable {
    let file = &index.files[position];
    PackedTable {
        name: file.name.clone(),
        file_size: file.file_size,
        start_pos: file.start_pos,
        is_compressed: file.is_compressed,
        guid: None,
        version: None,
        db_preamble: None,
        read_only: false,
        parse_error: None,
        table_schema: None,
        rows: None,
        tail: Vec::new(),
        hand_built: false,
        payload: None,
        raw: None,
        entry_count: None,
    }
}

/// `readDBPackedFiles` for one file: the parse state read from the pack.
fn read_table(ctx: &mut FlowContext, index: &PackIndexEntry, position: usize) -> PackedTable {
    let file = &index.files[position];
    let mut table = blank_table(index, position);
    let Some(db_name) = parse_db_path(&file.name) else { return table };
    let Some(versions) = schema_versions(ctx, db_name) else { return table };
    let fail = |table: &mut PackedTable, message: String| {
        table.read_only = true;
        table.parse_error = Some(message);
    };
    let available = index.file_len.saturating_sub(file.start_pos).min(u64::from(file.file_size));
    if available != u64::from(file.file_size) {
        let message = format!("Truncated packed file {}: expected {} bytes, got {}", file.name, file.file_size, available);
        fail(&mut table, message);
        return table;
    }
    let payload = match index.reader.read_payload(index.entry_of[position], whmm_core::pack::DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) {
        Ok(bytes) => bytes,
        Err(error) => {
            fail(&mut table, error.0);
            return table;
        }
    };
    let preamble = match read_preamble(&payload) {
        Ok(preamble) => preamble,
        Err(error) => {
            fail(&mut table, error.0);
            return table;
        }
    };
    table.guid = preamble.guid.clone();
    table.version = preamble.version;
    table.db_preamble = Some(payload[..preamble.bytes_len].to_vec());
    let Some(chosen) = resolve_parsed_version(&versions, preamble.version) else {
        table.payload = Some(Arc::new(payload));
        return table;
    };
    if chosen.parsed.fields.iter().any(|field| matches!(field.field_type, whmm_core::db::FieldType::Unknown(_))) {
        table.payload = Some(Arc::new(payload));
        return table;
    }
    match parse_db_table_gui_partial(&payload, &chosen.parsed) {
        Ok(partial) => {
            if let Some(error) = partial.error {
                fail(&mut table, error.0);
            }
            table.rows = Some(typed_cells(partial.table.rows));
        }
        Err(error) => fail(&mut table, error.0),
    }
    table.table_schema = Some(chosen);
    table.payload = Some(Arc::new(payload));
    table
}


fn canonical_lower(path: &str) -> Option<String> {
    std::fs::canonicalize(path).ok().map(|resolved| lower(&resolved.to_string_lossy()))
}

/// `canUseVanillaDbCacheForPack`: the pack is the game's base DB pack in the data folder.
fn is_vanilla_db_pack(ctx: &FlowContext, pack_path: &str) -> bool {
    let Some(name) = crate::nodes::sources::base_pack_name(&ctx.env.app_data.current_game) else { return false };
    let folder = &ctx.env.data_folder;
    if folder.is_empty() {
        return false;
    }
    match (canonical_lower(pack_path), canonical_lower(&crate::paths::join(folder, name))) {
        (Some(left), Some(right)) => left == right,
        _ => false,
    }
}

fn db_cache_reader(ctx: &mut FlowContext) -> Option<Arc<VanillaDbCache>> {
    if let Some(found) = &ctx.caches.db_cache {
        return found.clone();
    }
    let opened = ctx.env.vanilla_db_cache_path.clone().and_then(|path| {
        VanillaDbCache::open_path(std::path::Path::new(&path), None, DEFAULT_DECODED_CACHE_BYTES).ok().map(Arc::new)
    });
    ctx.caches.db_cache = Some(opened.clone());
    opened
}

fn typed_value(ty: &FieldType, column: &TypedColumn, row: usize) -> Option<CellValue> {
    Some(match column {
        TypedColumn::I64(values) => CellValue::I64(values.get(row)?.parse().ok()?),
        TypedColumn::Strings(values) => match ty {
            FieldType::StringU16 => CellValue::StringU16(values.get(row)?.encode_utf16().collect()),
            _ => CellValue::StringU8(values.get(row)?.clone()),
        },
        TypedColumn::OptionalStrings(values, present) => {
            CellValue::OptionalStringU8((*present.get(row)?).then(|| values[row].clone()))
        }
        TypedColumn::Booleans(values) => CellValue::Boolean(u8::from(*values.get(row)?)),
        TypedColumn::Numbers(values) => {
            let value = *values.get(row)?;
            match ty {
                FieldType::I16 => CellValue::I16(value as i16),
                FieldType::F32 => CellValue::F32(value as f32),
                FieldType::F64 => CellValue::F64(value),
                _ => CellValue::I32(value as i32),
            }
        }
    })
}

fn typed_rows(types: &[FieldType], typed: &TypedTable) -> Option<Vec<Vec<Cell>>> {
    let mut rows = Vec::with_capacity(typed.row_count);
    for row in 0..typed.row_count {
        let mut cells = Vec::with_capacity(typed.columns.len());
        for (field_index, (ty, (_, column))) in types.iter().zip(&typed.columns).enumerate() {
            cells.push(Cell { field_index, range: 0..0, value: typed_value(ty, column, row)? });
        }
        rows.push(cells);
    }
    Some(rows)
}

enum Fill {
    Served,
    NotServed,
    Corrupt(String),
}

/// `fillPackedFileFromReader`.
fn fill_from_reader(ctx: &mut FlowContext, reader: &VanillaDbCache, table: &mut PackedTable) -> Fill {
    let Some(meta) = reader.table_meta(&table.name).cloned() else { return Fill::NotServed };
    let typed = match reader.typed_table(&table.name) {
        Ok(Some(typed)) => typed,
        Ok(None) => return Fill::NotServed,
        Err(ReadError::Integrity(block)) => return Fill::Corrupt(ReadError::Integrity(block).message()),
        Err(_) => return Fill::NotServed,
    };
    // The version marker drives which schema the caller resolves, so it is restored first.
    let previous = table.version;
    table.version = meta.packed_file_version.map(|version| version as i32);
    let Some(viewer) = get_db_version(ctx, table) else {
        table.version = previous;
        return Fill::NotServed;
    };
    // `describeSchemaDisagreement`
    let fields = &viewer.parsed.fields;
    let disagrees = fields.len() != meta.columns.len()
        || fields.iter().zip(&meta.columns).any(|(field, column)| field.name != column.name || field.field_type.name() != column.field_type);
    if disagrees {
        table.version = previous;
        return Fill::NotServed;
    }
    let types: Vec<FieldType> = fields.iter().map(|field| field.field_type.clone()).collect();
    let Some(rows) = typed_rows(&types, &typed) else {
        table.version = previous;
        return Fill::NotServed;
    };
    table.rows = Some(typed_cells(rows));
    if meta.guid.is_some() {
        table.guid = meta.guid.clone();
    }
    Fill::Served
}

/// `fillVanillaTablesFromCache`: fills what the cache serves in place and returns the table prefixes that still have
/// to be read from the pack (all of them when there is no usable cache).
fn fill_from_vanilla_cache(ctx: &mut FlowContext, index: &PackIndexEntry, tables: &mut [PackedTable], prefixes: &[String]) -> Vec<String> {
    let all = || prefixes.to_vec();
    if !is_vanilla_db_pack(ctx, &index.path) {
        return all();
    }
    let Some(reader) = db_cache_reader(ctx) else { return all() };
    if !reader.meta().db_pack_path.as_deref().is_some_and(|path| canonical_lower(path).is_some() && canonical_lower(path) == canonical_lower(&index.path)) {
        return all();
    }
    let mut unserved = Vec::new();
    for prefix in prefixes {
        // Completeness is defined by the pack index: a table the cache skipped forces the pack read.
        let slots: Vec<usize> = (0..tables.len()).filter(|&slot| tables[slot].name.starts_with(prefix.as_str()) && parse_db_path(&tables[slot].name).is_some()).collect();
        if slots.is_empty() {
            continue;
        }
        let mut served_all = true;
        for slot in slots {
            if tables[slot].rows.is_some() {
                continue;
            }
            match fill_from_reader(ctx, &reader, &mut tables[slot]) {
                Fill::Served => {}
                Fill::NotServed => served_all = false,
                Fill::Corrupt(reason) => {
                    // The reader is dropped for the rest of the request and the adapter runs TS's discard.
                    ctx.caches.db_cache = Some(None);
                    ctx.vanilla_db_cache_corrupt = Some(reason);
                    return all();
                }
            }
        }
        if !served_all {
            unserved.push(prefix.clone());
        }
    }
    unserved
}

/// `getDBVersion` (for a DB table; loc files are not read by these nodes).
fn get_db_version(ctx: &mut FlowContext, table: &PackedTable) -> Option<Arc<SchemaVersion>> {
    let db_name = parse_db_path(&table.name)?;
    let versions = schema_versions(ctx, db_name)?;
    let found = versions
        .iter()
        .find(|candidate| Some(candidate.parsed.version) == table.version)
        .or_else(|| versions.iter().find(|candidate| candidate.parsed.version == 0))
        .or_else(|| versions.first())?
        .clone();
    if let Some(version) = table.version {
        if found.parsed.version < version {
            return None;
        }
    }
    Some(found)
}

/// `getPacksTableData` over the files of one pack for the requested table names: amends the cells and sets the
/// schema. A table no schema version fits ends the whole pass, as `return` does in the TypeScript.
fn amend_tables(ctx: &mut FlowContext, tables: &mut [PackedTable], table_names: &[String]) {
    for table_name in table_names {
        for table in tables.iter_mut().filter(|table| table.name.starts_with(table_name.as_str())) {
            let Some(version) = get_db_version(ctx, table) else { return };
            // `isUndecodableDBTable`: nothing was read and the reader says no version can decode it.
            if table.rows.is_none() {
                let db_versions = parse_db_path(&table.name).and_then(|name| schema_versions(ctx, name));
                let resolved = db_versions.as_ref().and_then(|versions| resolve_parsed_version(versions, table.version));
                let unsupported = resolved.as_ref().is_some_and(|v| v.parsed.fields.iter().any(|f| matches!(f.field_type, whmm_core::db::FieldType::Unknown(_))));
                let undecodable = match (&db_versions, &resolved) {
                    (None, _) => false,
                    (Some(_), Some(_)) => unsupported,
                    (Some(_), None) => table.db_preamble.is_some(),
                };
                if undecodable {
                    table.table_schema = Some(version);
                    continue;
                }
            }
            // A table whose rows were never read counts as no rows (`chunkSchemaIntoRows(undefined)`).
            if table.rows.is_none() {
                table.rows = Some(Vec::new());
            }
            table.table_schema = Some(version);
        }
    }
}

/// The source pack's name and path, and the matching tables per requested table name.
pub type MatchingTables = (String, String, Vec<Vec<Arc<PackedTable>>>);

/// `getTableFilesForPackAndTables` (with an execution context): the matching tables of one pack per table name, read
/// once per `(pack, table)` and cached. Partial tables are recorded on the node's scope every time.
pub fn get_table_files_for_pack_and_tables(
    ctx: &mut FlowContext,
    scope: &mut TaintScope,
    pack_path: &str,
    table_names: &[String],
) -> Result<MatchingTables, String> {
    let (index, matching) = read_pack_tables(ctx, pack_path, table_names)?;
    for table in matching.iter().flatten().filter(|table| table.is_partial()) {
        scope.record_partial_file(partial_source(table, Some(&index.path)));
    }
    Ok((index.name.clone(), index.path.clone(), matching))
}

/// A pack's directory and the matching tables per requested name.
pub type PackTables = (Arc<PackIndexEntry>, Vec<Vec<Arc<PackedTable>>>);

/// `getPacksTableData` plus the context's table cache for one pack, without recording partial files on a node (what
/// Save Changes does when it reads an earlier output pack back).
pub fn read_pack_tables(
    ctx: &mut FlowContext,
    pack_path: &str,
    table_names: &[String],
) -> Result<PackTables, String> {
    let index = pack_index(ctx, pack_path)?;
    let missing: Vec<String> =
        table_names.iter().filter(|name| !ctx.caches.table_files.contains_key(&format!("{}|{}", index.path, name))).cloned().collect();
    if !missing.is_empty() {
        // Indexed files of every missing table, one per name (a later duplicate replaces the value, keeps the place).
        let mut positions: Vec<usize> = Vec::new();
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for name in &missing {
            for (position, file) in index.files.iter().enumerate() {
                if !file.name.starts_with(name.as_str()) {
                    continue;
                }
                match by_name.get(file.name.as_str()) {
                    Some(&slot) => positions[slot] = position,
                    None => {
                        by_name.insert(file.name.as_str(), positions.len());
                        positions.push(position);
                    }
                }
            }
        }
        let mut tables: Vec<PackedTable> = positions.iter().map(|&position| blank_table(&index, position)).collect();
        // The base DB pack is served from the vanilla DB cache when TS ensured one; whatever it cannot serve is read from the pack.
        let unserved = fill_from_vanilla_cache(ctx, &index, &mut tables, &missing);
        for (slot, &position) in positions.iter().enumerate() {
            if unserved.iter().any(|prefix| tables[slot].name.starts_with(prefix.as_str())) {
                tables[slot] = read_table(ctx, &index, position);
            }
        }
        amend_tables(ctx, &mut tables, &missing);
        let shared: Vec<Arc<PackedTable>> = tables.into_iter().map(Arc::new).collect();
        for name in &missing {
            let matching = shared
                .iter()
                .filter(|table| table.name == *name || table.name.starts_with(&format!("{name}\\")))
                .cloned()
                .collect();
            ctx.caches.table_files.insert(format!("{}|{}", index.path, name), matching);
        }
    }
    let matching: Vec<Vec<Arc<PackedTable>>> =
        table_names.iter().map(|name| ctx.caches.table_files.get(&format!("{}|{}", index.path, name)).cloned().unwrap_or_default()).collect();
    Ok((index, matching))
}

/// `partialSourceOf`.
pub fn partial_source(table: &PackedTable, pack: Option<&str>) -> PartialSource {
    PartialSource {
        file: table.name.clone(),
        pack: pack.map(str::to_string),
        reason: table.parse_error.clone().unwrap_or_else(|| "table is read-only".into()),
        unverified: None,
    }
}

pub(crate) fn pack_index_file(ctx: &mut FlowContext) -> Option<Arc<VanillaPackIndexFile>> {
    if let Some(found) = &ctx.caches.pack_index_file {
        return found.clone();
    }
    let opened = ctx.env.vanilla_pack_index.as_ref().and_then(|arg| {
        let path = arg.path.as_deref()?;
        let index = VanillaPackIndexFile::open_path(std::path::Path::new(path)).ok()?;
        confirmed_index(&index, arg).then(|| Arc::new(index))
    });
    ctx.caches.pack_index_file = Some(opened.clone());
    opened
}

fn confirmed_index(index: &VanillaPackIndexFile, arg: &crate::context::VanillaPackIndexArg) -> bool {
    index.is_current(&arg.identity)
}

/// `collectVanillaFilesUnderPrefix`: `(normalised path, winning pack)` in rank order, from the F2b index file when TypeScript
/// handed one over, else from the vanilla packs themselves.
pub(crate) fn vanilla_files_under_prefix(ctx: &mut FlowContext, prefix: &str) -> Vec<(String, String)> {
    if let Some(index) = pack_index_file(ctx) {
        return whmm_core::vanilla_pack_index::query::files_under_prefix(&index, prefix)
            .into_iter()
            .map(|(name, pack)| (String::from_utf16_lossy(&name), pack.to_string()))
            .collect();
    }
    let Some(index) = vanilla_index(ctx) else { return Vec::new() };
    let normalized = normalize_vanilla_path(prefix);
    let mut found: Vec<(String, String)> = index
        .winner_by_path
        .iter()
        .filter(|(path, _)| path.starts_with(&normalized))
        .map(|(path, id)| (path.clone(), index.pack_names[*id].clone()))
        .collect();
    found.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
    found
}

/// `collectVanillaFilesMatching`: `(normalised path, winning pack)` for every vanilla file `matches` accepts, in rank order.
pub(crate) fn vanilla_files_matching(ctx: &mut FlowContext, matches: &dyn Fn(&str) -> bool) -> Vec<(String, String)> {
    if let Some(index) = pack_index_file(ctx) {
        return whmm_core::vanilla_pack_index::query::files_matching(&index, |path| matches(&String::from_utf16_lossy(path)))
            .into_iter()
            .map(|(name, pack)| (String::from_utf16_lossy(&name), pack.to_string()))
            .collect();
    }
    let Some(index) = vanilla_index(ctx) else { return Vec::new() };
    let mut found: Vec<(String, String)> =
        index.winner_by_path.iter().filter(|(path, _)| matches(path)).map(|(path, id)| (path.clone(), index.pack_names[*id].clone())).collect();
    found.sort_by(|a, b| cmp_utf16(&a.0, &b.0));
    found
}

/// Whether TypeScript's `getVanillaPackIndex()` would return an index (the F2b file, or vanilla packs on disk).
pub(crate) fn has_vanilla_pack_index(ctx: &mut FlowContext) -> bool {
    pack_index_file(ctx).is_some() || vanilla_index(ctx).is_some()
}

/// `findVanillaPackContaining(index, path)`: the name of the vanilla pack the game would load `path` from.
pub(crate) fn vanilla_pack_containing(ctx: &mut FlowContext, path: &str) -> Option<String> {
    if let Some(index) = pack_index_file(ctx) {
        return whmm_core::vanilla_pack_index::query::find_pack_containing(&index, path).map(str::to_string);
    }
    let index = vanilla_index(ctx)?;
    index.winner_by_path.get(&normalize_vanilla_path(path)).map(|id| index.pack_names[*id].clone())
}

fn vanilla_index(ctx: &mut FlowContext) -> Option<Arc<VanillaIndex>> {
    if let Some(found) = &ctx.caches.vanilla {
        return found.clone();
    }
    let game = PackGame::from_id(&ctx.env.app_data.current_game);
    let folder = ctx.env.data_folder.clone();
    let mut pack_names = Vec::new();
    let mut winner_by_path: HashMap<String, usize> = HashMap::new();
    if let (Some(game), false) = (game, folder.is_empty()) {
        for name in ctx.env.app_data.all_vanilla_pack_names.clone() {
            let path = crate::paths::join(&folder, &name);
            if !std::path::Path::new(&path).exists() {
                continue;
            }
            let Ok(reader) = PackReader::open(&path, game, whmm_core::pack::DEFAULT_MAX_INDEX_BYTES) else { continue };
            let id = pack_names.len();
            pack_names.push(name.clone());
            for entry in &reader.index().entries {
                winner_by_path.insert(normalize_vanilla_path(&entry.name), id);
            }
        }
    }
    let built = if pack_names.is_empty() { None } else { Some(Arc::new(VanillaIndex { pack_names, winner_by_path })) };
    ctx.caches.vanilla = Some(built.clone());
    built
}

/// `normalizeVanillaPackPath`.
fn normalize_vanilla_path(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

/// `narrowFilesToPacksWithTables`: with two or more vanilla packs in the list, only the vanilla packs that win a file
/// under one of the table prefixes are read (a pack whose copy of the table is overwritten by a later vanilla pack adds
/// nothing the game would load).
pub fn narrow_files_to_packs_with_tables(ctx: &mut FlowContext, files: &[Json], table_names: &[String]) -> Vec<Json> {
    if files.len() < 2 || table_names.is_empty() {
        return files.to_vec();
    }
    let folder = ctx.env.data_folder.clone();
    let vanilla_paths: std::collections::HashSet<String> = if folder.is_empty() {
        Default::default()
    } else {
        ctx.env
            .app_data
            .all_vanilla_pack_names
            .iter()
            .map(|name| crate::paths::join(&folder, name))
            .filter(|path| std::path::Path::new(path).exists())
            .map(|path| lower(&path))
            .collect()
    };
    let path_of = |file: &Json| file.get("path").map(Json::to_js_string).unwrap_or_default();
    let vanilla_count = files.iter().filter(|file| vanilla_paths.contains(&lower(&path_of(file)))).count();
    if vanilla_count < 2 {
        return files.to_vec();
    }
    let mut with_tables: std::collections::HashSet<String> = std::collections::HashSet::new();
    if let Some(index_file) = pack_index_file(ctx) {
        // The app's cached index: which vanilla pack wins a file under each table prefix.
        for table in table_names {
            for name in packs_under_prefix(&index_file, table) {
                with_tables.insert(lower(name));
            }
        }
        return files
            .iter()
            .filter(|file| {
                let path = lower(&path_of(file));
                !vanilla_paths.contains(&path) || with_tables.contains(crate::paths::basename(&path))
            })
            .cloned()
            .collect();
    }
    let Some(index) = vanilla_index(ctx) else { return files.to_vec() };
    for table in table_names {
        let prefix = normalize_vanilla_path(table);
        for (path, &pack) in &index.winner_by_path {
            if path.starts_with(&prefix) {
                with_tables.insert(lower(&index.pack_names[pack]));
            }
        }
    }
    files
        .iter()
        .filter(|file| {
            let path = lower(&path_of(file));
            !vanilla_paths.contains(&path) || with_tables.contains(crate::paths::basename(&path))
        })
        .cloned()
        .collect()
}

impl TableCaches {
    pub fn clear(&mut self) {
        *self = TableCaches::default();
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Effective rows

fn normalize_file_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut previous_separator = false;
    for ch in name.chars() {
        let separator = ch == '\\' || ch == '/';
        if separator {
            if !previous_separator {
                out.push('\\');
            }
        } else {
            out.push(ch);
        }
        previous_separator = separator;
    }
    lower(&out)
}

fn logical_table_name(name: &str) -> String {
    let normalized = normalize_file_name(name);
    let mut parts = normalized.split('\\');
    let (folder, table) = (parts.next(), parts.next());
    match (folder, table) {
        (Some("db"), Some(table)) if !table.is_empty() => format!("db\\{table}"),
        _ => normalized,
    }
}

/// What partly read files do to the result of `resolve_effective_table_rows` (`EffectiveRowProvenance`).
#[derive(Debug, Default)]
pub struct EffectiveRowProvenance {
    /// For each returned table, the index of the input entry it came from.
    pub source_index: Vec<usize>,
    /// For each INPUT entry: taint of itself and of every partial file that could have beaten it.
    pub input_taint: Vec<TaintSet>,
    /// Taint of partial entries that vanished and left nothing of their logical table behind.
    pub ghost: TaintSet,
}

struct Prepared<'a> {
    entry: &'a TableEntry,
    key_columns: Vec<usize>,
    logical: String,
    normalized: String,
    has_schema_rows: bool,
}

fn key_of(prepared: &Prepared<'_>, row: &[RowCell]) -> Option<String> {
    if prepared.key_columns.is_empty() {
        return None;
    }
    let table = &prepared.entry.table;
    let mut pairs = Vec::new();
    for &column in &prepared.key_columns {
        let name = table.column_name(column);
        // `row.find(cell => cell.name === keyField.name)`: the first cell of that name.
        let cell = table.find_cell(row, name)?;
        pairs.push(Json::Arr(vec![Json::Str(name.to_string()), Json::Str(table.resolved(cell))]));
    }
    Some(Json::Arr(pairs).to_json_string())
}

/// `resolveEffectiveTableRows`: the rows the game would expose from a set of table entries.
pub fn resolve_effective_table_rows(entries: &[Arc<TableEntry>], provenance: &mut EffectiveRowProvenance) -> Vec<Arc<TableEntry>> {
    let prepared: Vec<Prepared<'_>> = entries
        .iter()
        .map(|entry| {
            let table = &entry.table;
            let key_columns = table
                .table_schema
                .as_ref()
                .map(|schema| schema.parsed.fields.iter().enumerate().filter(|(_, field)| field.is_key).map(|(index, _)| index).collect())
                .unwrap_or_default();
            Prepared {
                entry,
                key_columns,
                logical: logical_table_name(&table.name),
                normalized: normalize_file_name(&table.name),
                has_schema_rows: table.has_schema_rows(),
            }
        })
        .collect();

    // identity -> (table index, row index, normalized file name)
    let mut winners: HashMap<String, (usize, usize, String)> = HashMap::new();
    for (table_index, item) in prepared.iter().enumerate() {
        if !item.has_schema_rows || item.key_columns.is_empty() {
            continue;
        }
        for (row_index, row) in item.entry.table.rows.as_deref().unwrap_or(&[]).iter().enumerate() {
            let Some(key) = key_of(item, row) else { continue };
            let identity = Json::Arr(vec![Json::Str(item.logical.clone()), Json::Str(key)]).to_json_string();
            let replace = match winners.get(&identity) {
                None => true,
                // Lower lexical filename wins; equality keeps the earlier row.
                Some((_, _, current)) => cmp_utf16(&item.normalized, current) == std::cmp::Ordering::Less,
            };
            if replace {
                winners.insert(identity, (table_index, row_index, item.normalized.clone()));
            }
        }
    }

    // Worked out before any table is dropped for having no rows.
    let entry_taint: Vec<TaintSet> = prepared
        .iter()
        .map(|item| {
            if item.entry.table.is_partial() {
                vec![partial_source(&item.entry.table, Some(&item.entry.source_path))]
            } else {
                Vec::new()
            }
        })
        .collect();
    let mut partial_by_logical: HashMap<&str, Vec<usize>> = HashMap::new();
    for (index, item) in prepared.iter().enumerate() {
        if item.entry.table.is_partial() {
            partial_by_logical.entry(item.logical.as_str()).or_default().push(index);
        }
    }
    provenance.input_taint = prepared
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let Some(peers) = partial_by_logical.get(item.logical.as_str()) else { return Vec::new() };
            let competes = item.has_schema_rows && !item.key_columns.is_empty();
            let mut sources: Vec<&[PartialSource]> = vec![&entry_taint[index]];
            if competes {
                for &peer_index in peers {
                    if peer_index == index {
                        continue;
                    }
                    let peer = &prepared[peer_index];
                    // A partial file with no schema cannot say whether it had keys: assume it did.
                    let peer_competes = peer.entry.table.table_schema.is_none() || !peer.key_columns.is_empty();
                    if !peer_competes {
                        continue;
                    }
                    let order = cmp_utf16(&peer.normalized, &item.normalized);
                    let beats = order == std::cmp::Ordering::Less || (order == std::cmp::Ordering::Equal && peer_index < index);
                    if beats {
                        sources.push(&entry_taint[peer_index]);
                    }
                }
            }
            union_taint(&sources)
        })
        .collect();
    provenance.source_index = Vec::new();
    provenance.ghost = Vec::new();

    let mut result: Vec<Arc<TableEntry>> = Vec::new();
    for (table_index, item) in prepared.iter().enumerate() {
        let table = &item.entry.table;
        if !item.has_schema_rows {
            // No schema data means no safe row extraction rule: preserve the entry.
            result.push(clone_entry(item.entry, table.with_rows(None)));
            provenance.source_index.push(table_index);
            continue;
        }
        let rows = table.rows.as_deref().unwrap_or(&[]);
        let retained: Vec<Vec<RowCell>> = if item.key_columns.is_empty() {
            rows.to_vec()
        } else {
            rows.iter()
                .enumerate()
                .filter(|(row_index, row)| {
                    let Some(key) = key_of(item, row) else { return true };
                    let identity = Json::Arr(vec![Json::Str(item.logical.clone()), Json::Str(key)]).to_json_string();
                    winners.get(&identity).is_some_and(|(winner_table, winner_row, _)| *winner_table == table_index && winner_row == row_index)
                })
                .map(|(_, row)| row.clone())
                .collect()
        };
        // A table entry that lost all of its rows is not emitted.
        if !retained.is_empty() {
            result.push(clone_entry(item.entry, table.with_rows(Some(retained))));
            provenance.source_index.push(table_index);
        }
    }

    let surviving: std::collections::HashSet<usize> = provenance.source_index.iter().copied().collect();
    let surviving_logical: std::collections::HashSet<&str> = provenance.source_index.iter().map(|&index| prepared[index].logical.as_str()).collect();
    let vanished: Vec<&[PartialSource]> = prepared
        .iter()
        .enumerate()
        .filter(|(index, item)| !surviving.contains(index) && item.entry.table.is_partial() && !surviving_logical.contains(item.logical.as_str()))
        .map(|(index, _)| provenance.input_taint[index].as_slice())
        .collect();
    provenance.ghost = union_taint(&vanished);
    result
}

fn clone_entry(entry: &TableEntry, table: PackedTable) -> Arc<TableEntry> {
    Arc::new(TableEntry {
        name: entry.name.clone(),
        file_name: entry.file_name.clone(),
        source_name: entry.source_name.clone(),
        source_path: entry.source_path.clone(),
        table: Arc::new(table),
        adjusted: None,
        output: None,
    })
}

/// `narrowTableSelectionTaint`: per-entry taint of a Table Selection result; every read is accounted for here.
pub fn narrow_table_selection_taint(scope: &mut TaintScope, provenance: &EffectiveRowProvenance) {
    let base = data_whole(scope.current_single_input());
    let tables: Vec<TaintSet> = provenance.source_index.iter().map(|&index| provenance.input_taint[index].clone()).collect();
    let ghost = if provenance.ghost.is_empty() { None } else { Some(provenance.ghost.clone()) };
    scope.set_narrowed_output(crate::taint::ResultTaint::data(DataTaint { base, tables: Some(tables), ghost }), true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::{AppData, FlowEnvironment, ModRef, RunKind, VanillaPackIndexArg};
    use crate::determinism::Determinism;
    use whmm_core::db::CellValue;
    use whmm_core::pack::PackGame;
    use whmm_core::pack_write::{write_pack_sorted, PackType, PackWriteEntry};
    use whmm_core::vanilla_pack_index::PackIndexIdentity;

    fn test_index_bytes(identity: &str) -> Vec<u8> {
        // A structurally valid one-entry WVPI, matching the core reader fixture layout.
        let mut bytes = Vec::new();
        let path = b"ui\\icons\\fixture.png";
        let mut block = vec![0, path.len() as u8];
        block.extend(path);
        let name = "old.pack";
        for word in [0x5756_5049u32, 2, identity.len() as u32, 1, block.len() as u32, 4, 2, name.len() as u32] {
            bytes.extend(word.to_le_bytes());
        }
        bytes.extend(identity.as_bytes());
        bytes.extend(block);
        bytes.extend(0u32.to_le_bytes());
        bytes.extend(0u16.to_le_bytes());
        bytes.extend(name.as_bytes());
        bytes
    }

    fn index_arg_for_data(path: Option<&str>, manifest_mtime_ms: f64, data_folder: &str) -> VanillaPackIndexArg {
        VanillaPackIndexArg {
            identity: PackIndexIdentity {
                game: "wh3".into(),
                data_folder: data_folder.into(),
                manifest_size: 10.0,
                manifest_mtime_ms,
                pack_count: 1.0,
            },
            path: path.map(str::to_string),
        }
    }

    #[test]
    fn flow_lookup_uses_matching_wvpi_but_stale_and_unconfirmed_files_scan_actual_vanilla_packs() {
        let root = std::env::temp_dir().join(format!("whmm-flow-wvpi-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        let data = root.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let actual_pack = data.join("actual.pack");
        write_pack_sorted(
            actual_pack.to_str().unwrap(),
            PackGame::Wh3,
            vec![PackWriteEntry::buffer("ui\\icons\\fixture.png", vec![1], false)],
            &[],
            PackType::Mod,
        )
        .unwrap();
        let data_folder = data.to_string_lossy().to_string();
        let stored_identity = format!(r#"{{"game":"wh3","dataFolder":{},"manifestSize":10,"manifestMtimeMs":1.5,"packCount":1}}"#, serde_json::to_string(&data_folder).unwrap());
        let index_path = root.join("vanilla.wvpi");
        let compressed = whmm_core::zstd_codec::compress(&test_index_bytes(&stored_identity), 1).unwrap();
        std::fs::write(&index_path, compressed).unwrap();

        let run = |arg: Option<VanillaPackIndexArg>| {
            let env = FlowEnvironment {
                kind: RunKind::Manual,
                game_path: root.to_string_lossy().to_string(),
                data_folder: data_folder.clone(),
                mods_folder: String::new(),
                app_data: AppData {
                    current_game: "wh3".into(),
                    enabled_mods: Vec::new(),
                    all_mods: Vec::new(),
                    all_vanilla_pack_names: vec!["actual.pack".into()],
                    modders_prefix: String::new(),
                },
                schemas: Json::Obj(Default::default()),
                default_table_versions: Json::Obj(Default::default()),
                mod_load_order: Vec::new(),
                native_patch_packs: Vec::<ModRef>::new(),
                deep_clone_references: Json::Obj(Default::default()),
                vanilla_db_cache_path: None,
                vanilla_pack_index: arg,
                onnx_runtime_path: None,
            };
            let mut ctx = FlowContext::new(Arc::new(env), Determinism::from_spec(None, 0).unwrap());
            vanilla_files_under_prefix(&mut ctx, "ui\\icons")
        };

        let path = index_path.to_string_lossy().to_string();
        assert_eq!(run(Some(index_arg_for_data(Some(&path), 1.5, &data_folder))), [("ui\\icons\\fixture.png".into(), "old.pack".into())]);
        assert_eq!(run(Some(index_arg_for_data(Some(&path), 2.5, &data_folder))), [("ui\\icons\\fixture.png".into(), "actual.pack".into())]);
        assert_eq!(run(Some(index_arg_for_data(None, 1.5, &data_folder))), [("ui\\icons\\fixture.png".into(), "actual.pack".into())]);
        assert_eq!(run(None), [("ui\\icons\\fixture.png".into(), "actual.pack".into())]);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn schema() -> Arc<SchemaVersion> {
        let json = Json::parse(
            r#"{"version":1,"fields":[{"name":"key","field_type":"StringU8","is_key":true,"is_reference":null},{"name":"value","field_type":"I32","is_key":false,"is_reference":null}]}"#,
        )
        .unwrap();
        let parsed = DbVersion::from_json(&json.to_json_string()).unwrap();
        Arc::new(SchemaVersion { json, parsed })
    }

    fn row(key: &str, value: i32) -> Vec<RowCell> {
        vec![
            RowCell::Typed(Cell { field_index: 0, range: 0..0, value: CellValue::StringU8(key.into()) }),
            RowCell::Typed(Cell { field_index: 1, range: 0..0, value: CellValue::I32(value) }),
        ]
    }

    fn entry(file: &str, rows: Vec<Vec<RowCell>>, partial: bool) -> Arc<TableEntry> {
        Arc::new(TableEntry {
            name: "db\\units_tables".into(),
            file_name: file.into(),
            source_name: "m.pack".into(),
            source_path: "M\\m.pack".into(),
            adjusted: None,
            output: None,
            table: Arc::new(PackedTable {
                name: file.into(),
                file_size: 1,
                start_pos: 0,
                is_compressed: false,
                guid: None,
                version: Some(1),
                db_preamble: None,
                read_only: partial,
                parse_error: partial.then(|| "cut off".to_string()),
                table_schema: Some(schema()),
                rows: Some(rows),
                tail: Vec::new(),
                hand_built: false,
                payload: None,
                raw: None,
                entry_count: None,
            }),
        })
    }

    fn synth(name: &str, resolved: Json) -> SynthCell {
        let mut object = crate::json::JsonObject::new();
        object.insert("name", Json::Str(name.into()));
        object.insert("resolvedKeyValue", resolved);
        SynthCell(Json::Obj(object))
    }

    /// A hand-built table is read back in rows of the schema's width, a short tail stays in the serialised cells, and
    /// a cell is named by itself, not by the schema column at its position.
    #[test]
    fn synthetic_cells_are_chunked_by_the_schema_width_and_named_by_themselves() {
        let base = entry("db\\units_tables\\a", Vec::new(), false);
        let cells = vec![
            synth("units_key", Json::Str("a".into())),
            synth("units_value", Json::Num(2.5)),
            synth("lone", Json::Str("x".into())),
        ];
        let table = base.table.with_synthetic_cells(Some(schema()), cells);
        assert_eq!(table.row_count(), 1, "the second row is short, so it is not a row");
        let row = &table.rows.as_ref().unwrap()[0];
        assert_eq!(table.cell_name(1, &row[1]), "units_value", "the cell's own name, not the schema column `value`");
        assert_eq!(table.resolved(&row[1]), "2.5", "a number reads as JS prints it");
        assert!(table.find_cell(row, "value").is_none() && table.find_cell(row, "units_key").is_some());
        let json = serde_json::to_value(&table).unwrap();
        assert_eq!(json["schemaFields"].as_array().unwrap().len(), 3, "the dropped cells are still serialised");
        assert_eq!(json["schemaFields"][1]["resolvedKeyValue"], serde_json::json!(2.5));
        let filtered = table.with_rows(table.rows.clone());
        assert_eq!(serde_json::to_value(&filtered).unwrap()["schemaFields"].as_array().unwrap().len(), 2, "rebuilt rows drop the tail");
    }

    fn keys(entry: &TableEntry) -> Vec<String> {
        entry.table.rows.as_ref().unwrap().iter().map(|row| entry.table.resolved(&row[0])).collect()
    }

    #[test]
    fn the_lower_file_name_wins_a_key_and_ties_keep_the_first_entry() {
        let entries = vec![
            entry("db\\units_tables\\zz_mod", vec![row("a", 1), row("b", 2)], false),
            entry("db\\units_tables\\aa_mod", vec![row("a", 9)], false),
            entry("DB\\units_tables\\ZZ_MOD", vec![row("b", 3), row("c", 4)], false),
        ];
        let mut provenance = EffectiveRowProvenance::default();
        let out = resolve_effective_table_rows(&entries, &mut provenance);
        // `a` goes to aa_mod; `b` stays with the first zz_mod (equal normalised names keep the earlier entry).
        assert_eq!(out.iter().map(|e| keys(e)).collect::<Vec<_>>(), vec![vec!["b"], vec!["a"], vec!["c"]]);
        assert_eq!(provenance.source_index, vec![0, 1, 2]);
        // A table that lost every row is not emitted.
        let lost = vec![entry("db\\units_tables\\aa", vec![row("a", 1)], false), entry("db\\units_tables\\zz", vec![row("a", 2)], false)];
        let out = resolve_effective_table_rows(&lost, &mut EffectiveRowProvenance::default());
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].file_name, "db\\units_tables\\aa");
    }

    #[test]
    fn a_partial_peer_that_could_win_taints_the_complete_table_and_a_vanished_one_becomes_ghost() {
        let entries = vec![
            entry("db\\units_tables\\zz", vec![row("a", 1)], false),
            entry("db\\units_tables\\aa", vec![], true),
        ];
        let mut provenance = EffectiveRowProvenance::default();
        let out = resolve_effective_table_rows(&entries, &mut provenance);
        assert_eq!(out.len(), 1);
        // The complete table is tainted by the partial `aa`, which sorts first and could have won its rows.
        assert_eq!(provenance.input_taint[0].len(), 1);
        assert_eq!(provenance.input_taint[0][0].file, "db\\units_tables\\aa");
        // `aa` vanished but its logical table survived: no ghost.
        assert!(provenance.ghost.is_empty());
        let only = vec![entry("db\\units_tables\\aa", vec![], true)];
        let mut alone = EffectiveRowProvenance::default();
        assert!(resolve_effective_table_rows(&only, &mut alone).is_empty());
        assert_eq!(alone.ghost.len(), 1);
    }

    #[test]
    fn narrowing_the_taint_keeps_the_input_base_and_the_surviving_entries_in_order() {
        let mut scope = TaintScope::new(crate::taint::InputTaint::single(DataTaint::base(vec![PartialSource {
            file: "in".into(),
            pack: None,
            reason: "r".into(),
            unverified: None,
        }])));
        let provenance = EffectiveRowProvenance {
            source_index: vec![1],
            input_taint: vec![vec![], vec![PartialSource { file: "t".into(), pack: Some("p".into()), reason: "x".into(), unverified: None }]],
            ghost: vec![],
        };
        narrow_table_selection_taint(&mut scope, &provenance);
        let taint = scope.finalize_result_taint();
        assert_eq!(taint.data.base.len(), 1);
        assert_eq!(taint.data.tables.as_ref().unwrap().len(), 1);
        assert_eq!(taint.data.tables.as_ref().unwrap()[0][0].file, "t");
        assert!(taint.else_data.is_none() && taint.data.ghost.is_none());
    }

    #[test]
    fn pack_paths_name_their_table_folder() {
        assert_eq!(parse_db_path("db\\land_units_tables\\data__"), Some("land_units_tables"));
        assert_eq!(parse_db_path("unusedtables\\x_tables\\y"), Some("x_tables"));
        assert_eq!(parse_db_path("db\\x_tables"), None);
        assert_eq!(parse_db_path("text\\db\\a.loc"), None);
        assert_eq!(logical_table_name("DB/Land_Units_Tables//Data__"), "db\\land_units_tables");
    }
}
