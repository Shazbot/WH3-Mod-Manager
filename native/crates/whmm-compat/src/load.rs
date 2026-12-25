//! Pack loading: index, DB tables (exact codec) and the vanilla table fill.
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use whmm_core::db::{parse_table_lenient, CellValue, DbVersion, FieldType, Schema};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::physical_path::same_physical_path;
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
    let lenient = parse_table_lenient(&payload, parsed.db_name, schema)?;
    let table = LoadedTable {
        file_name: file.name.clone(),
        db_name: parsed.db_name.to_string(),
        subname: parsed.subname.to_string(),
        version: lenient.version,
        rows: lenient.rows,
        tail: lenient.tail,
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
            Some(p) => same_physical_path(p, pack_path),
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::sync::atomic::AtomicBool;

    use whmm_core::vanilla_db_cache::reader::DbCacheIdentity;
    use whmm_core::vanilla_db_cache::{build_vanilla_db_cache, frame, EntrySpec};

    use super::*;

    const NAME: &str = "db\\units_tables\\data__";

    /// A pack with one `units_tables` file of one row, `key`.
    fn pack(path: &Path, key: &str) {
        let mut table = vec![1, 1, 0, 0, 0];
        table.extend_from_slice(&(key.len() as u16).to_le_bytes());
        table.extend_from_slice(key.as_bytes());
        let mut index = (table.len() as i32).to_le_bytes().to_vec();
        index.push(0);
        index.extend_from_slice(NAME.as_bytes());
        index.push(0);
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, 1, index.len() as i32, 0x7fff_ffff] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(&table);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn folders_differing_only_in_case_do_not_share_the_vanilla_cache() {
        let dir = std::env::temp_dir().join(format!("whmm-compat-case-{}", std::process::id()));
        let (cached, other) = (dir.join("Data").join("db.pack"), dir.join("data").join("db.pack"));
        pack(&cached, "cached");
        pack(&other, "parsed");
        let cached = cached.to_string_lossy().into_owned();
        let schema = Schema::from_json_bytes(
            br#"{"definitions":{"units_tables":[{"version":0,"fields":[{"name":"key","field_type":"StringU8","is_key":true}]}]}}"#,
        )
        .unwrap();
        let entries = [EntrySpec { index: 0, name: NAME.to_string(), db_name: "units_tables".to_string() }];
        let built = build_vanilla_db_cache(&cached, PackGame::Wh3, &entries, &schema, Some(1), &AtomicBool::new(false)).unwrap();
        let identity = DbCacheIdentity {
            game: "wh3".to_string(),
            db_pack_path: cached.clone(),
            db_pack_size: 0.0,
            db_pack_mtime_ms: 0.0,
            db_pack_mtime_ns: None,
            db_pack_ctime_ns: None,
            db_pack_dev: None,
            db_pack_ino: None,
            schema_hash: String::new(),
            source_format: None,
            decoder_revision: None,
        };
        let cache_path = dir.join("cache.bin");
        std::fs::write(&cache_path, frame::assemble(&identity, &built.meta_json, &built.payload).unwrap()).unwrap();
        let cache = VanillaCache::open(&cache_path.to_string_lossy()).expect("the built cache opens");
        assert!(cache.serves(&cached));
        assert!(!cache.serves(&other.to_string_lossy()));

        let (mut loaded, error) = open_pack(&other.to_string_lossy(), PackGame::Wh3, true, false);
        assert_eq!(error, None);
        load_vanilla_tables(&mut loaded, &HashSet::from(["units_tables".to_string()]), &schema, Some(&cache));
        assert!(matches!(&loaded.tables[0].rows[0][0], CellValue::StringU8(key) if key == "parsed"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
