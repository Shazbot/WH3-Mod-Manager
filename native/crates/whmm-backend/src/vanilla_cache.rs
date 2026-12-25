//! Vanilla cache readers (F2a): an open-reader registry in `Backend` and the `vanilla_*_cache_*` commands.
//!
//! The readers themselves live in `whmm-core` (`vanilla_db_cache::reader`, `vanilla_loc_cache::reader`). This
//! module keeps them open by normalised path, reopens one whose file changed (size or mtime) and exposes the
//! reads as commands. **A miss is not an error**: `*_open` resolves `{ status: "miss", reason }` for any file the
//! TypeScript readers would reject with `undefined` (foreign, old, truncated, stale identity). An integrity
//! failure is the error `CACHE_INTEGRITY`, any other decode problem `CACHE_INVALID`, and a read command on a
//! path that no longer opens is `CACHE_MISS`.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::SystemTime;

#[cfg(any(test, feature = "test-harness"))]
use serde::ser::{SerializeMap, SerializeSeq, Serializer};
use serde::{Deserialize, Serialize};
use whmm_core::fs_safe::{RealFs, SafeFs};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::vanilla_db_cache::{build_vanilla_db_cache, frame, BuildError, EntrySpec};
use whmm_core::vanilla_db_cache::reader::{DbCacheIdentity, OpenFailure, VanillaDbCache, DEFAULT_DECODED_CACHE_BYTES};
#[cfg(any(test, feature = "test-harness"))]
use whmm_core::vanilla_db_cache::reader::{TableMeta, TypedColumn};
#[cfg(any(test, feature = "test-harness"))]
use whmm_core::vanilla_db_cache::reader::{ReadError, TypedTable};
use whmm_core::vanilla_loc_cache::reader::VanillaLocCache;
#[cfg(any(test, feature = "test-harness"))]
use whmm_core::vanilla_pack_files_cache::VanillaPackFilesCache;
use whmm_core::vanilla_pack_index::{PackIndexIdentity, VanillaPackIndex};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

// ---------------------------------------------------------------------------------------------------------------
// Registry

#[derive(Clone)]
pub(crate) enum Reader {
    Db(Arc<VanillaDbCache>),
    Loc(Arc<VanillaLocCache>),
    PackIndex(Arc<VanillaPackIndex>),
    #[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheOpenArgs {
    pub path: String,
    /// When given, the cache must have been built from exactly this identity (`isVanillaDbCacheCurrent`).
    #[serde(default)]
    #[specta(optional)]
    pub identity: Option<DbIdentity>,
}

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
/// `ready` carries the summary fields next to `status`.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum VanillaDbCacheOpenResult {
    Ready(Box<VanillaDbCacheSummary>),
    Miss { reason: String },
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCachePathArgs {
    pub path: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTablePaths {
    pub paths: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTableArgs {
    pub path: String,
    /// Packed table path, matched like `normalizePackFilePathKey` (case and slash insensitive).
    pub table: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheColumnInfo {
    pub name: String,
    pub field_type: String,
    pub is_key: bool,
}

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
/// Serialises the table as an array of `{ column: value }` objects without building them first.
pub struct TypedRowsData(pub TypedTable);

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
struct TypedRow<'a> {
    table: &'a TypedTable,
    row: usize,
}

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
#[derive(Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheTypedRows {
    pub row_count: u32,
    #[specta(type = Vec<std::collections::HashMap<String, TypedValue>>)]
    pub rows: TypedRowsData,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ColumnKind {
    Strings,
    Numbers,
    I64Strings,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheColumnArgs {
    pub path: String,
    pub table: String,
    pub column: String,
    pub kind: ColumnKind,
}

#[cfg(any(test, feature = "test-harness"))]
/// A decoded column. `numbers` holds `null` where the value is NaN or infinite (JSON cannot carry them), exactly
/// what `JSON.stringify(Array.from(float64Array))` writes.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", content = "values", rename_all = "camelCase")]
pub enum VanillaDbCacheColumn {
    Strings(Vec<String>),
    Numbers(Vec<Option<f64>>),
    I64Strings(Vec<String>),
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum VanillaLocCacheOpenResult {
    Ready { count: u32, has_complete_provenance: bool },
    Miss { reason: String },
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheGetArgs {
    pub path: String,
    pub keys: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheValues {
    /// One per requested key; `null` when the cache does not hold it.
    pub values: Vec<Option<String>>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEntriesArgs {
    pub path: String,
    pub offset: u32,
    pub limit: u32,
}

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaLocCacheEntries {
    pub count: u32,
    pub entries: Vec<VanillaLocCacheEntry>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCacheCloseResult {
    /// False when the path was not open.
    pub closed: bool,
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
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

#[cfg(any(test, feature = "test-harness"))]
/// Drops the open reader (DB or loc) for `path`, releasing its file handle.
#[specta::specta]
pub async fn vanilla_cache_close(
    ctx: CommandContext,
    args: VanillaCachePathArgs,
) -> Result<VanillaCacheCloseResult, CommandError> {
    Ok(VanillaCacheCloseResult { closed: ctx.backend().shared.caches.release(&registry_key(&args.path)) })
}

// ---------------------------------------------------------------------------------------------------------------
// WDBC store (S9-4): identity, build, publish, policy, single flight, corrupt discard
//
// Rust is the only writer of `vanilla-db-cache-<game>.bin`. Port of `src/vanillaDbCache/{store,exactBuild,
// rebuildPolicy,openPolicy,buildGeneration}.ts` and `publishCacheFiles`: the result is a confirmed `{ path, identity }`
// instead of a TypeScript reader. State is process-wide (statics, as the WVPI store), keyed by userData root, game
// or identity key, so every test uses its own temp userData.

type ProgressFn<'a> = &'a mut dyn FnMut(&str, f64, &str, Option<String>);
type FlagFn<'a> = &'a (dyn Fn() -> bool + Sync);

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheEnsureArgs {
    pub game: String,
    pub data_folder: String,
    pub db_pack_name: String,
    /// The bundled `schema_<game>.json.zst`; its file bytes are hashed for the identity.
    pub schema_path: String,
    pub user_data_path: String,
    /// The captured app request generation (`buildGeneration`): a newer call supersedes older ones per userData root.
    #[specta(type = f64)]
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum VanillaDbCacheEnsureStatus {
    /// An existing current file (or the one confirmed earlier at this generation).
    Opened,
    Built,
    /// No data folder, readable schema or regular `db.pack`.
    Unavailable,
    /// The rebuild policy gave up on this identity for the session.
    Abandoned,
    Cancelled,
    /// `db.pack` has no DB tables; not recorded as a failure.
    Empty,
    Failed,
}

/// `VanillaDbCacheIdentity`: what the cache was built from.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheIdentityInfo {
    pub game: String,
    pub db_pack_path: String,
    pub db_pack_size: f64,
    pub db_pack_mtime_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub db_pack_mtime_ns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub db_pack_ctime_ns: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub db_pack_dev: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub db_pack_ino: Option<String>,
    pub schema_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source_format: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub decoder_revision: Option<String>,
}

impl From<&DbCacheIdentity> for VanillaDbCacheIdentityInfo {
    fn from(i: &DbCacheIdentity) -> Self {
        Self {
            game: i.game.clone(),
            db_pack_path: i.db_pack_path.clone(),
            db_pack_size: i.db_pack_size,
            db_pack_mtime_ms: i.db_pack_mtime_ms,
            db_pack_mtime_ns: i.db_pack_mtime_ns.clone(),
            db_pack_ctime_ns: i.db_pack_ctime_ns.clone(),
            db_pack_dev: i.db_pack_dev.clone(),
            db_pack_ino: i.db_pack_ino.clone(),
            schema_hash: i.schema_hash.clone(),
            source_format: i.source_format.clone(),
            decoder_revision: i.decoder_revision.clone(),
        }
    }
}

/// `path` and `identity` are present for `opened` and `built` (the confirmed pair); `identity` also tells a caller what
/// a `failed`/`cancelled`/`empty`/`abandoned` result was about.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaDbCacheEnsureResult {
    pub status: VanillaDbCacheEnsureStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub identity: Option<VanillaDbCacheIdentityInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub detail: Option<String>,
}

impl VanillaDbCacheEnsureResult {
    fn of(status: VanillaDbCacheEnsureStatus, identity: Option<&DbCacheIdentity>, detail: Option<String>) -> Self {
        Self { status, path: None, identity: identity.map(Into::into), detail }
    }
    /// No data folder (or game) to build a cache for.
    pub(crate) fn unavailable() -> Self {
        Self::of(VanillaDbCacheEnsureStatus::Unavailable, None, None)
    }
    fn confirmed(status: VanillaDbCacheEnsureStatus, path: String, identity: &DbCacheIdentity) -> Self {
        Self { status, path: Some(path), identity: Some(identity.into()), detail: None }
    }
}

/// A typed refusal: a table name that must be sorted holds a character the ASCII-exact collation cannot order like ICU.
pub const COLLATION_UNSUPPORTED: &str = "COLLATION_UNSUPPORTED";

struct Confirmed {
    generation: u64,
    path: String,
    identity: DbCacheIdentity,
    /// What `db.pack` and the schema file looked like when the pair was confirmed (step 4 hit-path stamp check).
    file: crate::file_identity::FileIdentity,
    schema_stamp: Option<(u64, Option<SystemTime>)>,
}

#[derive(Default)]
struct Flight {
    outcome: Mutex<Option<VanillaDbCacheEnsureResult>>,
    ready: Condvar,
}

#[derive(Default)]
pub(crate) struct WdbcState {
    /// Highest generation seen per userData root (`buildGeneration`: older work is superseded).
    pub(crate) latest: HashMap<String, u64>,
    /// `readerByGame`: the confirmed pair per `userData\ngame`, valid until the generation moves.
    confirmed: HashMap<String, Confirmed>,
    /// `rebuildPolicy`: identity keys given up on for the session, and the failures counted per key.
    abandoned: HashSet<String>,
    failures: HashMap<String, u32>,
    /// `buildsInFlight`, per identity key.
    flights: HashMap<String, Arc<Flight>>,
}

/// `MAX_RETRIES_AFTER_FAILURE`: one retry after a recoverable failure.
const MAX_RETRIES_AFTER_FAILURE: u32 = 1;
pub(crate) const CANCEL_POLL: std::time::Duration = std::time::Duration::from_millis(100);

static WDBC_STATE: OnceLock<Mutex<WdbcState>> = OnceLock::new();
static NEXT_BUILD_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn wdbc_state() -> std::sync::MutexGuard<'static, WdbcState> {
    WDBC_STATE.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn wdbc_cache_path(user_data: &str, game: &str) -> String {
    Path::new(user_data).join(format!("vanilla-db-cache-{game}.bin")).to_string_lossy().into_owned()
}

/// `buildGeneration.capture()` as seen by Rust: the call's generation becomes the latest if it is newer.
pub(crate) fn wdbc_register_generation(user_data: &str, generation: u64) {
    let mut state = wdbc_state();
    let latest = state.latest.entry(user_data.to_string()).or_default();
    *latest = (*latest).max(generation);
}

pub(crate) fn wdbc_generation_current(user_data: &str, generation: u64) -> bool {
    wdbc_state().latest.get(user_data).is_none_or(|latest| *latest <= generation)
}

/// `rebuildPolicy.mayBuild`.
pub(crate) fn wdbc_may_build(key: &str) -> bool {
    !wdbc_state().abandoned.contains(key)
}

/// `recordUnopenable`: abandoned at once.
pub(crate) fn wdbc_record_unopenable(key: &str) {
    wdbc_state().abandoned.insert(key.to_string());
}

/// `recordRecoverableFailure`: abandons on the second failure; returns `(abandoned, failureCount)`.
pub(crate) fn wdbc_record_failure(key: &str) -> (bool, u32) {
    let mut state = wdbc_state();
    let count = state.failures.entry(key.to_string()).or_default();
    *count += 1;
    let count = *count;
    if count > MAX_RETRIES_AFTER_FAILURE {
        state.abandoned.insert(key.to_string());
    }
    (state.abandoned.contains(key), count)
}

/// `getIdentity` plus the schema bytes it hashed. Undefined without a data folder, a readable schema or a regular
/// `db.pack`.
struct DbSource {
    identity: DbCacheIdentity,
    schema_bytes: Vec<u8>,
    schema_stamp: Option<(u64, Option<SystemTime>)>,
    file: crate::file_identity::FileIdentity,
}

fn db_pack_path(args: &VanillaDbCacheEnsureArgs) -> String {
    crate::file_identity::node_resolve(&format!("{}{}{}", args.data_folder, std::path::MAIN_SEPARATOR, args.db_pack_name))
}

fn read_db_source(args: &VanillaDbCacheEnsureArgs) -> Option<DbSource> {
    if args.data_folder.is_empty() {
        return None;
    }
    let schema_stamp = file_stamp(Path::new(&args.schema_path));
    let schema_bytes = match std::fs::read(&args.schema_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            log::warn!("vanilla db cache: could not hash the schema {}: {error}", args.schema_path);
            return None;
        }
    };
    let schema_hash = whmm_core::sha1::sha1_hex(&schema_bytes);
    let file = crate::file_identity::canonical_file_identity(&db_pack_path(args))?;
    let identity = DbCacheIdentity {
        game: args.game.clone(),
        db_pack_path: file.path.clone(),
        db_pack_size: file.stat.size as f64,
        db_pack_mtime_ms: file.mtime_ms(),
        db_pack_mtime_ns: Some(file.stat.mtime_ns.to_string()),
        db_pack_ctime_ns: Some(file.stat.ctime_ns.to_string()),
        db_pack_dev: Some(file.stat.dev.to_string()),
        db_pack_ino: Some(file.stat.ino.to_string()),
        schema_hash,
        source_format: Some(frame::SOURCE_FORMAT.to_string()),
        decoder_revision: Some(frame::DECODER_REVISION.to_string()),
    };
    Some(DbSource { identity, schema_bytes, schema_stamp, file })
}

/// `isSourceStillCurrent`: `db.pack` (canonical path, size, times, dev, ino) and the schema file are as they were. The
/// schema is hashed once per ensure, so this re-checks its size and mtime instead of hashing it every poll.
fn db_source_still_current(args: &VanillaDbCacheEnsureArgs, source: &DbSource) -> bool {
    crate::file_identity::canonical_file_identity(&db_pack_path(args)).as_ref() == Some(&source.file)
        && source.schema_stamp.is_some()
        && file_stamp(Path::new(&args.schema_path)) == source.schema_stamp
}

/// `openPolicy.openCacheCandidate` over the file source and the Rust reader.
enum Existing {
    Opened(Box<VanillaDbCache>),
    Missing,
    Stale,
    Invalid,
    IoError(String),
}

impl Existing {
    fn kind(&self) -> &'static str {
        match self {
            Existing::Opened(_) => "opened",
            Existing::Missing => "missing",
            Existing::Stale => "stale",
            Existing::Invalid => "invalid",
            Existing::IoError(_) => "io-error",
        }
    }
}

fn open_existing(path: &str, identity: &DbCacheIdentity) -> Existing {
    let source = match whmm_core::vanilla_db_cache::reader::FileSource::open(Path::new(path)) {
        Ok(source) => source,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Existing::Missing,
        Err(error) => return Existing::IoError(error.to_string()),
    };
    match VanillaDbCache::open(Box::new(source), None, DEFAULT_DECODED_CACHE_BYTES) {
        Err(_) => Existing::Invalid,
        Ok(reader) if whmm_core::vanilla_db_cache::reader::is_current(reader.meta(), identity) => {
            Existing::Opened(Box::new(reader))
        }
        Ok(_) => Existing::Stale,
    }
}

/// Keeps the confirmed reader open in the registry (the TypeScript store held it in `readerByGame`) and records the
/// confirmed pair for this generation.
fn confirm_db_cache(
    registry: &CacheRegistry,
    args: &VanillaDbCacheEnsureArgs,
    path: &str,
    identity: &DbCacheIdentity,
    reader: VanillaDbCache,
    stamp: Option<(u64, Option<SystemTime>)>,
    source: &DbSource,
) {
    registry.insert(
        registry_key(path),
        Entry { reader: Reader::Db(Arc::new(reader)), stamp, identity: Some(identity.clone()), index_identity: None },
    );
    wdbc_state().confirmed.insert(
        format!("{}\n{}", args.user_data_path, args.game),
        Confirmed {
            generation: args.generation,
            path: path.to_string(),
            identity: identity.clone(),
            file: source.file.clone(),
            schema_stamp: source.schema_stamp,
        },
    );
}

enum BuildEnd {
    Built,
    Empty,
    InvalidOutput,
    Cancelled,
}

enum BuildFailure {
    /// An exception in TypeScript terms: recorded as a recoverable failure.
    Failed(String),
    /// A refusal that is not a cache failure (not recorded).
    Refused(CommandError),
}

impl From<String> for BuildFailure {
    fn from(message: String) -> Self {
        BuildFailure::Failed(message)
    }
}

/// `selectVanillaDbTableEntries`: table files (`db\`, `unusedtables\` or any `.loc`) in collator order. Names with a
/// non-ASCII character cannot be ordered exactly by `collation::compare`, so they are refused.
fn select_table_entries(reader: &PackReader) -> Result<Vec<EntrySpec>, CommandError> {
    let mut entries = Vec::new();
    for (index, entry) in reader.index().entries.iter().enumerate() {
        let Some(path) = whmm_search::tables::parse_db_table_path(&entry.name) else { continue };
        if !entry.name.is_ascii() {
            return Err(CommandError::new(
                COLLATION_UNSUPPORTED,
                format!(
                    "The DB table name {:?} has a non-ASCII character; its collation order is not reproduced in Rust",
                    entry.name
                ),
            ));
        }
        entries.push(EntrySpec { index, name: entry.name.clone(), db_name: path.name.to_string() });
    }
    entries.sort_by(|a, b| whmm_core::collation::compare(&a.name, &b.name));
    Ok(entries)
}

/// `buildCacheFile`.
fn build_db_cache_file(
    args: &VanillaDbCacheEnsureArgs,
    game: PackGame,
    source: &DbSource,
    cache_path: &str,
    registry: &CacheRegistry,
    report: ProgressFn,
    cancelled: FlagFn,
) -> Result<BuildEnd, BuildFailure> {
    let identity = &source.identity;
    let current = || !cancelled() && wdbc_generation_current(&args.user_data_path, args.generation);
    let stopped = || !current() || !db_source_still_current(args, source);
    let started = std::time::Instant::now();
    log::info!("vanilla db cache: building for {} from {}", args.game, identity.db_pack_path);

    report("indexing", 5.0, "running", None);
    let reader = PackReader::open(&identity.db_pack_path, game, DEFAULT_MAX_INDEX_BYTES)
        .map_err(|e| BuildFailure::Failed(e.0))?;
    if stopped() {
        return Ok(BuildEnd::Cancelled);
    }
    let entries = select_table_entries(&reader).map_err(BuildFailure::Refused)?;
    drop(reader);
    if entries.is_empty() {
        log::info!("vanilla db cache: no db tables in the pack, nothing to build");
        return Ok(BuildEnd::Empty);
    }

    report("parsing", 20.0, "running", None);
    let schema_json = whmm_core::zstd_codec::decompress(&source.schema_bytes)
        .map_err(|e| BuildFailure::Failed(format!("Failed to decompress schema {}: {e}", args.schema_path)))?;
    let schema = whmm_core::db::Schema::from_json_bytes(&schema_json).map_err(|e| BuildFailure::Failed(e.0))?;
    let cancel_flag = std::sync::atomic::AtomicBool::new(false);
    let finished = std::sync::atomic::AtomicBool::new(false);
    let built = std::thread::scope(|scope| {
        // `buildVanillaDbCacheExact`: poll every 100 ms and cancel the native build once it is superseded or db.pack or
        // the schema changed.
        scope.spawn(|| {
            let mut waited = std::time::Duration::ZERO;
            while !finished.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_millis(5));
                waited += std::time::Duration::from_millis(5);
                if waited >= CANCEL_POLL {
                    waited = std::time::Duration::ZERO;
                    if stopped() {
                        cancel_flag.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                }
            }
        });
        let result = build_vanilla_db_cache(&identity.db_pack_path, game, &entries, &schema, None, &cancel_flag);
        finished.store(true, std::sync::atomic::Ordering::Relaxed);
        result
    });
    let output = match built {
        Ok(output) => {
            if stopped() {
                return Ok(BuildEnd::Cancelled);
            }
            output
        }
        Err(BuildError::Canceled) => return Ok(BuildEnd::Cancelled),
        Err(BuildError::Failed(message)) => {
            return if stopped() { Ok(BuildEnd::Cancelled) } else { Err(BuildFailure::Failed(message)) };
        }
    };
    report("encoding", 65.0, "running", None);
    let bytes = frame::assemble(identity, &output.meta_json, &output.payload)?;
    if !current() {
        return Ok(BuildEnd::Cancelled);
    }

    // The one failure known to be deterministic: the reader rejecting bytes straight from the builder.
    report("validating", 85.0, "running", None);
    if VanillaDbCache::open_bytes(bytes.clone(), Some(identity), DEFAULT_DECODED_CACHE_BYTES).is_err() {
        return Ok(BuildEnd::InvalidOutput);
    }
    if !current() {
        return Ok(BuildEnd::Cancelled);
    }

    report("writing", 92.0, "running", None);
    if let Some(parent) = Path::new(cache_path).parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| BuildFailure::Failed(format!("Cannot create {}: {e}", parent.display())))?;
    }
    if !publish_db_cache(args, source, cache_path, &bytes, registry, cancelled)? {
        return Ok(BuildEnd::Cancelled);
    }
    log::info!(
        "vanilla db cache: built {} tables, {} skipped, {:.1} MB in {:.1}s",
        output.table_count,
        output.skipped.len(),
        bytes.len() as f64 / 1_048_576.0,
        started.elapsed().as_secs_f64()
    );
    Ok(BuildEnd::Built)
}

/// A `SafeFs` whose rename is one guarded step: the registry handle of the cache path is closed, the build must still
/// be current (checked under the state lock, so a newer generation cannot slip in), then the temp file is renamed.
pub(crate) struct GuardedRename<F: FnMut(&Path, &Path) -> std::io::Result<()>>(pub(crate) F);

impl<F: FnMut(&Path, &Path) -> std::io::Result<()>> SafeFs for GuardedRename<F> {
    fn create_temp(&mut self, target: &Path) -> std::io::Result<(std::path::PathBuf, std::fs::File)> {
        RealFs.create_temp(target)
    }
    fn write_all(&mut self, file: &mut std::fs::File, bytes: &[u8]) -> std::io::Result<()> {
        RealFs.write_all(file, bytes)
    }
    fn sync(&mut self, file: &std::fs::File) -> std::io::Result<()> {
        RealFs.sync(file)
    }
    fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        (self.0)(from, to)
    }
    fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        RealFs.remove(path)
    }
    fn create_new(&mut self, destination: &Path) -> std::io::Result<std::fs::File> {
        RealFs.create_new(destination)
    }
    fn open_read(&mut self, source: &Path) -> std::io::Result<std::fs::File> {
        RealFs.open_read(source)
    }
    fn copy(&mut self, from: &mut std::fs::File, to: &mut std::fs::File) -> std::io::Result<()> {
        RealFs.copy(from, to)
    }
}

/// `publishCacheFiles`: `Ok(false)` when `shouldPublish` declined (superseded or the source changed).
fn publish_db_cache(
    args: &VanillaDbCacheEnsureArgs,
    source: &DbSource,
    cache_path: &str,
    bytes: &[u8],
    registry: &CacheRegistry,
    cancelled: FlagFn,
) -> Result<bool, BuildFailure> {
    let declined = std::cell::Cell::new(false);
    let mut fs = GuardedRename(|from: &Path, to: &Path| {
        // Windows will not rename over a handle that does not share DELETE; the registry may hold the old file.
        registry.release(&registry_key(cache_path));
        let state = wdbc_state();
        let current =
            !cancelled() && state.latest.get(&args.user_data_path).is_none_or(|latest| *latest <= args.generation);
        if !current || !db_source_still_current(args, source) {
            declined.set(true);
            return Err(std::io::Error::other("publish declined"));
        }
        let renamed = std::fs::rename(from, to);
        drop(state);
        renamed
    });
    // As the TypeScript store: no fsync. A torn file fails validation on open and is rebuilt.
    match whmm_core::fs_safe::write_file_streaming_opt_with(&mut fs, Path::new(cache_path), false, |sink| sink(bytes)) {
        Ok(()) => Ok(true),
        Err(_) if declined.get() => Ok(false),
        Err(error) => Err(BuildFailure::Failed(format!("Cannot publish {cache_path}: {error}"))),
    }
}

fn record_failure_logged(key: &str, message: &str) -> bool {
    let (abandoned, count) = wdbc_record_failure(key);
    log::info!("vanilla db cache: {message} ({count} this session){}", if abandoned { ", not trying again" } else { "" });
    abandoned
}

/// Removes the flight when the leader ends, however it ends, and wakes its followers.
struct LeaderGuard<'a> {
    key: &'a str,
    flight: Arc<Flight>,
}

impl LeaderGuard<'_> {
    fn finish(&self, result: VanillaDbCacheEnsureResult) {
        *self.flight.outcome.lock().unwrap_or_else(|p| p.into_inner()) = Some(result);
    }
}

impl Drop for LeaderGuard<'_> {
    fn drop(&mut self) {
        {
            let mut state = wdbc_state();
            if state.flights.get(self.key).is_some_and(|flight| Arc::ptr_eq(flight, &self.flight)) {
                state.flights.remove(self.key);
            }
        }
        let mut outcome = self.flight.outcome.lock().unwrap_or_else(|p| p.into_inner());
        if outcome.is_none() {
            *outcome = Some(VanillaDbCacheEnsureResult::of(
                VanillaDbCacheEnsureStatus::Failed,
                None,
                Some("The cache build did not finish".to_string()),
            ));
        }
        drop(outcome);
        self.flight.ready.notify_all();
    }
}

/// `db.pack` modified less than this long ago is treated as being written (a game update or a copy in progress).
const FRESH_DB_PACK_MS: u128 = 2000;

fn db_pack_is_fresh(file: &crate::file_identity::FileIdentity) -> bool {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i128);
    // A modification time in the future (clock skew) is not "just written".
    let age_ns = now - file.stat.mtime_ns;
    (0..(FRESH_DB_PACK_MS as i128 * 1_000_000)).contains(&age_ns)
}

/// The confirmed pair for this generation, if `db.pack` (canonical path, size, mtime, ctime, dev, ino) and the schema
/// file (size, mtime) are as they were. The schema is hashed again only when its stamp changed, and the pair is kept
/// only when the hash is unchanged. A pair that no longer holds is dropped.
fn confirmed_hit(args: &VanillaDbCacheEnsureArgs, confirmed_key: &str) -> Option<VanillaDbCacheEnsureResult> {
    let (path, identity, file, schema_stamp) = {
        let state = wdbc_state();
        let confirmed = state.confirmed.get(confirmed_key)?;
        if confirmed.generation != args.generation {
            drop(state);
            wdbc_state().confirmed.remove(confirmed_key);
            return None;
        }
        (confirmed.path.clone(), confirmed.identity.clone(), confirmed.file.clone(), confirmed.schema_stamp)
    };
    let mut still = crate::file_identity::canonical_file_identity(&db_pack_path(args)).as_ref() == Some(&file);
    let mut new_stamp = schema_stamp;
    if still {
        new_stamp = file_stamp(Path::new(&args.schema_path));
        if new_stamp != schema_stamp {
            still = new_stamp.is_some()
                && std::fs::read(&args.schema_path)
                    .is_ok_and(|bytes| whmm_core::sha1::sha1_hex(&bytes) == identity.schema_hash);
        }
    }
    let mut state = wdbc_state();
    if !still {
        state.confirmed.remove(confirmed_key);
        return None;
    }
    if new_stamp != schema_stamp {
        if let Some(confirmed) = state.confirmed.get_mut(confirmed_key) {
            confirmed.schema_stamp = new_stamp;
        }
    }
    Some(VanillaDbCacheEnsureResult::confirmed(VanillaDbCacheEnsureStatus::Opened, path, &identity))
}

/// `getVanillaDbCacheReader` + `buildCacheFile`, returning the confirmed `{ path, identity }`.
pub(crate) fn ensure_db_cache(
    args: &VanillaDbCacheEnsureArgs,
    registry: &CacheRegistry,
    report: ProgressFn,
    cancelled: FlagFn,
) -> Result<VanillaDbCacheEnsureResult, CommandError> {
    use VanillaDbCacheEnsureStatus as Status;
    let game = PackGame::from_id(&args.game)
        .ok_or_else(|| CommandError::invalid_args(format!("Unsupported game {}", args.game)))?;
    wdbc_register_generation(&args.user_data_path, args.generation);
    let cache_path = wdbc_cache_path(&args.user_data_path, &args.game);
    let confirmed_key = format!("{}\n{}", args.user_data_path, args.game);
    let superseded = |detail: &str| VanillaDbCacheEnsureResult::of(Status::Cancelled, None, Some(detail.to_string()));

    loop {
        if cancelled() {
            return Ok(superseded("Cancelled"));
        }
        if !wdbc_generation_current(&args.user_data_path, args.generation) {
            return Ok(superseded("A newer generation superseded this request"));
        }
        // A confirmed cache is returned only while db.pack and the schema file still have the stamps it was built from
        // (step 4); anything else drops the confirmation and continues as a cold ensure.
        if let Some(hit) = confirmed_hit(args, &confirmed_key) {
            return Ok(hit);
        }
        let Some(source) = read_db_source(args) else {
            return Ok(VanillaDbCacheEnsureResult::of(Status::Unavailable, None, None));
        };
        // Mid-update guard: a db.pack written moments ago may still be growing, so nothing is built from it yet.
        if db_pack_is_fresh(&source.file) {
            log::info!("vanilla db cache: {} was modified under {FRESH_DB_PACK_MS} ms ago; not building yet", source.file.path);
            return Ok(VanillaDbCacheEnsureResult::of(Status::Unavailable, None, Some("db.pack was just modified".into())));
        }
        let identity = &source.identity;
        let key = frame::identity_key(identity);
        if !wdbc_may_build(&key) {
            return Ok(VanillaDbCacheEnsureResult::of(Status::Abandoned, Some(identity), None));
        }

        // Single flight per identity key: a second caller waits for the build in progress and shares its result.
        let (flight, leader) = {
            let mut state = wdbc_state();
            match state.flights.get(&key) {
                Some(flight) => (flight.clone(), false),
                None => {
                    let flight = Arc::new(Flight::default());
                    state.flights.insert(key.clone(), flight.clone());
                    (flight, true)
                }
            }
        };
        if !leader {
            let mut outcome = flight.outcome.lock().unwrap_or_else(|p| p.into_inner());
            while outcome.is_none() {
                if cancelled() {
                    return Ok(superseded("Cancelled"));
                }
                outcome = flight.ready.wait_timeout(outcome, CANCEL_POLL).unwrap_or_else(|p| p.into_inner()).0;
            }
            let shared = outcome.clone().expect("checked above");
            drop(outcome);
            // A build another generation cancelled says nothing about this request: take it over.
            if shared.status == Status::Cancelled
                && wdbc_generation_current(&args.user_data_path, args.generation)
                && !cancelled()
            {
                continue;
            }
            return Ok(shared);
        }

        let guard = LeaderGuard { key: &key, flight };
        let result = lead_db_cache(args, game, &source, &key, &cache_path, registry, report, cancelled);
        match &result {
            Ok(result) => guard.finish(result.clone()),
            Err(error) => {
                guard.finish(VanillaDbCacheEnsureResult::of(Status::Failed, Some(identity), Some(error.message.clone())))
            }
        }
        return result;
    }
}

#[allow(clippy::too_many_arguments)]
fn lead_db_cache(
    args: &VanillaDbCacheEnsureArgs,
    game: PackGame,
    source: &DbSource,
    key: &str,
    cache_path: &str,
    registry: &CacheRegistry,
    report: ProgressFn,
    cancelled: FlagFn,
) -> Result<VanillaDbCacheEnsureResult, CommandError> {
    use VanillaDbCacheEnsureStatus as Status;
    let identity = &source.identity;
    let current = || !cancelled() && wdbc_generation_current(&args.user_data_path, args.generation);

    let stamp = file_stamp(Path::new(cache_path));
    match open_existing(cache_path, identity) {
        Existing::Opened(reader) => {
            confirm_db_cache(registry, args, cache_path, identity, *reader, stamp, source);
            return Ok(VanillaDbCacheEnsureResult::confirmed(Status::Opened, cache_path.to_string(), identity));
        }
        Existing::IoError(error) => {
            record_failure_logged(key, &format!("could not open the cache: {error}"));
            return Ok(VanillaDbCacheEnsureResult::of(
                Status::Failed,
                Some(identity),
                Some(format!("Could not open the cache: {error}")),
            ));
        }
        Existing::Invalid => {
            if record_failure_logged(key, "existing cache would not open") {
                return Ok(VanillaDbCacheEnsureResult::of(
                    Status::Abandoned,
                    Some(identity),
                    Some("The existing cache would not open".into()),
                ));
            }
        }
        Existing::Missing | Existing::Stale => {}
    }

    match build_db_cache_file(args, game, source, cache_path, registry, report, cancelled) {
        Ok(BuildEnd::Cancelled) => {
            report("complete", 0.0, "cancelled", None);
            return Ok(VanillaDbCacheEnsureResult::of(Status::Cancelled, Some(identity), None));
        }
        Ok(BuildEnd::Empty) => {
            report("complete", 0.0, "failed", Some("No DB tables found".into()));
            return Ok(VanillaDbCacheEnsureResult::of(Status::Empty, Some(identity), Some("No DB tables found".into())));
        }
        Ok(BuildEnd::InvalidOutput) => {
            wdbc_record_unopenable(key);
            report("complete", 0.0, "failed", Some("Generated cache failed validation".into()));
            log::info!("vanilla db cache: the reader rejected bytes directly from the builder, not building it again");
            return Ok(VanillaDbCacheEnsureResult::of(
                Status::Failed,
                Some(identity),
                Some("Generated cache failed validation".into()),
            ));
        }
        Err(BuildFailure::Refused(error)) => {
            report("complete", 0.0, "failed", Some(error.message.clone()));
            return Err(error);
        }
        Err(BuildFailure::Failed(message)) => {
            record_failure_logged(key, &format!("build failed: {message}"));
            report("complete", 0.0, "failed", Some(message.clone()));
            return Ok(VanillaDbCacheEnsureResult::of(Status::Failed, Some(identity), Some(message)));
        }
        Ok(BuildEnd::Built) => {}
    }

    if !current() {
        report("complete", 0.0, "cancelled", None);
        return Ok(VanillaDbCacheEnsureResult::of(Status::Cancelled, Some(identity), None));
    }
    let stamp = file_stamp(Path::new(cache_path));
    let reader = match open_existing(cache_path, identity) {
        Existing::Opened(reader) => reader,
        other => {
            let detail = format!("Cache could not be opened ({})", other.kind());
            record_failure_logged(key, &format!("freshly built cache could not be opened ({})", other.kind()));
            report("complete", 0.0, "failed", Some(detail.clone()));
            return Ok(VanillaDbCacheEnsureResult::of(Status::Failed, Some(identity), Some(detail)));
        }
    };
    if !current() {
        drop(reader);
        report("complete", 0.0, "cancelled", None);
        return Ok(VanillaDbCacheEnsureResult::of(Status::Cancelled, Some(identity), None));
    }
    confirm_db_cache(registry, args, cache_path, identity, *reader, stamp, source);
    report("complete", 100.0, "complete", None);
    Ok(VanillaDbCacheEnsureResult::confirmed(Status::Built, cache_path.to_string(), identity))
}

/// Ensures the current game's vanilla DB cache (`WDBC` v4) and returns the confirmed path and identity. Rust is the
/// only writer: identity, entry selection, framing, validation, atomic publish, rebuild policy, generation and cancel.
/// Progress goes out on `vanilla_db_cache_build_progress`. Cancel the request (or send a newer generation) to stop it.
#[specta::specta]
pub async fn vanilla_db_cache_ensure(
    ctx: CommandContext,
    args: VanillaDbCacheEnsureArgs,
) -> Result<VanillaDbCacheEnsureResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    let request_id = ctx.request_id().map(str::to_string);
    backend
        .spawn_heavy(move || {
            let game = args.game.clone();
            let mut build_id = None::<String>;
            ensure_db_cache(
                &args,
                &state.shared.caches,
                &mut |phase, percent, status, detail| {
                    // `buildId` is `<game>-<n>`, taken when the build starts (its first report).
                    let build_id = build_id
                        .get_or_insert_with(|| {
                            format!("{game}-{}", NEXT_BUILD_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
                        })
                        .clone();
                    ctx.emit(&crate::events::VanillaDbCacheBuildProgress {
                        request_id: request_id.clone(),
                        build_id,
                        game: game.clone(),
                        phase: phase.into(),
                        percent,
                        status: status.into(),
                        detail,
                    });
                },
                &|| ctx.is_cancelled(),
            )
        })
        .await?
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum VanillaCacheKind {
    Db,
    Loc,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCachesDiscardCorruptArgs {
    pub kind: VanillaCacheKind,
    pub game: String,
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VanillaCachesDiscardCorruptResult {
    /// The file existed and was deleted (ENOENT is not an error).
    pub removed: bool,
    /// The rebuild policy now gives up on the identity the file was built from (db only).
    pub abandoned: bool,
}

/// `discardCorruptReader`: records a recoverable failure for the identity the file was built from, forgets the
/// confirmed pair, closes the registry handle and unlinks the file. The loc kind has no policy counter in TypeScript, so
/// it only closes the handle and unlinks.
pub(crate) fn discard_corrupt_cache(
    registry: &CacheRegistry,
    args: &VanillaCachesDiscardCorruptArgs,
) -> VanillaCachesDiscardCorruptResult {
    let key = registry_key(&args.path);
    let mut abandoned = false;
    if args.kind == VanillaCacheKind::Db {
        let confirmed_identity_key = {
            let mut state = wdbc_state();
            let confirmed_keys: Vec<String> = state
                .confirmed
                .iter()
                .filter(|(_, confirmed)| registry_key(&confirmed.path) == key)
                .map(|(confirmed_key, _)| confirmed_key.clone())
                .collect();
            let mut failure_key = None;
            for confirmed_key in confirmed_keys {
                if let Some(confirmed) = state.confirmed.remove(&confirmed_key) {
                    failure_key.get_or_insert_with(|| frame::identity_key(&confirmed.identity));
                }
            }
            failure_key
        };
        let failure_key = confirmed_identity_key.or_else(|| match registry.get(&key) {
            Some(Entry { reader: Reader::Db(reader), .. }) => Some(frame::meta_identity_key(reader.meta())),
            _ => None,
        });
        if let Some(failure_key) = failure_key {
            let (gave_up, count) = wdbc_record_failure(&failure_key);
            abandoned = gave_up;
            log::info!(
                "vanilla db cache: corrupt payload in the {} cache ({count} failure(s) this session), discarding it{} ({})",
                args.game,
                if gave_up { " and not rebuilding it again" } else { "" },
                args.reason
            );
        }
    }
    registry.release(&key);
    let removed = match std::fs::remove_file(&args.path) {
        Ok(()) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => {
            log::warn!("vanilla caches: could not remove corrupt cache {}: {error}", args.path);
            false
        }
    };
    VanillaCachesDiscardCorruptResult { removed, abandoned }
}

/// Discards a cache file a reader found corrupt (`kind` `db` or `loc`): records the failure, closes the registry handle
/// and deletes the file so the next ensure rebuilds it.
#[specta::specta]
pub async fn vanilla_caches_discard_corrupt(
    ctx: CommandContext,
    args: VanillaCachesDiscardCorruptArgs,
) -> Result<VanillaCachesDiscardCorruptResult, CommandError> {
    let backend = ctx.backend().clone();
    let state = backend.clone();
    backend.spawn_cpu(move || discard_corrupt_cache(&state.shared.caches, &args)).await
}

#[cfg(any(test, feature = "test-harness"))]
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
        vanilla_db_cache_ensure,
        vanilla_caches_discard_corrupt,
    ]
}
