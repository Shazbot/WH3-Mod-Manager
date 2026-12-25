//! Lazy reader for the vanilla DB cache (`WDBC`). Port of `src/vanillaDbCache/read.ts` and the decode half of
//! `format.ts`: same acceptance rules (`open` fails with `Miss` exactly where `openVanillaDbCache` returns
//! `undefined`), same block checksums (a bad block is `ReadError::Integrity`, text identical to
//! `VanillaDbCacheIntegrityError`), same lazy per-block reads and the same byte-capped LRU of decoded blocks.
//!
//! Known, deliberate differences from TypeScript (none reachable from the builders): metadata numbers that are
//! not non-negative integers are a miss (TypeScript would keep going with fractional offsets), and a column that
//! claims more than `MAX_COLUMN_ROWS` rows is an error instead of an allocation attempt.
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use flate2::bufread::GzDecoder;
use serde_json::Value;

use super::decode::{
    decode_dictionary_column, decode_i64_values, decode_numeric_column, front_coded_entries,
};
use super::{checksum_bytes, normalize_path_key, FRONT_CODED_CHECKPOINT_INTERVAL};

pub const DEFAULT_DECODED_CACHE_BYTES: usize = 16 * 1024 * 1024;
pub const HEADER_BYTES: usize = 12;
pub const FORMAT_VERSION: u32 = 4;

// ---------------------------------------------------------------------------------------------------------------
// Sources

/// Positional reads; thread safe so one open reader can serve concurrent commands.
pub trait ByteSource: Send + Sync {
    fn size(&self) -> u64;
    /// Exactly `len` bytes at `offset`, or `UnexpectedEof` when the range leaves the file.
    fn read_at(&self, offset: u64, len: usize) -> io::Result<Vec<u8>>;
}

pub struct MemorySource(pub Vec<u8>);

impl ByteSource for MemorySource {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }
    fn read_at(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        let start = usize::try_from(offset).ok();
        let range = start.and_then(|s| s.checked_add(len).map(|e| s..e));
        match range.and_then(|r| self.0.get(r)) {
            Some(slice) => Ok(slice.to_vec()),
            None => Err(io::ErrorKind::UnexpectedEof.into()),
        }
    }
}

/// A kept-open file. std opens it with `FILE_SHARE_READ | WRITE | DELETE` on Windows, so a publisher can still
/// rename another file over the path while this handle is open.
pub struct FileSource {
    file: File,
    size: u64,
}

impl FileSource {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let size = file.metadata()?.len();
        Ok(Self { file, size })
    }
}

impl ByteSource for FileSource {
    fn size(&self) -> u64 {
        self.size
    }
    fn read_at(&self, offset: u64, len: usize) -> io::Result<Vec<u8>> {
        if offset.checked_add(len as u64).is_none_or(|end| end > self.size) {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let mut buffer = vec![0u8; len];
        read_exact_at(&self.file, &mut buffer, offset)?;
        Ok(buffer)
    }
}

#[cfg(unix)]
fn read_exact_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_exact_at(file: &File, buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    let mut filled = 0;
    while filled < buffer.len() {
        let read = std::os::windows::fs::FileExt::seek_read(file, &mut buffer[filled..], offset)?;
        if read == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        filled += read;
        offset += read as u64;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Errors

/// Why a file is not a usable cache (TypeScript returns `undefined`). Never an integrity failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenFailure {
    /// Foreign, old, truncated, stale or unparseable.
    Miss(String),
    /// The file could not be opened at all (`createFileSource` throws in TypeScript).
    Io(String),
}

impl OpenFailure {
    pub fn miss(reason: impl Into<String>) -> Self {
        OpenFailure::Miss(reason.into())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadError {
    /// `vanilla DB cache block failed its checksum: <block>` (`VanillaDbCacheIntegrityError`).
    Integrity(String),
    /// Anything else TypeScript would throw while reading (row count drift, non-finite numbers, decode errors).
    Invalid(String),
}

impl ReadError {
    pub fn message(&self) -> String {
        match self {
            ReadError::Integrity(block) => format!("vanilla DB cache block failed its checksum: {block}"),
            ReadError::Invalid(message) => message.clone(),
        }
    }
}

impl std::fmt::Display for ReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message())
    }
}

impl std::error::Error for ReadError {}

fn invalid(message: impl Into<String>) -> ReadError {
    ReadError::Invalid(message.into())
}

// ---------------------------------------------------------------------------------------------------------------
// Metadata

#[derive(Debug, Clone, PartialEq)]
pub struct ColumnMeta {
    pub name: String,
    /// Empty when the metadata's field type index pointed nowhere (TypeScript: `undefined`).
    pub field_type: String,
    pub is_key: bool,
    pub offset: u64,
    pub length: u64,
    pub checksum: f64,
    pub probe_checksum: Option<f64>,
    pub present_offset: Option<u64>,
    pub present_length: Option<u64>,
    pub present_checksum: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TableMeta {
    pub packed_file_path: String,
    pub db_name: String,
    pub row_count: u32,
    pub schema_version: f64,
    pub packed_file_version: Option<f64>,
    pub guid: Option<String>,
    pub columns: Vec<ColumnMeta>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PoolMeta {
    pub offset: u64,
    pub length: u64,
    pub count: u32,
    pub checkpoints_offset: u64,
    pub checkpoints_length: u64,
    pub checksum: f64,
    pub checkpoints_checksum: f64,
    pub chunk_checksums: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DbCacheMeta {
    pub game: Option<String>,
    pub payload_bytes: u64,
    pub db_pack_path: Option<String>,
    pub db_pack_size: Option<f64>,
    pub db_pack_mtime_ms: Option<f64>,
    pub db_pack_mtime_ns: Option<String>,
    pub db_pack_ctime_ns: Option<String>,
    pub db_pack_dev: Option<String>,
    pub db_pack_ino: Option<String>,
    pub source_format: Option<String>,
    pub decoder_revision: Option<String>,
    pub schema_hash: Option<String>,
    pub pool: PoolMeta,
    pub tables: Vec<TableMeta>,
}

/// `VanillaDbCacheIdentity`.
#[derive(Debug, Clone, PartialEq)]
pub struct DbCacheIdentity {
    pub game: String,
    pub db_pack_path: String,
    pub db_pack_size: f64,
    pub db_pack_mtime_ms: f64,
    pub db_pack_mtime_ns: Option<String>,
    pub db_pack_ctime_ns: Option<String>,
    pub db_pack_dev: Option<String>,
    pub db_pack_ino: Option<String>,
    pub schema_hash: String,
    pub source_format: Option<String>,
    pub decoder_revision: Option<String>,
}

/// `isVanillaDbCacheCurrent`.
pub fn is_current(meta: &DbCacheMeta, identity: &DbCacheIdentity) -> bool {
    meta.game.as_deref() == Some(identity.game.as_str())
        && meta.db_pack_path.as_deref() == Some(identity.db_pack_path.as_str())
        && meta.db_pack_size == Some(identity.db_pack_size)
        && meta.db_pack_mtime_ms == Some(identity.db_pack_mtime_ms)
        && meta.db_pack_mtime_ns == identity.db_pack_mtime_ns
        && meta.db_pack_ctime_ns == identity.db_pack_ctime_ns
        && meta.db_pack_dev == identity.db_pack_dev
        && meta.db_pack_ino == identity.db_pack_ino
        && meta.schema_hash.as_deref() == Some(identity.schema_hash.as_str())
        && meta.source_format == identity.source_format
        && meta.decoder_revision == identity.decoder_revision
}

fn as_uint(value: &Value) -> Option<u64> {
    let number = value.as_f64()?;
    (number >= 0.0 && number.fract() == 0.0 && number < 9.0e15).then_some(number as u64)
}

/// `Number.isInteger`.
fn as_integer(value: &Value) -> Option<f64> {
    let number = value.as_f64()?;
    (number.is_finite() && number.fract() == 0.0).then_some(number)
}

fn opt_string(value: Option<&Value>) -> Option<String> {
    value.and_then(Value::as_str).map(str::to_string)
}

/// `decodeVanillaDbCacheMeta` (None where it returns `undefined`).
pub fn decode_meta(json: &str) -> Option<DbCacheMeta> {
    let compact: Value = serde_json::from_str(json).ok()?;
    let object = compact.as_object()?;
    let tables = object.get("tables").filter(|v| truthy(v))?.as_array()?;
    let pool = object.get("pool").filter(|v| truthy(v))?.as_array()?;
    let field_types = object.get("fieldTypes").filter(|v| truthy(v))?.as_array()?;

    let pool_length = as_uint(pool.first()?)?;
    let pool_count = as_uint(pool.get(1)?)?;
    let checkpoints_length = as_uint(pool.get(2)?)?;
    let pool_checksum = as_integer(pool.get(3)?)?;
    let checkpoints_checksum = as_integer(pool.get(4)?)?;
    let chunk_checksums: Vec<f64> = pool
        .get(5)?
        .as_array()?
        .iter()
        .map(|v| v.as_f64().unwrap_or(f64::NAN))
        .collect();

    let mut cursor = 0u64;
    let pool_offset = cursor;
    cursor += pool_length;
    let checkpoints_offset = cursor;
    cursor += checkpoints_length;

    let mut decoded_tables = Vec::with_capacity(tables.len());
    for table in tables {
        let table = table.as_array()?;
        let packed_file_path = table.first()?.as_str()?.to_string();
        let row_count = as_uint(table.get(1)?)?;
        let schema_version = table.get(2)?.as_f64()?;
        let packed_file_version = table.get(3).and_then(|v| (!v.is_null()).then(|| v.as_f64())).flatten();
        let guid = table.get(4).and_then(Value::as_str).map(str::to_string);
        let mut columns = Vec::new();
        for column in table.get(5)?.as_array()? {
            let column = column.as_array()?;
            let name = column.first()?.as_str()?.to_string();
            let field_type_index = column.get(1)?.as_f64()?;
            let length = as_uint(column.get(2)?)?;
            let checksum = as_integer(column.get(3)?)?;
            let flags = column.get(4)?.as_f64()? as i64;
            let field_type = if field_type_index >= 0.0 && field_type_index.fract() == 0.0 {
                field_types.get(field_type_index as usize).and_then(Value::as_str).unwrap_or("").to_string()
            } else {
                String::new()
            };
            let offset = cursor;
            cursor += length;
            let mut decoded = ColumnMeta {
                name,
                field_type,
                is_key: flags & 1 != 0,
                offset,
                length,
                checksum,
                probe_checksum: None,
                present_offset: None,
                present_length: None,
                present_checksum: None,
            };
            if flags & 2 != 0 {
                decoded.present_offset = Some(cursor);
                let present_length = match column.get(5) {
                    Some(v) if !v.is_null() => as_uint(v)?,
                    _ => 0,
                };
                decoded.present_length = Some(present_length);
                decoded.present_checksum = Some(as_integer(column.get(6)?)?);
                cursor += present_length;
            }
            if let Some(probe) = column.get(7).filter(|v| !v.is_null()) {
                decoded.probe_checksum = Some(as_integer(probe)?);
            }
            columns.push(decoded);
        }
        let parts: Vec<&str> = packed_file_path.split('\\').collect();
        let db_name = if parts.len() >= 2 { parts[parts.len() - 2].to_string() } else { packed_file_path.clone() };
        decoded_tables.push(TableMeta {
            packed_file_path,
            db_name,
            row_count: u32::try_from(row_count).ok()?,
            schema_version,
            packed_file_version,
            guid,
            columns,
        });
    }

    let payload_bytes = object.get("payloadBytes").and_then(Value::as_f64)?;
    if cursor as f64 != payload_bytes {
        return None;
    }

    Some(DbCacheMeta {
        game: opt_string(object.get("game")),
        payload_bytes: cursor,
        db_pack_path: opt_string(object.get("dbPackPath")),
        db_pack_size: object.get("dbPackSize").and_then(Value::as_f64),
        db_pack_mtime_ms: object.get("dbPackMtimeMs").and_then(Value::as_f64),
        db_pack_mtime_ns: opt_string(object.get("dbPackMtimeNs")),
        db_pack_ctime_ns: opt_string(object.get("dbPackCtimeNs")),
        db_pack_dev: opt_string(object.get("dbPackDev")),
        db_pack_ino: opt_string(object.get("dbPackIno")),
        source_format: opt_string(object.get("sourceFormat")),
        decoder_revision: opt_string(object.get("decoderRevision")),
        schema_hash: opt_string(object.get("schemaHash")),
        pool: PoolMeta {
            offset: pool_offset,
            length: pool_length,
            count: u32::try_from(pool_count).ok()?,
            checkpoints_offset,
            checkpoints_length,
            checksum: pool_checksum,
            checkpoints_checksum,
            chunk_checksums,
        },
        tables: decoded_tables,
    })
}

/// JS truthiness of a JSON value (only used for the `!compact?.tables` style guards).
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Decoded-block cache

#[derive(Clone)]
enum Cached {
    Strings(Arc<Vec<String>>),
    Numbers(Arc<Vec<f64>>),
    Ids(Arc<Vec<u32>>),
    I64(Arc<Vec<i64>>),
}

struct SizedCache {
    max_bytes: usize,
    total_bytes: usize,
    tick: u64,
    entries: HashMap<String, (Cached, usize, u64)>,
}

impl SizedCache {
    fn new(max_bytes: usize) -> Self {
        Self { max_bytes, total_bytes: 0, tick: 0, entries: HashMap::new() }
    }

    fn get(&mut self, key: &str) -> Option<Cached> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|entry| {
            entry.2 = tick;
            entry.0.clone()
        })
    }

    fn set(&mut self, key: String, value: Cached, bytes: usize) {
        if let Some(existing) = self.entries.remove(&key) {
            self.total_bytes -= existing.1;
        }
        // One large value must not escape the byte cap just because it is the only entry.
        if bytes > self.max_bytes {
            return;
        }
        self.tick += 1;
        self.entries.insert(key, (value, bytes, self.tick));
        self.total_bytes += bytes;
        while self.total_bytes > self.max_bytes && self.entries.len() > 1 {
            let oldest = self.entries.iter().min_by_key(|(_, entry)| entry.2).map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { break };
            if let Some(entry) = self.entries.remove(&oldest) {
                self.total_bytes -= entry.1;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbCacheStats {
    pub bytes_read: u64,
    pub decoded_bytes: u64,
}

// ---------------------------------------------------------------------------------------------------------------
// Reader

/// Typed column data of one table, in schema order (`getTypedTableRows` before it builds row objects).
pub enum TypedColumn {
    I64(Vec<String>),
    Strings(Vec<String>),
    /// `true` where the string is present (presence byte 1).
    OptionalStrings(Vec<String>, Vec<bool>),
    Booleans(Vec<bool>),
    /// Finite values only.
    Numbers(Vec<f64>),
}

pub struct TypedTable {
    pub row_count: usize,
    pub columns: Vec<(String, TypedColumn)>,
}

pub struct VanillaDbCache {
    source: Box<dyn ByteSource>,
    meta: DbCacheMeta,
    payload_start: u64,
    pool_checkpoints: Vec<u32>,
    table_by_path: HashMap<String, usize>,
    decoded: Mutex<SizedCache>,
    bytes_read: AtomicU64,
}

// Not core::js `number_to_string`: no exponent forms.
fn js_number(value: f64) -> String {
    if value.is_nan() {
        "NaN".to_string()
    } else if value.is_infinite() {
        if value > 0.0 { "Infinity" } else { "-Infinity" }.to_string()
    } else if value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{}", value as i128)
    } else {
        format!("{value}")
    }
}

/// `zlib.gunzipSync` + `toString("utf8")`: concatenated members continue, trailing bytes that do not start another
/// member are ignored (as Node does).
pub(super) fn gunzip(block: &[u8]) -> Option<String> {
    let mut json = Vec::new();
    let mut input = block;
    loop {
        let mut decoder = GzDecoder::new(input);
        decoder.read_to_end(&mut json).ok()?;
        input = *decoder.get_ref();
        if input.len() >= 2 && input[0] == 0x1f && input[1] == 0x8b {
            continue;
        }
        break;
    }
    Some(String::from_utf8_lossy(&json).into_owned())
}

/// The furthest byte anything in the metadata points at (`requiredFileSize`).
fn required_file_size(meta: &DbCacheMeta, payload_start: u64) -> u64 {
    let mut furthest = (meta.pool.offset + meta.pool.length).max(meta.pool.checkpoints_offset + meta.pool.checkpoints_length);
    for table in &meta.tables {
        for column in &table.columns {
            furthest = furthest.max(column.offset + column.length);
            if let (Some(offset), Some(length)) = (column.present_offset, column.present_length) {
                furthest = furthest.max(offset + length);
            }
        }
    }
    payload_start + furthest
}

impl VanillaDbCache {
    pub fn open_path(
        path: &Path,
        identity: Option<&DbCacheIdentity>,
        max_decoded_bytes: usize,
    ) -> Result<Self, OpenFailure> {
        let source = FileSource::open(path).map_err(|e| OpenFailure::Io(e.to_string()))?;
        Self::open(Box::new(source), identity, max_decoded_bytes)
    }

    pub fn open_bytes(
        bytes: Vec<u8>,
        identity: Option<&DbCacheIdentity>,
        max_decoded_bytes: usize,
    ) -> Result<Self, OpenFailure> {
        Self::open(Box::new(MemorySource(bytes)), identity, max_decoded_bytes)
    }

    /// `openVanillaDbCache`.
    pub fn open(
        source: Box<dyn ByteSource>,
        identity: Option<&DbCacheIdentity>,
        max_decoded_bytes: usize,
    ) -> Result<Self, OpenFailure> {
        let bytes_read = AtomicU64::new(0);
        let read = |offset: u64, len: u64| -> Result<Vec<u8>, OpenFailure> {
            let len = usize::try_from(len).map_err(|_| OpenFailure::miss("block larger than memory"))?;
            let bytes = source.read_at(offset, len).map_err(|_| OpenFailure::miss("file shorter than its metadata says"))?;
            bytes_read.fetch_add(len as u64, Ordering::Relaxed);
            Ok(bytes)
        };

        let header = read(0, HEADER_BYTES as u64).map_err(|_| OpenFailure::miss("not a WDBC cache"))?;
        if &header[0..4] != b"WDBC" {
            return Err(OpenFailure::miss("not a WDBC cache"));
        }
        if u32::from_le_bytes(header[4..8].try_into().expect("4 bytes")) != FORMAT_VERSION {
            return Err(OpenFailure::miss("unsupported WDBC format version"));
        }
        let meta_json_length = u64::from(u32::from_le_bytes(header[8..12].try_into().expect("4 bytes")));

        let meta_block = read(HEADER_BYTES as u64, meta_json_length)?;
        let meta = gunzip(&meta_block)
            .and_then(|json| decode_meta(&json))
            .ok_or_else(|| OpenFailure::miss("metadata block unreadable"))?;
        if let Some(identity) = identity {
            if !is_current(&meta, identity) {
                return Err(OpenFailure::miss("identity does not match"));
            }
        }

        let payload_start = HEADER_BYTES as u64 + meta_json_length;
        // A file cut short mid-write still has a valid header and metadata.
        if source.size() < required_file_size(&meta, payload_start) {
            return Err(OpenFailure::miss("file truncated"));
        }

        let checkpoint_bytes = read(payload_start + meta.pool.checkpoints_offset, meta.pool.checkpoints_length)?;
        if checksum_bytes(&checkpoint_bytes) as f64 != meta.pool.checkpoints_checksum {
            // Inside the try block of openVanillaDbCache: a bad checkpoint block is a miss, not an integrity error.
            return Err(OpenFailure::miss("string pool checkpoints failed their checksum"));
        }
        if checkpoint_bytes.len() % 4 != 0 {
            return Err(OpenFailure::miss("string pool checkpoints are not a whole number of entries"));
        }
        let pool_checkpoints: Vec<u32> =
            checkpoint_bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
        let expected_chunks = (meta.pool.count as usize).div_ceil(FRONT_CODED_CHECKPOINT_INTERVAL);
        if pool_checkpoints.len() != expected_chunks || meta.pool.chunk_checksums.len() != pool_checkpoints.len() {
            return Err(OpenFailure::miss("string pool checkpoints do not match the pool"));
        }

        let mut table_by_path = HashMap::with_capacity(meta.tables.len());
        for (index, table) in meta.tables.iter().enumerate() {
            if table_by_path.insert(normalize_path_key(&table.packed_file_path), index).is_some() {
                return Err(OpenFailure::miss("two tables share one normalised path"));
            }
        }

        Ok(Self {
            bytes_read,
            source,
            meta,
            payload_start,
            pool_checkpoints,
            table_by_path,
            decoded: Mutex::new(SizedCache::new(max_decoded_bytes)),
        })
    }

    pub fn meta(&self) -> &DbCacheMeta {
        &self.meta
    }

    pub fn table_paths(&self) -> Vec<String> {
        self.meta.tables.iter().map(|t| t.packed_file_path.clone()).collect()
    }

    pub fn table_meta(&self, packed_file_path: &str) -> Option<&TableMeta> {
        self.table_by_path.get(&normalize_path_key(packed_file_path)).map(|&i| &self.meta.tables[i])
    }

    pub fn stats(&self) -> DbCacheStats {
        DbCacheStats {
            bytes_read: self.bytes_read.load(Ordering::Relaxed),
            decoded_bytes: self.decoded.lock().map(|c| c.total_bytes as u64).unwrap_or(0),
        }
    }

    // -- block reads ---------------------------------------------------------------------------------------------

    fn verified_block(&self, offset: u64, length: u64, checksum: f64, name: &str) -> Result<Vec<u8>, ReadError> {
        let length = usize::try_from(length).map_err(|_| invalid("block larger than memory"))?;
        let bytes = self
            .source
            .read_at(self.payload_start + offset, length)
            .map_err(|e| invalid(format!("vanilla DB cache read failed: {e}")))?;
        self.bytes_read.fetch_add(length as u64, Ordering::Relaxed);
        if checksum_bytes(&bytes) as f64 != checksum {
            return Err(ReadError::Integrity(name.to_string()));
        }
        Ok(bytes)
    }

    fn cache_get(&self, key: &str) -> Option<Cached> {
        self.decoded.lock().ok().and_then(|mut cache| cache.get(key))
    }

    fn cache_set(&self, key: String, value: Cached, bytes: usize) {
        if let Ok(mut cache) = self.decoded.lock() {
            cache.set(key, value, bytes);
        }
    }

    fn read_pool_chunk(&self, chunk_index: usize) -> Result<Arc<Vec<String>>, ReadError> {
        let key = format!("pool:{chunk_index}");
        if let Some(Cached::Strings(values)) = self.cache_get(&key) {
            return Ok(values);
        }
        let chunk_start = u64::from(self.pool_checkpoints[chunk_index]);
        let chunk_end = match self.pool_checkpoints.get(chunk_index + 1) {
            Some(next) => u64::from(*next),
            None => self.meta.pool.length,
        };
        if chunk_end < chunk_start {
            return Err(invalid("string pool checkpoints are not ascending"));
        }
        let entries = (self.meta.pool.count as usize - chunk_index * FRONT_CODED_CHECKPOINT_INTERVAL)
            .min(FRONT_CODED_CHECKPOINT_INTERVAL);
        let bytes = self.verified_block(
            self.meta.pool.offset + chunk_start,
            chunk_end - chunk_start,
            self.meta.pool.chunk_checksums[chunk_index],
            &format!("string pool chunk {chunk_index}"),
        )?;
        let mut values = Vec::with_capacity(entries);
        front_coded_entries(&bytes, entries, |_, units| values.push(String::from_utf16_lossy(units)));
        let size = values.iter().map(|v| v.encode_utf16().count() * 2 + 16).sum();
        let values = Arc::new(values);
        self.cache_set(key, Cached::Strings(values.clone()), size);
        Ok(values)
    }

    /// `resolvePoolValue`: `None` for an id outside the pool.
    pub fn resolve_pool_value(&self, pool_id: u32) -> Result<Option<String>, ReadError> {
        if pool_id >= self.meta.pool.count {
            return Ok(None);
        }
        let chunk = self.read_pool_chunk(pool_id as usize / FRONT_CODED_CHECKPOINT_INTERVAL)?;
        Ok(chunk.get(pool_id as usize % FRONT_CODED_CHECKPOINT_INTERVAL).cloned())
    }

    /// `forEachPoolValue`: pool order, stops when `visit` returns false.
    pub fn for_each_pool_value(&self, mut visit: impl FnMut(&str, u32) -> bool) -> Result<(), ReadError> {
        for chunk_index in 0..self.pool_checkpoints.len() {
            let values = self.read_pool_chunk(chunk_index)?;
            let first = (chunk_index * FRONT_CODED_CHECKPOINT_INTERVAL) as u32;
            for (index, value) in values.iter().enumerate() {
                if !visit(value, first + index as u32) {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    fn column_block_name(table: &TableMeta, column: &ColumnMeta) -> String {
        format!("{}:{}", table.packed_file_path, column.name)
    }

    fn i64_for(&self, table: &TableMeta, column: &ColumnMeta) -> Result<Arc<Vec<i64>>, ReadError> {
        let key = format!("i64:{}:{}", table.packed_file_path, column.name);
        if let Some(Cached::I64(values)) = self.cache_get(&key) {
            return Ok(values);
        }
        let bytes =
            self.verified_block(column.offset, column.length, column.checksum, &Self::column_block_name(table, column))?;
        let values = Arc::new(decode_i64_values(&bytes).map_err(ReadError::Invalid)?);
        self.cache_set(key, Cached::I64(values.clone()), values.len() * 8);
        Ok(values)
    }

    fn numbers_for(&self, table: &TableMeta, column: &ColumnMeta) -> Result<Arc<Vec<f64>>, ReadError> {
        let key = format!("num:{}:{}", table.packed_file_path, column.name);
        if let Some(Cached::Numbers(values)) = self.cache_get(&key) {
            return Ok(values);
        }
        let values = if column.field_type == "I64" {
            self.i64_for(table, column)?.iter().map(|v| *v as f64).collect()
        } else {
            let bytes = self.verified_block(
                column.offset,
                column.length,
                column.checksum,
                &Self::column_block_name(table, column),
            )?;
            decode_numeric_column(&bytes).map_err(ReadError::Invalid)?
        };
        let values = Arc::new(values);
        self.cache_set(key, Cached::Numbers(values.clone()), values.len() * 8);
        Ok(values)
    }

    fn presence_for(&self, table: &TableMeta, column: &ColumnMeta) -> Result<Option<Arc<Vec<f64>>>, ReadError> {
        let (Some(offset), Some(length)) = (column.present_offset, column.present_length) else { return Ok(None) };
        let key = format!("present:{}:{}", table.packed_file_path, column.name);
        if let Some(Cached::Numbers(values)) = self.cache_get(&key) {
            return Ok(Some(values));
        }
        let bytes = self.verified_block(
            offset,
            length,
            column.present_checksum.unwrap_or(f64::NAN),
            &format!("{}:presence", Self::column_block_name(table, column)),
        )?;
        let values = Arc::new(decode_numeric_column(&bytes).map_err(ReadError::Invalid)?);
        self.cache_set(key, Cached::Numbers(values.clone()), values.len() * 8);
        Ok(Some(values))
    }

    fn pool_ids_for(&self, table: &TableMeta, column: &ColumnMeta) -> Result<Arc<Vec<u32>>, ReadError> {
        let key = format!("ids:{}:{}", table.packed_file_path, column.name);
        if let Some(Cached::Ids(values)) = self.cache_get(&key) {
            return Ok(values);
        }
        let bytes =
            self.verified_block(column.offset, column.length, column.checksum, &Self::column_block_name(table, column))?;
        let values = Arc::new(decode_dictionary_column(&bytes).map_err(ReadError::Invalid)?);
        self.cache_set(key, Cached::Ids(values.clone()), values.len() * 4);
        Ok(values)
    }

    fn strings_for(&self, table: &TableMeta, column: &ColumnMeta) -> Result<Vec<String>, ReadError> {
        let ids = self.pool_ids_for(table, column)?;
        let mut by_id: HashMap<u32, String> = HashMap::new();
        let mut values = Vec::with_capacity(ids.len());
        for &id in ids.iter() {
            if let Some(value) = by_id.get(&id) {
                values.push(value.clone());
                continue;
            }
            let value = self.resolve_pool_value(id)?.unwrap_or_default();
            by_id.insert(id, value.clone());
            values.push(value);
        }
        Ok(values)
    }

    /// A string column and its presence column, checked as a row of `table` needs them.
    #[allow(clippy::type_complexity)]
    fn checked_strings(&self, table: &TableMeta, column: &ColumnMeta) -> Result<(Vec<String>, Option<Arc<Vec<f64>>>), ReadError> {
        let (name, row_count) = (&column.name, table.row_count as usize);
        let strings = self.strings_for(table, column)?;
        if strings.len() != row_count {
            return Err(invalid(format!("String column {name} has {} rows; expected {row_count}", strings.len())));
        }
        let presence = self.presence_for(table, column)?;
        let optional = column.field_type == "OptionalStringU8";
        if optional && presence.is_none() {
            return Err(invalid(format!("Optional string column {name} has no presence column")));
        }
        if let Some(presence) = &presence {
            if presence.len() != row_count {
                return Err(invalid(format!("Presence column {name} has {} rows; expected {row_count}", presence.len())));
            }
        }
        if optional {
            for &value in presence.as_ref().expect("checked").iter() {
                if value != 0.0 && value != 1.0 {
                    return Err(invalid(format!(
                        "Invalid OptionalStringU8 presence byte {} in column {name}",
                        js_number(value)
                    )));
                }
            }
        }
        Ok((strings, presence))
    }

    fn find<'a>(&'a self, packed_file_path: &str, column_name: &str) -> Option<(&'a TableMeta, &'a ColumnMeta)> {
        let table = self.table_meta(packed_file_path)?;
        let column = table.columns.iter().find(|c| c.name == column_name)?;
        Some((table, column))
    }

    /// `getColumnStrings`: `None` for an unknown table or column or a non string column.
    pub fn column_strings(&self, packed_file_path: &str, column_name: &str) -> Result<Option<Vec<String>>, ReadError> {
        match self.find(packed_file_path, column_name) {
            Some((table, column)) if is_string_type(&column.field_type) => self.strings_for(table, column).map(Some),
            _ => Ok(None),
        }
    }

    /// One `OptionalStringU8` column: its texts and presence bytes (0 or 1), checked as `typed_table` checks them.
    /// `None` for an unknown table or column or a column of another type.
    #[allow(clippy::type_complexity)]
    pub fn column_optional_strings(
        &self,
        packed_file_path: &str,
        column_name: &str,
    ) -> Result<Option<(Vec<String>, Arc<Vec<f64>>)>, ReadError> {
        match self.find(packed_file_path, column_name) {
            Some((table, column)) if column.field_type == "OptionalStringU8" => {
                let (strings, presence) = self.checked_strings(table, column)?;
                Ok(presence.map(|presence| (strings, presence)))
            }
            _ => Ok(None),
        }
    }

    /// `getColumnPoolIdsPerRow`: one pool id per row of a string column; `None` for an unknown table or column or a
    /// column that is not a string.
    pub fn column_pool_ids_per_row(&self, packed_file_path: &str, column_name: &str) -> Result<Option<Arc<Vec<u32>>>, ReadError> {
        match self.find(packed_file_path, column_name) {
            Some((table, column)) if is_string_type(&column.field_type) => self.pool_ids_for(table, column).map(Some),
            _ => Ok(None),
        }
    }

    /// `getColumnNumbers`: `None` for an unknown table or column or a string column. I64 goes through `Number`.
    pub fn column_numbers(&self, packed_file_path: &str, column_name: &str) -> Result<Option<Arc<Vec<f64>>>, ReadError> {
        match self.find(packed_file_path, column_name) {
            Some((table, column)) if !is_string_type(&column.field_type) => self.numbers_for(table, column).map(Some),
            _ => Ok(None),
        }
    }

    /// `getColumnI64Strings`.
    pub fn column_i64_strings(&self, packed_file_path: &str, column_name: &str) -> Result<Option<Vec<String>>, ReadError> {
        match self.find(packed_file_path, column_name) {
            Some((table, column)) if column.field_type == "I64" => {
                Ok(Some(self.i64_for(table, column)?.iter().map(i64::to_string).collect()))
            }
            _ => Ok(None),
        }
    }

    /// `getTypedTableRows`, column-wise. Errors carry the TypeScript messages and are raised in the same order.
    pub fn typed_table(&self, packed_file_path: &str) -> Result<Option<TypedTable>, ReadError> {
        let Some(table) = self.table_meta(packed_file_path) else { return Ok(None) };
        let row_count = table.row_count as usize;

        enum Pending {
            I64(Vec<String>),
            Strings(Vec<String>, Option<Arc<Vec<f64>>>, bool),
            Numbers(Arc<Vec<f64>>, bool),
        }
        let mut pending = Vec::with_capacity(table.columns.len());
        for column in &table.columns {
            let name = &column.name;
            if column.field_type == "I64" {
                let values: Vec<String> = self.i64_for(table, column)?.iter().map(i64::to_string).collect();
                if values.len() != row_count {
                    return Err(invalid(format!("I64 column {name} has {} rows; expected {row_count}", values.len())));
                }
                pending.push(Pending::I64(values));
            } else if is_string_type(&column.field_type) {
                let (strings, presence) = self.checked_strings(table, column)?;
                pending.push(Pending::Strings(strings, presence, column.field_type == "OptionalStringU8"));
            } else {
                let numbers = self.numbers_for(table, column)?;
                if numbers.len() != row_count {
                    return Err(invalid(format!("Numeric column {name} has {} rows; expected {row_count}", numbers.len())));
                }
                pending.push(Pending::Numbers(numbers, column.field_type == "Boolean"));
            }
        }

        // The row pass of TypeScript checks booleans and finiteness row by row, column by column.
        let mut columns = Vec::with_capacity(pending.len());
        let mut converted: Vec<Option<TypedColumn>> = Vec::with_capacity(pending.len());
        for entry in pending.iter() {
            converted.push(match entry {
                Pending::Numbers(numbers, true) => {
                    if numbers.iter().all(|v| *v == 0.0 || *v == 1.0) {
                        Some(TypedColumn::Booleans(numbers.iter().map(|v| *v == 1.0).collect()))
                    } else {
                        None
                    }
                }
                Pending::Numbers(numbers, false) => {
                    if numbers.iter().all(|v| v.is_finite()) {
                        Some(TypedColumn::Numbers(numbers.as_ref().clone()))
                    } else {
                        None
                    }
                }
                _ => None,
            });
        }
        let all_valid = pending
            .iter()
            .zip(&converted)
            .all(|(entry, converted)| !matches!(entry, Pending::Numbers(..)) || converted.is_some());
        if !all_valid {
            // Find the first offender in row-major order, as TypeScript's row loop does.
            for row in 0..row_count {
                for (entry, column) in pending.iter().zip(&table.columns) {
                    if let Pending::Numbers(numbers, is_boolean) = entry {
                        let value = numbers[row];
                        if *is_boolean {
                            if value != 0.0 && value != 1.0 {
                                return Err(invalid(format!(
                                    "Invalid Boolean value {} in column {}",
                                    js_number(value),
                                    column.name
                                )));
                            }
                        } else if !value.is_finite() {
                            return Err(invalid(format!(
                                "Non-finite numeric value {} in column {}",
                                js_number(value),
                                column.name
                            )));
                        }
                    }
                }
            }
        }
        for ((entry, column), converted) in pending.into_iter().zip(&table.columns).zip(converted) {
            let typed = match entry {
                Pending::I64(values) => TypedColumn::I64(values),
                Pending::Strings(strings, presence, true) => TypedColumn::OptionalStrings(
                    strings,
                    presence.expect("checked").iter().map(|v| *v == 1.0).collect(),
                ),
                Pending::Strings(strings, _, false) => TypedColumn::Strings(strings),
                Pending::Numbers(..) => converted.expect("validated"),
            };
            columns.push((column.name.clone(), typed));
        }
        Ok(Some(TypedTable { row_count, columns }))
    }
}

/// One matching cell of `search_pool`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolMatch {
    pub packed_file_path: String,
    pub column_name: String,
    pub row_index: u32,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolSearch {
    pub matches: Vec<PoolMatch>,
    /// The search stopped at `max_results` (set as soon as the count reaches it, without a look ahead).
    pub truncated: bool,
    pub canceled: bool,
    pub db_pack_path: String,
}

impl VanillaDbCache {
    /// `searchVanillaDbCache` with `matchesPoolValue` (what the global search always passes): one pass over the string
    /// pool collects the ids `matches` accepts, then every string column of every table is walked in meta order, row by
    /// row, so matches are column major within a table. The dictionary probe of the TypeScript only skips columns that
    /// cannot match; the output is the same. `cancelled` is polled every 4096 pool values and rows.
    pub fn search_pool(
        &self,
        mut matches: impl FnMut(&str) -> bool,
        max_results: f64,
        cancelled: impl Fn() -> bool,
    ) -> Result<PoolSearch, ReadError> {
        let db_pack_path = self.meta.db_pack_path.clone().unwrap_or_default();
        let done = |matches, truncated, canceled| PoolSearch { matches, truncated, canceled, db_pack_path: db_pack_path.clone() };
        let mut matching = vec![false; self.meta.pool.count as usize];
        let (mut any, mut canceled, mut seen) = (false, false, 0usize);
        self.for_each_pool_value(|value, id| {
            if seen % 4096 == 0 && cancelled() {
                canceled = true;
                return false;
            }
            seen += 1;
            if matches(value) {
                if let Some(slot) = matching.get_mut(id as usize) {
                    *slot = true;
                    any = true;
                }
            }
            true
        })?;
        if canceled {
            return Ok(done(Vec::new(), false, true));
        }
        if !any {
            return Ok(done(Vec::new(), false, false));
        }
        let mut found = Vec::new();
        for table in &self.meta.tables {
            if cancelled() {
                return Ok(done(found, false, true));
            }
            for column in &table.columns {
                let Some(per_row) = self.column_pool_ids_per_row(&table.packed_file_path, &column.name)? else { continue };
                for (row, &id) in per_row.iter().enumerate() {
                    if row % 4096 == 0 && cancelled() {
                        return Ok(done(found, false, true));
                    }
                    if !matching.get(id as usize).copied().unwrap_or(false) {
                        continue;
                    }
                    found.push(PoolMatch {
                        packed_file_path: table.packed_file_path.clone(),
                        column_name: column.name.clone(),
                        row_index: row as u32,
                        value: self.resolve_pool_value(id)?.unwrap_or_default(),
                    });
                    if found.len() as f64 >= max_results {
                        return Ok(done(found, true, false));
                    }
                }
            }
        }
        Ok(done(found, false, false))
    }
}

pub fn is_string_type(field_type: &str) -> bool {
    matches!(field_type, "StringU8" | "StringU16" | "OptionalStringU8")
}
