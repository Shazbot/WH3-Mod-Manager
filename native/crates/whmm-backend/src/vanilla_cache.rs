//! Vanilla cache readers (F2a): an open-reader registry in `Backend` and the `vanilla_*_cache_*` commands.
//!
//! The readers themselves live in `whmm-core` (`vanilla_db_cache::reader`, `vanilla_loc_cache::reader`). This
//! module keeps them open by normalised path, reopens one whose file changed (size or mtime) and exposes the
//! reads as commands. **A miss is not an error**: `*_open` resolves `{ status: "miss", reason }` for any file the
//! TypeScript readers would reject with `undefined` (foreign, old, truncated, stale identity). An integrity
//! failure is the error `CACHE_INTEGRITY`, any other decode problem `CACHE_INVALID`, and a read command on a
//! path that no longer opens is `CACHE_MISS`.
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::ser::{SerializeMap, SerializeSeq, Serializer};
use serde::{Deserialize, Serialize};
use whmm_core::vanilla_db_cache::reader::{
    DbCacheIdentity, OpenFailure, ReadError, TableMeta, TypedColumn, TypedTable, VanillaDbCache,
    DEFAULT_DECODED_CACHE_BYTES,
};
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
use whmm_core::vanilla_pack_files_cache::VanillaPackFilesCache;
use whmm_core::vanilla_pack_index::{PackIndexIdentity, VanillaPackIndex};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;

// ---------------------------------------------------------------------------------------------------------------
// Registry

#[derive(Clone)]
pub(crate) enum Reader {
    Db(Arc<VanillaDbCache>),
    Loc(Arc<VanillaLocCache>),
    PackIndex(Arc<VanillaPackIndex>),
    PackFiles(Arc<VanillaPackFilesCache>),
}

#[derive(Clone)]
pub(crate) struct Entry {
    pub(crate) reader: Reader,
    pub(crate) stamp: Option<(u64, Option<SystemTime>)>,
    pub(crate) identity: Option<DbCacheIdentity>,
    /// The identity a pack index was opened with (F2b); `None` for every other reader.
    pub(crate) index_identity: Option<PackIndexIdentity>,
}

/// A pack index opened for the features and DB Clone: its own slot, separate from the viewer's [`Entry`] for the same
/// path, so a lookup for one identity can never replace or remove what the viewer opened. It is only ever handed out
/// for an identity the reader is current for (`is_current`), also when it is already open.
#[derive(Clone)]
pub(crate) struct FeatureIndex {
    pub(crate) reader: Arc<VanillaPackIndex>,
    /// The file stamp taken BEFORE the file was opened.
    pub(crate) stamp: Option<(u64, Option<SystemTime>)>,
    /// The same stamp as the campaign map's key writes it (`size:mtime`).
    pub(crate) stamp_text: String,
}

/// Open readers keyed by normalised path. Interior mutability: `Backend` is shared and cloned.
#[derive(Default)]
pub(crate) struct CacheRegistry {
    entries: Mutex<HashMap<String, Entry>>,
    /// The feature / DB Clone slot of a pack index, by path.
    features: Mutex<HashMap<String, FeatureIndex>>,
    /// The identity the viewer last opened a pack index with, by path: later path-only reads are checked against it,
    /// whatever became of the open reader (a failed open or a replaced file never turns into an unchecked read).
    viewer_wanted: Mutex<HashMap<String, PackIndexIdentity>>,
}

impl CacheRegistry {
    /// Closes every open reader (in-flight reads keep their own reference).
    pub(crate) fn clear(&self) {
        self.entries.lock().expect("cache registry").clear();
        self.features.lock().expect("cache registry").clear();
        self.viewer_wanted.lock().expect("cache registry").clear();
    }

    /// `vanilla_cache_close`: releases every slot of the path, the viewer's and the features'.
    pub(crate) fn release(&self, key: &str) -> bool {
        let entry = self.remove(key);
        let feature = self.features.lock().map(|mut m| m.remove(key).is_some()).unwrap_or(false);
        let wanted = self.viewer_wanted.lock().map(|mut m| m.remove(key).is_some()).unwrap_or(false);
        entry || feature || wanted
    }

    pub(crate) fn feature_index(&self, key: &str) -> Option<FeatureIndex> {
        self.features.lock().ok()?.get(key).cloned()
    }
    pub(crate) fn set_feature_index(&self, key: String, slot: FeatureIndex) {
        if let Ok(mut map) = self.features.lock() {
            map.insert(key, slot);
        }
    }
    pub(crate) fn remove_feature_index(&self, key: &str) {
        if let Ok(mut map) = self.features.lock() {
            map.remove(key);
        }
    }

    pub(crate) fn viewer_wanted(&self, key: &str) -> Option<PackIndexIdentity> {
        self.viewer_wanted.lock().ok()?.get(key).cloned()
    }
    /// What the viewer asked its last open for: an identity (checked from now on) or none (the open was unchecked).
    pub(crate) fn set_viewer_wanted(&self, key: &str, identity: Option<PackIndexIdentity>) {
        if let Ok(mut map) = self.viewer_wanted.lock() {
            match identity {
                Some(identity) => map.insert(key.to_string(), identity),
                None => map.remove(key),
            };
        }
    }
}

/// Case-insensitive on Windows, where the file system is.
pub(crate) fn registry_key(path: &str) -> String {
    if cfg!(windows) {
        path.replace('/', "\\").to_lowercase()
    } else {
        path.to_string()
    }
}

pub(crate) fn file_stamp(path: &Path) -> Option<(u64, Option<SystemTime>)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()))
}

impl CacheRegistry {
    pub(crate) fn get(&self, key: &str) -> Option<Entry> {
        self.entries.lock().ok()?.get(key).cloned()
    }
    pub(crate) fn insert(&self, key: String, entry: Entry) {
        if let Ok(mut map) = self.entries.lock() {
            map.insert(key, entry);
        }
    }
    pub(crate) fn remove(&self, key: &str) -> bool {
        self.entries.lock().map(|mut m| m.remove(key).is_some()).unwrap_or(false)
    }
}

pub(crate) fn miss_error(path: &str, reason: &str) -> CommandError {
    CommandError::new(crate::error::CACHE_MISS, format!("{path} is not a usable vanilla cache: {reason}"))
}

fn read_error(error: ReadError) -> CommandError {
    match &error {
        ReadError::Integrity(_) => CommandError::new(crate::error::CACHE_INTEGRITY, error.message()),
        ReadError::Invalid(_) => CommandError::new(crate::error::CACHE_INVALID, error.message()),
    }
}

fn open_db(path: &str, identity: Option<&DbCacheIdentity>) -> Result<Result<VanillaDbCache, String>, CommandError> {
    match VanillaDbCache::open_path(Path::new(path), identity, DEFAULT_DECODED_CACHE_BYTES) {
        Ok(reader) => Ok(Ok(reader)),
        Err(OpenFailure::Miss(reason)) => Ok(Err(reason)),
        Err(OpenFailure::Io(message)) => Err(CommandError::internal(format!("Cannot open {path}: {message}"))),
    }
}

fn open_loc(path: &str) -> Result<Result<VanillaLocCache, String>, CommandError> {
    match VanillaLocCache::open_path(Path::new(path)) {
        Ok(reader) => Ok(Ok(reader)),
        Err(OpenFailure::Miss(reason)) => Ok(Err(reason)),
        Err(OpenFailure::Io(message)) => Err(CommandError::internal(format!("Cannot open {path}: {message}"))),
    }
}

/// The open DB reader for `path`: reused while the file is unchanged, reopened (with the identity it was opened
/// with) when its size or mtime moved, opened without an identity when never opened.
pub(crate) fn db_reader(registry: &CacheRegistry, path: &str) -> Result<Arc<VanillaDbCache>, CommandError> {
    let key = registry_key(path);
    let stamp = file_stamp(Path::new(path));
    let existing = registry.get(&key);
    if let Some(Entry { reader: Reader::Db(reader), stamp: opened, .. }) = &existing {
        if *opened == stamp {
            return Ok(reader.clone());
        }
    }
    let identity = existing.and_then(|e| e.identity);
    match open_db(path, identity.as_ref())? {
        Ok(reader) => {
            let reader = Arc::new(reader);
            registry.insert(key, Entry { reader: Reader::Db(reader.clone()), stamp, identity, index_identity: None });
            Ok(reader)
        }
        Err(reason) => {
            registry.remove(&key);
            Err(miss_error(path, &reason))
        }
    }
}

pub(crate) fn loc_reader(registry: &CacheRegistry, path: &str) -> Result<Arc<VanillaLocCache>, CommandError> {
    let key = registry_key(path);
    let stamp = file_stamp(Path::new(path));
    if let Some(Entry { reader: Reader::Loc(reader), stamp: opened, .. }) = registry.get(&key) {
        if opened == stamp {
            return Ok(reader);
        }
    }
    match open_loc(path)? {
        Ok(reader) => {
            let reader = Arc::new(reader);
            registry.insert(key, Entry { reader: Reader::Loc(reader.clone()), stamp, identity: None, index_identity: None });
            Ok(reader)
        }
        Err(reason) => {
            registry.remove(&key);
            Err(miss_error(path, &reason))
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Wire types

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbIdentity {
    pub game: String,
    pub db_pack_path: String,
    pub db_pack_size: f64,
    pub db_pack_mtime_ms: f64,
    #[serde(default)]
    #[specta(optional)]
    pub db_pack_mtime_ns: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub db_pack_ctime_ns: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub db_pack_dev: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub db_pack_ino: Option<String>,
    pub schema_hash: String,
    #[serde(default)]
    #[specta(optional)]
    pub source_format: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub decoder_revision: Option<String>,
}

impl From<DbIdentity> for DbCacheIdentity {
    fn from(i: DbIdentity) -> Self {
        DbCacheIdentity {
            game: i.game,
            db_pack_path: i.db_pack_path,
            db_pack_size: i.db_pack_size,
            db_pack_mtime_ms: i.db_pack_mtime_ms,
            db_pack_mtime_ns: i.db_pack_mtime_ns,
            db_pack_ctime_ns: i.db_pack_ctime_ns,
            db_pack_dev: i.db_pack_dev,
            db_pack_ino: i.db_pack_ino,
            schema_hash: i.schema_hash,
            source_format: i.source_format,
            decoder_revision: i.decoder_revision,
        }
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheOpenArgs {
    pub path: String,
    /// When given, the cache must have been built from exactly this identity (`isVanillaDbCacheCurrent`).
    #[serde(default)]
    #[specta(optional)]
    pub identity: Option<DbIdentity>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheSummary {
    pub table_count: u32,
    pub column_count: u32,
    /// Sum of every table's row count.
    pub row_total: f64,
    pub pool_count: u32,
    pub payload_bytes: f64,
    pub game: Option<String>,
    pub schema_hash: Option<String>,
    pub db_pack_path: Option<String>,
    pub db_pack_size: Option<f64>,
    pub db_pack_mtime_ms: Option<f64>,
    pub db_pack_mtime_ns: Option<String>,
    pub db_pack_ctime_ns: Option<String>,
    pub db_pack_dev: Option<String>,
    pub db_pack_ino: Option<String>,
    pub source_format: Option<String>,
    pub decoder_revision: Option<String>,
}

/// `ready` carries the summary fields next to `status`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum VanillaDbCacheOpenResult {
    Ready(Box<VanillaDbCacheSummary>),
    Miss { reason: String },
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCachePathArgs {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTablePaths {
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTableArgs {
    pub path: String,
    /// Packed table path, matched like `normalizePackFilePathKey` (case and slash insensitive).
    pub table: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheColumnInfo {
    pub name: String,
    pub field_type: String,
    pub is_key: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTableInfo {
    pub packed_file_path: String,
    pub db_name: String,
    pub row_count: u32,
    pub schema_version: f64,
    pub packed_file_version: Option<f64>,
    pub guid: Option<String>,
    pub columns: Vec<VanillaDbCacheColumnInfo>,
}

impl From<&TableMeta> for VanillaDbCacheTableInfo {
    fn from(t: &TableMeta) -> Self {
        Self {
            packed_file_path: t.packed_file_path.clone(),
            db_name: t.db_name.clone(),
            row_count: t.row_count,
            schema_version: t.schema_version,
            packed_file_version: t.packed_file_version,
            guid: t.guid.clone(),
            columns: t
                .columns
                .iter()
                .map(|c| VanillaDbCacheColumnInfo { name: c.name.clone(), field_type: c.field_type.clone(), is_key: c.is_key })
                .collect(),
        }
    }
}

/// One cell of `getTypedTableRows`: I64 as a decimal string, strings, finite numbers, booleans, `null` for an
/// absent OptionalStringU8. Only describes the wire type: rows serialise straight from `TypedTable`.
#[allow(dead_code)]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(untagged)]
pub enum TypedValue {
    Text(String),
    Number(f64),
    Bool(bool),
    Null,
}

/// Serialises the table as an array of `{ column: value }` objects without building them first.
pub struct TypedRowsData(pub TypedTable);

impl Serialize for TypedRowsData {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let table = &self.0;
        let mut rows = serializer.serialize_seq(Some(table.row_count))?;
        for row in 0..table.row_count {
            rows.serialize_element(&TypedRow { table, row })?;
        }
        rows.end()
    }
}

struct TypedRow<'a> {
    table: &'a TypedTable,
    row: usize,
}

impl Serialize for TypedRow<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.table.columns.len()))?;
        for (name, column) in &self.table.columns {
            let row = self.row;
            match column {
                TypedColumn::I64(values) | TypedColumn::Strings(values) => map.serialize_entry(name, &values[row])?,
                TypedColumn::OptionalStrings(values, present) => {
                    if present[row] {
                        map.serialize_entry(name, &values[row])?
                    } else {
                        map.serialize_entry(name, &Option::<()>::None)?
                    }
                }
                TypedColumn::Booleans(values) => map.serialize_entry(name, &values[row])?,
                TypedColumn::Numbers(values) => map.serialize_entry(name, &values[row])?,
            }
        }
        map.end()
    }
}

#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTypedRows {
    pub row_count: u32,
    #[specta(type = Vec<std::collections::HashMap<String, TypedValue>>)]
    pub rows: TypedRowsData,
}

#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ColumnKind {
    Strings,
    Numbers,
    I64Strings,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheColumnArgs {
    pub path: String,
    pub table: String,
    pub column: String,
    pub kind: ColumnKind,
}

/// A decoded column. `numbers` holds `null` where the value is NaN or infinite (JSON cannot carry them), exactly
/// what `JSON.stringify(Array.from(float64Array))` writes.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", content = "values", rename_all = "camelCase")]
pub enum VanillaDbCacheColumn {
    Strings(Vec<String>),
    Numbers(Vec<Option<f64>>),
    I64Strings(Vec<String>),
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VanillaLocCacheOpenResult {
    Ready { count: u32, has_complete_provenance: bool },
    Miss { reason: String },
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheGetArgs {
    pub path: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheValues {
    /// One per requested key; `null` when the cache does not hold it.
    pub values: Vec<Option<String>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEntriesArgs {
    pub path: String,
    pub offset: u32,
    pub limit: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEntry {
    pub key: String,
    pub value: String,
    pub rank: u32,
    pub source_label: Option<String>,
    /// `4294967295` when the cache was built without row indices.
    pub row_index: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEntries {
    pub count: u32,
    pub entries: Vec<VanillaLocCacheEntry>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCacheCloseResult {
    /// False when the path was not open.
    pub closed: bool,
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

fn summary(reader: &VanillaDbCache) -> VanillaDbCacheSummary {
    let meta = reader.meta();
    VanillaDbCacheSummary {
        table_count: meta.tables.len() as u32,
        column_count: meta.tables.iter().map(|t| t.columns.len() as u32).sum(),
        // fold, not sum: an empty f64 sum is -0.0
        row_total: meta.tables.iter().fold(0.0, |total, t| total + f64::from(t.row_count)),
        pool_count: meta.pool.count,
        payload_bytes: meta.payload_bytes as f64,
        game: meta.game.clone(),
        schema_hash: meta.schema_hash.clone(),
        db_pack_path: meta.db_pack_path.clone(),
        db_pack_size: meta.db_pack_size,
        db_pack_mtime_ms: meta.db_pack_mtime_ms,
        db_pack_mtime_ns: meta.db_pack_mtime_ns.clone(),
        db_pack_ctime_ns: meta.db_pack_ctime_ns.clone(),
        db_pack_dev: meta.db_pack_dev.clone(),
        db_pack_ino: meta.db_pack_ino.clone(),
        source_format: meta.source_format.clone(),
        decoder_revision: meta.decoder_revision.clone(),
    }
}

/// Opens (or reuses) the vanilla DB cache at `path` and keeps it open. Reuse requires the same file stamp and the
/// same identity; otherwise the file is reopened. `{ status: "miss" }` for any file `openVanillaDbCache` rejects.
#[specta::specta]
pub async fn vanilla_db_cache_open(
    ctx: CommandContext,
    args: VanillaDbCacheOpenArgs,
) -> Result<VanillaDbCacheOpenResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let registry = &state.shared.caches;
            let key = registry_key(&args.path);
            let identity: Option<DbCacheIdentity> = args.identity.map(Into::into);
            let stamp = file_stamp(Path::new(&args.path));
            if let Some(Entry { reader: Reader::Db(reader), stamp: opened, identity: opened_identity, .. }) = registry.get(&key) {
                if opened == stamp && opened_identity == identity {
                    return Ok(VanillaDbCacheOpenResult::Ready(Box::new(summary(&reader))));
                }
            }
            match open_db(&args.path, identity.as_ref())? {
                Ok(reader) => {
                    let result = VanillaDbCacheOpenResult::Ready(Box::new(summary(&reader)));
                    registry.insert(key, Entry { reader: Reader::Db(Arc::new(reader)), stamp, identity, index_identity: None });
                    Ok(result)
                }
                Err(reason) => {
                    registry.remove(&key);
                    Ok(VanillaDbCacheOpenResult::Miss { reason })
                }
            }
        })
        .await?
}

/// Packed paths of every table, in cache order.
#[specta::specta]
pub async fn vanilla_db_cache_table_paths(
    ctx: CommandContext,
    args: VanillaCachePathArgs,
) -> Result<VanillaDbCacheTablePaths, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = db_reader(&state.shared.caches, &args.path)?;
            Ok(VanillaDbCacheTablePaths { paths: reader.table_paths() })
        })
        .await?
}

/// Column layout of one table (`getTableMeta`); `null` for an unknown table.
#[specta::specta]
pub async fn vanilla_db_cache_table_meta(
    ctx: CommandContext,
    args: VanillaDbCacheTableArgs,
) -> Result<Option<VanillaDbCacheTableInfo>, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = db_reader(&state.shared.caches, &args.path)?;
            Ok(reader.table_meta(&args.table).map(VanillaDbCacheTableInfo::from))
        })
        .await?
}

/// `getTypedTableRows`: rows as objects of JSON-safe values; `null` for an unknown table.
#[specta::specta]
pub async fn vanilla_db_cache_typed_rows(
    ctx: CommandContext,
    args: VanillaDbCacheTableArgs,
) -> Result<Option<VanillaDbCacheTypedRows>, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = db_reader(&state.shared.caches, &args.path)?;
            let table = reader.typed_table(&args.table).map_err(read_error)?;
            Ok(table.map(|table| VanillaDbCacheTypedRows { row_count: table.row_count as u32, rows: TypedRowsData(table) }))
        })
        .await?
}

/// One column: `getColumnStrings`, `getColumnNumbers` or `getColumnI64Strings`; `null` when the table or column
/// does not exist or is of another kind.
#[specta::specta]
pub async fn vanilla_db_cache_column(
    ctx: CommandContext,
    args: VanillaDbCacheColumnArgs,
) -> Result<Option<VanillaDbCacheColumn>, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = db_reader(&state.shared.caches, &args.path)?;
            let column = match args.kind {
                ColumnKind::Strings => reader
                    .column_strings(&args.table, &args.column)
                    .map_err(read_error)?
                    .map(VanillaDbCacheColumn::Strings),
                ColumnKind::I64Strings => reader
                    .column_i64_strings(&args.table, &args.column)
                    .map_err(read_error)?
                    .map(VanillaDbCacheColumn::I64Strings),
                ColumnKind::Numbers => reader.column_numbers(&args.table, &args.column).map_err(read_error)?.map(|values| {
                    VanillaDbCacheColumn::Numbers(values.iter().map(|v| v.is_finite().then_some(*v)).collect())
                }),
            };
            Ok(column)
        })
        .await?
}

/// Opens (or reuses) the vanilla loc cache at `path` and keeps it open. `{ status: "miss" }` for any file
/// `openVanillaLocCache` rejects.
#[specta::specta]
pub async fn vanilla_loc_cache_open(
    ctx: CommandContext,
    args: VanillaCachePathArgs,
) -> Result<VanillaLocCacheOpenResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let registry = &state.shared.caches;
            let key = registry_key(&args.path);
            let stamp = file_stamp(Path::new(&args.path));
            if let Some(Entry { reader: Reader::Loc(reader), stamp: opened, .. }) = registry.get(&key) {
                if opened == stamp {
                    return Ok(VanillaLocCacheOpenResult::Ready {
                        count: reader.count(),
                        has_complete_provenance: reader.has_complete_provenance(),
                    });
                }
            }
            match open_loc(&args.path)? {
                Ok(reader) => {
                    let result = VanillaLocCacheOpenResult::Ready {
                        count: reader.count(),
                        has_complete_provenance: reader.has_complete_provenance(),
                    };
                    registry.insert(key, Entry { reader: Reader::Loc(Arc::new(reader)), stamp, identity: None, index_identity: None });
                    Ok(result)
                }
                Err(reason) => {
                    registry.remove(&key);
                    Ok(VanillaLocCacheOpenResult::Miss { reason })
                }
            }
        })
        .await?
}

/// `get` for each key, in order.
#[specta::specta]
pub async fn vanilla_loc_cache_get(
    ctx: CommandContext,
    args: VanillaLocCacheGetArgs,
) -> Result<VanillaLocCacheValues, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = loc_reader(&state.shared.caches, &args.path)?;
            let mut values = Vec::with_capacity(args.keys.len());
            for key in &args.keys {
                values.push(reader.get(key).map_err(CommandError::internal)?);
            }
            Ok(VanillaLocCacheValues { values })
        })
        .await?
}

/// Entries `[offset, offset + limit)` in key order with their provenance (`forEachEntry`, paginated).
#[specta::specta]
pub async fn vanilla_loc_cache_entries(
    ctx: CommandContext,
    args: VanillaLocCacheEntriesArgs,
) -> Result<VanillaLocCacheEntries, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend
        .spawn_cpu(move || {
            let reader = loc_reader(&state.shared.caches, &args.path)?;
            let entries = reader.entries(args.offset as usize, args.limit as usize).map_err(CommandError::internal)?;
            Ok(VanillaLocCacheEntries {
                count: reader.count(),
                entries: entries
                    .into_iter()
                    .map(|e| VanillaLocCacheEntry {
                        key: e.key,
                        value: e.value,
                        rank: e.rank,
                        source_label: e.source_label,
                        row_index: e.row_index,
                    })
                    .collect(),
            })
        })
        .await?
}

/// Drops the open reader (DB or loc) for `path`, releasing its file handle.
#[specta::specta]
pub async fn vanilla_cache_close(
    ctx: CommandContext,
    args: VanillaCachePathArgs,
) -> Result<VanillaCacheCloseResult, CommandError> {
    Ok(VanillaCacheCloseResult { closed: ctx.backend().shared.caches.release(&registry_key(&args.path)) })
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        vanilla_db_cache_open,
        vanilla_db_cache_table_paths,
        vanilla_db_cache_table_meta,
        vanilla_db_cache_typed_rows,
        vanilla_db_cache_column,
        vanilla_loc_cache_open,
        vanilla_loc_cache_get,
        vanilla_loc_cache_entries,
        vanilla_cache_close,
    ]
}
