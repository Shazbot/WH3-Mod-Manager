//! The open-pack model of the pack viewer/editor (S4b-1, read side): an in-memory registry of open packs and the
//! commands that serve `getPackData`, `getPackFilesList`, `readFileFromPack` and `getPackRowsForSave` from it.
//!
//! **Model.** `PackRegistry` (in `Shared.packs`) maps a normalised pack path to a [`Slot`]: the open pack (the
//! reader and index of one version of the file, plus the table files parsed so far, keyed by name) and a staging
//! area that S4b-2 fills (staged files, deleted paths); nothing stages yet.
//!
//! **Staleness.** Every command re-stats the pack. The open pack remembers the size and modification time it was
//! opened at; when either differs the parsed tables are dropped and the pack is reopened (a pack rewritten with the
//! same size inside one timestamp tick is not noticed; `pack_invalidate` forces it). The staging area survives a
//! reopen, because staged edits do not depend on the bytes on disk.
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::{
    parse_db_table_gui_partial, parse_loc_table_gui_partial, read_preamble, CellValue, DbError,
    FieldType,
};
use whmm_core::pack::{
    PackEntry, PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES,
};
use whmm_core::pack_write::{
    compare_packed_file_names, normalize_pack_file_path_key, PackSaveError,
};
use whmm_core::vanilla_db_cache::reader::{TypedColumn, TypedTable, VanillaDbCache};
use whmm_features::input::cell_text;

use crate::backend::{Backend, CommandContext};
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
use crate::pack_view::{
    parse_version_index, view_version_index, CellsView, Column, JsTextOwned, PackViewData,
    PackViewJson, PackedFileEntry, PackedFileView, PackedFilesMap, RawText, Rows, TableData,
    VanillaPackedFileView, ViewSchema, LOC_VERSION_JSON,
};
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, registry_key};

// ---------------------------------------------------------------------------------------------------------------
// Paths

const DB_ROOTS: [&str; 2] = ["db", "unusedtables"];

/// `parseDBTablePath` of the viewer: the root folder, table folder and the rest, for the folders the viewer treats as
/// DB tables; loc files have their own rule and no schema table, so they are not described here.
pub(crate) fn parse_db_table_path(name: &str) -> Option<(&str, &str, &str)> {
    for folder in DB_ROOTS {
        let Some(rest) = name.strip_prefix(folder).and_then(|r| r.strip_prefix('\\')) else {
            continue;
        };
        let separator = rest.find('\\')?;
        if separator < 1 {
            return None;
        }
        let (db_name, subname) = (&rest[..separator], &rest[separator + 1..]);
        if subname.is_empty() {
            return None;
        }
        return Some((folder, db_name, subname));
    }
    None
}

fn is_loc_name(name: &str) -> bool {
    name.to_lowercase().ends_with(".loc")
}

fn base_name(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}

// ---------------------------------------------------------------------------------------------------------------
// Schema cache

/// One version of a pack file: which file it is, its size and its modification time. Deliberately no ctime: launch
/// staging hard-links packs, which changes it and would refuse valid saves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stamp {
    dev: u64,
    ino: u64,
    size: u64,
    mtime_ns: i128,
}

impl Stamp {
    fn modified(&self) -> Option<SystemTime> {
        let nanos = self.mtime_ns.unsigned_abs();
        let offset = std::time::Duration::new(u64::try_from(nanos / 1_000_000_000).ok()?, (nanos % 1_000_000_000) as u32);
        if self.mtime_ns < 0 {
            SystemTime::UNIX_EPOCH.checked_sub(offset)
        } else {
            SystemTime::UNIX_EPOCH.checked_add(offset)
        }
    }
}

impl PartialEq for Stamp {
    fn eq(&self, other: &Self) -> bool {
        // A file system without file ids reports 0: then only the size and the time can be compared.
        let same_file = self.ino == 0 || other.ino == 0 || (self.dev, self.ino) == (other.dev, other.ino);
        same_file && self.size == other.size && self.mtime_ns == other.mtime_ns
    }
}

pub(crate) fn stamp_of(path: &str) -> Result<Stamp, CommandError> {
    crate::file_identity::stat(Path::new(path))
        .map(|s| Stamp { dev: s.dev, ino: s.ino, size: s.size, mtime_ns: s.mtime_ns })
        .map_err(|e| CommandError::internal(format!("Cannot read pack {path}: {e}")))
}

pub(crate) fn view_schema(path: &str) -> Result<Arc<ViewSchema>, CommandError> {
    type Cache = Mutex<HashMap<String, ((u64, Option<SystemTime>), Arc<ViewSchema>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let stamp = std::fs::metadata(path)
        .map(|m| (m.len(), m.modified().ok()))
        .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {path}: {e}")))?;
    if let Some((cached, schema)) = cache.lock().ok().and_then(|c| c.get(path).cloned()) {
        if cached == stamp {
            return Ok(schema);
        }
    }
    let compressed = std::fs::read(path)
        .map_err(|e| CommandError::invalid_args(format!("Cannot read schema {path}: {e}")))?;
    let json = whmm_core::zstd_codec::decompress(&compressed)
        .map_err(|e| CommandError::internal(format!("Failed to decompress schema {path}: {e}")))?;
    let schema = Arc::new(ViewSchema::from_json(&json).map_err(CommandError::internal)?);
    if let Ok(mut c) = cache.lock() {
        c.insert(path.to_string(), (stamp, schema.clone()));
    }
    Ok(schema)
}

// ---------------------------------------------------------------------------------------------------------------
// The registry

/// Parsed table files are cached up to this estimated size per pack; past it the cache is emptied first.
const TABLE_CACHE_CAP: usize = 768 * 1024 * 1024;

#[derive(Default)]
struct TableCache {
    /// `(physical pack entry index, schema revision)` to the parsed file.
    tables: HashMap<(usize, u64), Arc<TableData>>,
    cost: usize,
}

const REVERSE_REF_CACHE_CAP: usize = 128 * 1024 * 1024;
const REVERSE_REF_CACHE_ENTRIES: usize = 256;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct ReverseRefIndexKey(pub(crate) usize, pub(crate) u64, pub(crate) String);

struct CachedReverseRefIndex {
    index: Arc<HashMap<Vec<u16>, Vec<usize>>>,
    estimated_payload_cost: usize,
}

#[derive(Default)]
pub(crate) struct ReverseRefIndexCache {
    by_column: HashMap<ReverseRefIndexKey, CachedReverseRefIndex>,
    order: VecDeque<ReverseRefIndexKey>,
    cost: usize,
}

impl ReverseRefIndexCache {
    pub(crate) fn get_or_build(
        &mut self,
        key: ReverseRefIndexKey,
        data: &TableData,
        column_index: usize,
    ) -> Arc<HashMap<Vec<u16>, Vec<usize>>> {
        if let Some(index) = self.by_column.get(&key).map(|entry| entry.index.clone()) {
            self.order.retain(|k| k != &key);
            self.order.push_back(key);
            return index;
        }
        let mut index = HashMap::<Vec<u16>, Vec<usize>>::new();
        if let Some(table) = &data.table {
            for (row_index, row) in table.rows.iter().enumerate() {
                let Some(cell) = row.get(column_index) else {
                    continue;
                };
                let resolved = crate::pack_view::resolved_key_value(
                    &cell.value,
                    Some((&data.buf, cell.range.start)),
                );
                let units = match resolved {
                    crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect(),
                    crate::pack_view::Resolved::Units(units) => units.to_vec(),
                };
                index.entry(units).or_default().push(row_index);
            }
        }
        // The cap estimates UTF-16 key and row-index payload; allocator/hash-map overhead is additional.
        let cost = index
            .iter()
            .map(|(key, rows)| {
                64usize
                    .saturating_add(key.len().saturating_mul(2))
                    .saturating_add(rows.len().saturating_mul(8))
            })
            .sum::<usize>();
        let index = Arc::new(index);
        if cost > REVERSE_REF_CACHE_CAP {
            return index;
        }
        while self.cost.saturating_add(cost) > REVERSE_REF_CACHE_CAP
            || self.by_column.len() >= REVERSE_REF_CACHE_ENTRIES
        {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.by_column.remove(&oldest) {
                self.cost = self.cost.saturating_sub(removed.estimated_payload_cost);
            }
        }
        self.cost = self.cost.saturating_add(cost);
        self.order.push_back(key.clone());
        self.by_column.insert(
            key,
            CachedReverseRefIndex {
                index: index.clone(),
                estimated_payload_cost: cost,
            },
        );
        index
    }
}

/// One version of an opened pack file.
pub(crate) struct OpenPack {
    pub path: String,
    game: PackGame,
    pub(crate) stamp: Stamp,
    reader: PackReader,
    /// Entry indices in the order `readPack` sorts them (UTF-16 order of the names, stable).
    order: Vec<usize>,
    cache: Mutex<TableCache>,
    reverse_ref_cache: Mutex<ReverseRefIndexCache>,
    db_tables: OnceLock<HashMap<String, Vec<usize>>>,
}

impl OpenPack {
    fn open(path: &str, game: PackGame, stamp: Stamp) -> Result<Self, CommandError> {
        let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| CommandError::internal(format!("Cannot read pack {path}: {}", e.0)))?;
        let mut order: Vec<usize> = (0..reader.index().entries.len()).collect();
        let entries = &reader.index().entries;
        order.sort_by(|a, b| compare_packed_file_names(&entries[*a].name, &entries[*b].name));
        Ok(Self {
            path: path.to_string(),
            game,
            stamp,
            reader,
            order,
            cache: Mutex::new(TableCache::default()),
            reverse_ref_cache: Mutex::new(ReverseRefIndexCache::default()),
            db_tables: OnceLock::new(),
        })
    }

    pub(crate) fn entries(&self) -> &[PackEntry] {
        &self.reader.index().entries
    }

    pub(crate) fn reader(&self) -> &PackReader {
        &self.reader
    }

    /// `(entry index, entry)` in name order.
    pub(crate) fn sorted(&self) -> impl DoubleEndedIterator<Item = (usize, &PackEntry)> {
        self.order.iter().map(|i| (*i, &self.entries()[*i]))
    }

    /// The entry indexes of the table's files (`db\<table>\<file>`) in name order, from an index built on first use.
    pub(crate) fn db_entries(&self, table: &str) -> &[usize] {
        let map = self.db_tables.get_or_init(|| {
            let mut map: HashMap<String, Vec<usize>> = HashMap::new();
            for (index, entry) in self.sorted() {
                if let Some(("db", name, _)) = parse_db_table_path(&entry.name) {
                    map.entry(name.to_string()).or_default().push(index);
                }
            }
            map
        });
        map.get(table).map_or(&[], Vec::as_slice)
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.sorted().map(|(_, e)| e.name.clone()).collect()
    }

    fn payload(&self, index: usize) -> Result<Vec<u8>, String> {
        self.reader
            .read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES)
            .map_err(|e| e.0)
    }

    /// The parsed table for `key`, from the cache or made by `make`.
    pub(crate) fn table(
        &self,
        key: (usize, u64),
        make: impl FnOnce() -> TableData,
    ) -> Arc<TableData> {
        if let Some(hit) = self
            .cache
            .lock()
            .ok()
            .and_then(|c| c.tables.get(&key).cloned())
        {
            return hit;
        }
        let data = Arc::new(make());
        if let Ok(mut cache) = self.cache.lock() {
            if let Some(hit) = cache.tables.get(&key) {
                return hit.clone();
            }
            let cost = data.cost();
            if cost > TABLE_CACHE_CAP {
                return data;
            }
            if cache.cost.saturating_add(cost) > TABLE_CACHE_CAP {
                cache.tables.clear();
                cache.cost = 0;
            }
            cache.cost += cost;
            cache.tables.insert(key, data.clone());
        }
        data
    }

    pub(crate) fn reverse_rows(
        &self,
        key: ReverseRefIndexKey,
        data: &TableData,
        column_index: usize,
    ) -> Arc<HashMap<Vec<u16>, Vec<usize>>> {
        self.reverse_ref_cache
            .lock()
            .map(|mut cache| cache.get_or_build(key, data, column_index))
            .unwrap_or_else(|_| Arc::new(HashMap::new()))
    }

    /// Number of table files parsed and kept (tests and diagnostics).
    #[cfg(test)]
    pub(crate) fn cached_tables(&self) -> usize {
        self.cache.lock().map(|c| c.tables.len()).unwrap_or(0)
    }
}

type ReaderSlot = Arc<Mutex<Option<Arc<OpenPack>>>>;

pub(crate) struct Slot {
    /// Invalidating detaches this holder while keeping the pending edits.
    reader: ReaderSlot,
    staging: Staging,
    /// Serialises stage, discard, and save for this path.
    operation: Arc<Mutex<()>>,
}

#[derive(Default, Clone)]
struct Staging {
    upserts: Vec<StagedFile>,
    deleted: Vec<String>,
    source_stamp: Option<Stamp>,
    source_replaced: bool,
}

#[derive(Clone)]
struct StagedFile {
    name: String,
    bytes: Arc<[u8]>,
    /// Changes with every new content, so a page knows whether what it holds is still the staged file.
    revision: u32,
}

static NEXT_REVISION: AtomicU32 = AtomicU32::new(1);

#[derive(Default)]
pub(crate) struct PackRegistry {
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    pub(crate) save_gate: Mutex<()>,
}

impl PackRegistry {
    fn slot(&self, path: &str) -> Result<Arc<Mutex<Slot>>, CommandError> {
        let key = registry_key(path);
        let mut slots = self
            .slots
            .lock()
            .map_err(|_| CommandError::internal("pack registry poisoned"))?;
        Ok(slots
            .entry(key)
            .or_insert_with(|| {
                Arc::new(Mutex::new(Slot {
                    reader: Arc::default(),
                    staging: Staging::default(),
                    operation: Arc::new(Mutex::new(())),
                }))
            })
            .clone())
    }

    fn find_slot(&self, path: &str) -> Result<Option<Arc<Mutex<Slot>>>, CommandError> {
        self.slots
            .lock()
            .map(|slots| slots.get(&registry_key(path)).cloned())
            .map_err(|_| CommandError::internal("pack registry poisoned"))
    }

    fn staging(&self, path: &str) -> Result<Staging, CommandError> {
        let Some(slot) = self.find_slot(path)? else {
            return Ok(Staging::default());
        };
        let state = slot
            .lock()
            .map_err(|_| CommandError::internal("pack slot poisoned"))?;
        Ok(state.staging.clone())
    }

    pub(crate) fn has_staged_upserts(&self, path: &str) -> bool {
        self.find_slot(path).ok().flatten().is_some_and(|slot| {
            slot.lock().is_ok_and(|state| !state.staging.upserts.is_empty())
        })
    }

    /// The open pack for this path, reopened when its file stamp or game changes.
    pub(crate) fn open(&self, path: &str, game: PackGame) -> Result<Arc<OpenPack>, CommandError> {
        self.open_slot(path, game, &self.slot(path)?)
    }

    fn open_slot(
        &self,
        path: &str,
        game: PackGame,
        slot: &Arc<Mutex<Slot>>,
    ) -> Result<Arc<OpenPack>, CommandError> {
        let holder = slot
            .lock()
            .map_err(|_| CommandError::internal("pack slot poisoned"))?
            .reader
            .clone();
        let mut reader = holder
            .lock()
            .map_err(|_| CommandError::internal("pack reader slot poisoned"))?;
        loop {
            let open = stamp_of(path).and_then(|stamp| {
                if let Some(pack) = reader
                    .as_ref()
                    .filter(|pack| pack.stamp == stamp && pack.game == game)
                {
                    return Ok(pack.clone());
                }
                OpenPack::open(path, game, stamp).map(Arc::new)
            });
            let pack = match open {
                Ok(pack) => pack,
                Err(error) => {
                    *reader = None;
                    drop(reader);
                    self.forget_empty_slot(path, slot);
                    return Err(error);
                }
            };
            if stamp_of(path).ok() != Some(pack.stamp) {
                continue;
            }
            *reader = Some(pack.clone());
            return Ok(pack);
        }
    }

    fn forget_empty_slot(&self, path: &str, slot: &Arc<Mutex<Slot>>) {
        let Ok(mut slots) = self.slots.lock() else {
            return;
        };
        let key = registry_key(path);
        if slots
            .get(&key)
            .is_some_and(|current| Arc::ptr_eq(current, slot))
            && Arc::strong_count(slot) == 2
            && slot.try_lock().is_ok_and(|value| {
                value.staging.upserts.is_empty()
                    && value.staging.deleted.is_empty()
                    && value.reader.try_lock().is_ok_and(|reader| reader.is_none())
            })
        {
            slots.remove(&key);
        }
    }

    /// Detaches the pending edits and reader for this path.
    pub(crate) fn remove(&self, path: &str) -> bool {
        self.slots
            .lock()
            .map(|mut slots| slots.remove(&registry_key(path)).is_some())
            .unwrap_or(false)
    }

    /// Detaches the current reader holder, including from earlier opens.
    pub(crate) fn invalidate(&self, path: &str) -> bool {
        let Ok(Some(slot)) = self.find_slot(path) else {
            return false;
        };
        let Ok(mut value) = slot.lock() else {
            return false;
        };
        let previous = std::mem::take(&mut value.reader);
        let open = previous.try_lock().map_or(true, |reader| reader.is_some());
        open
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut slots) = self.slots.lock() {
            slots.clear();
        }
    }

    /// Open packs (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots
            .lock()
            .map(|s| {
                s.values()
                    .filter(|slot| {
                        slot.lock()
                            .is_ok_and(|s| s.reader.lock().is_ok_and(|r| r.is_some()))
                    })
                    .count()
            })
            .unwrap_or(0)
    }
}

pub(crate) fn game_of(id: &str) -> Result<PackGame, CommandError> {
    PackGame::from_id(id).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {id}")))
}

// ---------------------------------------------------------------------------------------------------------------
// Reading table files

fn msg(e: DbError) -> String {
    e.0
}

/// What `readDBPackedFiles` makes of one table file, keeping a partial table's rows.
pub(crate) fn read_db_table(
    pack: &OpenPack,
    index: usize,
    db_name: &str,
    schema: &ViewSchema,
) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_db_table_bytes(buf, db_name, schema),
        Err(error) => TableData {
            buf: Vec::new(),
            table: None,
            version: None,
            guid: None,
            preamble: None,
            parse_version: None,
            error: Some(error),
        },
    }
}

fn read_db_table_bytes(buf: Vec<u8>, db_name: &str, schema: &ViewSchema) -> TableData {
    let mut data = TableData {
        buf,
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    let preamble = match read_preamble(&data.buf) {
        Ok(preamble) => preamble,
        Err(e) => {
            data.error = Some(msg(e));
            return data;
        }
    };
    data.version = preamble.version;
    data.guid = preamble.guid.clone();
    data.preamble = Some(data.buf[..preamble.bytes_len].to_vec());
    let versions = schema.tables.get(db_name).map(Vec::as_slice).unwrap_or(&[]);
    let Some(chosen) = parse_version_index(versions, preamble.version) else {
        data.error = Some(match preamble.version {
            Some(v) => format!("No supported schema version {v} exists for table {db_name}"),
            None => format!("No compatible unversioned schema exists for table {db_name}"),
        });
        return data;
    };
    data.parse_version = Some(chosen);
    match parse_db_table_gui_partial(&data.buf, &versions[chosen].db) {
        Ok(partial) => {
            data.table = Some(partial.table);
            data.error = partial.error.map(msg);
        }
        Err(e) => data.error = Some(msg(e)),
    }
    data
}

pub(crate) fn read_loc_table(pack: &OpenPack, index: usize) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_loc_table_bytes(buf),
        Err(error) => TableData {
            buf: Vec::new(),
            table: None,
            version: None,
            guid: None,
            preamble: None,
            parse_version: None,
            error: Some(error),
        },
    }
}

fn read_loc_table_bytes(buf: Vec<u8>) -> TableData {
    let mut data = TableData {
        buf,
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    match parse_loc_table_gui_partial(&data.buf) {
        Ok(partial) => {
            data.table = Some(partial.table);
            data.error = partial.error.map(msg);
        }
        Err(e) => data.error = Some(msg(e)),
    }
    data
}

fn loc_columns() -> Arc<[Column]> {
    ["key", "text", "tooltip"]
        .iter()
        .zip([
            FieldType::StringU16,
            FieldType::StringU16,
            FieldType::Boolean,
        ])
        .map(|(name, ty)| Column {
            name: (*name).to_string(),
            ty,
            is_key: true,
        })
        .collect()
}

fn db_columns(schema: &ViewSchema, db_name: &str, version: usize) -> Arc<[Column]> {
    schema.tables[db_name][version]
        .db
        .fields
        .iter()
        .map(|f| Column {
            name: f.name.clone(),
            ty: f.field_type.clone(),
            is_key: f.is_key,
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Selection

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum PackSelector {
    /// A `DBTable`: every file whose name starts with `<dbFolder>\<dbName>\<dbSubname>`.
    #[serde(rename_all = "camelCase")]
    Table {
        db_name: String,
        db_subname: String,
        /// Absent means the live `db` folder; `""` is a loc one folder deep.
        #[serde(default)]
        #[specta(optional)]
        db_folder: Option<String>,
    },
    /// The file with exactly this name.
    #[serde(rename_all = "camelCase")]
    File { file_name: String },
    /// Bounded exact-file batch used by the viewer's TSV export.
    #[serde(rename_all = "camelCase")]
    Files { file_names: Vec<String> },
}

const MAX_EXACT_FILE_SELECTOR_PATHS: usize = 50;

/// `getDBPackedFilePath`.
fn table_path(db_name: &str, db_subname: &str, db_folder: Option<&str>) -> String {
    let folder = db_folder.unwrap_or("db");
    let path = format!("{db_name}\\{db_subname}");
    if folder.is_empty() {
        path
    } else {
        format!("{folder}\\{path}")
    }
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackOpenArgs {
    pub path: String,
    /// Game id (`wh3`, ...): the pack format.
    pub game: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackOpenResult {
    pub pack_name: String,
    pub pack_path: String,
    /// Every file name of the pack in `readPack` order.
    pub tables: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
/// Opens the pack (or reuses the open one while the file is unchanged) and lists its files.
#[specta::specta]
pub async fn pack_open(
    ctx: CommandContext,
    args: PackOpenArgs,
) -> Result<PackOpenResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            Ok(PackOpenResult {
                pack_name: base_name(&args.path),
                pack_path: args.path,
                tables: pack.names(),
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackViewArgs {
    pub path: String,
    pub game: String,
    /// `schema_<game>.json.zst`.
    pub schema_path: String,
    /// The table to parse; none gives the pack's file list only.
    #[serde(default)]
    #[specta(optional)]
    pub selector: Option<PackSelector>,
    #[serde(default)]
    pub get_locs: bool,
    /// Serialize non-finite float cell values as text for legacy TSV export.
    #[serde(default)]
    #[specta(optional)]
    pub tsv_export: bool,
    /// The vanilla DB cache (`WDBC`). Used when `path` is the pack the cache was built from, the selector names one
    /// existing table and no locs are asked for; any problem with it falls back to parsing the pack.
    #[serde(default)]
    #[specta(optional)]
    pub vanilla_db_cache_path: Option<String>,
}

/// One file of the view, before it becomes a `PackedFile`.
struct Selected {
    index: usize,
    name: String,
    is_loc: bool,
}

/// A table from the vanilla DB cache, as `fillPackedFileFromVanillaCache` fills it.
struct VanillaFill {
    rows: Vec<Vec<CellValue>>,
    columns: Arc<[Column]>,
    version: Option<i32>,
    guid: Option<String>,
}

fn typed_value(ty: &FieldType, column: &TypedColumn, row: usize) -> Option<CellValue> {
    Some(match column {
        TypedColumn::I64(values) => CellValue::I64(values[row].parse().ok()?),
        TypedColumn::Strings(values) => match ty {
            FieldType::StringU16 => CellValue::StringU16(values[row].encode_utf16().collect()),
            _ => CellValue::StringU8(values[row].clone()),
        },
        TypedColumn::OptionalStrings(values, present) => {
            CellValue::OptionalStringU8(present[row].then(|| values[row].clone()))
        }
        TypedColumn::Booleans(values) => CellValue::Boolean(u8::from(values[row])),
        TypedColumn::Numbers(values) => {
            let v = values[row];
            match ty {
                FieldType::I16 => CellValue::I16(v as i16),
                FieldType::F32 => CellValue::F32(v as f32),
                FieldType::F64 => CellValue::F64(v),
                _ => CellValue::I32(v as i32),
            }
        }
    })
}

fn typed_rows(types: &[FieldType], typed: &TypedTable) -> Option<Vec<Vec<CellValue>>> {
    let mut rows = Vec::with_capacity(typed.row_count);
    for row in 0..typed.row_count {
        let mut cells = Vec::with_capacity(typed.columns.len());
        for (ty, (_, column)) in types.iter().zip(&typed.columns) {
            cells.push(typed_value(ty, column, row)?);
        }
        rows.push(cells);
    }
    Some(rows)
}

fn same_path(a: &str, b: &str) -> bool {
    let Ok(a) = std::fs::canonicalize(a) else {
        return false;
    };
    let Ok(b) = std::fs::canonicalize(b) else {
        return false;
    };
    registry_key(&a.to_string_lossy()) == registry_key(&b.to_string_lossy())
}

fn pack_stamp_matches(
    size: u64,
    modified: Option<SystemTime>,
    cache_size: Option<f64>,
    cache_mtime_ns: Option<&str>,
    cache_mtime_ms: Option<f64>,
) -> bool {
    let modified_ns = modified
        .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos().to_string());
    let modified_ms = modified.and_then(whmm_core::js::node_mtime_ms);
    cache_size == Some(size as f64)
        && if let Some(cache_mtime_ns) = cache_mtime_ns {
            Some(cache_mtime_ns) == modified_ns.as_deref()
        } else {
            cache_mtime_ms == modified_ms
        }
}

#[cfg(test)]
mod pack_stamp_identity_tests {
    use super::pack_stamp_matches;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn ns_less_legacy_identity_matches_nodes_split_fractional_milliseconds() {
        let modified = UNIX_EPOCH + Duration::new(1_704_001_234, 1_100);
        let node_value = 1_704_001_234_000.0012;
        let old_rust_value =
            modified.duration_since(UNIX_EPOCH).unwrap().as_nanos() as f64 / 1_000_000.0;
        assert_ne!(old_rust_value, node_value);
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(node_value)
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(old_rust_value)
        ));
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            Some("1704001234000001100"),
            None
        ));
    }

    #[test]
    fn times_before_1970_have_no_millisecond_identity() {
        let modified = UNIX_EPOCH - Duration::new(86_400, 0);
        assert!(pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            None
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            None,
            Some(-86_400_000.0)
        ));
        assert!(!pack_stamp_matches(
            17,
            Some(modified),
            Some(17.0),
            Some("0"),
            None
        ));
    }
}

/// The vanilla cache path of `getPackData`: the table rows rebuilt from the cache, or `None` when TypeScript would
/// fall back to parsing the pack (no cache, another pack, an unknown table, a layout that disagrees with the schema,
/// anything unreadable).
fn vanilla_fill(
    ctx: &CommandContext,
    cache_path: &str,
    pack_path: &str,
    game: PackGame,
    pack_stamp: Stamp,
    name: &str,
    schema: &ViewSchema,
) -> Option<(VanillaFill, usize)> {
    let reader: Arc<VanillaDbCache> = db_reader(&ctx.backend().shared.caches, cache_path).ok()?;
    let meta = reader.meta();
    let (size, modified) = (pack_stamp.size, pack_stamp.modified());
    if meta.game.as_deref() != Some(game.id())
        || !meta
            .db_pack_path
            .as_deref()
            .is_some_and(|p| same_path(p, pack_path))
        || !pack_stamp_matches(
            size,
            modified,
            meta.db_pack_size,
            meta.db_pack_mtime_ns.as_deref(),
            meta.db_pack_mtime_ms,
        )
    {
        return None;
    }
    let meta = reader.table_meta(name)?.clone();
    let packed_version = meta.packed_file_version.map(|v| v as i32);
    let (_, db_name, _) = parse_db_table_path(name)?;
    let versions = schema.tables.get(db_name)?;
    let chosen = view_version_index(versions, packed_version)?;
    // `describeSchemaDisagreement`
    let fields = &versions[chosen].db.fields;
    if versions[chosen].db.version as f64 != meta.schema_version
        || fields.len() != meta.columns.len()
        || fields.iter().zip(&meta.columns).any(|(f, c)| {
            f.name != c.name || f.field_type.name() != c.field_type || f.is_key != c.is_key
        })
    {
        return None;
    }
    let typed = match reader.typed_table(name) {
        Ok(Some(typed)) => typed,
        Ok(None) => return None,
        Err(e) => {
            log::warn!(
                "pack view: vanilla DB cache could not serve {name}, parsing the pack: {}",
                e.message()
            );
            return None;
        }
    };
    let types: Vec<FieldType> = fields.iter().map(|f| f.field_type.clone()).collect();
    let rows = typed_rows(&types, &typed)?;
    let columns: Arc<[Column]> = fields
        .iter()
        .zip(&meta.columns)
        .map(|(f, c)| Column {
            name: f.name.clone(),
            ty: f.field_type.clone(),
            is_key: c.is_key,
        })
        .collect();
    Some((
        VanillaFill {
            rows,
            columns,
            version: packed_version,
            guid: meta.guid.clone(),
        },
        chosen,
    ))
}

fn index_fields(entry: &PackEntry) -> (String, u32, u64, bool, Option<u32>) {
    (
        entry.name.clone(),
        entry.file_size,
        entry.start_pos,
        entry.is_compressed,
        entry.file_name_hash,
    )
}

/// `getPackViewData(readPack(...), selector, getLocs)`. `None` where TypeScript returns `undefined`.
fn build_view(
    ctx: &CommandContext,
    pack: &OpenPack,
    args: &PackViewArgs,
    schema: &Arc<ViewSchema>,
) -> Result<Option<PackViewData>, CommandError> {
    let mut get_locs = args.get_locs;
    let prefix = match &args.selector {
        Some(PackSelector::Table {
            db_name,
            db_subname,
            db_folder,
        }) => {
            let path = table_path(db_name, db_subname, db_folder.as_deref());
            // A loc asked for as a table needs the loc reader on.
            if is_loc_name(&path) {
                get_locs = true;
            }
            Some(path)
        }
        _ => None,
    };
    let exact = match &args.selector {
        Some(PackSelector::File { file_name }) => Some(file_name.as_str()),
        _ => None,
    };
    let exact_files = match &args.selector {
        Some(PackSelector::Files { file_names }) => Some(file_names),
        _ => None,
    };
    let exact_file_keys = exact_files.map(|names| {
        names
            .iter()
            .map(|name| normalize_pack_file_path_key(name))
            .collect::<HashSet<_>>()
    });
    let export_batch = args.tsv_export && exact_files.is_some();

    let mut selected: Vec<Selected> = Vec::new();
    for (index, entry) in pack.sorted() {
        let hit = match (&prefix, exact, exact_files) {
            (Some(p), _, _) => entry.name.starts_with(p.as_str()),
            (_, Some(n), _) => entry.name == n,
            (_, _, Some(_)) => exact_file_keys
                .as_ref()
                .is_some_and(|keys| keys.contains(&normalize_pack_file_path_key(&entry.name))),
            _ => false,
        };
        if hit {
            // Exact TSV export batches name LOC files explicitly, without enabling the viewer's all-LOC mode.
            // Keep those selected entries on the LOC reader path while leaving unrelated LOC files untouched.
            selected.push(Selected {
                index,
                name: entry.name.clone(),
                is_loc: export_batch && is_loc_name(&entry.name),
            });
        }
    }
    let selected_count = selected.len();
    if get_locs {
        for (index, entry) in pack.sorted() {
            if entry.name.ends_with(".loc") {
                selected.push(Selected {
                    index,
                    name: entry.name.clone(),
                    is_loc: true,
                });
            }
        }
    }
    let loc_names: std::collections::HashSet<&str> = selected[selected_count..]
        .iter()
        .map(|s| s.name.as_str())
        .collect();

    // The vanilla cache serves one exact table, never with locs.
    let vanilla = args
        .vanilla_db_cache_path
        .as_deref()
        .filter(|_| !get_locs)
        .and_then(|cache| {
            let wanted = prefix.as_deref()?;
            let hit = selected.iter().find(|s| s.name == wanted)?;
            let (fill, chosen) = vanilla_fill(
                ctx, cache, &pack.path, pack.game, pack.stamp, &hit.name, schema,
            )?;
            Some((hit.index, fill, chosen))
        });

    let mut packed: Vec<(String, PackedFileEntry)> = Vec::new();
    let mut put =
        |name: String, entry: PackedFileEntry| match packed.iter_mut().find(|(n, _)| *n == name) {
            Some(slot) => slot.1 = entry,
            None => packed.push((name, entry)),
        };
    let identity = schema.revision;
    let vanilla_index = vanilla.as_ref().map(|(index, _, _)| *index);
    let mut vanilla = vanilla;
    for file in &selected {
        let entry = &pack.entries()[file.index];
        let (name, file_size, start_pos, is_compressed, file_name_hash) = index_fields(entry);
        let as_loc = file.is_loc || loc_names.contains(file.name.as_str());
        if !file.is_loc && vanilla.as_ref().is_some_and(|(i, _, _)| *i == file.index) {
            let (_, fill, chosen) = vanilla.take().expect("checked");
            let (_, db_name, _) =
                parse_db_table_path(&file.name).expect("served table has a db path");
            let version = &schema.tables[db_name][chosen];
            put(
                name,
                PackedFileEntry::Vanilla(VanillaPackedFileView {
                    name: file.name.clone(),
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    schema_fields: CellsView {
                        cols: fill.columns,
                        rows: Rows::Typed(fill.rows),
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(version.json()),
                    version: fill.version,
                    guid: fill.guid,
                }),
            );
            continue;
        }
        // The GUI cache path clones the index and fills one exact descriptor. Prefix siblings remain index-only and
        // are prepared with their viewer schema but no parsed rows.
        if !file.is_loc && vanilla_index.is_some() {
            let Some((_, db_name, _)) = parse_db_table_path(&file.name) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            let Some(versions) = schema.tables.get(db_name) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            let Some(view_index) = view_version_index(versions, None) else {
                if export_batch {
                    continue;
                }
                return Ok(None);
            };
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: db_columns(schema, db_name, view_index),
                        rows: Rows::Empty,
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(versions[view_index].json()),
                    parse_error: None,
                    read_only: None,
                }),
            );
            continue;
        }
        if as_loc {
            let data = pack.table((file.index, 0), || read_loc_table(pack, file.index));
            let read_only = data.error.is_some();
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: loc_columns(),
                        rows: Rows::Parsed(data.clone()),
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(Arc::from(LOC_VERSION_JSON)),
                    parse_error: data.error.clone(),
                    read_only: read_only.then_some(true),
                }),
            );
            continue;
        }
        if is_loc_name(&file.name) {
            // `getDBVersion` gives a loc file the loc schema even though nothing read its rows.
            put(
                name.clone(),
                PackedFileEntry::Pack(PackedFileView {
                    name,
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    guid: None,
                    version: None,
                    db_preamble: None,
                    schema_fields: CellsView {
                        cols: loc_columns(),
                        rows: Rows::Empty,
                        tsv_export: args.tsv_export,
                    },
                    table_schema: RawText(Arc::from(LOC_VERSION_JSON)),
                    parse_error: None,
                    read_only: None,
                }),
            );
            continue;
        }
        // A file with no schema for the viewer: `getPackViewData` gives up on the whole view.
        let Some((_, db_name, _)) = parse_db_table_path(&file.name) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let Some(versions) = schema.tables.get(db_name) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let data = pack.table((file.index, identity), || {
            read_db_table(pack, file.index, db_name, schema)
        });
        let Some(view_index) = view_version_index(versions, data.version) else {
            if export_batch {
                continue;
            }
            return Ok(None);
        };
        let columns = db_columns(schema, db_name, view_index);
        // Rows only exist when the parse used the layout the view shows (always, but for an unusable version).
        let rows = match (&data.table, data.parse_version) {
            (Some(_), Some(parsed)) if parsed == view_index => Rows::Parsed(data.clone()),
            _ => Rows::Empty,
        };
        let read_only = data.error.is_some();
        put(
            name.clone(),
            PackedFileEntry::Pack(PackedFileView {
                name,
                file_size,
                start_pos,
                is_compressed,
                file_name_hash,
                guid: data.guid.clone(),
                version: data.version,
                db_preamble: data.preamble.clone(),
                schema_fields: CellsView {
                    cols: columns,
                    rows,
                    tsv_export: args.tsv_export,
                },
                table_schema: RawText(versions[view_index].json()),
                parse_error: data.error.clone(),
                read_only: read_only.then_some(true),
            }),
        );
    }
    Ok(Some(PackViewData {
        pack_name: base_name(&args.path),
        pack_path: args.path.clone(),
        tables: if args.tsv_export {
            Vec::new()
        } else {
            pack.names()
        },
        packed_files: PackedFilesMap(packed),
    }))
}

/// The pack as the viewer shows it: the file list, plus the selected table files and (with `getLocs`) every loc file,
/// each with its amended cells and schema. A table that failed part way carries the rows read before that,
/// `parseError` and `readOnly: true`. `null` where `getPackViewData` returns `undefined`.
#[specta::specta]
pub async fn pack_view(
    ctx: CommandContext,
    args: PackViewArgs,
) -> Result<PackViewJson, CommandError> {
    if matches!(args.selector.as_ref(), Some(PackSelector::Files { file_names }) if file_names.len() > MAX_EXACT_FILE_SELECTOR_PATHS)
    {
        return Err(CommandError::invalid_args(format!(
            "At most {MAX_EXACT_FILE_SELECTOR_PATHS} exact files can be selected at once"
        )));
    }
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_heavy(move || {
            let schema = view_schema(&args.schema_path)?;
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            ctx.check_cancelled()?;
            let view = build_view(&ctx, &pack, &args, &schema)?;
            let text = serde_json::to_string(&view).map_err(|e| {
                CommandError::internal(format!("pack view failed to serialise: {e}"))
            })?;
            let raw =
                RawValue::from_string(text).map_err(|e| CommandError::internal(e.to_string()))?;
            Ok(PackViewJson(raw))
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackFilesListArgs {
    pub path: String,
    pub game: String,
}

#[cfg(any(test, feature = "test-harness"))]
/// `getPackFilesList`: the file names in `readPack` order.
#[specta::specta]
pub async fn pack_files_list(
    ctx: CommandContext,
    args: PackFilesListArgs,
) -> Result<Vec<String>, CommandError> {
    let game = game_of(&args.game)?;
    files_list(ctx.backend(), args.path, game).await
}

pub(crate) async fn files_list(
    backend: &crate::Backend,
    path: String,
    game: PackGame,
) -> Result<Vec<String>, CommandError> {
    let backend = backend.clone();
    backend
        .clone()
        .spawn_cpu(move || {
            if path.starts_with("memory://") {
                let staging = backend.shared.packs.staging(&path)?;
                return Ok(staging.upserts.into_iter().map(|file| file.name).collect());
            }
            Ok(backend.shared.packs.open(&path, game)?.names())
        })
        .await?
}

fn is_flow_entry(name: &str) -> bool {
    name.trim().replace('/', "\\").to_ascii_lowercase().starts_with("whmmflows\\")
}

/// List effective flow entries, retaining disk order followed by pending upserts.
pub(crate) fn read_flow_entries(
    registry: &PackRegistry,
    path: &str,
    game: PackGame,
    read_disk: bool,
    read_content: bool,
) -> Result<Vec<(String, Option<String>)>, CommandError> {
    let staging = registry.staging(path)?;
    let pending = staging.upserts.iter().filter(|file| is_flow_entry(&file.name));
    let overridden: std::collections::HashSet<_> = staging.deleted.iter().chain(pending.clone().map(|file| &file.name))
        .map(|name| normalize_pack_file_path_key(name)).collect();
    let mut flows = Vec::new();
    let disk = read_disk && !path.starts_with("memory://");
    let reader = if disk { Some(registry.open(path, game)?) } else { None };
    if let Some(reader) = reader {
        for (index, entry) in reader.sorted().filter(|(_, file)| is_flow_entry(&file.name) && !overridden.contains(&normalize_pack_file_path_key(&file.name))) {
            let content = if read_content {
                let bytes = reader.payload(index).map_err(CommandError::internal)?;
                Some(String::from_utf8_lossy(&bytes).into_owned())
            } else { None };
            flows.push((entry.name.clone(), content));
        }
    }
    flows.extend(pending.map(|file| (file.name.clone(), read_content.then(|| String::from_utf8_lossy(&file.bytes).into_owned()))));
    Ok(flows)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackBulkRenameArgs {
    pub path: String,
    pub search_pattern: String,
    pub replace_target: String,
    pub use_regex: bool,
    #[serde(default)]
    pub is_dev: bool,
    #[serde(default)]
    pub path_filter: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackBulkRenameResult {
    pub renamed_count: u32,
    pub backup_path: Option<String>,
}

/// Immediate bulk filename rename, matching `renamePackedFilesWithOptions`: a timestamped backup is made before
/// atomically replacing the pack. Staged edits are deliberately left untouched with their old source stamp.
#[specta::specta]
pub async fn pack_bulk_rename(
    ctx: CommandContext,
    args: PackBulkRenameArgs,
) -> Result<PackBulkRenameResult, CommandError> {
    let game = game_of(&ctx.backend().app().current_game_name())?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            if args.path.starts_with("memory://") {
                return Err(CommandError::invalid_args(
                    "Bulk rename requires a disk pack",
                ));
            }
            let path_filter = args
                .path_filter
                .as_deref()
                .unwrap_or_default()
                .trim()
                .to_owned();
            let regex_source = if args.use_regex {
                args.search_pattern.clone()
            } else {
                let mut escaped = String::new();
                for ch in args.search_pattern.chars() {
                    if ".*+?^${}()|[]\\".contains(ch) {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                escaped
            };
            let regex = regress::Regex::new(&regex_source).map_err(|error| {
                CommandError::invalid_args(format!("Invalid rename pattern: {error}"))
            })?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let slot = backend.shared.packs.slot(&args.path)?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let source = backend.shared.packs.open_slot(&args.path, game, &slot)?;
            let expected = source.stamp;
            let source_path = args.path.clone();
            let mut additions = Vec::new();
            let mut removed = Vec::new();
            let mut destinations = HashSet::new();
            let mut renamed_count = 0u32;
            for (index, entry) in source.sorted() {
                if !path_filter.is_empty() {
                    let folder = entry
                        .name
                        .rsplit_once('\\')
                        .map(|(folder, _)| folder)
                        .unwrap_or_default();
                    if !folder.contains(&path_filter) {
                        continue;
                    }
                }
                let basename = entry.name.rsplit('\\').next().unwrap_or(&entry.name);
                let replaced = js_regex_replace(basename, &regex, &args.replace_target);
                if replaced == basename {
                    continue;
                }
                if entry.file_name_hash.is_some() {
                    return Err(CommandError::invalid_args(format!(
                        "Cannot rename '{}' because its pack index stores a filename hash that cannot be recalculated safely",
                        entry.name
                    )));
                }
                let new_name = entry.name.rsplit_once('\\').map_or_else(
                    || replaced.clone(),
                    |(folder, _)| format!("{folder}\\{replaced}"),
                );
                if new_name.is_empty()
                    || new_name.contains('\0')
                    || new_name.split('\\').any(|part| part == "..")
                {
                    return Err(CommandError::invalid_args(format!(
                        "Invalid rename path: {new_name}"
                    )));
                }
                let key = normalize_pack_file_path_key(&new_name);
                if !destinations.insert(key) {
                    return Err(CommandError::invalid_args(format!(
                        "Multiple files would be renamed to {new_name}"
                    )));
                }
                let mut renamed = whmm_core::pack_write::PackWriteEntry::from_index_entry(
                    source.reader().index(),
                    index,
                );
                renamed.name = new_name;
                additions.push(renamed);
                removed.push(entry.name.clone());
                renamed_count += 1;
            }
            if renamed_count == 0 && !args.is_dev {
                return Ok(PackBulkRenameResult {
                    renamed_count: 0,
                    backup_path: None,
                });
            }
            let existing_keys: HashSet<_> = source
                .entries()
                .iter()
                .map(|entry| normalize_pack_file_path_key(&entry.name))
                .collect();
            for entry in &additions {
                let key = normalize_pack_file_path_key(&entry.name);
                if existing_keys.contains(&key)
                    && !removed
                        .iter()
                        .any(|name| normalize_pack_file_path_key(name) == key)
                {
                    return Err(CommandError::invalid_args(format!(
                        "Rename destination already exists: {}",
                        entry.name
                    )));
                }
            }
            let backup_path = create_pack_backup(&args.path)?;
            let options = whmm_core::pack_write::RewriteOptions {
                replace_duplicates: true,
                removed_file_names: removed,
                ..Default::default()
            };
            let write_result = whmm_core::pack_write::write_pack_gui_as(
                &args.path,
                game,
                additions,
                Some(source.reader()),
                &options,
                true,
                move || {
                    if stamp_of(&source_path).ok() != Some(expected) {
                        return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                    }
                    Ok(())
                },
            );
            if let Err(error) = write_result {
                let _ = std::fs::remove_file(&backup_path);
                return Err(writer_error(error));
            }
            backend.app().note_programmatic_pack_write(&args.path);
            // Do not clear the overlay or refresh its source stamp. A later staged save must detect the external rewrite.
            backend.shared.packs.invalidate(&args.path);
            Ok(PackBulkRenameResult {
                renamed_count,
                backup_path: Some(backup_path),
            })
        })
        .await?
}

fn create_pack_backup(path: &str) -> Result<String, CommandError> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for offset in 0..1000u128 {
        let candidate = format!("{path}.backup.{}", now.saturating_add(offset));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut output) => {
                let result = (|| {
                    let mut input = std::fs::File::open(path)?;
                    std::io::copy(&mut input, &mut output)?;
                    output.sync_all()
                })();
                if let Err(error) = result {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(CommandError::internal(format!(
                        "Could not create pack backup: {error}"
                    )));
                }
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(CommandError::internal(format!(
                    "Could not create pack backup path: {error}"
                )))
            }
        }
    }
    Err(CommandError::internal(
        "Could not allocate a unique pack backup path",
    ))
}

fn js_regex_replace(input: &str, regex: &regress::Regex, replacement: &str) -> String {
    let mut output = String::new();
    let mut cursor = 0usize;
    for matched in regex.find_iter(input) {
        let start = matched.range.start;
        let end = matched.range.end;
        if start < cursor {
            continue;
        }
        output.push_str(&input[cursor..start]);
        let mut chars = replacement.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch != '$' {
                output.push(ch);
                continue;
            }
            match chars.peek().copied() {
                Some('$') => {
                    chars.next();
                    output.push('$');
                }
                Some('&') => {
                    chars.next();
                    output.push_str(&input[start..end]);
                }
                Some('`') => {
                    chars.next();
                    output.push_str(&input[..start]);
                }
                Some('\'') => {
                    chars.next();
                    output.push_str(&input[end..]);
                }
                Some('<') => {
                    chars.next();
                    let name: String = chars.by_ref().take_while(|ch| *ch != '>').collect();
                    if matched.named_groups().next().is_some() {
                        if let Some(range) = matched.named_group(&name) {
                            output.push_str(&input[range]);
                        }
                    } else {
                        output.push_str("$<");
                        output.push_str(&name);
                        output.push('>');
                    }
                }
                Some(digit @ '1'..='9') => {
                    chars.next();
                    let mut group = digit.to_digit(10).unwrap_or(0) as usize;
                    if let Some(next @ '0'..='9') = chars.peek().copied() {
                        let candidate = group * 10 + next.to_digit(10).unwrap_or(0) as usize;
                        if candidate <= matched.captures.len() {
                            chars.next();
                            group = candidate;
                        }
                    }
                    if group <= matched.captures.len() {
                        if let Some(range) = matched.group(group) {
                            output.push_str(&input[range]);
                        }
                    } else {
                        output.push('$');
                        output.push(digit);
                    }
                }
                _ => output.push('$'),
            }
        }
        cursor = end;
    }
    output.push_str(&input[cursor..]);
    output
}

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
fn decode_packed_text(bytes: &[u8]) -> JsTextOwned {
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

pub(crate) use whmm_core::db::base64_string as base64;

/// The pack read of `readFileFromPack`: the file, found exactly or case and slash insensitively, and its bytes and/or
/// text. Pending replacements and deletions take precedence over disk. Main handles the viewer kind and images.
#[specta::specta]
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
#[specta::specta]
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

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackPathArgs {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PackStageOperation {
    UpsertBytes {
        name: String,
        bytes_base64: String,
    },
    UpsertText {
        name: String,
        text: String,
    },
    UpsertDb {
        name: String,
        #[specta(type = Vec<crate::pack_view::AmendedSchemaField>)]
        schema_fields: Box<RawValue>,
        #[specta(type = crate::pack_view::DbVersionView)]
        table_schema: serde_json::Value,
        #[specta(optional)]
        version: Option<i32>,
        #[specta(optional)]
        db_preamble: Option<Vec<u8>>,
    },
    UpsertLoc {
        name: String,
        #[specta(type = Vec<crate::pack_view::AmendedSchemaField>)]
        schema_fields: Box<RawValue>,
        #[specta(type = Option<crate::pack_view::DbVersionView>, optional)]
        table_schema: Option<serde_json::Value>,
    },
    Delete {
        name: String,
    },
}

impl<'de> Deserialize<'de> for PackStageOperation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)]
        struct Kind {
            kind: String,
        }
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let kind: Kind = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
        // Parse variants from the original JSON slice. This keeps nested JS strings with lone UTF-16
        // surrogates opaque until their string fields are decoded individually.
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Bytes {
            name: String,
            bytes_base64: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Text {
            name: String,
            text: JsTextOwned,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Db {
            name: String,
            schema_fields: Box<RawValue>,
            table_schema: serde_json::Value,
            version: Option<i32>,
            db_preamble: Option<Vec<u8>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Loc {
            name: String,
            schema_fields: Box<RawValue>,
            table_schema: Option<serde_json::Value>,
        }
        #[derive(Deserialize)]
        struct Delete {
            name: String,
        }
        fn parse<T: for<'a> Deserialize<'a>, E: Error>(raw: &RawValue) -> Result<T, E> {
            serde_json::from_str(raw.get()).map_err(E::custom)
        }
        Ok(match kind.kind.as_str() {
            "upsertBytes" => {
                let v: Bytes = parse(raw.as_ref())?;
                Self::UpsertBytes {
                    name: v.name,
                    bytes_base64: v.bytes_base64,
                }
            }
            "upsertText" => {
                let v: Text = parse(raw.as_ref())?;
                Self::UpsertText {
                    name: v.name,
                    text: String::from_utf16_lossy(&v.text.0),
                }
            }
            "upsertDb" => {
                let v: Db = parse(raw.as_ref())?;
                Self::UpsertDb {
                    name: v.name,
                    schema_fields: v.schema_fields,
                    table_schema: v.table_schema,
                    version: v.version,
                    db_preamble: v.db_preamble,
                }
            }
            "upsertLoc" => {
                let v: Loc = parse(raw.as_ref())?;
                Self::UpsertLoc {
                    name: v.name,
                    schema_fields: v.schema_fields,
                    table_schema: v.table_schema,
                }
            }
            "delete" => {
                let v: Delete = parse(raw.as_ref())?;
                Self::Delete { name: v.name }
            }
            _ => {
                return Err(D::Error::custom(format!(
                    "Unknown pack stage operation kind {}",
                    kind.kind
                )))
            }
        })
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackStageArgs {
    pub path: String,
    pub game: String,
    #[specta(optional)]
    pub schema_path: Option<String>,
    /// The caller just completed a known external write and wants the existing overlay rebased to its new stamp.
    #[serde(default)]
    pub rebase_source: bool,
    #[serde(default)]
    pub operations: Vec<PackStageOperation>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagedPackState {
    pub upserts: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StagedPackFile {
    pub name: String,
    pub size: u32,
    pub revision: u32,
}

/// What every page is told when a pack's staged edits change: names and sizes, never file contents.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackStagingReport {
    pub path: String,
    pub files: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
    /// Set when the edits left the staging because they were written to a pack.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved: Option<SavedStaging>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedStaging {
    pub files: Vec<StagedPackFile>,
    pub deleted: Vec<String>,
    pub replaced_original: bool,
}

/// The one place that reports a staging change. Call it while the pack's operation lock is held, so reports
/// arrive in the order of the changes.
fn report_staging(backend: &crate::Backend, path: &str, staging: &Staging, saved: Option<SavedStaging>) {
    let state = staged_state(staging);
    let report = PackStagingReport {
        path: path.to_owned(),
        files: state.upserts,
        deleted: state.deleted,
        saved,
    };
    match serde_json::to_string(&report) {
        Ok(json) => backend.shared.sink.pack_staging_changed(json),
        Err(error) => log::error!("staging report failed to serialise: {error}"),
    }
}

fn staged_state(staging: &Staging) -> StagedPackState {
    StagedPackState {
        upserts: staging
            .upserts
            .iter()
            .map(|f| StagedPackFile {
                name: f.name.clone(),
                size: f.bytes.len() as u32,
                revision: f.revision,
            })
            .collect(),
        deleted: staging.deleted.clone(),
    }
}

fn stage_upsert(staging: &mut Staging, name: String, bytes: Vec<u8>) {
    let key = normalize_pack_file_path_key(&name);
    let bytes: Arc<[u8]> = bytes.into();
    let revision = NEXT_REVISION.fetch_add(1, Ordering::Relaxed);
    if let Some(index) = staging
        .upserts
        .iter()
        .position(|f| normalize_pack_file_path_key(&f.name) == key)
    {
        staging.upserts[index] = StagedFile { name, bytes, revision };
    } else {
        staging.upserts.push(StagedFile {
            name: name.clone(),
            bytes,
            revision,
        });
    }
    staging
        .deleted
        .retain(|n| normalize_pack_file_path_key(n) != key);
}

fn stage_delete(staging: &mut Staging, name: String) {
    let key = normalize_pack_file_path_key(&name);
    staging
        .upserts
        .retain(|f| normalize_pack_file_path_key(&f.name) != key);
    if !staging
        .deleted
        .iter()
        .any(|n| normalize_pack_file_path_key(n) == key)
    {
        staging.deleted.push(name);
    }
}

#[derive(Deserialize)]
struct IncomingSchemaField {
    fields: Vec<IncomingFieldValue>,
}

#[derive(Deserialize)]
struct IncomingFieldValue {
    val: Box<RawValue>,
}

fn view_field_value(
    fields: &[IncomingFieldValue],
    ty: &FieldType,
) -> Result<CellValue, CommandError> {
    let value = |i: usize| fields.get(i).map(|f| f.val.as_ref());
    let last = || {
        value(fields.len().saturating_sub(1))
            .ok_or_else(|| CommandError::invalid_args("Invalid schemaFields cell value"))
    };
    let parse_i = |v: &RawValue| {
        serde_json::from_str::<i64>(v.get())
            .map_err(|_| CommandError::invalid_args("Invalid schemaFields integer"))
    };
    let parse_f = |v: &RawValue| {
        serde_json::from_str::<f64>(v.get())
            .map_err(|_| CommandError::invalid_args("Invalid schemaFields number"))
    };
    let parse_text = |v: &RawValue| {
        serde_json::from_str::<JsTextOwned>(v.get())
            .map(|s| String::from_utf16_lossy(&s.0))
            .map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields string: {e}")))
    };
    Ok(match ty {
        FieldType::Boolean => {
            CellValue::Boolean(u8::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("Boolean schemaFields value is out of range")
            })?)
        }
        FieldType::I16 => {
            CellValue::I16(i16::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("I16 schemaFields value is out of range")
            })?)
        }
        FieldType::I32 | FieldType::ColourRGB => {
            CellValue::I32(i32::try_from(parse_i(last()?)?).map_err(|_| {
                CommandError::invalid_args("I32 schemaFields value is out of range")
            })?)
        }
        FieldType::I64 => {
            let v = last()?;
            let n = serde_json::from_str::<String>(v.get())
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
                .or_else(|| parse_i(v).ok())
                .ok_or_else(|| CommandError::invalid_args("Invalid I64 schemaFields value"))?;
            CellValue::I64(n)
        }
        FieldType::F32 => CellValue::F32(parse_f(last()?)? as f32),
        FieldType::F64 => CellValue::F64(parse_f(last()?)?),
        FieldType::StringU8 => CellValue::StringU8(parse_text(last()?)?),
        FieldType::OptionalStringU8 => match value(0).map(parse_i).transpose()?.unwrap_or(0) {
            0 => CellValue::OptionalStringU8(None),
            1 => CellValue::OptionalStringU8(Some(parse_text(last()?)?)),
            _ => return Err(CommandError::invalid_args("Invalid OptionalStringU8 flag")),
        },
        FieldType::StringU16 => {
            let v = last()?;
            let units = if v.get().starts_with('"') {
                serde_json::from_str::<JsTextOwned>(v.get())
                    .map_err(|e| {
                        CommandError::invalid_args(format!(
                            "Invalid StringU16 schemaFields value: {e}"
                        ))
                    })?
                    .0
            } else {
                #[derive(Deserialize)]
                struct Units {
                    u16: Vec<u16>,
                }
                serde_json::from_str::<Units>(v.get())
                    .map_err(|_| {
                        CommandError::invalid_args("Invalid StringU16 schemaFields value")
                    })?
                    .u16
            };
            CellValue::StringU16(units)
        }
        FieldType::Unknown(name) => {
            return Err(CommandError::invalid_args(format!(
                "Unsupported DB field type {name}"
            )))
        }
    })
}

fn incoming_fields(
    fields: &RawValue,
    width: usize,
) -> Result<Vec<IncomingSchemaField>, CommandError> {
    let fields: Vec<IncomingSchemaField> = serde_json::from_str(fields.get())
        .map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields: {e}")))?;
    if (!fields.is_empty() && width == 0) || fields.len() % width.max(1) != 0 {
        return Err(CommandError::invalid_args(format!(
            "schemaFields has {} fields for a {width}-column table",
            fields.len()
        )));
    }
    Ok(fields)
}

fn edit_cell(
    field: &IncomingSchemaField,
    kind: &FieldType,
    original: Option<&whmm_core::db::Cell>,
    payload: &[u8],
) -> Result<whmm_core::db::RowCell, CommandError> {
    use whmm_core::db::RowCell;

    let raw = field
        .fields
        .last()
        .map(|value| value.val.get())
        .unwrap_or_default();
    if let Some(old) = original {
        let original_bytes = || RowCell::Original(old.range.clone());
        match &old.value {
            // JavaScript receives I64 as a Number. A decimal-string edit, in contrast, carries its exact value.
            CellValue::I64(n)
                if !raw.starts_with('"')
                    && serde_json::from_str::<f64>(raw).ok() == Some(*n as f64) =>
            {
                return Ok(original_bytes());
            }
            CellValue::F32(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::F64(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::OptionalStringU8(None) if payload[old.range.start] > 1 => {
                if field.fields.len() == 1
                    && serde_json::from_str::<u8>(raw).ok() == Some(payload[old.range.start])
                {
                    return Ok(original_bytes());
                }
                return Ok(RowCell::Value(view_field_value(&field.fields, kind)?));
            }
            _ => {}
        }
        let value = view_field_value(&field.fields, kind)?;
        return Ok(if old.value == value {
            original_bytes()
        } else {
            RowCell::Value(value)
        });
    }
    view_field_value(&field.fields, kind).map(RowCell::Value)
}

fn original_row_indices(
    incoming: &[IncomingSchemaField],
    schema: &whmm_core::db::DbVersion,
    originals: &[Vec<whmm_core::db::Cell>],
) -> Vec<Option<usize>> {
    let width = schema.fields.len().max(1);
    let mut key_columns: Vec<_> = schema
        .fields
        .iter()
        .enumerate()
        .filter_map(|(column, field)| field.is_key.then_some(column))
        .collect();
    if key_columns.is_empty() {
        key_columns.extend(0..schema.fields.len());
    }
    let mut by_key = HashMap::new();
    for (index, row) in originals.iter().enumerate() {
        let key: Vec<_> = key_columns
            .iter()
            .map(|&column| cell_text(&row[column].value))
            .collect();
        by_key
            .entry(key)
            .and_modify(|index| *index = None)
            .or_insert(Some(index));
    }
    let mut used = std::collections::HashSet::new();
    let mut origins: Vec<_> = incoming
        .chunks(width)
        .map(|row| {
            let key: Vec<_> = key_columns
                .iter()
                .map(|&column| {
                    view_field_value(&row[column].fields, &schema.fields[column].field_type)
                        .ok()
                        .map(|value| cell_text(&value))
                })
                .collect::<Option<_>>()?;
            by_key
                .get(&key)
                .copied()
                .flatten()
                .filter(|index| used.insert(*index))
        })
        .collect();
    // A key can itself be edited. For same-length updates, use a still-unmatched row in place.
    if origins.len() == originals.len() {
        for (index, origin) in origins.iter_mut().enumerate() {
            if origin.is_none() && used.insert(index) {
                *origin = Some(index);
            }
        }
    }
    origins
}

fn pack_file_index(pack: &OpenPack, name: &str) -> Option<usize> {
    let key = normalize_pack_file_path_key(name);
    pack.sorted()
        .find(|(_, entry)| entry.name == name)
        .or_else(|| {
            pack.sorted()
                .find(|(_, entry)| normalize_pack_file_path_key(&entry.name) == key)
        })
        .map(|(index, _)| index)
}

fn encode_view_table(
    pack: Option<&OpenPack>,
    schema_path: Option<&str>,
    op: PackStageOperation,
) -> Result<(String, Vec<u8>), CommandError> {
    let (name, fields, db) = match op {
        PackStageOperation::UpsertDb {
            name,
            schema_fields,
            table_schema,
            version,
            db_preamble,
        } => (
            name,
            schema_fields,
            Some((table_schema, version, db_preamble)),
        ),
        PackStageOperation::UpsertLoc {
            name,
            schema_fields,
            ..
        } => (name, schema_fields, None),
        _ => return Err(CommandError::invalid_args("Expected a DB or LOC table")),
    };
    let invalid = |error: whmm_core::db::DbError| CommandError::invalid_args(error.to_string());
    let payload = pack
        .and_then(|pack| {
            let index = pack_file_index(pack, &name)?;
            Some(pack.payload(index))
        })
        .transpose()
        .map_err(CommandError::internal)?;
    let (schema, original, header) = if let Some((provided, version, preamble)) = db {
        let (_, db_name, _) = parse_db_table_path(&name)
            .ok_or_else(|| CommandError::invalid_args("Expected a DB table path"))?;
        let schema = whmm_core::db::DbVersion::from_json(&provided.to_string()).map_err(invalid)?;
        let original = if let Some(payload) = &payload {
            let schema_path = schema_path.ok_or_else(|| {
                CommandError::invalid_args("schemaPath is required to edit a DB table on disk")
            })?;
            let trusted = view_schema(schema_path)?;
            let versions = trusted
                .tables
                .get(db_name)
                .ok_or_else(|| CommandError::invalid_args(format!("No schema for {db_name}")))?;
            let parsed_version = read_preamble(payload).map_err(invalid)?.version;
            let trusted = parse_version_index(versions, parsed_version)
                .map(|index| &versions[index].db)
                .ok_or_else(|| {
                    CommandError::invalid_args(format!(
                        "Cannot edit {name} with an unsupported table version"
                    ))
                })?;
            if schema.version != trusted.version
                || schema.fields.len() != trusted.fields.len()
                || schema
                    .fields
                    .iter()
                    .zip(&trusted.fields)
                    .any(|(a, b)| a.name != b.name || a.field_type != b.field_type)
            {
                return Err(CommandError::invalid_args(format!(
                    "The edit schema for {name} does not match the original table"
                )));
            }
            Some(parse_db_table_gui_partial(payload, trusted).map_err(invalid)?)
        } else {
            None
        };
        (
            schema,
            original,
            Some(whmm_core::db::DbHeader {
                preamble,
                version,
                ..Default::default()
            }),
        )
    } else {
        if !is_loc_name(&name) {
            return Err(CommandError::invalid_args("Expected a LOC file path"));
        }
        let original = payload
            .as_deref()
            .map(parse_loc_table_gui_partial)
            .transpose()
            .map_err(invalid)?;
        (whmm_core::db::loc_version(), original, None)
    };
    let incoming = incoming_fields(&fields, schema.fields.len())?;
    let width = schema.fields.len().max(1);
    let bytes = if let (Some(original), Some(payload)) = (original, payload) {
        if let Some(error) = original.error {
            return Err(CommandError::invalid_args(format!(
                "Cannot edit an incomplete table {name}: {error}"
            )));
        }
        let table = original.table;
        let origins = original_row_indices(&incoming, &schema, &table.rows);
        let rows: Vec<Vec<whmm_core::db::RowCell>> = incoming
            .chunks(width)
            .enumerate()
            .map(|(row_index, row)| {
                row.iter()
                    .zip(&schema.fields)
                    .enumerate()
                    .map(|(column, (field, definition))| {
                        let old =
                            origins[row_index].and_then(|index| table.rows[index].get(column));
                        edit_cell(field, &definition.field_type, old, &payload)
                    })
                    .collect::<Result<_, _>>()
            })
            .collect::<Result<_, _>>()?;
        whmm_core::db::rewrite_rows(&payload, &table, &schema, &rows).map_err(invalid)?
    } else {
        let rows: Vec<Vec<CellValue>> = incoming
            .chunks(width)
            .map(|row| {
                row.iter()
                    .zip(&schema.fields)
                    .map(|(field, definition)| {
                        view_field_value(&field.fields, &definition.field_type)
                    })
                    .collect::<Result<_, _>>()
            })
            .collect::<Result<_, _>>()?;
        match header {
            Some(header) => {
                whmm_core::db::encode_db_table(&header, &schema, &rows).map_err(invalid)?
            }
            None => whmm_core::db::encode_loc_table(&rows).map_err(invalid)?,
        }
    };
    Ok((name, bytes))
}

#[specta::specta]
pub async fn pack_stage(
    ctx: CommandContext,
    args: PackStageArgs,
) -> Result<StagedPackState, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    let path = args.path;
    backend
        .clone()
        .spawn_cpu(move || {
            let slot = backend.shared.packs.slot(&path)?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let pack = (!path.starts_with("memory://"))
                .then(|| backend.shared.packs.open_slot(&path, game, &slot))
                .transpose()?;
            let initial_stamp = pack.as_ref().map(|pack| pack.stamp);
            if args.rebase_source
                && !matches!(
                    args.operations.as_slice(),
                    [PackStageOperation::UpsertText { .. }]
                )
            {
                return Err(CommandError::invalid_args(
                    "Source rebasing requires exactly one text upsert operation",
                ));
            }
            enum Prepared {
                Upsert(String, Vec<u8>),
                Text(String, String, Option<String>),
                Delete(String),
            }
            let mut prepared = Vec::with_capacity(args.operations.len());
            for op in args.operations {
                match op {
                    PackStageOperation::UpsertBytes { name, bytes_base64 } => {
                        let bytes = whmm_core::db::base64_decode(&bytes_base64)
                            .map_err(|e| CommandError::invalid_args(e.to_string()))?;
                        prepared.push(Prepared::Upsert(name, bytes));
                    }
                    PackStageOperation::UpsertText { name, text } => {
                        let original = pack.as_deref().and_then(|pack| original_text(pack, &name));
                        prepared.push(Prepared::Text(name, text, original));
                    }
                    op @ (PackStageOperation::UpsertDb { .. }
                    | PackStageOperation::UpsertLoc { .. }) => {
                        let (name, bytes) =
                            encode_view_table(pack.as_deref(), args.schema_path.as_deref(), op)?;
                        prepared.push(Prepared::Upsert(name, bytes));
                    }
                    PackStageOperation::Delete { name } => prepared.push(Prepared::Delete(name)),
                }
            }
            if initial_stamp.is_some_and(|stamp| stamp_of(&path).ok() != Some(stamp)) {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::SourceChanged,
                ));
            }
            let mut state = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            let mut next = state.staging.clone();
            if args.rebase_source {
                next.source_stamp = initial_stamp;
            }
            for op in prepared {
                match op {
                    Prepared::Upsert(name, bytes) => stage_upsert(&mut next, name, bytes),
                    Prepared::Delete(name) => stage_delete(&mut next, name),
                    Prepared::Text(name, text, original) => {
                        if args.rebase_source
                            && !original.as_deref().is_some_and(|source| {
                                normalize_text(source) == normalize_text(&text)
                            })
                        {
                            return Err(CommandError::new(
                                "PACK_REBASE_MISMATCH",
                                "The rebased text does not match the newly written pack contents",
                            ));
                        }
                        let key = normalize_pack_file_path_key(&name);
                        if original
                            .is_some_and(|source| normalize_text(&source) == normalize_text(&text))
                        {
                            next.upserts
                                .retain(|f| normalize_pack_file_path_key(&f.name) != key);
                            next.deleted
                                .retain(|n| normalize_pack_file_path_key(n) != key);
                        } else {
                            let spelling = next
                                .upserts
                                .iter()
                                .find(|f| normalize_pack_file_path_key(&f.name) == key)
                                .map(|f| f.name.clone())
                                .unwrap_or(name);
                            stage_upsert(&mut next, spelling, text.into_bytes());
                        }
                    }
                }
            }
            if next.source_stamp.is_none() && (!next.upserts.is_empty() || !next.deleted.is_empty())
            {
                next.source_stamp = initial_stamp;
            }
            if next.upserts.is_empty() && next.deleted.is_empty() {
                next.source_stamp = None;
                next.source_replaced = false;
            }
            state.staging = next;
            let staging = state.staging.clone();
            drop(state);
            report_staging(&backend, &path, &staging, None);
            Ok(staged_state(&staging))
        })
        .await?
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn original_text(pack: &OpenPack, name: &str) -> Option<String> {
    let bytes = pack.payload(pack_file_index(pack, name)?).ok()?;
    Some(String::from_utf16_lossy(&decode_packed_text(&bytes).0))
}

#[specta::specta]
pub async fn pack_staging(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<StagedPackState, CommandError> {
    Ok(staged_state(
        &ctx.backend().shared.packs.staging(&args.path)?,
    ))
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackStagedViewArgs {
    pub path: String,
    pub schema_path: String,
    pub names: Vec<String>,
}

/// The staged DB and LOC files among `names`, in the shape `pack_view` gives a file, for a page that did not stage
/// them itself. Other files are left out: their readers ask for the content with `pack_read_file`.
#[specta::specta]
pub async fn pack_staged_view(
    ctx: CommandContext,
    args: PackStagedViewArgs,
) -> Result<PackViewJson, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let staging = backend.shared.packs.staging(&args.path)?;
            let wanted: HashSet<_> = args
                .names
                .iter()
                .map(|name| normalize_pack_file_path_key(name))
                .collect();
            let packed = staging
                .upserts
                .iter()
                .filter(|file| wanted.contains(&normalize_pack_file_path_key(&file.name)))
                .filter_map(|file| {
                    staged_table_view(file, &schema)
                        .map(|view| (file.name.clone(), PackedFileEntry::Pack(view)))
                })
                .collect();
            let view = PackViewData {
                pack_name: base_name(&args.path),
                pack_path: args.path,
                tables: Vec::new(),
                packed_files: PackedFilesMap(packed),
            };
            let text = serde_json::to_string(&view).map_err(|e| {
                CommandError::internal(format!("staged view failed to serialise: {e}"))
            })?;
            let raw =
                RawValue::from_string(text).map_err(|e| CommandError::internal(e.to_string()))?;
            Ok(PackViewJson(raw))
        })
        .await?
}

fn staged_table_view(file: &StagedFile, schema: &Arc<ViewSchema>) -> Option<PackedFileView> {
    let (data, columns, table_schema) = if is_loc_name(&file.name) {
        let data = read_loc_table_bytes(file.bytes.to_vec());
        (data, loc_columns(), RawText(Arc::from(LOC_VERSION_JSON)))
    } else {
        let (_, db_name, _) = parse_db_table_path(&file.name)?;
        let versions = schema.tables.get(db_name)?;
        let data = read_db_table_bytes(file.bytes.to_vec(), db_name, schema);
        let view_index = view_version_index(versions, data.version)?;
        let columns = db_columns(schema, db_name, view_index);
        (data, columns, RawText(versions[view_index].json()))
    };
    let is_loc = is_loc_name(&file.name);
    let data = Arc::new(data);
    let rows = match &data.table {
        Some(_) if is_loc => Rows::Parsed(data.clone()),
        Some(_) => {
            let (_, db_name, _) = parse_db_table_path(&file.name)?;
            let view_index = view_version_index(schema.tables.get(db_name)?, data.version);
            if data.parse_version == view_index {
                Rows::Parsed(data.clone())
            } else {
                Rows::Empty
            }
        }
        None => Rows::Empty,
    };
    Some(PackedFileView {
        name: file.name.clone(),
        file_size: file.bytes.len() as u32,
        start_pos: 0,
        is_compressed: false,
        file_name_hash: None,
        guid: (!is_loc).then(|| data.guid.clone()).flatten(),
        version: (!is_loc).then_some(data.version).flatten(),
        db_preamble: (!is_loc).then(|| data.preamble.clone()).flatten(),
        schema_fields: CellsView {
            cols: columns,
            rows,
            tsv_export: false,
        },
        table_schema,
        parse_error: data.error.clone(),
        read_only: data.error.is_some().then_some(true),
    })
}

#[specta::specta]
pub async fn pack_discard(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<StagedPackState, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            if let Some(slot) = backend.shared.packs.find_slot(&args.path)? {
                let operation = slot
                    .lock()
                    .map_err(|_| CommandError::internal("pack slot poisoned"))?
                    .operation
                    .clone();
                let _operation = operation
                    .lock()
                    .map_err(|_| CommandError::internal("pack operation poisoned"))?;
                let previous = std::mem::take(
                    &mut slot
                        .lock()
                        .map_err(|_| CommandError::internal("pack slot poisoned"))?
                        .staging,
                );
                if !previous.upserts.is_empty() || !previous.deleted.is_empty() {
                    report_staging(&backend, &args.path, &Staging::default(), None);
                }
                backend.shared.packs.forget_empty_slot(&args.path, &slot);
            }
            Ok(staged_state(&Staging::default()))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackSaveArgs {
    pub path: String,
    pub game: String,
    #[serde(default)]
    pub destination: Option<String>,
    #[serde(default)]
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackSaveResult {
    pub saved_path: String,
    pub replaced_original: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteCommittedFlowArgs {
    pub path: String,
    pub game: String,
    pub name: String,
    pub text: String,
    #[serde(default)]
    pub overwrite_existing: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteCommittedFlowResult {
    pub saved_path: String,
    pub flow_name: String,
    pub already_exists: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCreateEmptyArgs {
    pub path: String,
    pub game: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackCreateEmptyResult {
    pub saved_path: String,
}

/// Creates an empty pack without replacing a path another writer created concurrently.
#[specta::specta]
pub async fn pack_create_empty(
    ctx: CommandContext,
    args: PackCreateEmptyArgs,
) -> Result<PackCreateEmptyResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let path = args.path;
            let slot = backend.shared.packs.slot(&path)?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            if std::fs::symlink_metadata(&path).is_ok() {
                return Err(writer_error(PackSaveError::TargetExists));
            }
            whmm_core::pack_write::write_pack_gui_as(
                &path,
                game,
                Vec::new(),
                None,
                &whmm_core::pack_write::RewriteOptions::default(),
                false,
                || Ok(()),
            )
            .map_err(writer_error)?;
            backend.app().note_programmatic_pack_write(&path);
            Ok(PackCreateEmptyResult { saved_path: path })
        })
        .await?
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedPackFile {
    #[specta(type = String)]
    name: JsTextOwned,
    bytes_base64: String,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackWriteGeneratedArgs {
    path: String,
    game: String,
    files: Vec<GeneratedPackFile>,
}

/// Writes a complete generated pack and drops the cached reader of the path, keeping pending viewer edits.
fn write_entries(
    backend: &Backend,
    path: &str,
    game: PackGame,
    entries: Vec<whmm_core::pack_write::PackWriteEntry>,
) -> Result<(), CommandError> {
    let packs = &backend.shared.packs;
    let slot = packs.slot(path)?;
    let _saving = packs
        .save_gate
        .lock()
        .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
    let operation = slot
        .lock()
        .map_err(|_| CommandError::internal("pack slot poisoned"))?
        .operation
        .clone();
    let _operation = operation
        .lock()
        .map_err(|_| CommandError::internal("pack operation poisoned"))?;
    let mut state = slot
        .lock()
        .map_err(|_| CommandError::internal("pack slot poisoned"))?;
    whmm_core::pack_write::write_pack_gui_as(
        path,
        game,
        entries,
        None,
        &whmm_core::pack_write::RewriteOptions::default(),
        true,
        || Ok(()),
    )
    .map_err(writer_error)?;
    state.reader = Arc::default();
    state.staging.source_replaced =
        !state.staging.upserts.is_empty() || !state.staging.deleted.is_empty();
    drop(state);
    packs.forget_empty_slot(path, &slot);
    Ok(())
}

/// The generated files of a Rust save (name, bytes) written as a new pack.
pub(crate) fn write_generated(
    backend: &Backend,
    path: String,
    game: PackGame,
    files: Vec<(Vec<u16>, Vec<u8>)>,
) -> Result<(), CommandError> {
    let entries = files
        .into_iter()
        .map(|(name, bytes)| {
            if name.is_empty() || name.contains(&0) {
                return Err(CommandError::invalid_args(format!(
                    "{}: Invalid packed filename",
                    String::from_utf16_lossy(&name)
                )));
            }
            Ok(whmm_core::pack_write::PackWriteEntry::generated_buffer(name, bytes))
        })
        .collect::<Result<_, _>>()?;
    write_entries(backend, &path, game, entries)
}

#[cfg(any(test, feature = "test-harness"))]
/// Publishes a complete generated pack without discarding pending viewer edits.
#[specta::specta]
pub async fn pack_write_generated(
    ctx: CommandContext,
    args: PackWriteGeneratedArgs,
) -> Result<PackCreateEmptyResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let path = args.path;
            let mut entries = Vec::with_capacity(args.files.len());
            for file in args.files {
                let name = &file.name.0;
                let file_error = |message: &str| {
                    CommandError::invalid_args(format!(
                        "{}: {message}",
                        String::from_utf16_lossy(name)
                    ))
                };
                if name.is_empty() || name.contains(&0) {
                    return Err(file_error("Invalid packed filename"));
                }
                let bytes = whmm_core::db::base64_decode(&file.bytes_base64)
                    .map_err(|error| file_error(&error.to_string()))?;
                if base64(&bytes) != file.bytes_base64 {
                    return Err(file_error("Invalid base64 value"));
                }
                if bytes.len() > i32::MAX as usize {
                    return Err(file_error("Packed file exceeds the size limit"));
                }
                entries.push(whmm_core::pack_write::PackWriteEntry::generated_buffer(
                    file.name.0,
                    bytes,
                ));
            }
            write_entries(&backend, &path, game, entries)?;
            Ok(PackCreateEmptyResult { saved_path: path })
        })
        .await?
}

/// Atomically commits one text flow while leaving the viewer's staging overlay untouched.
#[specta::specta]
pub async fn pack_write_committed_flow(
    ctx: CommandContext,
    args: PackWriteCommittedFlowArgs,
) -> Result<PackWriteCommittedFlowResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let path = args.path;
            let slot = backend.shared.packs.slot(&path)?;
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let operation = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let exists = std::fs::symlink_metadata(&path).is_ok();
            let staging = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .staging
                .clone();
            let reader = if exists {
                Some(backend.shared.packs.open_slot(&path, game, &slot)?)
            } else {
                None
            };
            let requested_key = normalize_pack_file_path_key(&args.name);
            let deleted = staging
                .deleted
                .iter()
                .map(|name| normalize_pack_file_path_key(name))
                .collect::<std::collections::HashSet<_>>();
            let existing_name = reader
                .as_ref()
                .and_then(|pack| {
                    pack.sorted()
                        .find(|(_, entry)| {
                            normalize_pack_file_path_key(&entry.name) == requested_key
                                && !deleted.contains(&normalize_pack_file_path_key(&entry.name))
                        })
                        .map(|(_, entry)| entry.name.clone())
                })
                .or_else(|| {
                    staging
                        .upserts
                        .iter()
                        .find(|file| normalize_pack_file_path_key(&file.name) == requested_key)
                        .map(|file| file.name.clone())
                });
            if existing_name.is_some() && !args.overwrite_existing {
                return Ok(PackWriteCommittedFlowResult {
                    saved_path: path,
                    flow_name: existing_name.unwrap(),
                    already_exists: true,
                });
            }
            let name = existing_name.unwrap_or(args.name);
            let expected = reader.as_ref().map(|pack| pack.stamp);
            let source_path = path.clone();
            let additions = vec![whmm_core::pack_write::PackWriteEntry::buffer(
                name.clone(),
                args.text.into_bytes(),
                false,
            )];
            let options = whmm_core::pack_write::RewriteOptions {
                replace_duplicates: true,
                ..Default::default()
            };
            whmm_core::pack_write::write_pack_gui_as(
                &path,
                game,
                additions,
                reader.as_ref().map(|pack| pack.reader()),
                &options,
                exists,
                move || {
                    if expected.is_some_and(|stamp| stamp_of(&source_path).ok() != Some(stamp)) {
                        return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                    }
                    Ok(())
                },
            )
            .map_err(writer_error)?;
            let mut state = slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            state.reader = Arc::default();
            Ok(PackWriteCommittedFlowResult {
                saved_path: path,
                flow_name: name,
                already_exists: false,
            })
        })
        .await?
}

pub(crate) fn writer_error(error: whmm_core::pack_write::PackSaveError) -> CommandError {
    match error {
        PackSaveError::TargetExists => CommandError::new(
            "PACK_TARGET_EXISTS",
            "Pack file already exists at the save destination",
        ),
        PackSaveError::TargetLocked(error) => CommandError::new(
            "PACK_TARGET_LOCKED",
            format!("Pack save failed: {}", error.0),
        ),
        PackSaveError::SourceChanged => CommandError::new(
            "PACK_SOURCE_CHANGED",
            "Pack source changed after staging; reload it before saving",
        ),
        PackSaveError::Write(error) => {
            // PackError carries the formatted std::io::Error, including its raw OS code.
            let disk_full = if cfg!(windows) {
                error.0.ends_with("(os error 112)") || error.0.ends_with("(os error 39)")
            } else {
                error.0.ends_with("(os error 28)")
            };
            if disk_full {
                CommandError::new("PACK_DISK_FULL", error.0)
            } else {
                CommandError::internal(format!("Pack save failed: {}", error.0))
            }
        }
    }
}

#[specta::specta]
pub async fn pack_save(
    ctx: CommandContext,
    args: PackSaveArgs,
) -> Result<PackSaveResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_heavy(move || {
            let source_is_memory = args.path.starts_with("memory://");
            let destination = args
                .destination
                .as_deref()
                .unwrap_or(&args.path)
                .to_string();
            let explicit_destination = args.destination.is_some();
            let same_source =
                explicit_destination && !source_is_memory && same_path(&destination, &args.path);
            let save_as = explicit_destination && !same_source;
            if !save_as && source_is_memory {
                return Err(CommandError::invalid_args(
                    "Memory packs must use Save As to specify a destination",
                ));
            }
            let _saving = backend
                .shared
                .packs
                .save_gate
                .lock()
                .map_err(|_| CommandError::internal("pack save gate poisoned"))?;
            let source_slot = backend.shared.packs.slot(&args.path)?;
            let operation = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .operation
                .clone();
            let _operation = operation
                .lock()
                .map_err(|_| CommandError::internal("pack operation poisoned"))?;
            let staging = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?
                .staging
                .clone();
            let no_edits = staging.upserts.is_empty() && staging.deleted.is_empty();
            if explicit_destination
                && !args.overwrite
                && Path::new(&destination).symlink_metadata().is_ok()
            {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::TargetExists,
                ));
            }
            if same_source && no_edits {
                stamp_of(&args.path)?;
                return Ok(PackSaveResult {
                    saved_path: destination,
                    replaced_original: false,
                });
            }
            if no_edits && !save_as {
                return Err(CommandError::invalid_args(
                    "No unsaved files found for this pack",
                ));
            }
            if staging.source_replaced
                || staging
                    .source_stamp
                    .is_some_and(|stamp| stamp_of(&args.path).ok() != Some(stamp))
            {
                return Err(writer_error(
                    whmm_core::pack_write::PackSaveError::SourceChanged,
                ));
            }
            let reader = if source_is_memory {
                None
            } else {
                Some(
                    backend
                        .shared
                        .packs
                        .open_slot(&args.path, game, &source_slot)?,
                )
            };
            if let Some(reader) = &reader {
                let current = stamp_of(&args.path).map_err(|_| {
                    CommandError::new(
                        "PACK_SOURCE_CHANGED",
                        "Pack source changed after staging; reload it before saving",
                    )
                })?;
                if current != reader.stamp
                    || staging.source_stamp.is_some_and(|stamp| stamp != current)
                {
                    return Err(CommandError::new(
                        "PACK_SOURCE_CHANGED",
                        "Pack source changed after staging; reload it before saving",
                    ));
                }
            }
            if save_as && staging.upserts.is_empty() && staging.deleted.is_empty() {
                let source = reader.as_ref().ok_or_else(|| {
                    CommandError::invalid_args("Cannot copy a memory pack with no staged files")
                })?;
                let expected = source.stamp;
                let source_path = args.path.clone();
                whmm_core::pack_write::copy_pack_atomic(
                    &args.path,
                    &destination,
                    args.overwrite,
                    move || {
                        if stamp_of(&source_path).ok() != Some(expected) {
                            return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                        }
                        Ok(())
                    },
                )
                .map_err(writer_error)?;
            } else {
                let mut additions: Vec<_> = staging
                    .upserts
                    .iter()
                    .map(|f| {
                        whmm_core::pack_write::PackWriteEntry::buffer(
                            f.name.clone(),
                            f.bytes.to_vec(),
                            false,
                        )
                    })
                    .collect();
                additions.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
                let options = whmm_core::pack_write::RewriteOptions {
                    replace_duplicates: true,
                    removed_file_names: staging.deleted.clone(),
                    ..Default::default()
                };
                let expected = reader.as_ref().map(|source| source.stamp);
                let source_path = args.path.clone();
                whmm_core::pack_write::write_pack_gui_as(
                    &destination,
                    game,
                    additions,
                    reader.as_ref().map(|r| r.reader()),
                    &options,
                    args.overwrite || !save_as,
                    move || {
                        if expected
                            .is_some_and(|expected| stamp_of(&source_path).ok() != Some(expected))
                        {
                            return Err(whmm_core::pack_write::PackSaveError::SourceChanged);
                        }
                        Ok(())
                    },
                )
                .map_err(writer_error)?;
            }
            let mut slot = source_slot
                .lock()
                .map_err(|_| CommandError::internal("pack slot poisoned"))?;
            slot.staging = Staging::default();
            if !save_as {
                slot.reader = Arc::default();
            }
            drop(slot);
            if !no_edits {
                let saved = SavedStaging {
                    files: staged_state(&staging).upserts,
                    deleted: staging.deleted.clone(),
                    replaced_original: !save_as,
                };
                report_staging(&backend, &args.path, &Staging::default(), Some(saved));
            }
            if save_as {
                backend.shared.packs.invalidate(&destination);
            }
            backend.app().note_programmatic_pack_write(&destination);
            Ok(PackSaveResult {
                saved_path: destination,
                replaced_original: !save_as,
            })
        })
        .await?
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackClosed {
    /// Whether the pack was open.
    pub closed: bool,
}

/// Drops the open pack: its file handle, parsed tables and staging.
#[specta::specta]
pub async fn pack_close(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<PackClosed, CommandError> {
    let backend = ctx.backend();
    let staging = backend.shared.packs.staging(&args.path)?;
    let closed = backend.shared.packs.remove(&args.path);
    if !staging.upserts.is_empty() || !staging.deleted.is_empty() {
        report_staging(backend, &args.path, &Staging::default(), None);
    }
    Ok(PackClosed { closed })
}

/// Drops the parsed tables and reopens the file on the next command (the staging area is kept). For the caller that
/// wrote the pack itself and wants the next read to see it even if size and time did not change.
#[specta::specta]
pub async fn pack_invalidate(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<PackClosed, CommandError> {
    Ok(PackClosed {
        closed: ctx.backend().shared.packs.invalidate(&args.path),
    })
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![
        pack_open,
        pack_view,
        pack_files_list,
        pack_bulk_rename,
        pack_read_file,
        pack_rows_for_save,
        pack_stage,
        pack_staging,
        pack_staged_view,
        pack_discard,
        pack_save,
        pack_create_empty,
        pack_write_generated,
        pack_write_committed_flow,
        pack_close,
        pack_invalidate
    ]
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{Backend, NullSink};
    use serde_json::{json, Value};

    /// `test/stringU8Encoding.node.test.ts`: the length a cell carries is never trusted, the text decides it.
    #[test]
    fn edited_u8_string_cells_ignore_the_stored_length() {
        let fields = |json: &str| serde_json::from_str::<Vec<IncomingFieldValue>>(json).unwrap();
        for (ty, stored) in [
            (FieldType::StringU8, r#"[{"val":1},{"val":"Éé日"}]"#),
            (FieldType::OptionalStringU8, r#"[{"val":1},{"val":1},{"val":"Éé日"}]"#),
        ] {
            let value = view_field_value(&fields(stored), &ty).unwrap();
            let mut out = Vec::new();
            whmm_core::db::serialize_cell(&ty, &value, &mut out).unwrap();
            let text = "Éé日".as_bytes();
            let flag: &[u8] = if ty == FieldType::OptionalStringU8 { &[1] } else { &[] };
            assert_eq!(out, [flag, &[text.len() as u8, 0], text].concat());
        }
    }

    #[derive(Default)]
    struct StagingReports(Mutex<Vec<Value>>);
    impl crate::EventSink for StagingReports {
        fn emit(&self, _name: &str, _payload_json: String) {}
        fn pack_staging_changed(&self, report_json: String) {
            self.0.lock().unwrap().push(serde_json::from_str(&report_json).unwrap());
        }
    }

    #[tokio::test]
    async fn every_staging_change_is_reported_without_contents_and_staged_tables_can_be_read() {
        let dir = temp_dir("reports");
        let schema = schema_file(&dir);
        let path = write_pack(&dir, &sample_entries(0));
        let reports = Arc::new(StagingReports::default());
        let b = Backend::new("t", reports.clone());
        let take = || std::mem::take(&mut *reports.0.lock().unwrap());
        let table = "db\\things_tables\\data__";
        let stage = |operations: Value| json!({"path": path, "game": "wh3", "operations": operations});
        let bytes = base64(&things(&[("staged", 7, 1.0, None)], 0));
        let upserts = json!([{"kind": "upsertBytes", "name": table, "bytesBase64": bytes}, {"kind": "upsertText", "name": "script\\a.lua", "text": "secret"}]);

        call(&b, "pack_stage", stage(upserts.clone())).await.unwrap();
        let first = take();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0]["path"], json!(path));
        assert_eq!(first[0]["files"].as_array().unwrap().len(), 2);
        assert!(!first[0].to_string().contains("secret") && !first[0].to_string().contains(&bytes));

        // the same name with new content is a new revision
        call(&b, "pack_stage", stage(upserts)).await.unwrap();
        assert_ne!(take()[0]["files"][0]["revision"], first[0]["files"][0]["revision"]);

        let view = call(&b, "pack_staged_view", json!({"path": path, "schemaPath": schema, "names": [table, "script\\a.lua"]}))
            .await
            .unwrap();
        let file = &view["packedFiles"][table];
        assert!(file["schemaFields"].to_string().contains("staged"), "{file}");
        assert!(file.get("tableSchema").is_some());
        assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);

        call(&b, "pack_stage", stage(json!([{"kind": "delete", "name": "script\\a.lua"}]))).await.unwrap();
        assert_eq!(take()[0]["deleted"], json!(["script\\a.lua"]));

        call(&b, "pack_save", json!({"path": path, "game": "wh3"})).await.unwrap();
        let saved = take();
        assert_eq!(saved[0]["files"], json!([]));
        assert_eq!(saved[0]["saved"]["replacedOriginal"], true);
        assert_eq!(saved[0]["saved"]["files"][0]["name"], json!(table));
        assert_eq!(saved[0]["saved"]["deleted"], json!(["script\\a.lua"]));

        for command in ["pack_discard", "pack_close"] {
            call(&b, "pack_stage", stage(json!([{"kind": "upsertText", "name": "script\\b.lua", "text": "x"}]))).await.unwrap();
            take();
            call(&b, command, json!({"path": path})).await.unwrap();
            let after = take();
            assert_eq!((after.len(), &after[0]["files"]), (1, &json!([])), "{command}");
            call(&b, command, json!({"path": path})).await.unwrap();
            assert!(take().is_empty(), "{command} with nothing staged");
        }
    }

    #[test]
    fn bulk_rename_uses_global_javascript_replacement_tokens() {
        let regex = regress::Regex::new(r"(unit)_(?<suffix>\d+)").unwrap();
        assert_eq!(
            js_regex_replace("unit_1-unit_2", &regex, "$<suffix>-$1-$$-$&"),
            "1-unit-$-unit_1-2-unit-$-unit_2"
        );
        let optional = regress::Regex::new(r"(a)?b").unwrap();
        assert_eq!(js_regex_replace("b ab", &optional, "$1x"), "x ax");
    }

    pub(crate) struct Entry {
        pub(crate) name: &'static str,
        pub(crate) payload: Vec<u8>,
    }

    pub(crate) fn build_pack(entries: &[Entry]) -> Vec<u8> {
        let mut index = Vec::new();
        for e in entries {
            index.extend_from_slice(&(e.payload.len() as i32).to_le_bytes());
            index.push(0);
            index.extend_from_slice(e.name.as_bytes());
            index.push(0);
        }
        let mut out = Vec::new();
        out.extend_from_slice(b"PFH5");
        for n in [3i32, 0, 0, entries.len() as i32, index.len() as i32] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        out.extend_from_slice(&index);
        for e in entries {
            out.extend_from_slice(&e.payload);
        }
        out
    }

    /// `things_tables`: `key` StringU8, `n` I32, `f` F32, `opt` OptionalStringU8.
    pub(crate) fn things(rows: &[(&str, i32, f32, Option<&str>)], cut: usize) -> Vec<u8> {
        let mut out = vec![0xfc, 0xfd, 0xfe, 0xff];
        out.extend_from_slice(&0i32.to_le_bytes());
        out.push(1);
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (key, n, f, opt) in rows {
            out.extend_from_slice(&(key.len() as u16).to_le_bytes());
            out.extend_from_slice(key.as_bytes());
            out.extend_from_slice(&n.to_le_bytes());
            out.extend_from_slice(&f.to_le_bytes());
            match opt {
                Some(text) => {
                    out.push(1);
                    out.extend_from_slice(&(text.len() as u16).to_le_bytes());
                    out.extend_from_slice(text.as_bytes());
                }
                None => out.push(0),
            }
        }
        let keep = out.len() - cut;
        out.truncate(keep);
        out
    }

    pub(crate) fn loc_file(rows: &[(&str, &str)]) -> Vec<u8> {
        let units =
            |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
        let mut out = vec![0xff, 0xfe, b'L', b'O', b'C', 0, 1, 0, 0, 0];
        out.extend_from_slice(&(rows.len() as u32).to_le_bytes());
        for (key, value) in rows {
            out.extend_from_slice(&(key.encode_utf16().count() as u16).to_le_bytes());
            out.extend_from_slice(&units(key));
            out.extend_from_slice(&(value.encode_utf16().count() as u16).to_le_bytes());
            out.extend_from_slice(&units(value));
            out.push(0);
        }
        out
    }

    pub(crate) fn schema_file(dir: &std::path::Path) -> String {
        let field = |name: &str, ty: &str, key: bool| {
            json!({"name": name, "field_type": ty, "is_key": key, "default_value": "", "is_filename": false,
                   "is_reference": if name == "n" { json!(["other", "key"]) } else { json!([]) },
                   "description": "", "ca_order": 0, "is_bitwise": 0, "enum_values": {"2": "b", "1": "a"}})
        };
        let definitions = json!({
            "things_tables": [{"version": 0, "fields": [
                field("key", "StringU8", true), field("n", "I32", false), field("f", "F32", false), field("opt", "OptionalStringU8", false)]}]
            ,"unicode_tables": [{"version": 0, "fields": [field("text", "StringU16", true)]}]
        });
        let path = dir.join("schema_wh3.json.zst");
        std::fs::write(
            &path,
            whmm_core::zstd_codec::compress(
                json!({ "definitions": definitions }).to_string().as_bytes(),
                3,
            )
            .unwrap(),
        )
        .unwrap();
        path.to_string_lossy().into_owned()
    }

    pub(crate) fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-packs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn write_pack(dir: &std::path::Path, entries: &[Entry]) -> String {
        let path = dir.join("m.pack");
        std::fs::write(&path, build_pack(entries)).unwrap();
        path.to_string_lossy().into_owned()
    }

    pub(crate) fn sample_entries(cut: usize) -> Vec<Entry> {
        vec![
            Entry {
                name: "db\\things_tables\\data__",
                payload: things(
                    &[
                        ("a", 1, 1.5, Some("x")),
                        ("b", -2, 0.25, None),
                        ("c", 3, 2.0, Some("")),
                    ],
                    cut,
                ),
            },
            Entry {
                name: "db\\things_tables\\data__2",
                payload: things(&[("z", 9, 1.0, None)], 0),
            },
            Entry {
                name: "text\\db\\mod.loc",
                payload: loc_file(&[("k1", "one"), ("k2", "two \u{1f600}")]),
            },
            Entry {
                name: "script\\a.lua",
                payload: b"print(1)".to_vec(),
            },
        ]
    }

    pub(crate) async fn call(
        b: &Backend,
        name: &str,
        args: Value,
    ) -> Result<Value, crate::CommandError> {
        b.call(name, &args.to_string(), None)
            .await
            .map(|t| serde_json::from_str(&t).unwrap())
    }

    pub(crate) fn backend() -> Backend {
        Backend::new("t", Arc::new(NullSink))
    }

    #[tokio::test]
    async fn bulk_rename_keeps_staged_source_stamp_stale() {
        let dir = temp_dir("bulk-rename");
        let schema = schema_file(&dir);
        let path = write_pack(&dir, &sample_entries(0));
        let b = backend();
        call(&b, "pack_stage", json!({
            "path": path,
            "game": "wh3",
            "schemaPath": schema,
            "operations": [{"kind": "upsertText", "name": "script\\staged.lua", "text": "staged"}]
        })).await.unwrap();

        let renamed = call(
            &b,
            "pack_bulk_rename",
            json!({
                "path": path,
                "searchPattern": "a",
                "replaceTarget": "b",
                "useRegex": false
            }),
        )
        .await
        .unwrap();
        assert!(renamed["renamedCount"].as_u64().unwrap() >= 1);
        assert!(std::path::Path::new(renamed["backupPath"].as_str().unwrap()).exists());
        let files = call(&b, "pack_files_list", json!({"path": path, "game": "wh3"}))
            .await
            .unwrap();
        assert!(
            files
                .as_array()
                .unwrap()
                .iter()
                .any(|name| name == "script\\b.lub"),
            "files: {files:?}"
        );
        assert!(!files
            .as_array()
            .unwrap()
            .iter()
            .any(|name| name == "script\\a.lua"));
        let stale_save = call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
            .await
            .unwrap_err();
        assert_eq!(stale_save.code, "PACK_SOURCE_CHANGED");
    }

    /// The viewer shows the failure and reads the pack again when it is opened again, so nothing may remember it.
    #[tokio::test]
    async fn view_of_a_missing_pack_fails_until_the_pack_is_back() {
        let dir = temp_dir("view-missing");
        let schema = schema_file(&dir);
        let pack = write_pack(&dir, &sample_entries(0));
        let away = format!("{pack}.away");
        std::fs::rename(&pack, &away).unwrap();
        let b = backend();
        let args = json!({"path": pack, "game": "wh3", "schemaPath": schema});
        assert!(call(&b, "pack_view", args.clone()).await.is_err());
        std::fs::rename(&away, &pack).unwrap();
        assert_eq!(call(&b, "pack_view", args).await.unwrap()["packName"], "m.pack");
    }

    #[tokio::test]
    async fn view_selectors_and_shape() {
        let dir = temp_dir("view");
        let schema = schema_file(&dir);
        let pack = write_pack(&dir, &sample_entries(0));
        let b = backend();
        let opened = call(&b, "pack_open", json!({"path": pack, "game": "wh3"}))
            .await
            .unwrap();
        assert_eq!(opened["packName"], "m.pack");
        assert_eq!(opened["tables"].as_array().unwrap().len(), 4);

        // no selector, no locs: the file list only
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema}),
        )
        .await
        .unwrap();
        assert_eq!(view["packedFiles"], json!({}));
        assert_eq!(view["tables"][0], "db\\things_tables\\data__");

        // a DBTable selector is a prefix match: both data__ files
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "table", "dbName": "things_tables", "dbSubname": "data__"}}),
        )
        .await
        .unwrap();
        let files = view["packedFiles"].as_object().unwrap();
        assert_eq!(
            files.keys().collect::<Vec<_>>(),
            ["db\\things_tables\\data__", "db\\things_tables\\data__2"]
        );
        let first = &view["packedFiles"]["db\\things_tables\\data__"];
        assert_eq!(first["version"], 0);
        assert_eq!(
            first["dbPreamble"],
            json!([0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0, 1])
        );
        let cells = first["schemaFields"].as_array().unwrap();
        assert_eq!(cells.len(), 12);
        assert_eq!(
            cells[0],
            json!({"name": "key", "resolvedKeyValue": "a", "type": "StringU8", "fields": [{"type": "Int16", "val": 1}, {"type": "String", "val": "a"}], "isKey": true})
        );
        assert_eq!(cells[2]["resolvedKeyValue"], "1.500");
        assert_eq!(
            cells[3]["fields"],
            json!([{"type": "Int8", "val": 1}, {"type": "Int16", "val": 1}, {"type": "String", "val": "x"}])
        );
        assert_eq!(cells[7]["fields"], json!([{"type": "Int8", "val": 0}]));
        // present but empty: resolves through the length cell
        assert_eq!(cells[11]["resolvedKeyValue"], "0");
        // the schema as JSON: array-index keys of enum_values first, is_reference suffixed
        assert_eq!(
            first["tableSchema"]["fields"][1]["is_reference"],
            json!(["other_tables", "key"])
        );
        assert!(first.get("parseError").is_none() && first.get("readOnly").is_none());

        // a file selector is exact
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}}),
        )
        .await
        .unwrap();
        assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);

        let export_view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "files", "fileNames": ["db\\things_tables\\data__", "db\\missing_tables\\unknown", "text\\db\\mod.loc"]}, "tsvExport": true}),
        ).await.unwrap();
        assert_eq!(export_view["tables"], json!([]));
        assert_eq!(
            export_view["packedFiles"]
                .as_object()
                .unwrap()
                .keys()
                .collect::<Vec<_>>(),
            ["db\\things_tables\\data__", "text\\db\\mod.loc"]
        );
        assert_eq!(
            export_view["packedFiles"]["text\\db\\mod.loc"]["schemaFields"]
                .as_array()
                .unwrap()
                .len(),
            6
        );

        // locs
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "getLocs": true}),
        )
        .await
        .unwrap();
        let loc = &view["packedFiles"]["text\\db\\mod.loc"];
        assert_eq!(loc["schemaFields"].as_array().unwrap().len(), 6);
        assert_eq!(loc["schemaFields"][4]["resolvedKeyValue"], "two \u{1f600}");
        assert_eq!(loc["tableSchema"]["fields"][2]["field_type"], "Boolean");
        assert!(loc.get("version").is_none());

        // a selected file with no schema: the view is null, like `getPackViewData` returning undefined
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "script\\a.lua"}}),
        )
        .await
        .unwrap();
        assert!(view.is_null());
    }

    #[tokio::test]
    async fn a_partial_table_keeps_its_complete_rows_and_is_read_only() {
        let dir = temp_dir("partial");
        let schema = schema_file(&dir);
        // cut into the third row's optional string
        let pack = write_pack(&dir, &sample_entries(2));
        let b = backend();
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}}),
        )
        .await
        .unwrap();
        let file = &view["packedFiles"]["db\\things_tables\\data__"];
        assert_eq!(file["schemaFields"].as_array().unwrap().len(), 8);
        assert_eq!(file["readOnly"], true);
        assert!(file["parseError"].as_str().unwrap().contains("Truncated"));
        // the intact neighbour is untouched
        let view = call(
            &b,
            "pack_view",
            json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__2"}}),
        )
        .await
        .unwrap();
        assert!(view["packedFiles"]["db\\things_tables\\data__2"]
            .get("readOnly")
            .is_none());
    }

    #[tokio::test]
    async fn the_registry_reopens_a_changed_file_and_keeps_an_unchanged_one() {
        let dir = temp_dir("stale");
        let schema = schema_file(&dir);
        let path = write_pack(&dir, &sample_entries(0));
        let b = backend();
        let args = json!({"path": path, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}});
        call(&b, "pack_view", args.clone()).await.unwrap();
        let first = b
            .shared
            .packs
            .open(&path, PackGame::from_id("wh3").unwrap())
            .unwrap();
        assert_eq!(first.cached_tables(), 1);
        call(&b, "pack_view", args.clone()).await.unwrap();
        let again = b
            .shared
            .packs
            .open(&path, PackGame::from_id("wh3").unwrap())
            .unwrap();
        assert!(
            Arc::ptr_eq(&first, &again),
            "an unchanged file keeps its open pack and parsed tables"
        );

        // the file changes (a longer table): the next command sees the new rows
        let mut entries = sample_entries(0);
        entries[0].payload = things(
            &[
                ("a", 1, 1.5, None),
                ("b", 2, 2.5, None),
                ("c", 3, 3.5, None),
                ("d", 4, 4.5, None),
            ],
            0,
        );
        std::fs::write(&path, build_pack(&entries)).unwrap();
        let view = call(&b, "pack_view", args.clone()).await.unwrap();
        assert_eq!(
            view["packedFiles"]["db\\things_tables\\data__"]["schemaFields"]
                .as_array()
                .unwrap()
                .len(),
            16
        );
        let reopened = b
            .shared
            .packs
            .open(&path, PackGame::from_id("wh3").unwrap())
            .unwrap();
        assert!(!Arc::ptr_eq(&first, &reopened));
        assert_eq!(
            reopened.cached_tables(),
            1,
            "the old parsed tables are gone"
        );

        // invalidate and close
        assert_eq!(
            call(&b, "pack_invalidate", json!({"path": path}))
                .await
                .unwrap()["closed"],
            true
        );
        let view = call(&b, "pack_view", args).await.unwrap();
        assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);
        assert_eq!(b.shared.packs.len(), 1);
        assert_eq!(
            call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"],
            true
        );
        assert_eq!(
            call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"],
            false
        );
        assert_eq!(b.shared.packs.len(), 0);
        // a missing file is an error and leaves nothing open
        std::fs::remove_file(&path).unwrap();
        assert!(call(&b, "pack_open", json!({"path": path, "game": "wh3"}))
            .await
            .is_err());
    }

    #[test]
    fn close_and_invalidate_detach_slots_from_in_flight_opens() {
        let dir = temp_dir("detached-slot");
        let path = write_pack(&dir, &sample_entries(0));
        let game = PackGame::Wh3;
        for invalidate in [false, true] {
            let registry = PackRegistry::default();
            let old = registry.open(&path, game).unwrap();
            let slot = registry.slot(&path).unwrap();
            let mut state = slot.lock().unwrap();
            state.staging.deleted.push("script\\a.lua".to_string());
            let reader = state.reader.clone();
            drop(state);

            let mut in_flight = reader.lock().unwrap();
            assert!(if invalidate {
                registry.invalidate(&path)
            } else {
                registry.remove(&path)
            });
            *in_flight = Some(old.clone());
            drop(in_flight);

            let current = registry.open(&path, game).unwrap();
            assert!(!Arc::ptr_eq(&old, &current));
            assert_eq!(
                registry.staging(&path).unwrap().deleted.len(),
                usize::from(invalidate)
            );
        }
    }

    #[tokio::test]
    async fn files_list_read_file_and_rows_for_save() {
        let dir = temp_dir("rows");
        let schema = schema_file(&dir);
        let pack = write_pack(&dir, &sample_entries(2));
        let b = backend();
        let list = call(&b, "pack_files_list", json!({"path": pack, "game": "wh3"}))
            .await
            .unwrap();
        assert_eq!(list[3], "text\\db\\mod.loc");

        let memory_path = "memory://copy-target";
        call(
            &b,
            "pack_stage",
            json!({
                "path": memory_path,
                "game": "wh3",
                "schemaPath": schema,
                "operations": [
                    {"kind": "upsertBytes", "name": "text\\copied.txt", "bytesBase64": "Y29weQ=="},
                    {"kind": "upsertText", "name": "script\\staged.lua", "text": "staged"}
                ]
            }),
        )
        .await
        .unwrap();
        assert_eq!(
            call(
                &b,
                "pack_files_list",
                json!({"path": memory_path, "game": "wh3"})
            )
            .await
            .unwrap(),
            json!(["text\\copied.txt", "script\\staged.lua"])
        );
        let memory_file = call(&b, "pack_read_file", json!({"path": memory_path, "game": "wh3", "fileName": "text\\copied.txt", "wantBytes": true})).await.unwrap();
        assert_eq!(memory_file["found"], true);
        assert_eq!(memory_file["bytesBase64"], "Y29weQ==");

        let file = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "SCRIPT/A.lua", "wantBytes": true, "wantText": true})).await.unwrap();
        assert_eq!(file["found"], true);
        assert_eq!(file["name"], "script\\a.lua");
        assert_eq!(file["text"], "print(1)");
        assert_eq!(file["bytesBase64"], "cHJpbnQoMSk=");
        let missing = call(
            &b,
            "pack_read_file",
            json!({"path": pack, "game": "wh3", "fileName": "nope"}),
        )
        .await
        .unwrap();
        assert_eq!(missing["found"], false);

        let rows = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": true})).await.unwrap();
        assert_eq!(rows["fileNames"].as_array().unwrap().len(), 4);
        // data__ is partial (two complete rows), data__2 has one
        let things = rows["rowsByTable"]["things_tables"].as_array().unwrap();
        assert_eq!(things.len(), 3);
        assert_eq!(
            things[0],
            json!({"key": "a", "n": "1", "f": "1.500", "opt": "x"})
        );
        assert_eq!(things[1]["opt"], "");
        let loc = rows["rowsByTable"]["__loc__"].as_array().unwrap();
        assert_eq!(loc[0], json!({"key": "k1", "text": "one", "tooltip": "0"}));
        let no_locs = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": false})).await.unwrap();
        assert!(no_locs["rowsByTable"].get("__loc__").is_none());
    }

    #[tokio::test]
    async fn generated_write_reopens_and_keeps_staging_conflicted() {
        let dir = temp_dir("generated-write");
        let target = dir.join("generated.pack");
        let path = target.to_string_lossy().into_owned();
        let b = backend();
        let generated = |bytes: &str| json!({"path": path, "game": "wh3", "files": [{"name": "a.txt", "bytesBase64": bytes}]});
        let read = json!({"path": path, "game": "wh3", "fileName": "a.txt", "wantBytes": true});
        call(&b, "pack_write_generated", generated("b2xk"))
            .await
            .unwrap();
        let stamp = stamp_of(&path).unwrap();
        assert_eq!(
            call(&b, "pack_read_file", read.clone()).await.unwrap()["bytesBase64"],
            "b2xk"
        );
        call(
            &b,
            "pack_stage",
            json!({"path": path, "game": "wh3", "operations": [
                {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
            ]}),
        )
        .await
        .unwrap();
        let staging = call(&b, "pack_staging", json!({"path": path}))
            .await
            .unwrap();
        let old_bytes = std::fs::read(&target).unwrap();
        let old_reader = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
        for bad_file in [
            json!({"name": "bad.txt", "bytesBase64": "YQ==junk"}),
            json!({"name": "bad.txt", "bytesBase64": "YQ!"}),
            json!({"name": "bad.txt"}),
        ] {
            let args = json!({"path": path, "game": "wh3", "files": [
                {"name": "ok.txt", "bytesBase64": ""}, bad_file
            ]});
            assert_eq!(
                call(&b, "pack_write_generated", args)
                    .await
                    .unwrap_err()
                    .code,
                "INVALID_ARGS"
            );
        }
        let missing = dir.join("missing").join("output.pack");
        assert!(call(
            &b,
            "pack_write_generated",
            json!({"path": missing, "game": "wh3", "files": []})
        )
        .await
        .is_err());
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _lock = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(&target)
                .unwrap();
            assert_eq!(
                call(&b, "pack_write_generated", generated("bmV3"))
                    .await
                    .unwrap_err()
                    .code,
                "PACK_TARGET_LOCKED"
            );
        }
        assert_eq!(std::fs::read(&target).unwrap(), old_bytes);
        assert!(Arc::ptr_eq(
            &old_reader,
            &b.shared.packs.open(&path, PackGame::Wh3).unwrap()
        ));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(
            call(&b, "pack_staging", json!({"path": path}))
                .await
                .unwrap(),
            staging
        );

        call(&b, "pack_write_generated", generated("bmV3"))
            .await
            .unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&target)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(stamp.modified().unwrap()))
            .unwrap();
        // Same size and time, but another file.
        assert_ne!(stamp_of(&path).unwrap(), stamp);
        assert_eq!(
            call(&b, "pack_read_file", read).await.unwrap()["bytesBase64"],
            "bmV3"
        );
        assert_eq!(
            call(&b, "pack_staging", json!({"path": path}))
                .await
                .unwrap(),
            staging
        );
        assert_eq!(
            call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
                .await
                .unwrap_err()
                .code,
            "PACK_SOURCE_CHANGED"
        );
        call(&b, "pack_discard", json!({"path": path}))
            .await
            .unwrap();
        call(
            &b,
            "pack_stage",
            json!({"path": path, "game": "wh3", "operations": [
                {"kind": "upsertText", "name": "pending.txt", "text": "fresh"}
            ]}),
        )
        .await
        .unwrap();
        call(&b, "pack_save", json!({"path": path, "game": "wh3"}))
            .await
            .unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn stamps_compare_file_ids_only_when_both_are_known() {
        let stamp = |ino| Stamp { dev: 1, ino, size: 10, mtime_ns: 5 };
        assert_eq!(stamp(7), stamp(7));
        assert_ne!(stamp(7), stamp(8));
        assert_eq!(stamp(0), stamp(8));
        assert_eq!(stamp(7), stamp(0));
        assert_ne!(stamp(0), Stamp { size: 11, ..stamp(0) });
        assert_ne!(stamp(0), Stamp { mtime_ns: 6, ..stamp(0) });
    }

    #[tokio::test]
    async fn a_same_size_same_time_replacement_is_refused_and_keeps_the_edits() {
        let dir = temp_dir("replaced-base");
        let target = dir.join("base.pack");
        let path = target.to_string_lossy().into_owned();
        let other = dir.join("other.pack");
        let b = backend();
        for (pack, bytes) in [(&target, "b2xk"), (&other, "bmV3")] {
            let files = json!([{"name": "a.txt", "bytesBase64": bytes}]);
            call(&b, "pack_write_generated", json!({"path": pack, "game": "wh3", "files": files}))
                .await
                .unwrap();
        }
        let original = std::fs::metadata(&target).unwrap();
        let replacement = std::fs::OpenOptions::new().write(true).open(&other).unwrap();
        replacement.set_times(std::fs::FileTimes::new().set_modified(original.modified().unwrap())).unwrap();
        drop(replacement);
        assert_eq!(std::fs::metadata(&other).unwrap().len(), original.len());

        let stage = json!({"path": path, "game": "wh3", "operations": [
            {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
        ]});
        call(&b, "pack_stage", stage).await.unwrap();
        let staging = call(&b, "pack_staging", json!({"path": path})).await.unwrap();
        let reader = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
        std::fs::rename(&other, &target).unwrap();
        let replaced_bytes = std::fs::read(&target).unwrap();

        let reopened = b.shared.packs.open(&path, PackGame::Wh3).unwrap();
        assert!(!Arc::ptr_eq(&reader, &reopened), "the reader cache reopens");
        let save_as = dir.join("copy.pack");
        for args in [
            json!({"path": path, "game": "wh3"}),
            json!({"path": path, "game": "wh3", "destination": save_as}),
        ] {
            assert_eq!(call(&b, "pack_save", args).await.unwrap_err().code, "PACK_SOURCE_CHANGED");
        }
        assert!(!save_as.exists());
        assert_eq!(std::fs::read(&target).unwrap(), replaced_bytes);
        assert_eq!(call(&b, "pack_staging", json!({"path": path})).await.unwrap(), staging);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_hard_link_to_the_pack_does_not_refuse_the_save_or_save_as() {
        let dir = temp_dir("hard-linked-base");
        let target = dir.join("base.pack");
        let path = target.to_string_lossy().into_owned();
        let b = backend();
        let files = json!([{"name": "a.txt", "bytesBase64": "b2xk"}]);
        call(&b, "pack_write_generated", json!({"path": path, "game": "wh3", "files": files}))
            .await
            .unwrap();
        let save_as = dir.join("copy.pack");
        for (link, args) in [
            ("one.pack", json!({"path": path, "game": "wh3", "destination": save_as})),
            ("two.pack", json!({"path": path, "game": "wh3"})),
        ] {
            let stage = json!({"path": path, "game": "wh3", "operations": [
                {"kind": "upsertText", "name": "pending.txt", "text": "pending"}
            ]});
            call(&b, "pack_stage", stage).await.unwrap();
            std::fs::hard_link(&target, dir.join(link)).unwrap();
            call(&b, "pack_save", args).await.unwrap();
        }
        assert!(save_as.is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn committed_flow_writes_are_atomic_and_leave_pending_staging() {
        let dir = temp_dir("committed-flow");
        let path = dir.join("new.pack").to_string_lossy().into_owned();
        let b = backend();
        assert_eq!(
            call(
                &b,
                "pack_create_empty",
                json!({"path": path.clone(), "game": "wh3"})
            )
            .await
            .unwrap()["savedPath"],
            path
        );
        assert_eq!(
            call(
                &b,
                "pack_create_empty",
                json!({"path": path.clone(), "game": "wh3"})
            )
            .await
            .unwrap_err()
            .code,
            "PACK_TARGET_EXISTS"
        );
        let first = call(
            &b,
            "pack_write_committed_flow",
            json!({"path": path.clone(), "game": "wh3", "name": "flows\\a.json", "text": "first"}),
        )
        .await
        .unwrap();
        assert_eq!(first["alreadyExists"], false);
        call(
            &b,
            "pack_write_committed_flow",
            json!({"path": path.clone(), "game": "wh3", "name": "flows\\b.json", "text": "other"}),
        )
        .await
        .unwrap();
        let collision = call(&b, "pack_write_committed_flow", json!({"path": path.clone(), "game": "wh3", "name": "FLOWS/a.json", "text": "collision"})).await.unwrap();
        assert_eq!(collision["alreadyExists"], true);
        assert_eq!(collision["flowName"], "flows\\a.json");
        call(&b, "pack_stage", json!({"path": path.clone(), "game": "wh3", "operations": [{"kind": "upsertText", "name": "flows\\pending.json", "text": "pending"}]})).await.unwrap();
        call(&b, "pack_write_committed_flow", json!({"path": path.clone(), "game": "wh3", "name": "flows\\a.json", "text": "replacement", "overwriteExisting": true})).await.unwrap();
        let staging = call(&b, "pack_staging", json!({"path": path.clone()}))
            .await
            .unwrap();
        assert_eq!(staging["upserts"][0]["name"], "flows\\pending.json");
        let saved = call(&b, "pack_read_file", json!({"path": path.clone(), "game": "wh3", "fileName": "flows\\a.json", "wantText": true})).await.unwrap();
        assert_eq!(saved["text"], "replacement");
        let other = call(
            &b,
            "pack_read_file",
            json!({"path": path, "game": "wh3", "fileName": "flows\\b.json", "wantText": true}),
        )
        .await
        .unwrap();
        assert_eq!(other["text"], "other");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `test/packViewParity.node.test.ts`: tables of other versions, damaged loc files and UTF-16 text.
    #[tokio::test]
    async fn other_versions_damaged_locs_and_wide_text_are_shown_as_far_as_they_go() {
        let dir = temp_dir("odd");
        let schema = schema_file(&dir);
        let mut newer = vec![0xfc, 0xfd, 0xfe, 0xff, 9, 0, 0, 0, 1, 0, 0, 0, 0];
        newer[9] = 0;
        let mut cut = loc_file(&[("k1", "one"), ("k2", "two"), ("k3", "three")]);
        cut.truncate(cut.len() - 5);
        let mut bad_marker = loc_file(&[("k", "v")]);
        bad_marker[2] = b'X';
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("wide text".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let pack = write_pack(
            &dir,
            &[
                Entry { name: "db\\things_tables\\newer", payload: newer },
                Entry { name: "text\\db\\cut.loc", payload: cut },
                Entry { name: "text\\db\\bad.loc", payload: bad_marker },
                Entry { name: "ui\\text.txt", payload: wide },
                Entry { name: "ui\\surrogate.txt", payload: vec![0xff, 0xfe, 0x61, 0, 0, 0xd8, 0x62, 0, 0x43] },
            ],
        );
        let b = backend();
        let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\newer"}})).await.unwrap();
        assert!(view.is_null() || view["packedFiles"]["db\\things_tables\\newer"]["schemaFields"].as_array().is_none_or(Vec::is_empty), "{view}");
        let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "getLocs": true})).await.unwrap();
        for (name, cells) in [("text\\db\\cut.loc", 6), ("text\\db\\bad.loc", 0)] {
            let file = &view["packedFiles"][name];
            assert_eq!(file["readOnly"], true, "{name}: {file}");
            assert!(file["parseError"].is_string(), "{name}");
            assert_eq!(file["schemaFields"].as_array().map_or(0, Vec::len), cells, "{name}");
        }
        let read = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "UI/Text.txt", "wantText": true, "wantBytes": true})).await.unwrap();
        assert_eq!((&read["found"], &read["name"], &read["text"]), (&json!(true), &json!("ui\\text.txt"), &json!("wide text")));
        assert_eq!(read["bytesBase64"], json!(base64(&[0xff, 0xfe].into_iter().chain("wide text".encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>())));
        // A lone surrogate stays one, so the answer is not valid UTF-8 JSON for serde: compare the text.
        let surrogate = b.call("pack_read_file", &json!({"path": pack, "game": "wh3", "fileName": "ui\\surrogate.txt", "wantText": true}).to_string(), None).await.unwrap();
        assert!(surrogate.contains(r#""a\ud800b""#), "{surrogate}");
        let missing = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "nope.txt"})).await.unwrap();
        assert_eq!(missing, json!({"found": false}));
    }

    /// `test/readPackBadIndex.node.test.ts`: a pack whose index does not fit is refused by name; its neighbour is read.
    #[tokio::test]
    async fn a_pack_whose_index_does_not_fit_is_refused_with_its_name() {
        let dir = temp_dir("bad-index");
        let good = build_pack(&sample_entries(0));
        let patched = |delta: i32| {
            let mut bytes = good.clone();
            let size = i32::from_le_bytes(bytes[20..24].try_into().unwrap()) + delta;
            bytes[20..24].copy_from_slice(&size.to_le_bytes());
            bytes
        };
        let b = backend();
        std::fs::write(dir.join("good.pack"), &good).unwrap();
        for (name, bytes) in [("large", patched(3)), ("small", patched(-3)), ("short", good[..good.len() - 2].to_vec())] {
            let path = dir.join(format!("{name}.pack"));
            std::fs::write(&path, bytes).unwrap();
            let error = call(&b, "pack_open", json!({"path": path, "game": "wh3"})).await.unwrap_err();
            assert!(error.message.contains(&format!("{name}.pack: ")) && error.message.contains("Invalid pack "), "{}", error.message);
        }
        let opened = call(&b, "pack_open", json!({"path": dir.join("good.pack"), "game": "wh3"})).await.unwrap();
        assert_eq!(opened["tables"].as_array().unwrap().len(), 4);
    }

    /// `test/packViewParity.node.test.ts`: the view through the vanilla DB cache, and every case that falls back to the pack.
    #[tokio::test]
    async fn the_view_uses_the_vanilla_db_cache_only_for_its_own_source_and_schema() {
        let dir = temp_dir("view-cache");
        let schema = schema_file(&dir);
        for sub in ["data", "user"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let source = dir.join("data").join("db.pack");
        std::fs::write(&source, build_pack(&sample_entries(0))).unwrap();
        let age = |path: &std::path::Path, seconds: u64| {
            let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
            file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(seconds)).unwrap();
        };
        // A db.pack modified within the last 2 s counts as being written.
        age(&source, 3600);
        let b = backend();
        call(&b, "vanilla_db_cache_ensure", json!({"game": "wh3", "dataFolder": dir.join("data"), "dbPackName": "db.pack", "schemaPath": schema, "userDataPath": dir.join("user"), "generation": 1})).await.unwrap();
        let cache = dir.join("user").join("vanilla-db-cache-wh3.bin");
        assert!(cache.is_file());
        let view = |path: std::path::PathBuf, schema: String, cache: Option<std::path::PathBuf>| {
            let b = b.clone();
            async move {
                let mut args = json!({"path": path, "game": "wh3", "schemaPath": schema, "selector": {"kind": "table", "dbName": "things_tables", "dbSubname": "data__"}});
                if let Some(cache) = cache {
                    args["vanillaDbCachePath"] = json!(cache);
                }
                call(&b, "pack_view", args).await.unwrap()
            }
        };
        let cells = |view: &Value, name: &str| view["packedFiles"][name]["schemaFields"].as_array().unwrap().len();
        let direct = view(source.clone(), schema.clone(), None).await;
        assert_eq!((cells(&direct, "db\\things_tables\\data__"), cells(&direct, "db\\things_tables\\data__2")), (12, 4));
        // From the cache: the one exact table has its rows, the prefix sibling stays index-only.
        let cached = view(source.clone(), schema.clone(), Some(cache.clone())).await;
        assert_eq!(cached["packedFiles"]["db\\things_tables\\data__"]["schemaFields"], direct["packedFiles"]["db\\things_tables\\data__"]["schemaFields"]);
        assert_eq!(cells(&cached, "db\\things_tables\\data__2"), 0);

        // Another source pack.
        let other = dir.join("other.pack");
        std::fs::copy(&source, &other).unwrap();
        assert_eq!(view(other.clone(), schema.clone(), Some(cache.clone())).await, view(other, schema.clone(), None).await);
        // A truncated cache.
        let corrupt = dir.join("corrupt.bin");
        let bytes = std::fs::read(&cache).unwrap();
        std::fs::write(&corrupt, &bytes[..bytes.len() - 1]).unwrap();
        assert_eq!(view(source.clone(), schema.clone(), Some(corrupt)).await, direct);
        // A schema with another key layout.
        let text = whmm_core::zstd_codec::decompress(&std::fs::read(&schema).unwrap()).unwrap();
        let mut changed: Value = serde_json::from_slice(&text).unwrap();
        changed["definitions"]["things_tables"][0]["fields"][0]["is_key"] = json!(false);
        let mismatched = dir.join("mismatched.json.zst");
        std::fs::write(&mismatched, whmm_core::zstd_codec::compress(changed.to_string().as_bytes(), 3).unwrap()).unwrap();
        let mismatched = mismatched.to_string_lossy().into_owned();
        assert_eq!(view(source.clone(), mismatched.clone(), Some(cache.clone())).await, view(source.clone(), mismatched, None).await);
        // The source was written again since the cache was built.
        age(&source, 1800);
        assert_eq!(view(source.clone(), schema.clone(), Some(cache)).await, view(source.clone(), schema, None).await);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn table_paths_and_array_index_keys() {
        assert_eq!(
            parse_db_table_path("db\\x_tables\\data__"),
            Some(("db", "x_tables", "data__"))
        );
        assert_eq!(
            parse_db_table_path("unusedtables\\x_tables\\a\\b"),
            Some(("unusedtables", "x_tables", "a\\b"))
        );
        assert_eq!(parse_db_table_path("db\\x_tables"), None);
        assert_eq!(parse_db_table_path("db\\\\a"), None);
        assert_eq!(table_path("t", "s", None), "db\\t\\s");
        assert_eq!(table_path("db", "x.loc", Some("text")), "text\\db\\x.loc");
        assert_eq!(table_path("db", "x.loc", Some("")), "db\\x.loc");
        assert_eq!(
            crate::pack_view::LOC_VERSION_JSON
                .matches("StringU16")
                .count(),
            2
        );
    }
}

#[cfg(test)]
#[path = "packs_save_tests.rs"]
mod save_tests;
