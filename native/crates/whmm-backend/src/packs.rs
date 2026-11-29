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
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use whmm_core::db::{
    parse_db_table_gui_partial, parse_loc_table_gui_partial, read_preamble, CellValue, DbError, FieldType,
};
use whmm_core::pack_write::{compare_packed_file_names, normalize_pack_file_path_key};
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
use crate::vanilla_cache::{db_reader, registry_key};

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

/// One version of an opened pack file.
pub(crate) struct OpenPack {
    pub path: String,
    game: PackGame,
    stamp: Stamp,
    reader: PackReader,
    /// Entry indices in the order `readPack` sorts them (UTF-16 order of the names, stable).
    order: Vec<usize>,
    cache: Mutex<TableCache>,
}

impl OpenPack {
    fn open(path: &str, game: PackGame, stamp: Stamp) -> Result<Self, CommandError> {
        let reader = PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES)
            .map_err(|e| CommandError::internal(format!("Cannot read pack {path}: {}", e.0)))?;
        let mut order: Vec<usize> = (0..reader.index().entries.len()).collect();
        let entries = &reader.index().entries;
        order.sort_by(|a, b| compare_packed_file_names(&entries[*a].name, &entries[*b].name));
        Ok(Self { path: path.to_string(), game, stamp, reader, order, cache: Mutex::new(TableCache::default()) })
    }

    fn entries(&self) -> &[PackEntry] {
        &self.reader.index().entries
    }

    /// `(entry index, entry)` in name order.
    fn sorted(&self) -> impl Iterator<Item = (usize, &PackEntry)> {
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

    /// Number of table files parsed and kept (tests and diagnostics).
    #[cfg(test)]
    pub(crate) fn cached_tables(&self) -> usize {
        self.cache.lock().map(|c| c.tables.len()).unwrap_or(0)
    }
}

pub(crate) struct Slot {
    /// `None` after `pack_invalidate`: the next command reopens the file.
    pack: Option<Arc<OpenPack>>,
}

#[derive(Default)]
pub(crate) struct PackRegistry {
    slots: Mutex<HashMap<String, Arc<Mutex<Slot>>>>,
}

impl PackRegistry {
    /// The open pack for `path`, reopened when the file changed since it was opened.
    pub(crate) fn open(&self, path: &str, game: PackGame) -> Result<Arc<OpenPack>, CommandError> {
        let key = registry_key(path);
        let slot_arc = {
            let mut slots = self.slots.lock().map_err(|_| CommandError::internal("pack registry poisoned"))?;
            slots.entry(key.clone()).or_insert_with(|| Arc::new(Mutex::new(Slot { pack: None }))).clone()
        };
        let mut slot = slot_arc.lock().map_err(|_| CommandError::internal("pack slot poisoned"))?;
        loop {
            let stamp = match stamp_of(path) {
                Ok(stamp) => stamp,
                Err(error) => {
                    slot.pack = None;
                    drop(slot);
                    self.forget_empty_slot(&key, &slot_arc);
                    return Err(error);
                }
            };
            if let Some(pack) = slot.pack.as_ref().filter(|p| p.stamp == stamp && p.game == game) {
                return Ok(pack.clone());
            }
            let pack = match OpenPack::open(path, game, stamp) {
                Ok(pack) => Arc::new(pack),
                Err(error) => {
                    drop(slot);
                    self.forget_empty_slot(&key, &slot_arc);
                    return Err(error);
                }
            };
            // Avoid publishing a reader for a file changed while its index was being opened.
            if stamp_of(path).ok().as_ref() != Some(&stamp) {
                continue;
            }
            slot.pack = Some(pack.clone());
            return Ok(pack);
        }
    }

    fn forget_empty_slot(&self, key: &str, slot: &Arc<Mutex<Slot>>) {
        let Ok(mut slots) = self.slots.lock() else { return };
        let Some(current) = slots.get(key) else { return };
        if Arc::ptr_eq(current, slot) && current.lock().is_ok_and(|slot| slot.pack.is_none()) {
            slots.remove(key);
        }
    }

    /// Drops the open pack and detaches its slot. `true` when it was open.
    pub(crate) fn remove(&self, path: &str) -> bool {
        self.slots.lock().map(|mut slots| slots.remove(&registry_key(path)).is_some()).unwrap_or(false)
    }

    /// Drops the parsed tables and detaches the slot so the next command opens a fresh reader.
    pub(crate) fn invalidate(&self, path: &str) -> bool {
        self.remove(path)
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut slots) = self.slots.lock() {
            slots.clear();
        }
    }

    /// Open packs (tests).
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.slots.lock().map(|s| s.values().filter(|slot| slot.lock().is_ok_and(|s| s.pack.is_some())).count()).unwrap_or(0)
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
    let mut data = TableData {
        buf: Vec::new(),
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    match pack.payload(index) {
        Ok(buf) => data.buf = buf,
        Err(e) => {
            data.error = Some(e);
            return data;
        }
    }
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
    let mut data = TableData {
        buf: Vec::new(),
        table: None,
        version: None,
        guid: None,
        preamble: None,
        parse_version: None,
        error: None,
    };
    match pack.payload(index) {
        Ok(buf) => data.buf = buf,
        Err(e) => {
            data.error = Some(e);
            return data;
        }
    }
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
/// text. The caller (main) keeps the staged/deleted overlay, the viewer kind and image handling.
#[specta::specta]
pub async fn pack_read_file(ctx: CommandContext, args: PackReadFileArgs) -> Result<PackReadFileResult, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            let target = normalize_pack_file_path_key(&args.file_name);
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

/// `getPackRowsForSave` for a pack on disk (no staged files): the resolved rows of the named tables (and locs), and
/// the file names. A partly readable table gives the rows read before it failed, like the chunking of the TypeScript.
#[specta::specta]
pub async fn pack_rows_for_save(ctx: CommandContext, args: PackRowsForSaveArgs) -> Result<PackRowsForSave, CommandError> {
    let game = game_of(&args.game)?;
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            let schema = view_schema(&args.schema_path)?;
            let pack = ctx.backend().shared.packs.open(&args.path, game)?;
            let requested: std::collections::HashSet<&str> = args.tables.iter().map(String::as_str).collect();
            let prefixes: Vec<String> = args.tables.iter().map(|t| format!("db\\{t}\\")).collect();
            let identity = schema.revision;
            // `filesByName`: keyed by lower case name, first position, last value (no staging here, so values are the entries).
            let mut by_name: Vec<(String, usize)> = Vec::new();
            for (index, entry) in pack.sorted() {
                let key = entry.name.to_lowercase();
                match by_name.iter_mut().find(|(k, _)| *k == key) {
                    Some(slot) => slot.1 = index,
                    None => by_name.push((key, index)),
                }
            }
            let mut tables: RowsByTable = RowsByTable::default();
            let mut file_names = Vec::with_capacity(by_name.len());
            for (_, index) in &by_name {
                let entry = &pack.entries()[*index];
                file_names.push(entry.name.clone());
                let (table_name, columns, data): (String, Arc<[Column]>, Arc<TableData>);
                if is_loc_name(&entry.name) {
                    if !args.include_locs || !entry.name.ends_with(".loc") {
                        continue;
                    }
                    table_name = LOC_TABLE.to_string();
                    columns = loc_columns();
                    data = pack.table((*index, 0), || read_loc_table(&pack, *index));
                } else {
                    // `parseLiveDBTablePath`, and the file was read because it sits under a requested table's folder.
                    let Some(("db", db_name, _)) = parse_db_table_path(&entry.name) else { continue };
                    if !requested.contains(db_name) || !prefixes.iter().any(|p| entry.name.starts_with(p.as_str())) {
                        continue;
                    }
                    let Some(versions) = schema.tables.get(db_name) else { continue };
                    let read = pack.table((*index, identity), || read_db_table(&pack, *index, db_name, &schema));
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
    collect_commands![pack_open, pack_view, pack_files_list, pack_read_file, pack_rows_for_save, pack_close, pack_invalidate]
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
            let key = registry_key(&path);
            let old_pack = Arc::new(OpenPack::open(&path, game, stamp_of(&path).unwrap()).unwrap());
            let old_slot = Arc::new(Mutex::new(Slot { pack: Some(old_pack) }));
            registry.slots.lock().unwrap().insert(key.clone(), old_slot.clone());
            // An in-flight open has cloned this slot before the close/invalidate removes it.
            let in_flight_slot = old_slot.clone();
            assert!(if invalidate { registry.invalidate(&path) } else { registry.remove(&path) });

            // Simulate that old open completing after the slot was detached.
            let late_pack = Arc::new(OpenPack::open(&path, game, stamp_of(&path).unwrap()).unwrap());
            in_flight_slot.lock().unwrap().pack = Some(late_pack.clone());
            let current = registry.open(&path, game).unwrap();
            assert!(!Arc::ptr_eq(&late_pack, &current));
            assert!(!Arc::ptr_eq(&old_slot, registry.slots.lock().unwrap().get(&key).unwrap()));
            assert!(Arc::ptr_eq(&late_pack, in_flight_slot.lock().unwrap().pack.as_ref().unwrap()));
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
