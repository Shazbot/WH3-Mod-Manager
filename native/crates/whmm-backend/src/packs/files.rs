//! Reading one file of a pack, and the rows for save.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use whmm_core::db::CellValue;
use whmm_core::pack_write::normalize_pack_file_path_key;
use whmm_features::input::cell_text;

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::pack_view::{view_version_index, Column, JsTextOwned, TableData};
use super::{base64, game_of, is_loc_name, parse_db_table_path};
use super::tables::{db_columns, loc_columns, read_db_table, read_db_table_bytes, read_loc_table, read_loc_table_bytes};
use super::registry::view_schema;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackReadFileArgs {
    pub path: String,
    pub game: String,
    pub file_name: String,
    /// Also return the bytes (base64). Default false.
    #[serde(default)]
    pub want_bytes: bool,
    /// Also return the text (`decodePackedTextBuffer`). Default false.
    #[serde(default)]
    pub want_text: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackReadFileResult {
    /// `false` when the pack has no such file (matched exactly, else case and slash insensitively).
    pub found: bool,
    /// The file's name in the pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The decompressed size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes_base64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<String>)]
    pub text: Option<JsTextOwned>,
}

/// `decodePackedTextBuffer`: UTF-16LE after an `FF FE` marker, else UTF-8 (a BOM stays), retaining JS code units.
pub(super) fn decode_packed_text(bytes: &[u8]) -> JsTextOwned {
    if bytes.starts_with(&[0xff, 0xfe]) {
        return JsTextOwned(
            bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect(),
        );
    }
    JsTextOwned(String::from_utf8_lossy(bytes).encode_utf16().collect())
}

/// The pack read of `readFileFromPack`: the file, found exactly or case and slash insensitively, and its bytes and/or
/// text. Pending replacements and deletions take precedence over disk. Main handles the viewer kind and images.
pub async fn pack_read_file(
    ctx: CommandContext,
    args: PackReadFileArgs,
) -> Result<PackReadFileResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let target = normalize_pack_file_path_key(&args.file_name);
            let staging = ctx.backend().shared.packs.staging(&args.path)?;
            if let Some(staged) = staging
                .upserts
                .iter()
                .find(|f| normalize_pack_file_path_key(&f.name) == target)
            {
                return Ok(PackReadFileResult {
                    found: true,
                    name: Some(staged.name.clone()),
                    size: Some(staged.bytes.len() as u32),
                    bytes_base64: args.want_bytes.then(|| base64(&staged.bytes)),
                    text: args.want_text.then(|| decode_packed_text(&staged.bytes)),
                });
            }
            if staging
                .deleted
                .iter()
                .any(|name| normalize_pack_file_path_key(name) == target)
                || args.path.starts_with("memory://")
            {
                return Ok(PackReadFileResult {
                    found: false,
                    name: None,
                    size: None,
                    bytes_base64: None,
                    text: None,
                });
            }
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            let hit = pack
                .sorted()
                .find(|(_, e)| e.name == args.file_name)
                .or_else(|| {
                    pack.sorted()
                        .find(|(_, e)| normalize_pack_file_path_key(&e.name) == target)
                });
            let Some((index, entry)) = hit else {
                return Ok(PackReadFileResult {
                    found: false,
                    name: None,
                    size: None,
                    bytes_base64: None,
                    text: None,
                });
            };
            let bytes = pack.payload(index).map_err(CommandError::internal)?;
            Ok(PackReadFileResult {
                found: true,
                name: Some(entry.name.clone()),
                size: Some(bytes.len() as u32),
                bytes_base64: args.want_bytes.then(|| base64(&bytes)),
                text: args.want_text.then(|| decode_packed_text(&bytes)),
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackRowsForSaveArgs {
    pub path: String,
    pub game: String,
    pub schema_path: String,
    /// Table names (`main_units_tables`), without folders.
    pub tables: Vec<String>,
    pub include_locs: bool,
}

/// `PackRowsForSave`: `rowsByTable` maps a table name (`__loc__` for locs) to rows of `column -> resolved value`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackRowsForSave {
    pub file_names: Vec<String>,
    #[specta(type = HashMap<String, Vec<HashMap<String, String>>>)]
    pub rows_by_table: RowsByTable,
}

/// Ordered like the JS object: tables in first-insertion order, columns in schema order.
#[derive(Debug, Clone, Default)]
pub struct RowsByTable(pub Vec<(String, Vec<Vec<(String, RowValue)>>)>);

/// A resolved value: text, or UTF-16 units of a loc/StringU16 string (which may hold a lone surrogate, as a JS string can).
#[derive(Debug, Clone)]
pub enum RowValue {
    Text(String),
    Units(Vec<u16>),
}

impl Serialize for RowsByTable {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        struct Row<'a>(&'a [(String, RowValue)]);
        impl Serialize for Row<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                let mut map = s.serialize_map(Some(self.0.len()))?;
                for (k, v) in self.0 {
                    match v {
                        RowValue::Text(text) => map.serialize_entry(k, text)?,
                        RowValue::Units(units) => {
                            map.serialize_entry(k, &crate::pack_view::JsText(units))?
                        }
                    }
                }
                map.end()
            }
        }
        struct Rows<'a>(&'a [Vec<(String, RowValue)>]);
        impl Serialize for Rows<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                use serde::ser::SerializeSeq;
                let mut seq = s.serialize_seq(Some(self.0.len()))?;
                for row in self.0 {
                    seq.serialize_element(&Row(row))?;
                }
                seq.end()
            }
        }
        let mut map = s.serialize_map(Some(self.0.len()))?;
        for (table, rows) in &self.0 {
            map.serialize_entry(table, &Rows(rows))?;
        }
        map.end()
    }
}

const LOC_TABLE: &str = "__loc__";

/// A row's JS object: a repeated column name keeps its first position and last value.
fn push_cell(row: &mut Vec<(String, RowValue)>, name: &str, value: RowValue) {
    match row.iter_mut().find(|(k, _)| k == name) {
        Some(slot) => slot.1 = value,
        None => row.push((name.to_string(), value)),
    }
}

fn collect_rows(data: &TableData, columns: &[Column], out: &mut Vec<Vec<(String, RowValue)>>) {
    let Some(table) = &data.table else { return };
    for cells in &table.rows {
        if cells.len() != columns.len() {
            continue;
        }
        let mut row = Vec::with_capacity(columns.len());
        for (column, cell) in columns.iter().zip(cells) {
            let raw_flag = matches!(cell.value, CellValue::OptionalStringU8(None))
                .then(|| data.buf[cell.range.start]);
            let text = match (&cell.value, raw_flag) {
                (CellValue::StringU16(units), _) => RowValue::Units(units.clone()),
                (_, Some(flag)) if flag > 1 => RowValue::Text(flag.to_string()),
                (value, _) => RowValue::Text(cell_text(value)),
            };
            push_cell(&mut row, &column.name, text);
        }
        out.push(row);
    }
}

/// Resolved rows from the effective pack and its ordered file names.
/// A partly readable table contributes the rows read before the failure.
pub async fn pack_rows_for_save(
    ctx: CommandContext,
    args: PackRowsForSaveArgs,
) -> Result<PackRowsForSave, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let registry = &ctx.backend().shared.packs;
            let pack = (!args.path.starts_with("memory://"))
                .then(|| registry.open(&args.path, game))
                .transpose()?;
            let staging = registry.staging(&args.path)?;
            let requested: std::collections::HashSet<&str> =
                args.tables.iter().map(String::as_str).collect();
            let prefixes: Vec<String> = args.tables.iter().map(|t| format!("db\\{t}\\")).collect();
            let identity = schema.revision;
            enum FileBytes<'a> {
                Disk(usize),
                Staged(&'a [u8]),
            }
            let deleted: std::collections::HashSet<_> = staging
                .deleted
                .iter()
                .map(|name| normalize_pack_file_path_key(name))
                .collect();
            let mut files = Vec::new();
            if let Some(pack) = &pack {
                let mut positions = HashMap::new();
                for (index, entry) in pack.sorted() {
                    if deleted.contains(&normalize_pack_file_path_key(&entry.name)) {
                        continue;
                    }
                    let file = (entry.name.as_str(), FileBytes::Disk(index));
                    if let Some(&position) = positions.get(&entry.name.to_lowercase()) {
                        files[position] = file;
                    } else {
                        positions.insert(entry.name.to_lowercase(), files.len());
                        files.push(file);
                    }
                }
            }
            for staged in &staging.upserts {
                let key = normalize_pack_file_path_key(&staged.name);
                let file = (staged.name.as_str(), FileBytes::Staged(&staged.bytes));
                if let Some(existing) = files
                    .iter_mut()
                    .find(|(name, _)| normalize_pack_file_path_key(name) == key)
                {
                    *existing = file;
                } else {
                    files.push(file);
                }
            }

            let mut tables: RowsByTable = RowsByTable::default();
            let mut file_names = Vec::with_capacity(files.len());
            for (name, source) in files {
                file_names.push(name.to_string());
                let (table_name, columns, data): (String, Arc<[Column]>, Arc<TableData>);
                if is_loc_name(name) {
                    if !args.include_locs || !name.ends_with(".loc") {
                        continue;
                    }
                    table_name = LOC_TABLE.to_string();
                    columns = loc_columns();
                    data = match source {
                        FileBytes::Staged(bytes) => Arc::new(read_loc_table_bytes(bytes.to_vec())),
                        FileBytes::Disk(index) => {
                            let pack = pack.as_ref().expect("disk file has a reader");
                            pack.table((index, 0), || read_loc_table(pack, index))
                        }
                    };
                } else {
                    // `parseLiveDBTablePath`, and the file was read because it sits under a requested table's folder.
                    let Some(("db", db_name, _)) = parse_db_table_path(name) else {
                        continue;
                    };
                    if !requested.contains(db_name)
                        || !prefixes.iter().any(|p| name.starts_with(p.as_str()))
                    {
                        continue;
                    }
                    let Some(versions) = schema.tables.get(db_name) else {
                        continue;
                    };
                    let read = match source {
                        FileBytes::Staged(bytes) => {
                            Arc::new(read_db_table_bytes(bytes.to_vec(), db_name, &schema))
                        }
                        FileBytes::Disk(index) => {
                            let pack = pack.as_ref().expect("disk file has a reader");
                            pack.table((index, identity), || {
                                read_db_table(pack, index, db_name, &schema)
                            })
                        }
                    };
                    let Some(view_index) = view_version_index(versions, read.version) else {
                        continue;
                    };
                    if read.parse_version != Some(view_index) {
                        continue;
                    }
                    table_name = db_name.to_string();
                    columns = db_columns(&schema, db_name, view_index);
                    data = read;
                }
                let mut rows = Vec::new();
                collect_rows(&data, &columns, &mut rows);
                if rows.is_empty() {
                    continue;
                }
                match tables.0.iter_mut().find(|(t, _)| *t == table_name) {
                    Some(slot) => slot.1.extend(rows),
                    None => tables.0.push((table_name, rows)),
                }
            }
            Ok(PackRowsForSave {
                file_names,
                rows_by_table: tables,
            })
        })
        .await?
}
