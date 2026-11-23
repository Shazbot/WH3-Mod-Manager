//! Pack loading: index, DB tables (exact codec) and the vanilla table fill.
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use whmm_core::db::{parse_field, read_preamble, CellValue, DbVersion, FieldType, Schema};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::vanilla_db_cache::reader::{DbCacheMeta, TypedColumn, VanillaDbCache, DEFAULT_DECODED_CACHE_BYTES};
use whmm_core::vanilla_db_cache::resolve_parsed_db_version;

use crate::js::cmp_utf16;
use crate::model::{FileInfo, LoadedTable, PackData};
use crate::paths::{pack_name_from_path, parse_live_db_table_path};

/// Opens a pack and builds its file list. A pack that cannot be opened becomes an empty pack, like `readPack`
/// (which logs the error and returns a pack without files); the message is returned for the caller to report.
pub fn open_pack(path: &str, game: PackGame, is_vanilla: bool, sort: bool) -> (PackData, Option<String>) {
    let name = pack_name_from_path(path);
    match PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) {
        Ok(reader) => {
            let mut files: Vec<FileInfo> = reader
                .index()
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| FileInfo { name: e.name.clone(), file_size: e.file_size, entry: i as u32 })
                .collect();
            if sort {
                files.sort_by(|a, b| cmp_utf16(&a.name, &b.name));
            }
            (
                PackData { name, path: path.to_string(), is_vanilla, reader: Some(Arc::new(reader)), files, tables: Vec::new() },
                None,
            )
        }
        Err(e) => {
            let message = format!("Cannot read pack {path}: {}", e.0);
            (PackData { name, path: path.to_string(), is_vanilla, reader: None, files: Vec::new(), tables: Vec::new() }, Some(message))
        }
    }
}

/// Preamble version, complete rows and the cells of a trailing incomplete row.
pub type LenientTable = (Option<i32>, Vec<Vec<CellValue>>, Vec<CellValue>);

/// Parses rows with the exact codec. Like the legacy reader a table that fails part way keeps the cells read so far;
/// a table whose preamble fails, whose version has no schema or whose schema has no fields is skipped.
pub fn parse_table_lenient(buf: &[u8], db_name: &str, schema: &Schema) -> Option<LenientTable> {
    let preamble = read_preamble(buf).ok()?;
    let version = resolve_parsed_db_version(preamble.version, schema.versions(db_name))?;
    if version.fields.is_empty() {
        return None;
    }
    let fields = &version.fields;
    let mut position = preamble.data_position();
    let mut rows: Vec<Vec<CellValue>> = Vec::with_capacity((preamble.row_count as usize).min(buf.len() / 4));
    let mut tail = Vec::new();
    'rows: for _ in 0..preamble.row_count {
        let mut cells = Vec::with_capacity(fields.len());
        for field in fields {
            match parse_field(buf, position, &field.field_type) {
                Ok((value, next)) => {
                    position = next;
                    cells.push(value);
                }
                Err(_) => {
                    tail = cells;
                    break 'rows;
                }
            }
        }
        rows.push(cells);
    }
    Some((preamble.version, rows, tail))
}

fn load_table(reader: &PackReader, file: &FileInfo, schema: &Schema) -> Option<LoadedTable> {
    let parsed = parse_live_db_table_path(&file.name)?;
    schema.versions(parsed.db_name)?;
    let payload = match reader.read_payload(file.entry as usize, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("compat: cannot read {}: {}", file.name, e.0);
            return None;
        }
    };
    let (version, rows, tail) = parse_table_lenient(&payload, parsed.db_name, schema)?;
    let table = LoadedTable {
        file_name: file.name.clone(),
        db_name: parsed.db_name.to_string(),
        subname: parsed.subname.to_string(),
        version,
        rows,
        tail,
    };
    table.has_cells().then_some(table)
}

/// Parses every live DB table of a mod pack (in file order) into `pack.tables`.
pub fn load_mod_tables(pack: &mut PackData, schema: &Schema) {
    let Some(reader) = pack.reader.clone() else { return };
    let tables: Vec<Option<LoadedTable>> =
        pack.files.par_iter().map(|file| load_table(&reader, file, schema)).collect();
    pack.tables = tables.into_iter().flatten().map(Arc::new).collect();
}

/// An open vanilla DB cache (F2a) used instead of parsing `db.pack`.
pub struct VanillaCache {
    reader: VanillaDbCache,
    db_pack_path: Option<String>,
}

impl VanillaCache {
    pub fn open(path: &str) -> Option<Self> {
        let reader = VanillaDbCache::open_path(Path::new(path), None, DEFAULT_DECODED_CACHE_BYTES).ok()?;
        let db_pack_path = reader.meta().db_pack_path.clone();
        Some(Self { reader, db_pack_path })
    }

    pub fn meta(&self) -> &DbCacheMeta {
        self.reader.meta()
    }

    fn serves(&self, pack_path: &str) -> bool {
        match &self.db_pack_path {
            Some(p) => normalize(p) == normalize(pack_path),
            None => false,
        }
    }

    /// Rows of one table from the cache, when it holds the table with exactly the layout of `version`.
    fn table(&self, file: &FileInfo, db_name: &str, subname: &str, version: &DbVersion) -> Option<LoadedTable> {
        let meta = self.reader.table_meta(&file.name)?;
        let fields = &version.fields;
        if meta.columns.len() != fields.len()
            || meta.columns.iter().zip(fields).any(|(c, f)| c.name != f.name || c.field_type != f.field_type.name())
        {
            return None;
        }
        let typed = self.reader.typed_table(&file.name).ok()??;
        let row_count = typed.row_count;
        let mut rows: Vec<Vec<CellValue>> = (0..row_count).map(|_| Vec::with_capacity(fields.len())).collect();
        for ((_, column), field) in typed.columns.iter().zip(fields) {
            for (r, row) in rows.iter_mut().enumerate() {
                row.push(typed_cell(column, &field.field_type, r)?);
            }
        }
        let version_number = meta.packed_file_version.map(|v| v as i32);
        Some(LoadedTable { file_name: file.name.clone(), db_name: db_name.to_string(), subname: subname.to_string(), version: version_number, rows, tail: Vec::new() })
    }
}

fn normalize(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

fn typed_cell(column: &TypedColumn, field_type: &FieldType, row: usize) -> Option<CellValue> {
    Some(match column {
        TypedColumn::I64(values) => CellValue::I64(values[row].parse().ok()?),
        TypedColumn::Strings(values) => match field_type {
            FieldType::StringU16 => CellValue::StringU16(values[row].encode_utf16().collect()),
            _ => CellValue::StringU8(values[row].clone()),
        },
        TypedColumn::OptionalStrings(values, present) => {
            CellValue::OptionalStringU8(present[row].then(|| values[row].clone()))
        }
        TypedColumn::Booleans(values) => CellValue::Boolean(u8::from(values[row])),
        TypedColumn::Numbers(values) => {
            let v = values[row];
            match field_type {
                FieldType::I16 => CellValue::I16(v as i16),
                FieldType::I32 | FieldType::ColourRGB => CellValue::I32(v as i32),
                FieldType::F32 => CellValue::F32(v as f32),
                FieldType::F64 => CellValue::F64(v),
                _ => return None,
            }
        }
    })
}

/// Reads the live tables named in `wanted` from a vanilla pack: from the DB cache when it serves this pack and holds
/// the table with the right layout, otherwise by parsing the pack.
pub fn load_vanilla_tables(pack: &mut PackData, wanted: &HashSet<String>, schema: &Schema, cache: Option<&VanillaCache>) {
    let Some(reader) = pack.reader.clone() else { return };
    let from_cache = cache.filter(|c| c.serves(&pack.path));
    let targets: Vec<&FileInfo> = pack
        .files
        .iter()
        .filter(|f| parse_live_db_table_path(&f.name).is_some_and(|p| wanted.contains(p.db_name)))
        .collect();
    let served = std::sync::atomic::AtomicUsize::new(0);
    let tables: Vec<Option<LoadedTable>> = targets
        .par_iter()
        .map(|file| {
            if let Some(cache) = from_cache {
                let parsed = parse_live_db_table_path(&file.name)?;
                if let Some(meta) = cache.reader.table_meta(&file.name) {
                    let version = resolve_parsed_db_version(
                        meta.packed_file_version.map(|v| v as i32),
                        schema.versions(parsed.db_name),
                    );
                    if let Some(version) = version {
                        if let Some(table) = cache.table(file, parsed.db_name, parsed.subname, version) {
                            served.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            return Some(table).filter(LoadedTable::has_cells);
                        }
                    }
                }
            }
            load_table(&reader, file, schema)
        })
        .collect();
    if std::env::var_os("WHMM_COMPAT_TRACE").is_some() && !targets.is_empty() {
        let served = served.load(std::sync::atomic::Ordering::Relaxed);
        eprintln!("[compat]   {}: {} wanted vanilla tables, {served} served by the DB cache", pack.name, targets.len());
    }
    pack.tables = tables.into_iter().flatten().map(Arc::new).collect();
}
