//! Reader for the vanilla pack files cache (`WVFC`, version 4). Port of the read half of
//! `src/vanillaPackFilesCacheFormat.ts`: `indexVanillaPackFilesCache` (the record directory),
//! `inspectVanillaPackFilesCache`, `decodeVanillaPackFilesCacheRecord` and `decodeVanillaPackFilesCache`.
//!
//! The encoder stays TypeScript and **the format does not change**: `WH3AssetHost.exe` reads this file too
//! (`docs/WH3_ASSET_HOST.md`). Like the TypeScript store the whole (decompressed) file is held in memory, the
//! directory is read once and a pack's record is decoded only when asked for, so no file handle stays open.
//!
//! Every failure inside the TypeScript `try` blocks (a `BinaryReader` that runs out of bytes, a count over its
//! limit, a non-finite double, a uint64 above 2^53) is `Err(())` here and becomes a miss (directory) or a rejected
//! record, exactly where TypeScript returns `undefined`.
use std::collections::HashMap;
use std::path::Path;

use crate::vanilla_db_cache::reader::OpenFailure;

#[cfg(test)]
mod tests;

pub const FORMAT_VERSION: u32 = 4;
const MAGIC: &[u8; 4] = b"WVFC";
const ENTRY_EXPANDED: u8 = 1;
const ENTRY_NAMES_ONLY: u8 = 2;
const MAX_ENTRY_COUNT: u32 = 100_000;
const MAX_TOTAL_FILE_COUNT: u64 = 5_000_000;
const MAX_STRING_BYTES: u32 = 16 * 1024 * 1024;
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

type Parse<T> = Result<T, ()>;

/// `BinaryReader` (bounds checks, `uint64` above `Number.MAX_SAFE_INTEGER` and non-finite doubles throw).
struct Reader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }
    fn remaining(&self) -> usize {
        self.bytes.len() - self.offset
    }
    fn take(&mut self, length: usize) -> Parse<&'a [u8]> {
        if length > self.remaining() {
            return Err(());
        }
        let value = &self.bytes[self.offset..self.offset + length];
        self.offset += length;
        Ok(value)
    }
    fn u8(&mut self) -> Parse<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Parse<u32> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    fn i32(&mut self) -> Parse<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    fn u64(&mut self) -> Parse<u64> {
        let value = u64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes"));
        if value > MAX_SAFE_INTEGER { Err(()) } else { Ok(value) }
    }
    fn double(&mut self) -> Parse<f64> {
        let value = f64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes"));
        if value.is_finite() { Ok(value) } else { Err(()) }
    }
    fn string_bytes(&mut self) -> Parse<&'a [u8]> {
        let length = self.u32()?;
        if length > MAX_STRING_BYTES {
            return Err(());
        }
        self.take(length as usize)
    }
    fn string(&mut self) -> Parse<String> {
        Ok(String::from_utf8_lossy(self.string_bytes()?).into_owned())
    }
    fn skip_string(&mut self) -> Parse<()> {
        self.string_bytes().map(|_| ())
    }
}

/// One entry of the record directory (`VanillaPackFilesCacheRecord`).
#[derive(Debug, Clone, PartialEq)]
pub struct RecordMeta {
    pub pack_path: String,
    pub size: f64,
    pub last_changed_local: f64,
    pub has_expanded_index: bool,
    kind: u8,
    data_offset: usize,
    data_length: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PackedFile {
    pub name: String,
    pub file_size: u32,
    pub start_pos: f64,
    pub is_compressed: bool,
}

/// `VanillaPackFilesCacheEntry`: the expanded shape (`packedFiles` + `packHeader` + `dependencyPacks`) or the
/// legacy names-only shape.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Expanded(ExpandedEntry),
    NamesOnly(NamesOnlyEntry),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExpandedEntry {
    pub size: f64,
    pub last_changed_local: f64,
    pub header: Vec<u8>,
    pub byte_mask: i32,
    pub ref_file_count: u32,
    pub pack_file_index_size: u32,
    pub pack_file_count: u32,
    pub header_buffer: Vec<u8>,
    pub dependency_packs: Vec<String>,
    pub packed_files: Vec<PackedFile>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NamesOnlyEntry {
    pub size: f64,
    pub last_changed_local: f64,
    pub packed_file_names: Vec<String>,
}

pub struct VanillaPackFilesCache {
    bytes: Vec<u8>,
    records: Vec<RecordMeta>,
    by_path: HashMap<String, usize>,
    /// First record per `normalizeCacheKey` (lower case, `/` as `\`), the fallback of `pack_record`.
    by_normalized_path: HashMap<String, usize>,
    total_file_count: u64,
}

/// `.wem` test of `isWemPath` (`path.toLowerCase().endsWith(".wem")`): the lower-casing can only matter for
/// ASCII letters here, no other character lower-cases to `w`, `e`, `m` or `.`.
fn is_wem(units: &[u16]) -> bool {
    let n = units.len();
    n >= 4 && units[n - 4] == 0x2e && [(units[n - 3], b'w'), (units[n - 2], b'e'), (units[n - 1], b'm')].iter().all(|&(u, c)| u == u16::from(c) || u == u16::from(c - 32))
}

/// `readFrontCodedString`: the prefix length counts UTF-16 code units of the previous name.
fn read_front_coded(reader: &mut Reader, previous: &[u16]) -> Parse<Vec<u16>> {
    let prefix = reader.u32()? as usize;
    if prefix > previous.len() {
        return Err(());
    }
    let suffix = reader.string_bytes()?;
    let mut name = previous[..prefix].to_vec();
    name.extend(String::from_utf8_lossy(suffix).encode_utf16());
    Ok(name)
}

/// `inspectRecordFileCount`.
fn inspect_record_file_count(kind: u8, record: &[u8]) -> Parse<u64> {
    let mut reader = Reader::new(record);
    reader.skip_string()?;
    reader.u64()?;
    reader.double()?;
    if kind == ENTRY_NAMES_ONLY {
        return Ok(u64::from(reader.u32()?));
    }
    if kind != ENTRY_EXPANDED {
        return Err(());
    }
    let header_length = reader.u32()?;
    if header_length > 1024 {
        return Err(());
    }
    reader.take(header_length as usize)?;
    reader.i32()?;
    reader.u32()?;
    reader.u32()?;
    let pack_file_count = reader.u32()?;
    let header_buffer_length = reader.u32()?;
    if header_buffer_length > 1024 * 1024 {
        return Err(());
    }
    reader.take(header_buffer_length as usize)?;
    let dependency_count = reader.u32()?;
    if dependency_count > 100_000 {
        return Err(());
    }
    for _ in 0..dependency_count {
        reader.skip_string()?;
    }
    let file_count = reader.u32()?;
    let non_wem_file_count = reader.u32()?;
    if u64::from(file_count) > MAX_TOTAL_FILE_COUNT || non_wem_file_count > file_count || pack_file_count != file_count {
        return Err(());
    }
    Ok(u64::from(file_count))
}

fn decode_expanded(reader: &mut Reader, size: f64, last_changed_local: f64, total: &mut u64) -> Parse<Entry> {
    let header_length = reader.u32()?;
    if header_length > 1024 {
        return Err(());
    }
    let header = reader.take(header_length as usize)?.to_vec();
    let byte_mask = reader.i32()?;
    let ref_file_count = reader.u32()?;
    let pack_file_index_size = reader.u32()?;
    let pack_file_count = reader.u32()?;
    let header_buffer_length = reader.u32()?;
    if header_buffer_length > 1024 * 1024 {
        return Err(());
    }
    let header_buffer = reader.take(header_buffer_length as usize)?.to_vec();

    let dependency_count = reader.u32()?;
    if dependency_count > 100_000 {
        return Err(());
    }
    let mut dependency_packs = Vec::with_capacity((dependency_count as usize).min(reader.remaining() / 4));
    for _ in 0..dependency_count {
        dependency_packs.push(reader.string()?);
    }

    let file_count = reader.u32()?;
    let non_wem_file_count = reader.u32()?;
    if u64::from(file_count) > MAX_TOTAL_FILE_COUNT || non_wem_file_count > file_count {
        return Err(());
    }
    *total += u64::from(file_count);
    if *total > MAX_TOTAL_FILE_COUNT {
        return Err(());
    }

    let mut start_pos = reader.u64()?;
    let mut previous: Vec<u16> = Vec::new();
    let mut decoded_non_wem = 0u32;
    // Every file costs at least 13 bytes, so a hostile count cannot reserve more than the record can hold.
    let mut packed_files = Vec::with_capacity((file_count as usize).min(reader.remaining() / 13));
    for _ in 0..file_count {
        let name = read_front_coded(reader, &previous)?;
        let file_size = reader.u32()?;
        let compressed = reader.u8()?;
        if compressed > 1 {
            return Err(());
        }
        if !is_wem(&name) {
            decoded_non_wem += 1;
        }
        packed_files.push(PackedFile {
            name: String::from_utf16_lossy(&name),
            file_size,
            start_pos: start_pos as f64,
            is_compressed: compressed == 1,
        });
        start_pos += u64::from(file_size);
        if start_pos > MAX_SAFE_INTEGER {
            return Err(());
        }
        previous = name;
    }

    if pack_file_count != file_count || decoded_non_wem != non_wem_file_count {
        return Err(());
    }
    Ok(Entry::Expanded(ExpandedEntry {
        size,
        last_changed_local,
        header,
        byte_mask,
        ref_file_count,
        pack_file_index_size,
        pack_file_count,
        header_buffer,
        dependency_packs,
        packed_files,
    }))
}

/// `decodeCacheRecord`: the pack path with its entry, `Err` where TypeScript returns `undefined` or throws.
fn decode_cache_record(kind: u8, record: &[u8], total: &mut u64) -> Parse<(String, Entry)> {
    let mut reader = Reader::new(record);
    let pack_path = reader.string()?;
    let size = reader.u64()? as f64;
    let last_changed_local = reader.double()?;
    let entry = match kind {
        ENTRY_EXPANDED => decode_expanded(&mut reader, size, last_changed_local, total)?,
        ENTRY_NAMES_ONLY => {
            let name_count = reader.u32()?;
            *total += u64::from(name_count);
            if *total > MAX_TOTAL_FILE_COUNT {
                return Err(());
            }
            let mut names = Vec::with_capacity((name_count as usize).min(reader.remaining() / 8));
            let mut previous: Vec<u16> = Vec::new();
            for _ in 0..name_count {
                let name = read_front_coded(&mut reader, &previous)?;
                names.push(String::from_utf16_lossy(&name));
                previous = name;
            }
            Entry::NamesOnly(NamesOnlyEntry { size, last_changed_local, packed_file_names: names })
        }
        _ => return Err(()),
    };
    if reader.remaining() != 0 {
        return Err(());
    }
    Ok((pack_path, entry))
}

fn normalize_key(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

impl VanillaPackFilesCache {
    /// Reads the file the store writes: zstd of the encoded cache. A missing file is a miss.
    pub fn open_path(path: &Path) -> Result<Self, OpenFailure> {
        let compressed = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(OpenFailure::miss("file not found")),
            Err(e) => return Err(OpenFailure::Io(e.to_string())),
        };
        let bytes = crate::zstd_codec::decompress(&compressed).map_err(|e| OpenFailure::miss(format!("zstd: {e}")))?;
        Self::open_bytes(bytes)
    }

    /// `indexVanillaPackFilesCache` on the uncompressed bytes.
    pub fn open_bytes(bytes: Vec<u8>) -> Result<Self, OpenFailure> {
        let miss = || OpenFailure::miss("not a usable WVFC cache");
        let mut reader = Reader::new(&bytes);
        if reader.take(4).map_err(|_| miss())? != MAGIC {
            return Err(OpenFailure::miss("not a WVFC cache"));
        }
        if reader.u32().map_err(|_| miss())? != FORMAT_VERSION {
            return Err(OpenFailure::miss("unsupported WVFC format version"));
        }
        let entry_count = reader.u32().map_err(|_| miss())?;
        if entry_count > MAX_ENTRY_COUNT {
            return Err(OpenFailure::miss("too many entries"));
        }
        let mut records: Vec<RecordMeta> = Vec::new();
        let mut by_path: HashMap<String, usize> = HashMap::new();
        let mut total_file_count = 0u64;
        for _ in 0..entry_count {
            let kind = reader.u8().map_err(|_| miss())?;
            if kind != ENTRY_EXPANDED && kind != ENTRY_NAMES_ONLY {
                return Err(OpenFailure::miss("invalid cache entry kind"));
            }
            let record_length = reader.u32().map_err(|_| miss())? as usize;
            let data_offset = reader.offset;
            let record = reader.take(record_length).map_err(|_| miss())?;
            let mut record_reader = Reader::new(record);
            let pack_path = record_reader.string().map_err(|_| miss())?;
            let size = record_reader.u64().map_err(|_| miss())? as f64;
            let last_changed_local = record_reader.double().map_err(|_| miss())?;
            total_file_count += inspect_record_file_count(kind, record).map_err(|_| miss())?;
            if total_file_count > MAX_TOTAL_FILE_COUNT {
                return Err(OpenFailure::miss("cache contains too many files"));
            }
            let meta = RecordMeta {
                pack_path: pack_path.clone(),
                size,
                last_changed_local,
                has_expanded_index: kind == ENTRY_EXPANDED,
                kind,
                data_offset,
                data_length: record_length,
            };
            // `Map.set`: a repeated pack path replaces the record in the position of the first.
            match by_path.get(&pack_path) {
                Some(&at) => records[at] = meta,
                None => {
                    by_path.insert(pack_path, records.len());
                    records.push(meta);
                }
            }
        }
        if reader.remaining() != 0 {
            return Err(OpenFailure::miss("trailing bytes after the last record"));
        }
        let mut by_normalized_path = HashMap::new();
        for (at, record) in records.iter().enumerate() {
            by_normalized_path.entry(normalize_key(&record.pack_path)).or_insert(at);
        }
        Ok(Self { bytes, records, by_path, by_normalized_path, total_file_count })
    }

    /// The directory in `Map` order (`inspectVanillaPackFilesCache` is the same list without offsets).
    pub fn records(&self) -> &[RecordMeta] {
        &self.records
    }

    /// Sum of every record's file count, as checked against the 5,000,000 limit.
    pub fn total_file_count(&self) -> u64 {
        self.total_file_count
    }

    /// The record for a pack path: exact first, then the first record whose lower-cased, `\`-separated path agrees.
    pub fn find_record(&self, pack_path: &str) -> Option<&RecordMeta> {
        let at = self.by_path.get(pack_path).or_else(|| self.by_normalized_path.get(&normalize_key(pack_path)))?;
        self.records.get(*at)
    }

    /// `decodeVanillaPackFilesCacheRecord`: `Err` for malformed contents or contents that disagree with the directory.
    pub fn decode_record(&self, record: &RecordMeta) -> Result<Entry, String> {
        let rejected = || format!("vanilla pack files cache record for {} is malformed", record.pack_path);
        let end = record.data_offset.checked_add(record.data_length).filter(|&end| end <= self.bytes.len()).ok_or_else(rejected)?;
        let (pack_path, entry) =
            decode_cache_record(record.kind, &self.bytes[record.data_offset..end], &mut 0).map_err(|_| rejected())?;
        let (size, last_changed_local) = match &entry {
            Entry::Expanded(e) => (e.size, e.last_changed_local),
            Entry::NamesOnly(e) => (e.size, e.last_changed_local),
        };
        // `!==` on numbers: the doubles were finite, so `==` is the same test.
        if pack_path != record.pack_path || size != record.size || last_changed_local != record.last_changed_local {
            return Err(rejected());
        }
        Ok(entry)
    }

    /// `decodeVanillaPackFilesCache`: every record, in file order, with the file-count limit shared across them.
    /// A repeated pack path replaces the earlier entry. `None` where TypeScript returns `undefined`.
    pub fn decode_all(&self) -> Option<Vec<(String, Entry)>> {
        let mut reader = Reader::new(&self.bytes);
        reader.take(4).ok()?;
        reader.u32().ok()?;
        let entry_count = reader.u32().ok()?;
        let mut entries: Vec<(String, Entry)> = Vec::new();
        let mut positions: HashMap<String, usize> = HashMap::new();
        let mut total = 0u64;
        for _ in 0..entry_count {
            let kind = reader.u8().ok()?;
            let length = reader.u32().ok()? as usize;
            let record = reader.take(length).ok()?;
            let (pack_path, entry) = decode_cache_record(kind, record, &mut total).ok()?;
            match positions.get(&pack_path) {
                Some(&at) => entries[at].1 = entry,
                None => {
                    positions.insert(pack_path.clone(), entries.len());
                    entries.push((pack_path, entry));
                }
            }
        }
        (reader.remaining() == 0).then_some(entries)
    }
}
