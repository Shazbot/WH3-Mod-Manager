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
use std::collections::{hash_map::RandomState, HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::{
    parse_db_table_gui_partial, parse_loc_table_gui_partial, read_preamble, CellValue, DbError, FieldType,
};
use whmm_core::pack_write::{compare_packed_file_names, normalize_pack_file_path_key, PackSaveError, PackWriteEntry, RewriteOptions, write_pack_gui_as};
use whmm_core::pack::{PackEntry, PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES};
use whmm_core::vanilla_db_cache::reader::{TypedColumn, TypedTable, VanillaDbCache};
use whmm_features::input::cell_text;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::pack_view::{
    parse_version_index, view_version_index, CellsView, Column, PackViewData, PackViewJson, PackedFileEntry,
    PackedFileView, PackedFilesMap, RawText, Rows, TableData, VanillaPackedFileView, ViewSchema, JsTextOwned, LOC_VERSION_JSON,
};
use crate::registry::Command;
use crate::vanilla_cache::{db_reader, loc_reader, registry_key};

// ---------------------------------------------------------------------------------------------------------------
// Paths

const DB_ROOTS: [&str; 2] = ["db", "unusedtables"];

/// `parseDBTablePath` of the viewer: the root folder, table folder and the rest, for the folders the viewer treats as
/// DB tables; loc files have their own rule and no schema table, so they are not described here.
fn parse_db_table_path(name: &str) -> Option<(&str, &str, &str)> {
    for folder in DB_ROOTS {
        let Some(rest) = name.strip_prefix(folder).and_then(|r| r.strip_prefix('\\')) else { continue };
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

type Stamp = (u64, Option<SystemTime>);

fn stamp_of(path: &str) -> Result<Stamp, CommandError> {
    std::fs::metadata(path)
        .map(|m| (m.len(), m.modified().ok()))
        .map_err(|e| CommandError::internal(format!("Cannot read pack {path}: {e}")))
}

fn view_schema(path: &str) -> Result<Arc<ViewSchema>, CommandError> {
    type Cache = Mutex<HashMap<String, (Stamp, Arc<ViewSchema>)>>;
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

const REVERSE_REF_CACHE_CAP: usize = 32 * 1024 * 1024;
const REVERSE_REF_CACHE_ENTRIES: usize = 16;

#[derive(Clone, PartialEq, Eq, Hash)]
struct ReverseRefIndexKey(usize, u64, String);

struct CachedReverseRefIndex {
    index: Arc<HashMap<Vec<u16>, Vec<usize>>>,
    estimated_payload_cost: usize,
}

#[derive(Default)]
struct ReverseRefIndexCache {
    by_column: HashMap<ReverseRefIndexKey, CachedReverseRefIndex>,
    order: VecDeque<ReverseRefIndexKey>,
    cost: usize,
}

impl ReverseRefIndexCache {
    fn get_or_build(&mut self, key: ReverseRefIndexKey, data: &TableData, column_index: usize) -> Arc<HashMap<Vec<u16>, Vec<usize>>> {
        if let Some(index) = self.by_column.get(&key).map(|entry| entry.index.clone()) {
            self.order.retain(|k| k != &key);
            self.order.push_back(key);
            return index;
        }
        let mut index = HashMap::<Vec<u16>, Vec<usize>>::new();
        if let Some(table) = &data.table {
            for (row_index, row) in table.rows.iter().enumerate() {
                let Some(cell) = row.get(column_index) else { continue };
                let resolved = crate::pack_view::resolved_key_value(&cell.value, Some((&data.buf, cell.range.start)));
                let units = match resolved {
                    crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect(),
                    crate::pack_view::Resolved::Units(units) => units.to_vec(),
                };
                index.entry(units).or_default().push(row_index);
            }
        }
        // The cap estimates UTF-16 key and row-index payload; allocator/hash-map overhead is additional.
        let cost = index.iter().map(|(key, rows)| 64usize.saturating_add(key.len().saturating_mul(2)).saturating_add(rows.len().saturating_mul(8))).sum::<usize>();
        let index = Arc::new(index);
        if cost > REVERSE_REF_CACHE_CAP { return index; }
        while self.cost.saturating_add(cost) > REVERSE_REF_CACHE_CAP || self.by_column.len() >= REVERSE_REF_CACHE_ENTRIES {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(removed) = self.by_column.remove(&oldest) {
                self.cost = self.cost.saturating_sub(removed.estimated_payload_cost);
            }
        }
        self.cost = self.cost.saturating_add(cost);
        self.order.push_back(key.clone());
        self.by_column.insert(key, CachedReverseRefIndex { index: index.clone(), estimated_payload_cost: cost });
        index
    }
}

/// One version of an opened pack file.
pub(crate) struct OpenPack {
    pub path: String,
    game: PackGame,
    stamp: Stamp,
    reader: PackReader,
    /// Entry indices in the order `readPack` sorts them (UTF-16 order of the names, stable).
    order: Vec<usize>,
    cache: Mutex<TableCache>,
    reverse_ref_cache: Mutex<ReverseRefIndexCache>,
}

impl OpenPack {
    fn open(path: &str, game: PackGame, stamp: Stamp) -> Result<Self, CommandError> {
        let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| CommandError::internal(format!("Cannot read pack {path}: {}", e.0)))?;
        let mut order: Vec<usize> = (0..reader.index().entries.len()).collect();
        let entries = &reader.index().entries;
        order.sort_by(|a, b| compare_packed_file_names(&entries[*a].name, &entries[*b].name));
        Ok(Self { path: path.to_string(), game, stamp, reader, order, cache: Mutex::new(TableCache::default()), reverse_ref_cache: Mutex::new(ReverseRefIndexCache::default()) })
    }

    fn entries(&self) -> &[PackEntry] {
        &self.reader.index().entries
    }

    fn reader(&self) -> &PackReader { &self.reader }

    /// `(entry index, entry)` in name order.
    fn sorted(&self) -> impl DoubleEndedIterator<Item = (usize, &PackEntry)> {
        self.order.iter().map(|i| (*i, &self.entries()[*i]))
    }

    pub(crate) fn names(&self) -> Vec<String> {
        self.sorted().map(|(_, e)| e.name.clone()).collect()
    }

    fn payload(&self, index: usize) -> Result<Vec<u8>, String> {
        self.reader.read_payload(index, DEFAULT_MAX_LOGICAL_PAYLOAD_BYTES).map_err(|e| e.0)
    }

    /// The parsed table for `key`, from the cache or made by `make`.
    fn table(&self, key: (usize, u64), make: impl FnOnce() -> TableData) -> Arc<TableData> {
        if let Some(hit) = self.cache.lock().ok().and_then(|c| c.tables.get(&key).cloned()) {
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

    fn reverse_rows(&self, key: ReverseRefIndexKey, data: &TableData, column_index: usize) -> Arc<HashMap<Vec<u16>, Vec<usize>>> {
        self.reverse_ref_cache.lock().map(|mut cache| cache.get_or_build(key, data, column_index))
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
}

#[derive(Clone)]
struct StagedFile {
    name: String,
    bytes: Arc<[u8]>,
}

#[derive(Default)]
pub(crate) struct PackRegistry {
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
    save_gate: Mutex<()>,
}

impl PackRegistry {
    fn slot(&self, path: &str) -> Result<Arc<Mutex<Slot>>, CommandError> {
        let key = registry_key(path);
        let mut slots = self.slots.lock().map_err(|_| CommandError::internal("pack registry poisoned"))?;
        Ok(slots.entry(key).or_insert_with(|| Arc::new(Mutex::new(Slot {
            reader: Arc::default(), staging: Staging::default(), operation: Arc::new(Mutex::new(())),
        }))).clone())
    }

    fn find_slot(&self, path: &str) -> Result<Option<Arc<Mutex<Slot>>>, CommandError> {
        self.slots.lock().map(|slots| slots.get(&registry_key(path)).cloned())
            .map_err(|_| CommandError::internal("pack registry poisoned"))
    }

    fn staging(&self, path: &str) -> Result<Staging, CommandError> {
        let Some(slot) = self.find_slot(path)? else { return Ok(Staging::default()) };
        let state = slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?;
        Ok(state.staging.clone())
    }

    /// The open pack for this path, reopened when its file stamp or game changes.
    pub(crate) fn open(&self, path: &str, game: PackGame) -> Result<Arc<OpenPack>, CommandError> {
        self.open_slot(path, game, &self.slot(path)?)
    }

    fn open_slot(&self, path: &str, game: PackGame, slot: &Arc<Mutex<Slot>>) -> Result<Arc<OpenPack>, CommandError> {
        let holder = slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.reader.clone();
        let mut reader = holder.lock().map_err(|_| CommandError::internal("pack reader slot poisoned"))?;
        loop {
            let open = stamp_of(path).and_then(|stamp| {
                if let Some(pack) = reader.as_ref().filter(|pack| pack.stamp == stamp && pack.game == game) {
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
        let Ok(mut slots) = self.slots.lock() else { return };
        let key = registry_key(path);
        if slots.get(&key).is_some_and(|current| Arc::ptr_eq(current, slot))
            && Arc::strong_count(slot) == 2
            && slot.try_lock().is_ok_and(|value| value.staging.upserts.is_empty() && value.staging.deleted.is_empty()
                && value.reader.try_lock().is_ok_and(|reader| reader.is_none()))
        {
            slots.remove(&key);
        }
    }

    /// Detaches the pending edits and reader for this path.
    pub(crate) fn remove(&self, path: &str) -> bool {
        self.slots.lock().map(|mut slots| slots.remove(&registry_key(path)).is_some()).unwrap_or(false)
    }

    /// Detaches the current reader holder, including from earlier opens.
    pub(crate) fn invalidate(&self, path: &str) -> bool {
        let Ok(Some(slot)) = self.find_slot(path) else { return false };
        let Ok(mut value) = slot.lock() else { return false };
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
        self.slots.lock().map(|s| s.values().filter(|slot| slot.lock().is_ok_and(|s| s.reader.lock().is_ok_and(|r| r.is_some()))).count()).unwrap_or(0)
    }
}

fn game_of(id: &str) -> Result<PackGame, CommandError> {
    PackGame::from_id(id).ok_or_else(|| CommandError::invalid_args(format!("Unknown game {id}")))
}

// ---------------------------------------------------------------------------------------------------------------
// Reading table files

fn msg(e: DbError) -> String {
    e.0
}

/// What `readDBPackedFiles` makes of one table file, keeping a partial table's rows.
fn read_db_table(pack: &OpenPack, index: usize, db_name: &str, schema: &ViewSchema) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_db_table_bytes(buf, db_name, schema),
        Err(error) => TableData { buf: Vec::new(), table: None, version: None, guid: None, preamble: None, parse_version: None, error: Some(error) },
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

fn read_loc_table(pack: &OpenPack, index: usize) -> TableData {
    match pack.payload(index) {
        Ok(buf) => read_loc_table_bytes(buf),
        Err(error) => TableData { buf: Vec::new(), table: None, version: None, guid: None, preamble: None, parse_version: None, error: Some(error) },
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
        .zip([FieldType::StringU16, FieldType::StringU16, FieldType::Boolean])
        .map(|(name, ty)| Column { name: (*name).to_string(), ty, is_key: true })
        .collect()
}

fn db_columns(schema: &ViewSchema, db_name: &str, version: usize) -> Arc<[Column]> {
    schema.tables[db_name][version]
        .db
        .fields
        .iter()
        .map(|f| Column { name: f.name.clone(), ty: f.field_type.clone(), is_key: f.is_key })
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
}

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

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackOpenArgs {
    pub path: String,
    /// Game id (`wh3`, ...): the pack format.
    pub game: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackOpenResult {
    pub pack_name: String,
    pub pack_path: String,
    /// Every file name of the pack in `readPack` order.
    pub tables: Vec<String>,
}

/// Opens the pack (or reuses the open one while the file is unchanged) and lists its files.
#[specta::specta]
pub async fn pack_open(ctx: CommandContext, args: PackOpenArgs) -> Result<PackOpenResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            Ok(PackOpenResult { pack_name: base_name(&args.path), pack_path: args.path, tables: pack.names() })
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
    let Ok(a) = std::fs::canonicalize(a) else { return false };
    let Ok(b) = std::fs::canonicalize(b) else { return false };
    registry_key(&a.to_string_lossy()) == registry_key(&b.to_string_lossy())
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
    let (size, modified) = pack_stamp;
    let modified_ns = modified.and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos().to_string());
    let modified_ms = modified_ns.as_deref().and_then(|ns| ns.parse::<u128>().ok()).map(|ns| ns as f64 / 1_000_000.0);
    if meta.game.as_deref() != Some(game.id())
        || !meta.db_pack_path.as_deref().is_some_and(|p| same_path(p, pack_path))
        || meta.db_pack_size != Some(size as f64)
        || (meta.db_pack_mtime_ns.is_some() && meta.db_pack_mtime_ns != modified_ns)
        || (meta.db_pack_mtime_ns.is_none() && meta.db_pack_mtime_ms != modified_ms)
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
            log::warn!("pack view: vanilla DB cache could not serve {name}, parsing the pack: {}", e.message());
            return None;
        }
    };
    let types: Vec<FieldType> = fields.iter().map(|f| f.field_type.clone()).collect();
    let rows = typed_rows(&types, &typed)?;
    let columns: Arc<[Column]> = fields
        .iter()
        .zip(&meta.columns)
        .map(|(f, c)| Column { name: f.name.clone(), ty: f.field_type.clone(), is_key: c.is_key })
        .collect();
    Some((VanillaFill { rows, columns, version: packed_version, guid: meta.guid.clone() }, chosen))
}

fn index_fields(entry: &PackEntry) -> (String, u32, u64, bool, Option<u32>) {
    (entry.name.clone(), entry.file_size, entry.start_pos, entry.is_compressed, entry.file_name_hash)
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
        Some(PackSelector::Table { db_name, db_subname, db_folder }) => {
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

    let mut selected: Vec<Selected> = Vec::new();
    for (index, entry) in pack.sorted() {
        let hit = match (&prefix, exact) {
            (Some(p), _) => entry.name.starts_with(p.as_str()),
            (_, Some(n)) => entry.name == n,
            _ => false,
        };
        if hit {
            selected.push(Selected { index, name: entry.name.clone(), is_loc: false });
        }
    }
    let selected_count = selected.len();
    if get_locs {
        for (index, entry) in pack.sorted() {
            if entry.name.ends_with(".loc") {
                selected.push(Selected { index, name: entry.name.clone(), is_loc: true });
            }
        }
    }
    let loc_names: std::collections::HashSet<&str> =
        selected[selected_count..].iter().map(|s| s.name.as_str()).collect();

    // The vanilla cache serves one exact table, never with locs.
    let vanilla = args.vanilla_db_cache_path.as_deref().filter(|_| !get_locs).and_then(|cache| {
        let wanted = prefix.as_deref()?;
        let hit = selected.iter().find(|s| s.name == wanted)?;
        let (fill, chosen) = vanilla_fill(ctx, cache, &pack.path, pack.game, pack.stamp, &hit.name, schema)?;
        Some((hit.index, fill, chosen))
    });

    let mut packed: Vec<(String, PackedFileEntry)> = Vec::new();
    let mut put = |name: String, entry: PackedFileEntry| match packed.iter_mut().find(|(n, _)| *n == name) {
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
            let (_, db_name, _) = parse_db_table_path(&file.name).expect("served table has a db path");
            let version = &schema.tables[db_name][chosen];
            put(
                name,
                PackedFileEntry::Vanilla(VanillaPackedFileView {
                    name: file.name.clone(),
                    file_size,
                    start_pos,
                    is_compressed,
                    file_name_hash,
                    schema_fields: CellsView { cols: fill.columns, rows: Rows::Typed(fill.rows) },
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
            let Some((_, db_name, _)) = parse_db_table_path(&file.name) else { return Ok(None) };
            let Some(versions) = schema.tables.get(db_name) else { return Ok(None) };
            let Some(view_index) = view_version_index(versions, None) else { return Ok(None) };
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
                    schema_fields: CellsView { cols: db_columns(schema, db_name, view_index), rows: Rows::Empty },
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
                    schema_fields: CellsView { cols: loc_columns(), rows: Rows::Parsed(data.clone()) },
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
                    schema_fields: CellsView { cols: loc_columns(), rows: Rows::Empty },
                    table_schema: RawText(Arc::from(LOC_VERSION_JSON)),
                    parse_error: None,
                    read_only: None,
                }),
            );
            continue;
        }
        // A file with no schema for the viewer: `getPackViewData` gives up on the whole view.
        let Some((_, db_name, _)) = parse_db_table_path(&file.name) else { return Ok(None) };
        let Some(versions) = schema.tables.get(db_name) else { return Ok(None) };
        let data = pack.table((file.index, identity), || read_db_table(pack, file.index, db_name, schema));
        let Some(view_index) = view_version_index(versions, data.version) else { return Ok(None) };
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
                schema_fields: CellsView { cols: columns, rows },
                table_schema: RawText(versions[view_index].json()),
                parse_error: data.error.clone(),
                read_only: read_only.then_some(true),
            }),
        );
    }
    Ok(Some(PackViewData {
        pack_name: base_name(&args.path),
        pack_path: args.path.clone(),
        tables: pack.names(),
        packed_files: PackedFilesMap(packed),
    }))
}

/// The pack as the viewer shows it: the file list, plus the selected table files and (with `getLocs`) every loc file,
/// each with its amended cells and schema. A table that failed part way carries the rows read before that,
/// `parseError` and `readOnly: true`. `null` where `getPackViewData` returns `undefined`.
#[specta::specta]
pub async fn pack_view(ctx: CommandContext, args: PackViewArgs) -> Result<PackViewJson, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            ctx.check_cancelled()?;
            let view = build_view(&ctx, &pack, &args, &schema)?;
            let text = serde_json::to_string(&view).map_err(|e| CommandError::internal(format!("pack view failed to serialise: {e}")))?;
            let raw = RawValue::from_string(text).map_err(|e| CommandError::internal(e.to_string()))?;
            Ok(PackViewJson(raw))
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackFilesListArgs {
    pub path: String,
    pub game: String,
}

/// `getPackFilesList`: the file names in `readPack` order.
#[specta::specta]
pub async fn pack_files_list(ctx: CommandContext, args: PackFilesListArgs) -> Result<Vec<String>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.spawn_cpu(move || Ok(ctx.backend().shared.packs.open(&args.path, game)?.names())).await?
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
        return JsTextOwned(bytes[2..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect());
    }
    JsTextOwned(String::from_utf8_lossy(bytes).encode_utf16().collect())
}

fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() / 3 * 4 + 4);
    whmm_core::db::base64_encode(bytes, &mut out);
    out
}

/// The pack read of `readFileFromPack`: the file, found exactly or case and slash insensitively, and its bytes and/or
/// text. Pending replacements and deletions take precedence over disk. Main handles the viewer kind and images.
#[specta::specta]
pub async fn pack_read_file(ctx: CommandContext, args: PackReadFileArgs) -> Result<PackReadFileResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let target = normalize_pack_file_path_key(&args.file_name);
            let staging = ctx.backend().shared.packs.staging(&args.path)?;
            if let Some(staged) = staging.upserts.iter().find(|f| normalize_pack_file_path_key(&f.name) == target) {
                return Ok(PackReadFileResult {
                    found: true, name: Some(staged.name.clone()), size: Some(staged.bytes.len() as u32),
                    bytes_base64: args.want_bytes.then(|| base64(&staged.bytes)),
                    text: args.want_text.then(|| decode_packed_text(&staged.bytes)),
                });
            }
            if staging.deleted.iter().any(|name| normalize_pack_file_path_key(name) == target) || args.path.starts_with("memory://") {
                return Ok(PackReadFileResult { found: false, name: None, size: None, bytes_base64: None, text: None });
            }
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            let hit = pack
                .sorted()
                .find(|(_, e)| e.name == args.file_name)
                .or_else(|| pack.sorted().find(|(_, e)| normalize_pack_file_path_key(&e.name) == target));
            let Some((index, entry)) = hit else {
                return Ok(PackReadFileResult { found: false, name: None, size: None, bytes_base64: None, text: None });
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
                        RowValue::Units(units) => map.serialize_entry(k, &crate::pack_view::JsText(units))?,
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
            let raw_flag = matches!(cell.value, CellValue::OptionalStringU8(None)).then(|| data.buf[cell.range.start]);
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
pub async fn pack_rows_for_save(ctx: CommandContext, args: PackRowsForSaveArgs) -> Result<PackRowsForSave, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let registry = &ctx.backend().shared.packs;
            let pack = (!args.path.starts_with("memory://")).then(|| registry.open(&args.path, game)).transpose()?;
            let staging = registry.staging(&args.path)?;
            let requested: std::collections::HashSet<&str> = args.tables.iter().map(String::as_str).collect();
            let prefixes: Vec<String> = args.tables.iter().map(|t| format!("db\\{t}\\")).collect();
            let identity = schema.revision;
            enum FileBytes<'a> {
                Disk(usize),
                Staged(&'a [u8]),
            }
            let deleted: std::collections::HashSet<_> = staging.deleted.iter().map(|name| normalize_pack_file_path_key(name)).collect();
            let mut files = Vec::new();
            if let Some(pack) = &pack {
                let mut positions = HashMap::new();
                for (index, entry) in pack.sorted() {
                    if deleted.contains(&normalize_pack_file_path_key(&entry.name)) { continue; }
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
                if let Some(existing) = files.iter_mut().find(|(name, _)| normalize_pack_file_path_key(name) == key) {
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
                    let Some(("db", db_name, _)) = parse_db_table_path(name) else { continue };
                    if !requested.contains(db_name) || !prefixes.iter().any(|p| name.starts_with(p.as_str())) {
                        continue;
                    }
                    let Some(versions) = schema.tables.get(db_name) else { continue };
                    let read = match source {
                        FileBytes::Staged(bytes) => Arc::new(read_db_table_bytes(bytes.to_vec(), db_name, &schema)),
                        FileBytes::Disk(index) => {
                            let pack = pack.as_ref().expect("disk file has a reader");
                            pack.table((index, identity), || read_db_table(pack, index, db_name, &schema))
                        }
                    };
                    let Some(view_index) = view_version_index(versions, read.version) else { continue };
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
            Ok(PackRowsForSave { file_names, rows_by_table: tables })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackPathArgs {
    pub path: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum PackStageOperation {
    UpsertBytes { name: String, bytes_base64: String },
    UpsertText { name: String, text: String },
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
    Delete { name: String },
}

impl<'de> Deserialize<'de> for PackStageOperation {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)] struct Kind { kind: String }
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let kind: Kind = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
        // Parse variants from the original JSON slice. This keeps nested JS strings with lone UTF-16
        // surrogates opaque until their string fields are decoded individually.
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Bytes { name: String, bytes_base64: String }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Text { name: String, text: JsTextOwned }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Db { name: String, schema_fields: Box<RawValue>, table_schema: serde_json::Value, version: Option<i32>, db_preamble: Option<Vec<u8>> }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Loc { name: String, schema_fields: Box<RawValue>, table_schema: Option<serde_json::Value> }
        #[derive(Deserialize)] struct Delete { name: String }
        fn parse<T: for<'a> Deserialize<'a>, E: Error>(raw: &RawValue) -> Result<T, E> {
            serde_json::from_str(raw.get()).map_err(E::custom)
        }
        Ok(match kind.kind.as_str() {
            "upsertBytes" => { let v: Bytes = parse(raw.as_ref())?; Self::UpsertBytes { name: v.name, bytes_base64: v.bytes_base64 } }
            "upsertText" => { let v: Text = parse(raw.as_ref())?; Self::UpsertText { name: v.name, text: String::from_utf16_lossy(&v.text.0) } }
            "upsertDb" => { let v: Db = parse(raw.as_ref())?; Self::UpsertDb { name: v.name, schema_fields: v.schema_fields, table_schema: v.table_schema, version: v.version, db_preamble: v.db_preamble } }
            "upsertLoc" => { let v: Loc = parse(raw.as_ref())?; Self::UpsertLoc { name: v.name, schema_fields: v.schema_fields, table_schema: v.table_schema } }
            "delete" => { let v: Delete = parse(raw.as_ref())?; Self::Delete { name: v.name } }
            _ => return Err(D::Error::custom(format!("Unknown pack stage operation kind {}", kind.kind))),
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
}

fn staged_state(staging: &Staging) -> StagedPackState {
    StagedPackState {
        upserts: staging.upserts.iter().map(|f| StagedPackFile { name: f.name.clone(), size: f.bytes.len() as u32 }).collect(),
        deleted: staging.deleted.clone(),
    }
}

fn stage_upsert(staging: &mut Staging, name: String, bytes: Vec<u8>) {
    let key = normalize_pack_file_path_key(&name);
    let bytes: Arc<[u8]> = bytes.into();
    if let Some(index) = staging.upserts.iter().position(|f| normalize_pack_file_path_key(&f.name) == key) {
        staging.upserts[index] = StagedFile { name, bytes };
    } else {
        staging.upserts.push(StagedFile { name: name.clone(), bytes });
    }
    staging.deleted.retain(|n| normalize_pack_file_path_key(n) != key);
}

fn stage_delete(staging: &mut Staging, name: String) {
    let key = normalize_pack_file_path_key(&name);
    staging.upserts.retain(|f| normalize_pack_file_path_key(&f.name) != key);
    if !staging.deleted.iter().any(|n| normalize_pack_file_path_key(n) == key) {
        staging.deleted.push(name);
    }
}

#[derive(Deserialize)]
struct IncomingSchemaField { fields: Vec<IncomingFieldValue> }

#[derive(Deserialize)]
struct IncomingFieldValue { val: Box<RawValue> }

fn view_field_value(fields: &[IncomingFieldValue], ty: &FieldType) -> Result<CellValue, CommandError> {
    let value = |i: usize| fields.get(i).map(|f| f.val.as_ref());
    let last = || value(fields.len().saturating_sub(1)).ok_or_else(|| CommandError::invalid_args("Invalid schemaFields cell value"));
    let parse_i = |v: &RawValue| serde_json::from_str::<i64>(v.get()).map_err(|_| CommandError::invalid_args("Invalid schemaFields integer"));
    let parse_f = |v: &RawValue| serde_json::from_str::<f64>(v.get()).map_err(|_| CommandError::invalid_args("Invalid schemaFields number"));
    let parse_text = |v: &RawValue| serde_json::from_str::<JsTextOwned>(v.get()).map(|s| String::from_utf16_lossy(&s.0)).map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields string: {e}")));
    Ok(match ty {
        FieldType::Boolean => CellValue::Boolean(u8::try_from(parse_i(last()?)?).map_err(|_| CommandError::invalid_args("Boolean schemaFields value is out of range"))?),
        FieldType::I16 => CellValue::I16(i16::try_from(parse_i(last()?)?).map_err(|_| CommandError::invalid_args("I16 schemaFields value is out of range"))?),
        FieldType::I32 | FieldType::ColourRGB => CellValue::I32(i32::try_from(parse_i(last()?)?).map_err(|_| CommandError::invalid_args("I32 schemaFields value is out of range"))?),
        FieldType::I64 => {
            let v = last()?;
            let n = serde_json::from_str::<String>(v.get()).ok().and_then(|s| s.parse::<i64>().ok()).or_else(|| parse_i(v).ok()).ok_or_else(|| CommandError::invalid_args("Invalid I64 schemaFields value"))?;
            CellValue::I64(n)
        }
        FieldType::F32 => CellValue::F32(parse_f(last()?)? as f32),
        FieldType::F64 => CellValue::F64(parse_f(last()?)?),
        FieldType::StringU8 => CellValue::StringU8(parse_text(last()?)?),
        FieldType::OptionalStringU8 => {
            match value(0).map(parse_i).transpose()?.unwrap_or(0) {
                0 => CellValue::OptionalStringU8(None),
                1 => CellValue::OptionalStringU8(Some(parse_text(last()?)?)),
                _ => return Err(CommandError::invalid_args("Invalid OptionalStringU8 flag")),
            }
        }
        FieldType::StringU16 => {
            let v = last()?;
            let units = if v.get().starts_with('"') { serde_json::from_str::<JsTextOwned>(v.get()).map_err(|e| CommandError::invalid_args(format!("Invalid StringU16 schemaFields value: {e}")))?.0 }
            else {
                #[derive(Deserialize)] struct Units { u16: Vec<u16> }
                serde_json::from_str::<Units>(v.get()).map_err(|_| CommandError::invalid_args("Invalid StringU16 schemaFields value"))?.u16
            };
            CellValue::StringU16(units)
        }
        FieldType::Unknown(name) => return Err(CommandError::invalid_args(format!("Unsupported DB field type {name}"))),
    })
}

fn incoming_fields(fields: &RawValue, width: usize) -> Result<Vec<IncomingSchemaField>, CommandError> {
    let fields: Vec<IncomingSchemaField> = serde_json::from_str(fields.get())
        .map_err(|e| CommandError::invalid_args(format!("Invalid schemaFields: {e}")))?;
    if (!fields.is_empty() && width == 0) || fields.len() % width.max(1) != 0 {
        return Err(CommandError::invalid_args(format!("schemaFields has {} fields for a {width}-column table", fields.len())));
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

    let raw = field.fields.last().map(|value| value.val.get()).unwrap_or_default();
    if let Some(old) = original {
        let original_bytes = || RowCell::Original(old.range.clone());
        match &old.value {
            // JavaScript receives I64 as a Number. A decimal-string edit, in contrast, carries its exact value.
            CellValue::I64(n) if !raw.starts_with('"') && serde_json::from_str::<f64>(raw).ok() == Some(*n as f64) => {
                return Ok(original_bytes());
            }
            CellValue::F32(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::F64(n) if !n.is_finite() && raw == "null" => return Ok(original_bytes()),
            CellValue::OptionalStringU8(None) if payload[old.range.start] > 1 => {
                if field.fields.len() == 1 && serde_json::from_str::<u8>(raw).ok() == Some(payload[old.range.start]) {
                    return Ok(original_bytes());
                }
                return Ok(RowCell::Value(view_field_value(&field.fields, kind)?));
            }
            _ => {}
        }
        let value = view_field_value(&field.fields, kind)?;
        return Ok(if old.value == value { original_bytes() } else { RowCell::Value(value) });
    }
    view_field_value(&field.fields, kind).map(RowCell::Value)
}

fn original_row_indices(
    incoming: &[IncomingSchemaField],
    schema: &whmm_core::db::DbVersion,
    originals: &[Vec<whmm_core::db::Cell>],
) -> Vec<Option<usize>> {
    let width = schema.fields.len().max(1);
    let mut key_columns: Vec<_> = schema.fields.iter().enumerate()
        .filter_map(|(column, field)| field.is_key.then_some(column)).collect();
    if key_columns.is_empty() {
        key_columns.extend(0..schema.fields.len());
    }
    let mut by_key = HashMap::new();
    for (index, row) in originals.iter().enumerate() {
        let key: Vec<_> = key_columns.iter().map(|&column| cell_text(&row[column].value)).collect();
        by_key.entry(key).and_modify(|index| *index = None).or_insert(Some(index));
    }
    let mut used = std::collections::HashSet::new();
    let mut origins: Vec<_> = incoming.chunks(width).map(|row| {
        let key: Vec<_> = key_columns.iter().map(|&column| {
            view_field_value(&row[column].fields, &schema.fields[column].field_type).ok().map(|value| cell_text(&value))
        }).collect::<Option<_>>()?;
        by_key.get(&key).copied().flatten().filter(|index| used.insert(*index))
    }).collect();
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
    pack.sorted().find(|(_, entry)| entry.name == name)
        .or_else(|| pack.sorted().find(|(_, entry)| normalize_pack_file_path_key(&entry.name) == key))
        .map(|(index, _)| index)
}

fn encode_view_table(
    pack: Option<&OpenPack>,
    schema_path: Option<&str>,
    op: PackStageOperation,
) -> Result<(String, Vec<u8>), CommandError> {
    let (name, fields, db) = match op {
        PackStageOperation::UpsertDb { name, schema_fields, table_schema, version, db_preamble } => {
            (name, schema_fields, Some((table_schema, version, db_preamble)))
        }
        PackStageOperation::UpsertLoc { name, schema_fields, .. } => (name, schema_fields, None),
        _ => return Err(CommandError::invalid_args("Expected a DB or LOC table")),
    };
    let invalid = |error: whmm_core::db::DbError| CommandError::invalid_args(error.to_string());
    let payload = pack.and_then(|pack| {
        let index = pack_file_index(pack, &name)?;
        Some(pack.payload(index))
    }).transpose().map_err(CommandError::internal)?;
    let (schema, original, header) = if let Some((provided, version, preamble)) = db {
        let (_, db_name, _) = parse_db_table_path(&name).ok_or_else(|| CommandError::invalid_args("Expected a DB table path"))?;
        let schema = whmm_core::db::DbVersion::from_json(&provided.to_string()).map_err(invalid)?;
        let original = if let Some(payload) = &payload {
            let schema_path = schema_path.ok_or_else(|| CommandError::invalid_args("schemaPath is required to edit a DB table on disk"))?;
            let trusted = view_schema(schema_path)?;
            let versions = trusted.tables.get(db_name).ok_or_else(|| CommandError::invalid_args(format!("No schema for {db_name}")))?;
            let parsed_version = read_preamble(payload).map_err(invalid)?.version;
            let trusted = parse_version_index(versions, parsed_version)
                .map(|index| &versions[index].db)
                .ok_or_else(|| CommandError::invalid_args(format!("Cannot edit {name} with an unsupported table version")))?;
            if schema.version != trusted.version || schema.fields.len() != trusted.fields.len()
                || schema.fields.iter().zip(&trusted.fields).any(|(a, b)| a.name != b.name || a.field_type != b.field_type)
            {
                return Err(CommandError::invalid_args(format!("The edit schema for {name} does not match the original table")));
            }
            Some(parse_db_table_gui_partial(payload, trusted).map_err(invalid)?)
        } else { None };
        (schema, original, Some(whmm_core::db::DbHeader { preamble, version, ..Default::default() }))
    } else {
        if !is_loc_name(&name) { return Err(CommandError::invalid_args("Expected a LOC file path")); }
        let original = payload.as_deref().map(parse_loc_table_gui_partial).transpose().map_err(invalid)?;
        (whmm_core::db::loc_version(), original, None)
    };
    let incoming = incoming_fields(&fields, schema.fields.len())?;
    let width = schema.fields.len().max(1);
    let bytes = if let (Some(original), Some(payload)) = (original, payload) {
        if let Some(error) = original.error {
            return Err(CommandError::invalid_args(format!("Cannot edit an incomplete table {name}: {error}")));
        }
        let table = original.table;
        let origins = original_row_indices(&incoming, &schema, &table.rows);
        let rows: Vec<Vec<whmm_core::db::RowCell>> = incoming.chunks(width).enumerate().map(|(row_index, row)| {
            row.iter().zip(&schema.fields).enumerate().map(|(column, (field, definition))| {
                let old = origins[row_index].and_then(|index| table.rows[index].get(column));
                edit_cell(field, &definition.field_type, old, &payload)
            }).collect::<Result<_, _>>()
        }).collect::<Result<_, _>>()?;
        whmm_core::db::rewrite_rows(&payload, &table, &schema, &rows).map_err(invalid)?
    } else {
        let rows: Vec<Vec<CellValue>> = incoming.chunks(width).map(|row| {
            row.iter().zip(&schema.fields).map(|(field, definition)| view_field_value(&field.fields, &definition.field_type)).collect::<Result<_, _>>()
        }).collect::<Result<_, _>>()?;
        match header {
            Some(header) => whmm_core::db::encode_db_table(&header, &schema, &rows).map_err(invalid)?,
            None => whmm_core::db::encode_loc_table(&rows).map_err(invalid)?,
        }
    };
    Ok((name, bytes))
}

#[specta::specta]
pub async fn pack_stage(ctx: CommandContext, args: PackStageArgs) -> Result<StagedPackState, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    let path = args.path;
    backend.clone().spawn_cpu(move || {
        let slot = backend.shared.packs.slot(&path)?;
        let operation = slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.operation.clone();
        let _operation = operation.lock().map_err(|_| CommandError::internal("pack operation poisoned"))?;
        let pack = (!path.starts_with("memory://")).then(|| backend.shared.packs.open_slot(&path, game, &slot)).transpose()?;
        let initial_stamp = pack.as_ref().map(|pack| pack.stamp);
        if args.rebase_source
            && !matches!(args.operations.as_slice(), [PackStageOperation::UpsertText { .. }])
        {
            return Err(CommandError::invalid_args(
                "Source rebasing requires exactly one text upsert operation",
            ));
        }
        enum Prepared { Upsert(String, Vec<u8>), Text(String, String, Option<String>), Delete(String) }
        let mut prepared = Vec::with_capacity(args.operations.len());
        for op in args.operations {
            match op {
                PackStageOperation::UpsertBytes { name, bytes_base64 } => {
                    let bytes = whmm_core::db::base64_decode(&bytes_base64).map_err(|e| CommandError::invalid_args(e.to_string()))?;
                    prepared.push(Prepared::Upsert(name, bytes));
                }
                PackStageOperation::UpsertText { name, text } => {
                    let original = pack.as_deref().and_then(|pack| original_text(pack, &name));
                    prepared.push(Prepared::Text(name, text, original));
                }
                op @ (PackStageOperation::UpsertDb { .. } | PackStageOperation::UpsertLoc { .. }) => {
                    let (name, bytes) = encode_view_table(pack.as_deref(), args.schema_path.as_deref(), op)?;
                    prepared.push(Prepared::Upsert(name, bytes));
                }
                PackStageOperation::Delete { name } => prepared.push(Prepared::Delete(name)),
            }
        }
        if initial_stamp.is_some_and(|stamp| stamp_of(&path).ok() != Some(stamp)) {
            return Err(writer_error(whmm_core::pack_write::PackSaveError::SourceChanged));
        }
        let mut state = slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?;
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
                        && !original.as_deref().is_some_and(|source| normalize_text(source) == normalize_text(&text))
                    {
                        return Err(CommandError::new(
                            "PACK_REBASE_MISMATCH",
                            "The rebased text does not match the newly written pack contents",
                        ));
                    }
                    let key = normalize_pack_file_path_key(&name);
                    if original.is_some_and(|source| normalize_text(&source) == normalize_text(&text)) {
                        next.upserts.retain(|f| normalize_pack_file_path_key(&f.name) != key);
                        next.deleted.retain(|n| normalize_pack_file_path_key(n) != key);
                    } else {
                        let spelling = next.upserts.iter().find(|f| normalize_pack_file_path_key(&f.name) == key).map(|f| f.name.clone()).unwrap_or(name);
                        stage_upsert(&mut next, spelling, text.into_bytes());
                    }
                }
            }
        }
        if next.source_stamp.is_none() && (!next.upserts.is_empty() || !next.deleted.is_empty()) {
            next.source_stamp = initial_stamp;
        }
        if next.upserts.is_empty() && next.deleted.is_empty() {
            next.source_stamp = None;
        }
        state.staging = next;
        Ok(staged_state(&state.staging))
    }).await?
}

fn normalize_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn original_text(pack: &OpenPack, name: &str) -> Option<String> {
    let bytes = pack.payload(pack_file_index(pack, name)?).ok()?;
    Some(String::from_utf16_lossy(&decode_packed_text(&bytes).0))
}

#[specta::specta]
pub async fn pack_staging(ctx: CommandContext, args: PackPathArgs) -> Result<StagedPackState, CommandError> {
    Ok(staged_state(&ctx.backend().shared.packs.staging(&args.path)?))
}

#[specta::specta]
pub async fn pack_discard(ctx: CommandContext, args: PackPathArgs) -> Result<StagedPackState, CommandError> {
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        if let Some(slot) = backend.shared.packs.find_slot(&args.path)? {
            let operation = slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.operation.clone();
            let _operation = operation.lock().map_err(|_| CommandError::internal("pack operation poisoned"))?;
            slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.staging = Staging::default();
            backend.shared.packs.forget_empty_slot(&args.path, &slot);
        }
        Ok(staged_state(&Staging::default()))
    }).await?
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

fn writer_error(error: whmm_core::pack_write::PackSaveError) -> CommandError {
    match error {
        PackSaveError::TargetExists => CommandError::new("PACK_TARGET_EXISTS", "Pack file already exists at the save destination"),
        PackSaveError::TargetLocked(error) => CommandError::new("PACK_TARGET_LOCKED", format!("Pack save failed: {}", error.0)),
        PackSaveError::SourceChanged => CommandError::new("PACK_SOURCE_CHANGED", "Pack source changed after staging; reload it before saving"),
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

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneFile {
    pub name: String,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneDbFile {
    pub name: String,
    pub version: Option<i32>,
    pub row_count: u32,
    /// Encoded cell bytes in row order, without a table header.
    pub cells_base64: String,
}

impl DbCloneDbFile {
    fn into_payload(self) -> Result<(String, Vec<u8>), CommandError> {
        let invalid = |error: DbError| CommandError::invalid_args(error.to_string());
        let header = whmm_core::db::DbHeader {
            version: self.version,
            ..Default::default()
        };
        let mut bytes = whmm_core::db::encode_db_table_header(&header, self.row_count as usize)
            .map_err(invalid)?;
        bytes.extend(whmm_core::db::base64_decode(&self.cells_base64).map_err(invalid)?);
        Ok((self.name, bytes))
    }
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneOutputBatch {
    pub name: String,
    pub version: Option<i32>,
    pub column_count: u32,
    #[specta(type = u32)]
    pub cell_count: usize,
    #[specta(type = u32)]
    pub cell_bytes: usize,
}

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneGroupOutputArgs {
    pub batches: Vec<DbCloneOutputBatch>,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneOutputGroup {
    #[specta(type = Vec<u32>)]
    pub batch_indexes: Vec<usize>,
    #[specta(type = u32)]
    pub file_size: usize,
    #[specta(type = u32)]
    pub row_count: usize,
}

#[specta::specta]
pub async fn db_clone_group_output(
    ctx: CommandContext,
    args: DbCloneGroupOutputArgs,
) -> Result<Vec<DbCloneOutputGroup>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let mut groups = Vec::<Vec<usize>>::new();
            let mut group_indexes = HashMap::new();
            for (index, batch) in args.batches.iter().enumerate() {
                if batch.cell_bytes == 0 || batch.cell_count == 0 {
                    continue;
                }
                if batch.column_count == 0 {
                    return Err(CommandError::invalid_args(
                        "A DB Clone output batch must have columns",
                    ));
                }
                let group_index = *group_indexes.entry(batch.name.as_str()).or_insert_with(|| {
                    let next = groups.len();
                    groups.push(Vec::new());
                    next
                });
                groups[group_index].push(index);
            }
            groups
                .into_iter()
                .map(|batch_indexes| {
                    let first = &args.batches[batch_indexes[0]];
                    let header = whmm_core::db::DbHeader {
                        version: first.version,
                        ..Default::default()
                    };
                    let header_bytes = whmm_core::db::encode_db_table_header(&header, 0)
                        .map_err(|error| CommandError::invalid_args(error.to_string()))?
                        .len();
                    let invalid_size = || {
                        CommandError::invalid_args(
                            "DB Clone output size exceeds the supported range",
                        )
                    };
                    let (cell_count, file_size) = batch_indexes.iter().try_fold(
                        (0usize, header_bytes),
                        |(count, size), index| {
                            let batch = &args.batches[*index];
                            Ok((
                                count
                                    .checked_add(batch.cell_count)
                                    .ok_or_else(invalid_size)?,
                                size.checked_add(batch.cell_bytes)
                                    .ok_or_else(invalid_size)?,
                            ))
                        },
                    )?;
                    Ok(DbCloneOutputGroup {
                        batch_indexes,
                        file_size,
                        row_count: cell_count / first.column_count as usize,
                    })
                })
                .collect()
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneReverseRefsArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub reverse_ref_column: String,
    pub target_columns: Vec<String>,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneReverseRef {
    pub target_column: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum DbCloneForwardQuery {
    Row { #[specta(type = u32)] row: usize, #[specta(type = u32)] column: usize },
    Key {
        columns: Vec<String>,
        #[specta(type = String)]
        value: JsTextOwned,
        #[serde(default)]
        first_row_only: bool,
    },
}

impl<'de> Deserialize<'de> for DbCloneForwardQuery {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        #[derive(Deserialize)] struct Kind { kind: String }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Row { row: usize, column: usize }
        #[derive(Deserialize)] #[serde(rename_all = "camelCase")] struct Key { columns: Vec<String>, value: JsTextOwned, #[serde(default)] first_row_only: bool }
        let raw = Box::<RawValue>::deserialize(deserializer)?;
        let kind: Kind = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
        Ok(match kind.kind.as_str() {
            "row" => {
                let row: Row = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
                Self::Row { row: row.row, column: row.column }
            }
            "key" => {
                // Parse from the original JSON text so lone UTF-16 surrogates remain valid JS cell values.
                let key: Key = serde_json::from_str(raw.get()).map_err(D::Error::custom)?;
                Self::Key { columns: key.columns, value: key.value, first_row_only: key.first_row_only }
            }
            _ => return Err(D::Error::custom(format!("Unknown DB clone forward query kind {}", kind.kind))),
        })
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRowsArgs {
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    /// Root-table subname, including the empty string that selects the first physical table file.
    pub subname: Option<String>,
    /// Pins a later lookup to the physical file returned by a previous request.
    pub file_name: Option<String>,
    pub query: DbCloneForwardQuery,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardCell {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRow {
    pub cells: Vec<DbCloneForwardCell>,
    #[specta(type = u32)]
    pub match_column_index: usize,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneForwardRows {
    pub pack_path: String,
    pub file_name: String,
    pub rows: Vec<DbCloneForwardRow>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSelection {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceRowsArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub selection: Vec<DbCloneSelection>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceCell {
    pub column_name: String,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub bytes_base64: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneSourceFile {
    pub file_name: String,
    pub version: Option<i32>,
    pub table_schema: String,
    pub rows: Vec<Vec<DbCloneSourceCell>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneColumnValuesArgs {
    /// Ordered selected pack followed by routed vanilla pack paths.
    pub pack_paths: Vec<String>,
    pub game: String,
    pub schema_path: String,
    pub table_name: String,
    pub column_name: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneColumnValues {
    #[specta(type = Vec<String>)]
    pub values: Vec<JsTextOwned>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneAllocateIdsArgs {
    pub table_name: String,
    pub column_name: String,
    pub field_types: Vec<String>,
    #[specta(type = Vec<String>)]
    pub occupied: Vec<JsTextOwned>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneAllocatedId {
    pub value: String,
    pub collision_key: String,
}

fn numeric_id_key(value: &str) -> &str {
    let integer = value.strip_suffix(".000").unwrap_or(value);
    if integer == "-0" {
        "0"
    } else {
        integer
    }
}

fn allocate_db_clone_ids(
    args: DbCloneAllocateIdsArgs,
) -> Result<Vec<DbCloneAllocatedId>, CommandError> {
    let mut occupied: HashSet<_> = args
        .occupied
        .into_iter()
        .filter_map(|value| String::from_utf16(&value.0).ok())
        .map(|value| numeric_id_key(&value).to_owned())
        .collect();
    let random = RandomState::new();
    let mut nonce = 0_u64;
    args.field_types
        .iter()
        .map(|name| {
            let field = FieldType::from_name(name);
            let upper = match field {
                FieldType::I32 | FieldType::F32 => (1_u64 << 31) - 1,
                FieldType::I64 | FieldType::F64 => (1_u64 << 63) - 1,
                FieldType::Boolean => 256,
                FieldType::Unknown(_) => {
                    return Err(CommandError::invalid_args(format!(
                        "Invalid DB Clone {name} value"
                    )));
                }
                _ => (1_u64 << 15) - 1,
            };
            for _ in 0..1000 {
                let candidate = random.hash_one(nonce) % upper;
                nonce += 1;
                // Reserve the GUI-resolved key of the value that will decode from the saved cell.
                let (value, resolved) = match field {
                    FieldType::I64 => (candidate, cell_text(&CellValue::I64(candidate as i64))),
                    FieldType::F32 => {
                        let encoded = candidate as f32;
                        (encoded as u64, cell_text(&CellValue::F32(encoded)))
                    }
                    FieldType::F64 => {
                        let encoded = candidate as f64;
                        (encoded as u64, cell_text(&CellValue::F64(encoded)))
                    }
                    FieldType::ColourRGB => {
                        let decoded = i32::from_le_bytes((candidate as i32).to_be_bytes());
                        (candidate, decoded.to_string())
                    }
                    _ => (candidate, candidate.to_string()),
                };
                let collision_key = numeric_id_key(&resolved).to_owned();
                if occupied.insert(collision_key.clone()) {
                    return Ok(DbCloneAllocatedId {
                        value: value.to_string(),
                        collision_key,
                    });
                }
            }
            Err(CommandError::new(
                "PACK_DB_CLONE_ID_EXHAUSTED",
                format!(
                    "Could not generate unique numeric id for {}.{}",
                    args.table_name, args.column_name
                ),
            ))
        })
        .collect()
}

#[specta::specta]
pub async fn db_clone_allocate_ids(
    ctx: CommandContext,
    args: DbCloneAllocateIdsArgs,
) -> Result<Vec<DbCloneAllocatedId>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || allocate_db_clone_ids(args))
        .await?
}

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneLocalizationKeysArgs {
    pub files: Vec<DbCloneLocalizationFile>,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneLocalizationFile {
    pub table_name: String,
    pub fields: Vec<String>,
    /// Ordered original/replacement pairs per key column, if the column has rewrites.
    #[specta(type = Vec<Option<Vec<[String; 2]>>>)]
    pub key_column_rewrites: Vec<Option<Vec<[JsTextOwned; 2]>>>,
    #[specta(type = Vec<Vec<String>>)]
    pub rows: Vec<Vec<JsTextOwned>>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct DbCloneLocalizationKey {
    #[specta(type = String)]
    pub output: JsTextOwned,
    #[specta(type = String)]
    pub source: JsTextOwned,
}

fn plan_db_clone_localization(
    args: DbCloneLocalizationKeysArgs,
) -> Result<Vec<DbCloneLocalizationKey>, CommandError> {
    let mut output_keys = Vec::new();
    let mut source_keys = HashMap::new();
    for file in args.files {
        let table = file
            .table_name
            .rsplit_once("_tables")
            .map_or(file.table_name.as_str(), |(prefix, _)| prefix);
        let reverse_columns: Vec<_> = file
            .key_column_rewrites
            .iter()
            .map(|column| {
                column.as_ref().map(|rewrites| {
                    let mut originals = HashMap::new();
                    for [original, replacement] in rewrites {
                        originals
                            .entry(replacement.0.as_slice())
                            .or_insert(original.0.as_slice());
                    }
                    originals
                })
            })
            .collect();
        if file
            .rows
            .iter()
            .any(|row| row.len() != reverse_columns.len())
        {
            return Err(CommandError::invalid_args(
                "DB Clone localization rows must match the key columns",
            ));
        }
        for field in file.fields {
            let prefix: Vec<_> = format!("{table}_{field}_").encode_utf16().collect();
            for row in &file.rows {
                let mut output = prefix.clone();
                let mut source = prefix.clone();
                for (value, originals) in row.iter().zip(&reverse_columns) {
                    output.extend_from_slice(&value.0);
                    match originals {
                        None => source.extend_from_slice(&value.0),
                        Some(originals) => {
                            if let Some(original) = originals.get(value.0.as_slice()) {
                                source.extend_from_slice(original);
                            }
                        }
                    }
                }
                source_keys.insert(output.clone(), source);
                output_keys.push(output);
            }
        }
    }
    // Preserve output order and repeats. The last source mapped to a repeated output key wins.
    Ok(output_keys
        .into_iter()
        .map(|output| DbCloneLocalizationKey {
            source: JsTextOwned(source_keys[&output].clone()),
            output: JsTextOwned(output),
        })
        .collect())
}

#[specta::specta]
pub async fn db_clone_localization_keys(
    ctx: CommandContext,
    args: DbCloneLocalizationKeysArgs,
) -> Result<Vec<DbCloneLocalizationKey>, CommandError> {
    ctx.backend()
        .spawn_cpu(move || plan_db_clone_localization(args))
        .await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneLocalizationSources {
    pub game: String,
    pub vanilla_pack_path: String,
    pub vanilla_cache_path: Option<String>,
    pub selected_pack_path: Option<String>,
}

#[derive(Debug, Deserialize, specta::Type)]
pub struct DbCloneLocalizationTextsArgs {
    #[serde(flatten)]
    pub sources: DbCloneLocalizationSources,
    #[specta(type = Vec<String>)]
    pub keys: Vec<JsTextOwned>,
}

#[derive(Debug, Serialize, specta::Type)]
pub struct DbCloneLocalizationTexts {
    /// Null when the vanilla localization source is unavailable.
    #[specta(type = Option<Vec<String>>)]
    pub texts: Option<Vec<JsTextOwned>>,
}

fn fill_db_clone_localization(
    pack: &OpenPack,
    wanted: &mut HashSet<&[u16]>,
    values: &mut HashMap<Vec<u16>, Vec<u16>>,
) {
    let mut visited = HashSet::new();
    // The last file of each name is visible, and the last matching row in file order wins.
    for (index, entry) in pack.sorted().rev() {
        if wanted.is_empty() {
            break;
        }
        if !entry.name.ends_with(".loc") || !visited.insert(entry.name.as_str()) {
            continue;
        }
        let Some(table) = read_loc_table(pack, index).table else {
            continue;
        };
        for row in table.rows.into_iter().rev() {
            let mut cells = row.into_iter();
            let (Some(key), Some(text)) = (cells.next(), cells.next()) else {
                continue;
            };
            if let (CellValue::StringU16(key), CellValue::StringU16(text)) = (key.value, text.value)
            {
                if wanted.remove(key.as_slice()) {
                    values.insert(key, text);
                }
            }
        }
    }
}

fn lookup_db_clone_localization<'a>(
    shared: &crate::backend::Shared,
    game: PackGame,
    sources: &DbCloneLocalizationSources,
    keys: impl Iterator<Item = &'a [u16]> + Clone,
) -> Result<Option<Vec<JsTextOwned>>, CommandError> {
    let cache = sources
        .vanilla_cache_path
        .as_deref()
        .and_then(|path| loc_reader(&shared.caches, path).ok());
    let open_vanilla = || shared.packs.open(&sources.vanilla_pack_path, game).ok();
    let vanilla = if cache.is_none() {
        let Some(pack) = open_vanilla() else {
            return Ok(None);
        };
        Some(pack)
    } else {
        None
    };
    let mut wanted: HashSet<_> = keys.clone().filter(|key| !key.is_empty()).collect();
    let mut values = HashMap::new();
    if let Some(path) = sources.selected_pack_path.as_deref() {
        let pack = shared.packs.open(path, game)?;
        fill_db_clone_localization(&pack, &mut wanted, &mut values);
    }
    let mut fallback = cache.is_none();
    if let Some(cache) = cache {
        wanted.retain(|key| match cache.get_utf16(key) {
            Ok(Some(text)) => {
                values.insert(key.to_vec(), text.encode_utf16().collect());
                false
            }
            Ok(None) => true,
            Err(_) => {
                fallback = true;
                true
            }
        });
    }
    if fallback {
        let Some(pack) = vanilla.or_else(open_vanilla) else {
            return Ok(None);
        };
        fill_db_clone_localization(&pack, &mut wanted, &mut values);
    }
    Ok(Some(
        keys.map(|key| JsTextOwned(values.get(key).cloned().unwrap_or_default()))
            .collect(),
    ))
}

#[specta::specta]
pub async fn db_clone_localization_texts(
    ctx: CommandContext,
    args: DbCloneLocalizationTextsArgs,
) -> Result<DbCloneLocalizationTexts, CommandError> {
    let game = game_of(&args.sources.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let texts = lookup_db_clone_localization(
                &backend.shared,
                game,
                &args.sources,
                args.keys.iter().map(|key| key.0.as_slice()),
            )?;
            Ok(DbCloneLocalizationTexts { texts })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneCellEdit {
    pub field_type: String,
    /// Numeric strings have already undergone the GUI's JavaScript coercion and wrapping.
    #[specta(type = String)]
    pub value: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct DbCloneEncodeCellsArgs {
    pub cells: Vec<DbCloneCellEdit>,
}

fn encode_db_clone_cell(cell: DbCloneCellEdit) -> Result<String, CommandError> {
    let field = FieldType::from_name(&cell.field_type);
    let text = || String::from_utf16_lossy(&cell.value.0);
    let invalid = || CommandError::invalid_args(format!("Invalid DB Clone {} value", cell.field_type));
    let value = match field {
        FieldType::StringU8 => CellValue::StringU8(text()),
        FieldType::StringU16 => CellValue::StringU16(cell.value.0),
        FieldType::OptionalStringU8 => CellValue::OptionalStringU8((!cell.value.0.is_empty()).then(text)),
        FieldType::Boolean => CellValue::Boolean(text().parse().map_err(|_| invalid())?),
        FieldType::I16 => CellValue::I16(text().parse().map_err(|_| invalid())?),
        FieldType::I32 => CellValue::I32(text().parse().map_err(|_| invalid())?),
        FieldType::I64 => CellValue::I64(text().parse().map_err(|_| invalid())?),
        FieldType::F32 => CellValue::F32(text().parse::<f64>().map_err(|_| invalid())? as f32),
        FieldType::F64 => CellValue::F64(text().parse().map_err(|_| invalid())?),
        // Preserve the byte order of the original DB Clone typeToBuffer path.
        FieldType::ColourRGB => {
            let colour: i32 = text().parse().map_err(|_| invalid())?;
            return Ok(base64(&colour.to_be_bytes()));
        }
        FieldType::Unknown(_) => return Err(invalid()),
    };
    let mut bytes = Vec::new();
    whmm_core::db::serialize_cell(&field, &value, &mut bytes)
        .map_err(|error| CommandError::invalid_args(error.to_string()))?;
    Ok(base64(&bytes))
}

#[specta::specta]
pub async fn db_clone_encode_cells(ctx: CommandContext, args: DbCloneEncodeCellsArgs) -> Result<Vec<String>, CommandError> {
    ctx.backend().spawn_cpu(move || args.cells.into_iter().map(encode_db_clone_cell).collect()).await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneEncodeLocalizationArgs {
    #[specta(type = Vec<[String; 2]>)]
    pub rows: Vec<[JsTextOwned; 2]>,
    pub include_cell_offsets: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneEncodedLocalization {
    pub bytes_base64: String,
    /// Byte offsets of the key, text, tooltip, and end of each row.
    #[specta(type = Vec<[u32; 4]>)]
    pub row_cell_offsets: Vec<[usize; 4]>,
}

fn encode_db_clone_localization(
    rows: Vec<[JsTextOwned; 2]>,
    include_cell_offsets: bool,
) -> Result<DbCloneEncodedLocalization, CommandError> {
    let rows: Vec<_> = rows
        .into_iter()
        .map(|[key, text]| {
            vec![
                CellValue::StringU16(key.0),
                CellValue::StringU16(text.0),
                CellValue::Boolean(0),
            ]
        })
        .collect();
    let bytes = whmm_core::db::encode_loc_table(&rows)
        .map_err(|error| CommandError::invalid_args(error.to_string()))?;
    let mut row_cell_offsets = Vec::new();
    if include_cell_offsets {
        let table = whmm_core::db::parse_loc_table_gui(&bytes)
            .map_err(|error| CommandError::internal(error.to_string()))?;
        row_cell_offsets = table
            .rows
            .iter()
            .map(|row| {
                [
                    row[0].range.start,
                    row[1].range.start,
                    row[2].range.start,
                    row[2].range.end,
                ]
            })
            .collect();
    }
    Ok(DbCloneEncodedLocalization {
        bytes_base64: base64(&bytes),
        row_cell_offsets,
    })
}

#[specta::specta]
pub async fn db_clone_encode_localization(
    ctx: CommandContext,
    args: DbCloneEncodeLocalizationArgs,
) -> Result<DbCloneEncodedLocalization, CommandError> {
    ctx.backend()
        .spawn_cpu(move || encode_db_clone_localization(args.rows, args.include_cell_offsets))
        .await?
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneBuildLocalizationArgs {
    pub files: Vec<DbCloneLocalizationFile>,
    pub sources: DbCloneLocalizationSources,
    pub include_preview_rows: bool,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneBuiltLocalization {
    /// Null when the vanilla localization source is unavailable.
    pub encoded: Option<DbCloneEncodedLocalization>,
    #[specta(type = Vec<[String; 2]>)]
    pub preview_rows: Vec<[JsTextOwned; 2]>,
}

#[specta::specta]
pub async fn db_clone_build_localization(
    ctx: CommandContext,
    args: DbCloneBuildLocalizationArgs,
) -> Result<DbCloneBuiltLocalization, CommandError> {
    let game = game_of(&args.sources.game)?;
    let backend = ctx.backend().clone();
    backend
        .clone()
        .spawn_cpu(move || {
            let keys =
                plan_db_clone_localization(DbCloneLocalizationKeysArgs { files: args.files })?;
            let Some(texts) = lookup_db_clone_localization(
                &backend.shared,
                game,
                &args.sources,
                keys.iter().map(|key| key.source.0.as_slice()),
            )?
            else {
                return Ok(DbCloneBuiltLocalization {
                    encoded: None,
                    preview_rows: Vec::new(),
                });
            };
            let rows: Vec<_> = keys
                .into_iter()
                .zip(texts)
                .map(|(key, text)| [key.output, text])
                .collect();
            let preview_rows = if args.include_preview_rows {
                rows.clone()
            } else {
                Vec::new()
            };
            let encoded = encode_db_clone_localization(rows, args.include_preview_rows)?;
            Ok(DbCloneBuiltLocalization {
                encoded: Some(encoded),
                preview_rows,
            })
        })
        .await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRename {
    pub table_name: String,
    pub column_name: String,
    #[specta(type = String)]
    pub original: JsTextOwned,
    #[specta(type = String)]
    pub replacement: JsTextOwned,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRewriteRowsArgs {
    pub table_name: String,
    pub files: Vec<DbCloneRewriteFile>,
    pub renames: Vec<DbCloneRename>,
    pub seen_identities: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRewriteFile {
    pub columns: Vec<String>,
    pub references: Vec<Option<[String; 2]>>,
    pub identity_columns: Vec<String>,
    #[specta(type = Vec<Vec<String>>)]
    pub rows: Vec<Vec<JsTextOwned>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRowChange {
    #[specta(type = u32)]
    pub column_index: usize,
    #[specta(type = String)]
    pub value: JsTextOwned,
    pub propagated: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneRowRewrite {
    #[specta(type = u32)]
    pub row_index: usize,
    pub changes: Vec<DbCloneRowChange>,
    /// A duplicate still carries changes for cross-pass propagation, but contributes no output row.
    pub source_identity: Option<String>,
}

#[specta::specta]
pub async fn db_clone_rewrite_rows(ctx: CommandContext, args: DbCloneRewriteRowsArgs) -> Result<Vec<Vec<DbCloneRowRewrite>>, CommandError> {
    ctx.backend().spawn_cpu(move || {
        let renames: HashMap<_, _> = args.renames.iter().map(|rename| (
            (rename.table_name.as_str(), rename.column_name.as_str(), rename.original.0.as_slice()),
            &rename.replacement,
        )).collect();
        let mut seen: HashSet<_> = args.seen_identities.into_iter().collect();
        args.files.into_iter().map(|file| {
            if file.references.len() != file.columns.len() || file.rows.iter().any(|row| row.len() != file.columns.len()) {
                return Err(CommandError::invalid_args("DB Clone rewrite rows and references must match the column count"));
            }
            let mut keys = file.identity_columns;
            // JavaScript sorts column names by UTF-16 code units.
            keys.sort_by(|left, right| left.encode_utf16().cmp(right.encode_utf16()));
            keys.dedup();
            let mut identity_indexes: Vec<_> = keys.iter()
                .filter_map(|key| file.columns.iter().position(|column| column == key))
                .collect();
            if identity_indexes.is_empty() { identity_indexes.extend(0..file.columns.len()); }

            let mut rewrites = Vec::new();
            for (row_index, row) in file.rows.iter().enumerate() {
                let mut changes = Vec::new();
                for (column_index, (value, reference)) in row.iter().zip(&file.references).enumerate() {
                    let Some([table, column]) = reference else { continue };
                    if let Some(&replacement) = renames.get(&(table.as_str(), column.as_str(), value.0.as_slice())) {
                        changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: true });
                    }
                }
                // Match both rules against the original row. Direct renames override reference changes.
                for (column_index, (value, column)) in row.iter().zip(&file.columns).enumerate() {
                    if let Some(&replacement) = renames.get(&(args.table_name.as_str(), column.as_str(), value.0.as_slice())) {
                        changes.push(DbCloneRowChange { column_index, value: replacement.clone(), propagated: false });
                    }
                }
                if changes.is_empty() { continue; }
                let pairs: Vec<_> = identity_indexes.iter().map(|&index| (&file.columns[index], &row[index])).collect();
                let identity = serde_json::to_string(&pairs).map_err(|error| CommandError::internal(error.to_string()))?;
                let source_identity = seen.insert(identity.clone()).then_some(identity);
                rewrites.push(DbCloneRowRewrite { row_index, changes, source_identity });
            }
            Ok(rewrites)
        }).collect()
    }).await?
}

/// Reads every selected source row in pack and physical-file order, keeping original encoded cell bytes.
#[specta::specta]
pub async fn db_clone_source_rows(ctx: CommandContext, args: DbCloneSourceRowsArgs) -> Result<Vec<DbCloneSourceFile>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let Some(first_path) = args.pack_paths.first() else { return Ok(Vec::new()) };
        // The caller already validates the selected pack; keeping this open strict preserves that error path.
        let first_pack = backend.shared.packs.open(first_path, game)?;
        let schema = view_schema(&args.schema_path)?;
        let Some(versions) = schema.tables.get(&args.table_name) else { return Ok(Vec::new()) };
        let mut result = Vec::new();
        for (pack_position, path) in args.pack_paths.iter().enumerate() {
            let pack = if pack_position == 0 { first_pack.clone() } else {
                let Ok(pack) = backend.shared.packs.open(path, game) else { continue };
                pack
            };
            for (index, entry) in pack.sorted() {
                let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
                if db_name != args.table_name { continue; }
                let data = pack.table((index, schema.revision), || read_db_table(&pack, index, db_name, &schema));
                let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
                let Some(version) = versions.get(version_index) else { continue };
                let selected_by_name: HashMap<&str, HashSet<Vec<u16>>> = args.selection.iter().fold(HashMap::new(), |mut map, selected| {
                    map.entry(selected.column_name.as_str()).or_default().insert(selected.value.0.clone());
                    map
                });
                let rows = parsed.rows.iter().filter_map(|row| {
                    let matches = version.db.fields.iter().enumerate().any(|(column, field)| {
                        let Some(wanted) = selected_by_name.get(field.name.as_str()) else { return false; };
                        row.get(column).is_some_and(|cell| wanted.contains(&resolved_units(&cell.value, &data, cell.range.start)))
                    });
                    if !matches { return None; }
                    Some(version.db.fields.iter().enumerate().filter_map(|(column, field)| {
                        let cell = row.get(column)?;
                        let bytes = data.buf.get(cell.range.clone())?;
                        Some(DbCloneSourceCell {
                            column_name: field.name.clone(),
                            value: JsTextOwned(resolved_units(&cell.value, &data, cell.range.start)),
                            bytes_base64: base64(bytes),
                        })
                    }).collect::<Vec<_>>())
                }).collect::<Vec<_>>();
                if !rows.is_empty() {
                    result.push(DbCloneSourceFile {
                        file_name: entry.name.clone(), version: data.version,
                        table_schema: version.json().to_string(), rows,
                    });
                }
            }
        }
        Ok(result)
    }).await?
}

/// Reads unique GUI-resolved values from one column in pack and row encounter order.
#[specta::specta]
pub async fn db_clone_column_values(ctx: CommandContext, args: DbCloneColumnValuesArgs) -> Result<DbCloneColumnValues, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let Some(first_path) = args.pack_paths.first() else { return Ok(DbCloneColumnValues { values: Vec::new() }) };
        let first_pack = backend.shared.packs.open(first_path, game)?;
        let schema = view_schema(&args.schema_path)?;
        let Some(versions) = schema.tables.get(&args.table_name) else { return Ok(DbCloneColumnValues { values: Vec::new() }) };
        let mut seen = HashSet::<Vec<u16>>::new();
        let mut result = Vec::new();
        for (pack_position, path) in args.pack_paths.iter().enumerate() {
            let pack = if pack_position == 0 { first_pack.clone() } else {
                let Ok(pack) = backend.shared.packs.open(path, game) else { continue };
                pack
            };
            for (index, entry) in pack.sorted() {
                let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
                if db_name != args.table_name { continue; }
                let data = pack.table((index, schema.revision), || read_db_table(&pack, index, db_name, &schema));
                let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
                let Some(version) = versions.get(version_index) else { continue };
                let Some(column) = version.db.fields.iter().rposition(|field| field.name == args.column_name) else { continue };
                for row in &parsed.rows {
                    let Some(cell) = row.get(column) else { continue };
                    let value = resolved_units(&cell.value, &data, cell.range.start);
                    if seen.insert(value.clone()) { result.push(JsTextOwned(value)); }
                }
            }
        }
        Ok(DbCloneColumnValues { values: result })
    }).await?
}

fn resolved_units(value: &CellValue, data: &TableData, cell_start: usize) -> Vec<u16> {
    match crate::pack_view::resolved_key_value(value, Some((&data.buf, cell_start))) {
        crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect(),
        crate::pack_view::Resolved::Units(units) => units.to_vec(),
    }
}

fn db_clone_forward_rows_for_file(
    pack: &OpenPack,
    index: usize,
    entry: &PackEntry,
    table_name: &str,
    schema: &ViewSchema,
    query: &DbCloneForwardQuery,
) -> Option<DbCloneForwardRows> {
    let data = pack.table((index, schema.revision), || read_db_table(pack, index, table_name, schema));
    let parsed = data.table.as_ref()?;
    let version_index = data.parse_version?;
    let version = schema.tables.get(table_name)?.get(version_index)?;

    let selected: Vec<(usize, usize)> = match query {
        DbCloneForwardQuery::Row { row, column } => {
            if *row >= parsed.rows.len() || *column >= version.db.fields.len() { return None; }
            vec![(*row, *column)]
        }
        DbCloneForwardQuery::Key { columns, value, first_row_only } => {
            let wanted = &value.0;
            // Use the bounded per-file reverse index for the common single-column lookup.
            if columns.len() == 1 {
                let column_name = &columns[0];
                let Some(column_index) = version.db.fields.iter().rposition(|field| field.name == *column_name) else { return None };
                let index_rows = pack.reverse_rows(
                    ReverseRefIndexKey(index, schema.revision, column_name.clone()),
                    &data,
                    column_index,
                );
                index_rows.get(wanted).into_iter().flatten().map(|row| (*row, column_index))
                    .take(if *first_row_only { 1 } else { usize::MAX }).collect()
            } else {
                // Match the legacy row-major, then schema-column-major key fallback.
                let column_indexes: Vec<usize> = version.db.fields.iter().enumerate()
                    .filter_map(|(index, field)| columns.contains(&field.name).then_some(index)).collect();
                let mut matches = Vec::new();
                'rows: for (row_index, row) in parsed.rows.iter().enumerate() {
                    for column_index in &column_indexes {
                        let Some(cell) = row.get(*column_index) else { continue };
                        if resolved_units(&cell.value, &data, cell.range.start) == *wanted {
                            matches.push((row_index, *column_index));
                            if *first_row_only { break 'rows; }
                            break;
                        }
                    }
                }
                matches
            }
        }
    };
    if selected.is_empty() { return None; }

    let rows = selected.into_iter().filter_map(|(row_index, match_column_index)| {
        let parsed_row = parsed.rows.get(row_index)?;
        let cells = version.db.fields.iter().enumerate().filter_map(|(column_index, field)| {
            let cell = parsed_row.get(column_index)?;
            let reference = field.is_reference.as_ref().and_then(|reference| {
                (reference.len() >= 2).then(|| vec![format!("{}_tables", reference[0]), reference[1].clone()])
            });
            Some(DbCloneForwardCell {
                column_name: field.name.clone(),
                value: JsTextOwned(resolved_units(&cell.value, &data, cell.range.start)),
                reference,
            })
        }).collect();
        Some(DbCloneForwardRow { cells, match_column_index })
    }).collect::<Vec<_>>();
    (!rows.is_empty()).then(|| DbCloneForwardRows { pack_path: pack.path.clone(), file_name: entry.name.clone(), rows })
}

/// Reads full partial-table rows and forward matches in sorted pack order, reusing pack-view tables and bounded
/// single-column row indexes. A successful key search is confined to the first file containing a match.
#[specta::specta]
pub async fn db_clone_forward_rows(ctx: CommandContext, args: DbCloneForwardRowsArgs) -> Result<Option<DbCloneForwardRows>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let Some(first_path) = args.pack_paths.first() else { return Ok(None) };
        // A missing selected pack is an ordinary miss, matching DBClone's current empty-selection behavior.
        let first_pack = match backend.shared.packs.open(first_path, game) {
            Ok(pack) => pack,
            Err(_) => return Ok(None),
        };
        let schema = view_schema(&args.schema_path)?;
        let Some(versions) = schema.tables.get(&args.table_name) else { return Ok(None) };
        if versions.is_empty() { return Ok(None); }

        let pinned = args.file_name.is_some() || args.subname.is_some();
        for (pack_position, path) in args.pack_paths.iter().enumerate() {
            let pack = if pack_position == 0 {
                first_pack.clone()
            } else {
                if pinned { break; }
                let Ok(pack) = backend.shared.packs.open(path, game) else { continue };
                pack
            };
            let mut first_physical_file = true;
            for (index, entry) in pack.sorted() {
                let Some(("db", db_name, subname)) = parse_db_table_path(&entry.name) else { continue };
                if db_name != args.table_name { continue; }
                if let Some(file_name) = &args.file_name {
                    if entry.name != *file_name { continue; }
                } else if let Some(root_subname) = &args.subname {
                    if !root_subname.is_empty() && subname != root_subname { continue; }
                    if root_subname.is_empty() && !first_physical_file { continue; }
                }
                first_physical_file = false;
                if let Some(result) = db_clone_forward_rows_for_file(&pack, index, entry, db_name, &schema, &args.query) {
                    return Ok(Some(result));
                }
                if pinned { return Ok(None); }
            }
            if pinned { return Ok(None); }
        }
        Ok(None)
    }).await?
}

/// Finds reverse references in ordered packs using the same partial GUI parse and resolved cell values as pack view.
/// Parsed table files and reverse-column row indexes are cached by source stamp and schema revision.
#[specta::specta]
pub async fn db_clone_reverse_refs(ctx: CommandContext, args: DbCloneReverseRefsArgs) -> Result<Vec<DbCloneReverseRef>, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let Some(selected_path) = args.pack_paths.first() else { return Ok(Vec::new()) };
        // The selected pack is authoritative: the UI's existing missing-pack behavior is an empty result.
        let selected = match backend.shared.packs.open(selected_path, game) {
            Ok(pack) => pack,
            Err(_) => return Ok(Vec::new()),
        };
        let schema = view_schema(&args.schema_path)?;
        let mut packs = vec![selected];
        for path in args.pack_paths.iter().skip(1) {
            if let Ok(pack) = backend.shared.packs.open(path, game) { packs.push(pack); }
        }
        let Some(versions) = schema.tables.get(&args.table_name) else { return Ok(Vec::new()) };
        let target_units = &args.value.0;
        let mut result = Vec::new();
        let mut seen = HashSet::<(String, Vec<u16>)>::new();
        for pack in packs {
            for (index, entry) in pack.sorted() {
                let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
                if db_name != args.table_name { continue; }
                let data = pack.table((index, schema.revision), || read_db_table(&pack, index, db_name, &schema));
                let (Some(parsed), Some(version_index)) = (&data.table, data.parse_version) else { continue };
                let Some(version) = versions.get(version_index) else { continue };
                // The GUI's amended schema map keeps the last duplicate field name.
                let field_index = |name: &str| version.db.fields.iter().rposition(|field| field.name == name);
                let Some(reverse_index) = field_index(&args.reverse_ref_column) else { continue };
                let target_indexes: Vec<(String, usize)> = args.target_columns.iter()
                    .filter_map(|name| field_index(name).map(|index| (name.clone(), index)))
                    .collect();
                let reverse_rows = pack.reverse_rows(ReverseRefIndexKey(index, schema.revision, args.reverse_ref_column.clone()), &data, reverse_index);
                for row_index in reverse_rows.get(target_units).into_iter().flatten() {
                    let Some(row) = parsed.rows.get(*row_index) else { continue };
                    if target_indexes.is_empty() {
                        if seen.insert((args.reverse_ref_column.clone(), target_units.clone())) {
                            result.push(DbCloneReverseRef { target_column: args.reverse_ref_column.clone(), value: args.value.clone() });
                        }
                    } else {
                        for (column_name, column_index) in &target_indexes {
                            let Some(cell) = row.get(*column_index) else { continue };
                            let resolved = crate::pack_view::resolved_key_value(&cell.value, Some((&data.buf, cell.range.start)));
                            let units = match resolved {
                                crate::pack_view::Resolved::Text(text) => text.encode_utf16().collect::<Vec<_>>(),
                                crate::pack_view::Resolved::Units(units) => units.to_vec(),
                            };
                            if seen.insert((column_name.clone(), units.clone())) {
                                result.push(DbCloneReverseRef { target_column: column_name.clone(), value: JsTextOwned(units) });
                            }
                        }
                    }
                }
            }
        }
        Ok(result)
    }).await?
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DbCloneWriteArgs {
    pub path: String,
    pub game: String,
    pub append: bool,
    #[serde(default)]
    #[specta(optional)]
    pub db_files: Vec<DbCloneDbFile>,
    pub files: Vec<DbCloneFile>,
}

/// Writes generated clone output without changing staged viewer edits. Append retains the source pack bytes and
/// chooses an unused name for every incoming entry.
#[specta::specta]
pub async fn db_clone_write(ctx: CommandContext, args: DbCloneWriteArgs) -> Result<(), CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let _saving = backend.shared.packs.save_gate.lock().map_err(|_| CommandError::internal("pack save gate poisoned"))?;
        let exists = Path::new(&args.path).try_exists().map_err(|e| CommandError::internal(format!("Cannot inspect clone destination {}: {e}", args.path)))?;
        let existing = if args.append && exists { Some(backend.shared.packs.open(&args.path, game)?) } else { None };
        let mut names: HashSet<_> = existing.iter().flat_map(|pack| pack.entries()).map(|file| file.name.clone()).collect();
        let mut additions = Vec::with_capacity(args.db_files.len() + args.files.len());
        let db_payloads = args.db_files.into_iter().map(DbCloneDbFile::into_payload);
        let raw_payloads = args.files.into_iter().map(|file| {
            let bytes = whmm_core::db::base64_decode(&file.bytes_base64)
                .map_err(|error| CommandError::invalid_args(error.to_string()))?;
            Ok((file.name, bytes))
        });
        for payload in db_payloads.chain(raw_payloads) {
            let (mut name, bytes) = payload?;
            while !names.insert(name.clone()) {
                let at = name.rfind('.').unwrap_or(name.len());
                name.insert(at, '_');
            }
            additions.push(PackWriteEntry::buffer(name, bytes, false));
        }
        additions.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
        let expected = existing.as_ref().map(|pack| pack.stamp);
        write_pack_gui_as(
            &args.path,
            game,
            additions,
            existing.as_deref().map(OpenPack::reader),
            &RewriteOptions::default(),
            !args.append || existing.is_some(),
            || {
                if expected.is_some_and(|stamp| stamp_of(&args.path).ok() != Some(stamp)) {
                    return Err(PackSaveError::SourceChanged);
                }
                Ok(())
            },
        ).map_err(writer_error)?;
        backend.shared.packs.invalidate(&args.path);
        Ok(())
    }).await?
}

#[specta::specta]
pub async fn pack_save(ctx: CommandContext, args: PackSaveArgs) -> Result<PackSaveResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend.clone().spawn_cpu(move || {
        let source_is_memory = args.path.starts_with("memory://");
        let destination = args.destination.as_deref().unwrap_or(&args.path).to_string();
        let explicit_destination = args.destination.is_some();
        let same_source = explicit_destination && !source_is_memory && same_path(&destination, &args.path);
        let save_as = explicit_destination && !same_source;
        if !save_as && source_is_memory {
            return Err(CommandError::invalid_args("Memory packs must use Save As to specify a destination"));
        }
        let _saving = backend.shared.packs.save_gate.lock().map_err(|_| CommandError::internal("pack save gate poisoned"))?;
        let source_slot = backend.shared.packs.slot(&args.path)?;
        let operation = source_slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.operation.clone();
        let _operation = operation.lock().map_err(|_| CommandError::internal("pack operation poisoned"))?;
        let staging = source_slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?.staging.clone();
        let no_edits = staging.upserts.is_empty() && staging.deleted.is_empty();
        if explicit_destination && !args.overwrite && Path::new(&destination).symlink_metadata().is_ok() {
            return Err(writer_error(whmm_core::pack_write::PackSaveError::TargetExists));
        }
        if same_source && no_edits {
            stamp_of(&args.path)?;
            return Ok(PackSaveResult { saved_path: destination, replaced_original: false });
        }
        if no_edits && !save_as {
            return Err(CommandError::invalid_args("No unsaved files found for this pack"));
        }
        if staging.source_stamp.is_some_and(|stamp| stamp_of(&args.path).ok() != Some(stamp)) {
            return Err(writer_error(whmm_core::pack_write::PackSaveError::SourceChanged));
        }
        let reader = if source_is_memory { None } else { Some(backend.shared.packs.open_slot(&args.path, game, &source_slot)?) };
        if let Some(reader) = &reader {
            let current = stamp_of(&args.path).map_err(|_| CommandError::new("PACK_SOURCE_CHANGED", "Pack source changed after staging; reload it before saving"))?;
            if current != reader.stamp || staging.source_stamp.is_some_and(|stamp| stamp != current) {
                return Err(CommandError::new("PACK_SOURCE_CHANGED", "Pack source changed after staging; reload it before saving"));
            }
        }
        if save_as && staging.upserts.is_empty() && staging.deleted.is_empty() {
            let source = reader.as_ref().ok_or_else(|| CommandError::invalid_args("Cannot copy a memory pack with no staged files"))?;
            let expected = source.stamp;
            let source_path = args.path.clone();
            whmm_core::pack_write::copy_pack_atomic(&args.path, &destination, args.overwrite, move || {
                if stamp_of(&source_path).ok() != Some(expected) { return Err(whmm_core::pack_write::PackSaveError::SourceChanged); }
                Ok(())
            }).map_err(writer_error)?;
        } else {
            let mut additions: Vec<_> = staging.upserts.iter().map(|f| whmm_core::pack_write::PackWriteEntry::buffer(f.name.clone(), f.bytes.to_vec(), false)).collect();
            additions.sort_by(|a, b| compare_packed_file_names(&a.name, &b.name));
            let options = whmm_core::pack_write::RewriteOptions { replace_duplicates: true, removed_file_names: staging.deleted.clone(), ..Default::default() };
            let expected = reader.as_ref().map(|source| source.stamp);
            let source_path = args.path.clone();
            whmm_core::pack_write::write_pack_gui_as(&destination, game, additions, reader.as_ref().map(|r| r.reader()), &options, args.overwrite || !save_as, move || {
                if expected.is_some_and(|expected| stamp_of(&source_path).ok() != Some(expected)) { return Err(whmm_core::pack_write::PackSaveError::SourceChanged); }
                Ok(())
            }).map_err(writer_error)?;
        }
        let mut slot = source_slot.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?;
        slot.staging = Staging::default();
        if !save_as {
            slot.reader = Arc::default();
        }
        drop(slot);
        if save_as { backend.shared.packs.invalidate(&destination); }
        Ok(PackSaveResult { saved_path: destination, replaced_original: !save_as })
    }).await?
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PackClosed {
    /// Whether the pack was open.
    pub closed: bool,
}

/// Drops the open pack: its file handle, parsed tables and staging.
#[specta::specta]
pub async fn pack_close(ctx: CommandContext, args: PackPathArgs) -> Result<PackClosed, CommandError> {
    Ok(PackClosed { closed: ctx.backend().shared.packs.remove(&args.path) })
}

/// Drops the parsed tables and reopens the file on the next command (the staging area is kept). For the caller that
/// wrote the pack itself and wants the next read to see it even if size and time did not change.
#[specta::specta]
pub async fn pack_invalidate(ctx: CommandContext, args: PackPathArgs) -> Result<PackClosed, CommandError> {
    Ok(PackClosed { closed: ctx.backend().shared.packs.invalidate(&args.path) })
}

pub fn commands() -> Vec<Command> {
    collect_commands![pack_open, pack_view, pack_files_list, pack_read_file, pack_rows_for_save, pack_stage, pack_staging, pack_discard, pack_save, pack_close, pack_invalidate, db_clone_forward_rows, db_clone_source_rows, db_clone_column_values, db_clone_allocate_ids, db_clone_localization_keys, db_clone_localization_texts, db_clone_build_localization, db_clone_reverse_refs, db_clone_encode_cells, db_clone_encode_localization, db_clone_rewrite_rows, db_clone_group_output, db_clone_write]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Backend, NullSink};
    use serde_json::{json, Value};

    struct Entry {
        name: &'static str,
        payload: Vec<u8>,
    }

    fn build_pack(entries: &[Entry]) -> Vec<u8> {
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
    fn things(rows: &[(&str, i32, f32, Option<&str>)], cut: usize) -> Vec<u8> {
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

    fn loc_file(rows: &[(&str, &str)]) -> Vec<u8> {
        let units = |s: &str| -> Vec<u8> { s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect() };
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

    fn schema_file(dir: &std::path::Path) -> String {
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
        std::fs::write(&path, whmm_core::zstd_codec::compress(json!({ "definitions": definitions }).to_string().as_bytes(), 3).unwrap()).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-packs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_pack(dir: &std::path::Path, entries: &[Entry]) -> String {
        let path = dir.join("m.pack");
        std::fs::write(&path, build_pack(entries)).unwrap();
        path.to_string_lossy().into_owned()
    }

    fn sample_entries(cut: usize) -> Vec<Entry> {
        vec![
            Entry { name: "db\\things_tables\\data__", payload: things(&[("a", 1, 1.5, Some("x")), ("b", -2, 0.25, None), ("c", 3, 2.0, Some(""))], cut) },
            Entry { name: "db\\things_tables\\data__2", payload: things(&[("z", 9, 1.0, None)], 0) },
            Entry { name: "text\\db\\mod.loc", payload: loc_file(&[("k1", "one"), ("k2", "two \u{1f600}")]) },
            Entry { name: "script\\a.lua", payload: b"print(1)".to_vec() },
        ]
    }

    async fn call(b: &Backend, name: &str, args: Value) -> Result<Value, crate::CommandError> {
        b.call(name, &args.to_string(), None).await.map(|t| serde_json::from_str(&t).unwrap())
    }

    #[tokio::test]
    async fn db_clone_reverse_refs_preserves_pack_order_deduplicates_and_reopens_stale_sources() {
        let dir = temp_dir("db-clone-reverse-refs");
        let schema = schema_file(&dir);
        let selected_path = dir.join("selected.pack");
        let vanilla_path = dir.join("vanilla.pack");
        let corrupt_path = dir.join("corrupt-secondary.pack");
        let selected_entries = [
            Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_first", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
            Entry { name: "db\\things_tables\\data__2", payload: things(&[("mod_second_file", 1, 0.0, None)], 0) },
        ];
        let vanilla_entries = [
            Entry { name: "db\\things_tables\\data__", payload: things(&[("duplicate", 1, 0.0, None), ("vanilla_last", 1, 0.0, None)], 0) },
        ];
        let corrupt_entries = [Entry { name: "db\\things_tables\\data__", payload: b"not a db table".to_vec() }];
        std::fs::write(&selected_path, build_pack(&selected_entries)).unwrap();
        std::fs::write(&vanilla_path, build_pack(&vanilla_entries)).unwrap();
        std::fs::write(&corrupt_path, build_pack(&corrupt_entries)).unwrap();
        let selected_path = selected_path.to_string_lossy().into_owned();
        let vanilla_path = vanilla_path.to_string_lossy().into_owned();
        let corrupt_path = corrupt_path.to_string_lossy().into_owned();
        let missing_path = dir.join("missing.pack").to_string_lossy().into_owned();
        let b = backend();

        let args = json!({
            "packPaths": [selected_path, missing_path, corrupt_path, vanilla_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
        });
        let result = call(&b, "db_clone_reverse_refs", args.clone()).await.unwrap();
        assert_eq!(result, json!([
            {"targetColumn": "key", "value": "mod_first"},
            {"targetColumn": "key", "value": "duplicate"},
            {"targetColumn": "key", "value": "mod_second_file"},
            {"targetColumn": "key", "value": "vanilla_last"}
        ]));

        let fallback = call(&b, "db_clone_reverse_refs", json!({
            "packPaths": [selected_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
            "reverseRefColumn": "n", "targetColumns": [], "value": "1"
        })).await.unwrap();
        assert_eq!(fallback, json!([{"targetColumn": "n", "value": "1"}]));

        let missing_selected = call(&b, "db_clone_reverse_refs", json!({
            "packPaths": [missing_path, vanilla_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
            "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
        })).await.unwrap();
        assert_eq!(missing_selected, json!([]));

        // Reopening after a source-size change replaces the parsed-table and reverse-row caches.
        let replacement = [Entry { name: "db\\things_tables\\data__", payload: things(&[("fresh_after_reopen", 1, 0.0, None)], 0) }];
        std::fs::write(&selected_path, build_pack(&replacement)).unwrap();
        let reopened = call(&b, "db_clone_reverse_refs", json!({
            "packPaths": [selected_path], "game": "wh3", "schemaPath": schema, "tableName": "things_tables",
            "reverseRefColumn": "n", "targetColumns": ["key"], "value": "1"
        })).await.unwrap();
        assert_eq!(reopened, json!([{"targetColumn": "key", "value": "fresh_after_reopen"}]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn db_clone_source_rows_keeps_pack_file_order_exact_bytes_and_column_value_order() {
        let dir = temp_dir("db-clone-source-rows");
        let schema = schema_file(&dir);
        let selected_path = dir.join("selected.pack");
        let vanilla_path = dir.join("vanilla.pack");
        std::fs::write(&selected_path, build_pack(&[
            Entry { name: "db\\things_tables\\data__2", payload: things(&[("mod_second_file", 1, 0.0, None)], 0) },
            Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_first", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
            Entry { name: "db\\unicode_tables\\data__", payload: {
                let mut bytes = vec![0xfc, 0xfd, 0xfe, 0xff];
                bytes.extend_from_slice(&0i32.to_le_bytes());
                bytes.push(1);
                bytes.extend_from_slice(&1u32.to_le_bytes());
                bytes.extend_from_slice(&1u16.to_le_bytes());
                bytes.extend_from_slice(&0xd800u16.to_le_bytes());
                bytes
            } },
        ])).unwrap();
        std::fs::write(&vanilla_path, build_pack(&[
            Entry { name: "db\\things_tables\\data__", payload: things(&[("duplicate", 1, 0.0, None), ("vanilla_last", 1, 0.0, None)], 0) },
        ])).unwrap();
        let selected_path = selected_path.to_string_lossy().into_owned();
        let vanilla_path = vanilla_path.to_string_lossy().into_owned();
        let b = backend();

        let rows = call(&b, "db_clone_source_rows", json!({
            "packPaths": [selected_path, vanilla_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "selection": [
                {"columnName": "key", "value": "duplicate"}, {"columnName": "n", "value": "1"}
            ]
        })).await.unwrap();
        assert_eq!(rows.as_array().unwrap().iter().map(|file| file["fileName"].as_str().unwrap()).collect::<Vec<_>>(), vec![
            "db\\things_tables\\data__", "db\\things_tables\\data__2", "db\\things_tables\\data__"
        ]);
        assert_eq!(rows[0]["rows"].as_array().unwrap().len(), 2, "a row matching multiple selected values is returned once");
        let key_bytes = whmm_core::db::base64_decode(rows[0]["rows"][0][0]["bytesBase64"].as_str().unwrap()).unwrap();
        assert_eq!(key_bytes, [9, 0, b'm', b'o', b'd', b'_', b'f', b'i', b'r', b's', b't']);
        assert!(rows[0]["tableSchema"].as_str().unwrap().contains("\"name\":\"key\""));

        let values = call(&b, "db_clone_column_values", json!({
            "packPaths": [selected_path, vanilla_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "columnName": "key"
        })).await.unwrap();
        assert_eq!(values, json!({"values": ["mod_first", "duplicate", "mod_second_file", "vanilla_last"]}));

        // Use JSON text so the lone surrogate survives the JS-compatible UTF-16 decoder.
        let unicode_args = format!(r#"{{"packPaths":[{:?}],"game":"wh3","schemaPath":{:?},"tableName":"unicode_tables","selection":[{{"columnName":"text","value":"\ud800"}}]}}"#, selected_path, schema);
        let unicode_rows = b.call("db_clone_source_rows", &unicode_args, None).await.unwrap();
        assert!(unicode_rows.contains(r#""value":"\ud800""#));
        assert!(unicode_rows.contains(r#""bytesBase64":"AQAA2A==""#));
        let unicode_values = b.call("db_clone_column_values", &format!(r#"{{"packPaths":[{:?}],"game":"wh3","schemaPath":{:?},"tableName":"unicode_tables","columnName":"text"}}"#, selected_path, schema), None).await.unwrap();
        assert!(unicode_values.contains(r#""values":["\ud800"]"#));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn db_clone_forward_rows_pins_root_and_returns_all_matches_from_first_winning_file() {
        let dir = temp_dir("db-clone-forward-rows");
        let schema = schema_file(&dir);
        let selected_path = dir.join("selected.pack");
        let vanilla_path = dir.join("vanilla.pack");
        let selected_entries = [
            Entry { name: "db\\things_tables\\data__", payload: things(&[("mod_é", 1, 0.0, None), ("duplicate", 1, 0.0, None)], 0) },
            Entry { name: "db\\things_tables\\data__2", payload: things(&[("later_file", 1, 0.0, None)], 0) },
        ];
        let vanilla_entries = [
            Entry { name: "db\\things_tables\\data__", payload: things(&[("vanilla_match", 1, 0.0, None)], 0) },
        ];
        std::fs::write(&selected_path, build_pack(&selected_entries)).unwrap();
        std::fs::write(&vanilla_path, build_pack(&vanilla_entries)).unwrap();
        let selected_path = selected_path.to_string_lossy().into_owned();
        let vanilla_path = vanilla_path.to_string_lossy().into_owned();
        let b = backend();

        let explicit_root = call(&b, "db_clone_forward_rows", json!({
            "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "subname": "data__2",
            "query": {"kind": "row", "row": 0, "column": 0}
        })).await.unwrap();
        assert_eq!(explicit_root["fileName"], "db\\things_tables\\data__2");
        assert_eq!(explicit_root["rows"][0]["cells"][0]["value"], "later_file");

        let first_root = call(&b, "db_clone_forward_rows", json!({
            "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "subname": "",
            "query": {"kind": "key", "columns": ["key"], "value": "mod_é", "firstRowOnly": true}
        })).await.unwrap();
        assert_eq!(first_root["fileName"], "db\\things_tables\\data__");
        assert_eq!(first_root["rows"][0]["cells"][0]["value"], "mod_é");

        let forward_matches = call(&b, "db_clone_forward_rows", json!({
            "packPaths": [selected_path, vanilla_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables",
            "query": {"kind": "key", "columns": ["n"], "value": "1"}
        })).await.unwrap();
        assert_eq!(forward_matches["fileName"], "db\\things_tables\\data__");
        assert_eq!(forward_matches["rows"].as_array().unwrap().len(), 2);
        assert_eq!(forward_matches["rows"][0]["cells"][0]["value"], "mod_é");
        assert_eq!(forward_matches["rows"][1]["cells"][0]["value"], "duplicate");
        assert_eq!(forward_matches["rows"][0]["cells"][1]["reference"], json!(["other_tables", "key"]));

        let missing = call(&b, "db_clone_forward_rows", json!({
            "packPaths": [selected_path], "game": "wh3", "schemaPath": schema,
            "tableName": "things_tables", "fileName": "db\\things_tables\\missing",
            "query": {"kind": "row", "row": 0, "column": 0}
        })).await.unwrap();
        assert_eq!(missing, Value::Null);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn db_clone_reverse_row_index_preserves_utf16_and_gui_i64_resolution() {
        let data = TableData {
            buf: Vec::new(),
            table: Some(whmm_core::db::ParsedTable {
                preamble: whmm_core::db::Preamble { guid: None, version: None, bytes_len: 0, row_count: 2 },
                rows: vec![
                    vec![whmm_core::db::Cell { field_index: 0, range: 0..0, value: CellValue::StringU16(vec![0xd800]) }],
                    vec![whmm_core::db::Cell { field_index: 0, range: 0..0, value: CellValue::I64(9_007_199_254_740_993) }],
                ],
                trailing: 0..0,
            }),
            version: None,
            guid: None,
            preamble: None,
            parse_version: Some(0),
            error: None,
        };
        let mut cache = ReverseRefIndexCache::default();
        let index = cache.get_or_build(ReverseRefIndexKey(0, 1, "ref".into()), &data, 0);
        assert_eq!(index.get(&vec![0xd800]), Some(&vec![0]));
        assert_eq!(index.get(&"9007199254740992".encode_utf16().collect::<Vec<_>>()), Some(&vec![1]));
        assert_eq!(serde_json::to_string(&JsTextOwned(vec![0xd800])).unwrap(), "\"\\ud800\"");
    }

    fn backend() -> Backend {
        Backend::new("t", Arc::new(NullSink))
    }

    #[tokio::test]
    async fn view_selectors_and_shape() {
        let dir = temp_dir("view");
        let schema = schema_file(&dir);
        let pack = write_pack(&dir, &sample_entries(0));
        let b = backend();
        let opened = call(&b, "pack_open", json!({"path": pack, "game": "wh3"})).await.unwrap();
        assert_eq!(opened["packName"], "m.pack");
        assert_eq!(opened["tables"].as_array().unwrap().len(), 4);

        // no selector, no locs: the file list only
        let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema})).await.unwrap();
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
        assert_eq!(files.keys().collect::<Vec<_>>(), ["db\\things_tables\\data__", "db\\things_tables\\data__2"]);
        let first = &view["packedFiles"]["db\\things_tables\\data__"];
        assert_eq!(first["version"], 0);
        assert_eq!(first["dbPreamble"], json!([0xfc, 0xfd, 0xfe, 0xff, 0, 0, 0, 0, 1]));
        let cells = first["schemaFields"].as_array().unwrap();
        assert_eq!(cells.len(), 12);
        assert_eq!(cells[0], json!({"name": "key", "resolvedKeyValue": "a", "type": "StringU8", "fields": [{"type": "Int16", "val": 1}, {"type": "String", "val": "a"}], "isKey": true}));
        assert_eq!(cells[2]["resolvedKeyValue"], "1.500");
        assert_eq!(cells[3]["fields"], json!([{"type": "Int8", "val": 1}, {"type": "Int16", "val": 1}, {"type": "String", "val": "x"}]));
        assert_eq!(cells[7]["fields"], json!([{"type": "Int8", "val": 0}]));
        // present but empty: resolves through the length cell
        assert_eq!(cells[11]["resolvedKeyValue"], "0");
        // the schema as JSON: array-index keys of enum_values first, is_reference suffixed
        assert_eq!(first["tableSchema"]["fields"][1]["is_reference"], json!(["other_tables", "key"]));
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

        // locs
        let view = call(&b, "pack_view", json!({"path": pack, "game": "wh3", "schemaPath": schema, "getLocs": true})).await.unwrap();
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
        assert!(view["packedFiles"]["db\\things_tables\\data__2"].get("readOnly").is_none());
    }

    #[tokio::test]
    async fn the_registry_reopens_a_changed_file_and_keeps_an_unchanged_one() {
        let dir = temp_dir("stale");
        let schema = schema_file(&dir);
        let path = write_pack(&dir, &sample_entries(0));
        let b = backend();
        let args = json!({"path": path, "game": "wh3", "schemaPath": schema, "selector": {"kind": "file", "fileName": "db\\things_tables\\data__"}});
        call(&b, "pack_view", args.clone()).await.unwrap();
        let first = b.shared.packs.open(&path, PackGame::from_id("wh3").unwrap()).unwrap();
        assert_eq!(first.cached_tables(), 1);
        call(&b, "pack_view", args.clone()).await.unwrap();
        let again = b.shared.packs.open(&path, PackGame::from_id("wh3").unwrap()).unwrap();
        assert!(Arc::ptr_eq(&first, &again), "an unchanged file keeps its open pack and parsed tables");

        // the file changes (a longer table): the next command sees the new rows
        let mut entries = sample_entries(0);
        entries[0].payload = things(&[("a", 1, 1.5, None), ("b", 2, 2.5, None), ("c", 3, 3.5, None), ("d", 4, 4.5, None)], 0);
        std::fs::write(&path, build_pack(&entries)).unwrap();
        let view = call(&b, "pack_view", args.clone()).await.unwrap();
        assert_eq!(view["packedFiles"]["db\\things_tables\\data__"]["schemaFields"].as_array().unwrap().len(), 16);
        let reopened = b.shared.packs.open(&path, PackGame::from_id("wh3").unwrap()).unwrap();
        assert!(!Arc::ptr_eq(&first, &reopened));
        assert_eq!(reopened.cached_tables(), 1, "the old parsed tables are gone");

        // invalidate and close
        assert_eq!(call(&b, "pack_invalidate", json!({"path": path})).await.unwrap()["closed"], true);
        let view = call(&b, "pack_view", args).await.unwrap();
        assert_eq!(view["packedFiles"].as_object().unwrap().len(), 1);
        assert_eq!(b.shared.packs.len(), 1);
        assert_eq!(call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"], true);
        assert_eq!(call(&b, "pack_close", json!({"path": path})).await.unwrap()["closed"], false);
        assert_eq!(b.shared.packs.len(), 0);
        // a missing file is an error and leaves nothing open
        std::fs::remove_file(&path).unwrap();
        assert!(call(&b, "pack_open", json!({"path": path, "game": "wh3"})).await.is_err());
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
            assert!(if invalidate { registry.invalidate(&path) } else { registry.remove(&path) });
            *in_flight = Some(old.clone());
            drop(in_flight);

            let current = registry.open(&path, game).unwrap();
            assert!(!Arc::ptr_eq(&old, &current));
            assert_eq!(registry.staging(&path).unwrap().deleted.len(), usize::from(invalidate));
        }
    }

    #[tokio::test]
    async fn files_list_read_file_and_rows_for_save() {
        let dir = temp_dir("rows");
        let schema = schema_file(&dir);
        let pack = write_pack(&dir, &sample_entries(2));
        let b = backend();
        let list = call(&b, "pack_files_list", json!({"path": pack, "game": "wh3"})).await.unwrap();
        assert_eq!(list[3], "text\\db\\mod.loc");

        let file = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "SCRIPT/A.lua", "wantBytes": true, "wantText": true})).await.unwrap();
        assert_eq!(file["found"], true);
        assert_eq!(file["name"], "script\\a.lua");
        assert_eq!(file["text"], "print(1)");
        assert_eq!(file["bytesBase64"], "cHJpbnQoMSk=");
        let missing = call(&b, "pack_read_file", json!({"path": pack, "game": "wh3", "fileName": "nope"})).await.unwrap();
        assert_eq!(missing["found"], false);

        let rows = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": true})).await.unwrap();
        assert_eq!(rows["fileNames"].as_array().unwrap().len(), 4);
        // data__ is partial (two complete rows), data__2 has one
        let things = rows["rowsByTable"]["things_tables"].as_array().unwrap();
        assert_eq!(things.len(), 3);
        assert_eq!(things[0], json!({"key": "a", "n": "1", "f": "1.500", "opt": "x"}));
        assert_eq!(things[1]["opt"], "");
        let loc = rows["rowsByTable"]["__loc__"].as_array().unwrap();
        assert_eq!(loc[0], json!({"key": "k1", "text": "one", "tooltip": "0"}));
        let no_locs = call(&b, "pack_rows_for_save", json!({"path": pack, "game": "wh3", "schemaPath": schema, "tables": ["things_tables"], "includeLocs": false})).await.unwrap();
        assert!(no_locs["rowsByTable"].get("__loc__").is_none());
    }

    #[test]
    fn table_paths_and_array_index_keys() {
        assert_eq!(parse_db_table_path("db\\x_tables\\data__"), Some(("db", "x_tables", "data__")));
        assert_eq!(parse_db_table_path("unusedtables\\x_tables\\a\\b"), Some(("unusedtables", "x_tables", "a\\b")));
        assert_eq!(parse_db_table_path("db\\x_tables"), None);
        assert_eq!(parse_db_table_path("db\\\\a"), None);
        assert_eq!(table_path("t", "s", None), "db\\t\\s");
        assert_eq!(table_path("db", "x.loc", Some("text")), "text\\db\\x.loc");
        assert_eq!(table_path("db", "x.loc", Some("")), "db\\x.loc");
        assert_eq!(crate::pack_view::LOC_VERSION_JSON.matches("StringU16").count(), 2);
    }
}
