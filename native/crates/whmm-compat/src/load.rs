//! Pack loading: index, DB tables (exact codec) and the vanilla table fill.
use std::collections::HashSet;
use std::path::Path;
use std::sync::Arc;

use rayon::prelude::*;
use whmm_core::db::{parse_table_lenient, CellValue, DbVersion, FieldType, Schema};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::physical_path::same_physical_path;
use whmm_core::table_problem::{self, TableProblem};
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

/// `Ok(None)`: not a live DB table, or one without cells.
fn load_table(reader: &PackReader, file: &FileInfo, schema: &Schema) -> Result<Option<LoadedTable>, TableProblem> {
    let Some(parsed) = parse_live_db_table_path(&file.name) else { return Ok(None) };
    if schema.versions(parsed.db_name).is_none() {
        return Err(TableProblem::UnsupportedSchema);
    }
    let payload = reader
        .read_payload(file.entry as usize, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
        .map_err(|e| TableProblem::Io(e.0))?;
    let lenient = parse_table_lenient(&payload, parsed.db_name, schema).ok_or_else(|| TableProblem::of_unparsed(&payload))?;
    let table = LoadedTable {
        file_name: file.name.clone(),
        db_name: parsed.db_name.to_string(),
        subname: parsed.subname.to_string(),
        version: lenient.version,
        rows: lenient.rows,
        tail: lenient.tail,
    };
    Ok(table.has_cells().then_some(table))
}

/// What one file of a pack gave: its table, and what went wrong on the way (one cache and one pack problem at most).
type Loaded = (Option<LoadedTable>, Vec<(String, TableProblem)>);

fn parsed(reader: &PackReader, file: &FileInfo, schema: &Schema, mut problems: Vec<(String, TableProblem)>) -> Loaded {
    let table = load_table(reader, file, schema).unwrap_or_else(|problem| {
        problems.push((file.name.clone(), problem));
        None
    });
    (table, problems)
}

/// Puts the tables into the pack and logs its problems on one line.
fn keep(pack: &mut PackData, loaded: Vec<Loaded>) -> Vec<(String, TableProblem)> {
    let mut tables = Vec::new();
    let mut problems = Vec::new();
    for (table, found) in loaded {
        tables.extend(table.map(Arc::new));
        problems.extend(found);
    }
    pack.tables = tables;
    if let Some(line) = table_problem::summary(&problems) {
        log::warn!("compat: {}: {line}", pack.path);
    }
    problems
}

/// Parses every live DB table of a mod pack (in file order) into `pack.tables`.
pub fn load_mod_tables(pack: &mut PackData, schema: &Schema) {
    let Some(reader) = pack.reader.clone() else { return };
    let loaded: Vec<Loaded> = pack.files.par_iter().map(|file| parsed(&reader, file, schema, Vec::new())).collect();
    keep(pack, loaded);
}

/// An open vanilla DB cache (F2a) used instead of parsing `db.pack`.
pub struct VanillaCache {
    reader: VanillaDbCache,
    db_pack_path: Option<String>,
}

impl VanillaCache {
    pub fn open(path: &str) -> Option<Self> {
        let reader = VanillaDbCache::open_path(Path::new(path), None, DEFAULT_DECODED_CACHE_BYTES)
            .map_err(|failure| {
                // A cache that is not there yet is expected.
                if Path::new(path).exists() {
                    log::warn!("compat: the vanilla DB cache {path} is not used: {failure:?}");
                }
            })
            .ok()?;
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

    /// Rows of one table from the cache, when it holds the table with exactly the layout of `version`. `Err(None)` is a
    /// plain miss; `Err(Some(reason))` is a table the cache should have had but could not give.
    fn table(&self, file: &FileInfo, db_name: &str, subname: &str, version: &DbVersion) -> Result<LoadedTable, Option<String>> {
        let meta = self.reader.table_meta(&file.name).ok_or(None)?;
        let fields = &version.fields;
        if meta.columns.len() != fields.len()
            || meta.columns.iter().zip(fields).any(|(c, f)| c.name != f.name || c.field_type != f.field_type.name())
        {
            return Err(None);
        }
        let typed = self.reader.typed_table(&file.name).map_err(|e| Some(e.message()))?.ok_or(None)?;
        let row_count = typed.row_count;
        let mut rows: Vec<Vec<CellValue>> = (0..row_count).map(|_| Vec::with_capacity(fields.len())).collect();
        for ((_, column), field) in typed.columns.iter().zip(fields) {
            for (r, row) in rows.iter_mut().enumerate() {
                let cell = typed_cell(column, &field.field_type, r);
                row.push(cell.ok_or_else(|| Some(format!("cannot convert column {}", field.name)))?);
            }
        }
        let version_number = meta.packed_file_version.map(|v| v as i32);
        Ok(LoadedTable { file_name: file.name.clone(), db_name: db_name.to_string(), subname: subname.to_string(), version: version_number, rows, tail: Vec::new() })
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
    load_vanilla_tables_and_problems(pack, wanted, schema, cache);
}

fn load_vanilla_tables_and_problems(
    pack: &mut PackData,
    wanted: &HashSet<String>,
    schema: &Schema,
    cache: Option<&VanillaCache>,
) -> Vec<(String, TableProblem)> {
    let Some(reader) = pack.reader.clone() else { return Vec::new() };
    let from_cache = cache.filter(|c| c.serves(&pack.path));
    let targets: Vec<&FileInfo> = pack
        .files
        .iter()
        .filter(|f| parse_live_db_table_path(&f.name).is_some_and(|p| wanted.contains(p.db_name)))
        .collect();
    let served = std::sync::atomic::AtomicUsize::new(0);
    let loaded: Vec<Loaded> = targets
        .par_iter()
        .map(|file| {
            let mut problems = Vec::new();
            if let (Some(cache), Some(path)) = (from_cache, parse_live_db_table_path(&file.name)) {
                if let Some(meta) = cache.reader.table_meta(&file.name) {
                    let version = resolve_parsed_db_version(
                        meta.packed_file_version.map(|v| v as i32),
                        schema.versions(path.db_name),
                    );
                    if let Some(version) = version {
                        match cache.table(file, path.db_name, path.subname, version) {
                            Ok(table) => {
                                served.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                return (Some(table).filter(LoadedTable::has_cells), problems);
                            }
                            Err(Some(reason)) => problems.push((file.name.clone(), TableProblem::Cache(reason))),
                            Err(None) => {}
                        }
                    }
                }
            }
            parsed(&reader, file, schema, problems)
        })
        .collect();
    if std::env::var_os("WHMM_COMPAT_TRACE").is_some() && !targets.is_empty() {
        let served = served.load(std::sync::atomic::Ordering::Relaxed);
        eprintln!("[compat]   {}: {} wanted vanilla tables, {served} served by the DB cache", pack.name, targets.len());
    }
    keep(pack, loaded)
}

#[cfg(test)]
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
        raw_pack(path, &table);
    }

    /// A pack with the one table file `table`.
    fn raw_pack(path: &Path, table: &[u8]) {
        let mut index = (table.len() as i32).to_le_bytes().to_vec();
        index.push(0);
        index.extend_from_slice(NAME.as_bytes());
        index.push(0);
        let mut bytes = b"PFH5".to_vec();
        for value in [3, 0, 0, 1, index.len() as i32, 0x7fff_ffff] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(table);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn schema() -> Schema {
        Schema::from_json_bytes(
            br#"{"definitions":{"units_tables":[{"version":0,"fields":[{"name":"key","field_type":"StringU8","is_key":true}]}]}}"#,
        )
        .unwrap()
    }

    /// Writes a DB cache of `pack_path` beside `dir`; `damaged` flips the last byte, which belongs to the table's column.
    fn write_cache(dir: &Path, pack_path: &str, damaged: bool) -> String {
        let entries = [EntrySpec { index: 0, name: NAME.to_string(), db_name: "units_tables".to_string() }];
        let built =
            build_vanilla_db_cache(pack_path, PackGame::Wh3, &entries, &schema(), Some(1), &AtomicBool::new(false)).unwrap();
        let identity = DbCacheIdentity {
            game: "wh3".to_string(),
            db_pack_path: pack_path.to_string(),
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
        let mut bytes = frame::assemble(&identity, &built.meta_json, &built.payload).unwrap();
        if damaged {
            *bytes.last_mut().unwrap() ^= 0xff;
        }
        let cache_path = dir.join("cache.bin");
        std::fs::write(&cache_path, bytes).unwrap();
        cache_path.to_string_lossy().into_owned()
    }

    fn load(pack_path: &str, cache: &VanillaCache) -> (Vec<String>, Vec<(String, TableProblem)>) {
        let (mut loaded, error) = open_pack(pack_path, PackGame::Wh3, true, false);
        assert_eq!(error, None);
        let wanted = HashSet::from(["units_tables".to_string()]);
        let problems = load_vanilla_tables_and_problems(&mut loaded, &wanted, &schema(), Some(cache));
        let keys = loaded
            .tables
            .iter()
            .flat_map(|table| &table.rows)
            .map(|row| match &row[0] {
                CellValue::StringU8(key) => key.clone(),
                other => panic!("{other:?}"),
            })
            .collect();
        (keys, problems)
    }

    #[test]
    fn a_damaged_cache_falls_back_to_the_pack_and_both_failures_are_reported() {
        let dir = std::env::temp_dir().join(format!("whmm-compat-problems-{}", std::process::id()));
        let path = dir.join("db.pack");
        pack(&path, "k");
        let pack_path = path.to_string_lossy().into_owned();
        let cache = VanillaCache::open(&write_cache(&dir, &pack_path, true)).expect("the damaged cache still opens");

        let (keys, problems) = load(&pack_path, &cache);
        assert_eq!(keys, ["k"]);
        assert!(matches!(&problems[..], [(_, TableProblem::Cache(_))]), "{problems:?}");

        raw_pack(&path, &[1]);
        let (keys, problems) = load(&pack_path, &cache);
        assert!(keys.is_empty());
        assert!(matches!(&problems[..], [(_, TableProblem::Cache(_)), (_, TableProblem::Malformed)]), "{problems:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn folders_differing_only_in_case_do_not_share_the_vanilla_cache() {
        let dir = std::env::temp_dir().join(format!("whmm-compat-case-{}", std::process::id()));
        let (cached, other) = (dir.join("Data").join("db.pack"), dir.join("data").join("db.pack"));
        pack(&cached, "cached");
        pack(&other, "parsed");
        let cached = cached.to_string_lossy().into_owned();
        let cache_path = write_cache(&dir, &cached, false);
        let cache = VanillaCache::open(&cache_path).expect("the built cache opens");
        assert!(cache.serves(&cached));
        assert!(!cache.serves(&other.to_string_lossy()));

        let (mut loaded, error) = open_pack(&other.to_string_lossy(), PackGame::Wh3, true, false);
        assert_eq!(error, None);
        load_vanilla_tables(&mut loaded, &HashSet::from(["units_tables".to_string()]), &schema(), Some(&cache));
        assert!(matches!(&loaded.tables[0].rows[0][0], CellValue::StringU8(key) if key == "parsed"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
