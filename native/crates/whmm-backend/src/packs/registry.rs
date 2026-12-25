//! The registry of open packs and their staging areas, with the open, close and invalidate commands.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

#[cfg(any(test, feature = "test-harness"))]
use serde::Deserialize;
use serde::Serialize;
use whmm_core::pack::{PackEntry, PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::pack_write::compare_packed_file_names;

use crate::backend::CommandContext;
use crate::error::CommandError;
use crate::pack_view::{TableData, ViewSchema};
use crate::vanilla_cache::registry_key;
#[cfg(any(test, feature = "test-harness"))]
use super::{base_name, game_of};
use super::{parse_db_table_path, PackPathArgs};
use super::staging::report_staging;

// ---------------------------------------------------------------------------------------------------------------
// File identity and schema

/// One version of a pack file: which file it is, its size and its modification time. Deliberately no ctime: launch
/// staging hard-links packs, which changes it and would refuse valid saves.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Stamp {
    pub(super) dev: u64,
    pub(super) ino: u64,
    pub(super) size: u64,
    pub(super) mtime_ns: i128,
}

impl Stamp {
    pub(super) fn modified(&self) -> Option<SystemTime> {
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
    pub(super) game: PackGame,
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

    pub(super) fn payload(&self, index: usize) -> Result<Vec<u8>, String> {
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
    pub(super) reader: ReaderSlot,
    pub(super) staging: Staging,
    /// Serialises stage, discard, and save for this path.
    pub(super) operation: Arc<Mutex<()>>,
}

#[derive(Default, Clone)]
pub(super) struct Staging {
    pub(super) upserts: Vec<StagedFile>,
    pub(super) deleted: Vec<String>,
    pub(super) source_stamp: Option<Stamp>,
    pub(super) source_replaced: bool,
}

#[derive(Clone)]
pub(super) struct StagedFile {
    pub(super) name: String,
    pub(super) bytes: Arc<[u8]>,
    /// Changes with every new content, so a page knows whether what it holds is still the staged file.
    pub(super) revision: u32,
}

pub(super) static NEXT_REVISION: AtomicU32 = AtomicU32::new(1);

#[derive(Default)]
pub(crate) struct PackRegistry {
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    pub(crate) save_gate: Mutex<()>,
}

impl PackRegistry {
    pub(super) fn slot(&self, path: &str) -> Result<Arc<Mutex<Slot>>, CommandError> {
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

    pub(super) fn find_slot(&self, path: &str) -> Result<Option<Arc<Mutex<Slot>>>, CommandError> {
        self.slots
            .lock()
            .map(|slots| slots.get(&registry_key(path)).cloned())
            .map_err(|_| CommandError::internal("pack registry poisoned"))
    }

    pub(super) fn staging(&self, path: &str) -> Result<Staging, CommandError> {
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

    pub(super) fn open_slot(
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

    pub(super) fn forget_empty_slot(&self, path: &str, slot: &Arc<Mutex<Slot>>) {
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

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackClosed {
    /// Whether the pack was open.
    pub closed: bool,
}

/// Drops the open pack: its file handle, parsed tables and staging.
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
pub async fn pack_invalidate(
    ctx: CommandContext,
    args: PackPathArgs,
) -> Result<PackClosed, CommandError> {
    Ok(PackClosed {
        closed: ctx.backend().shared.packs.invalidate(&args.path),
    })
}
