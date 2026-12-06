//! Reader for the vanilla pack files cache (`WVFC`, version 4). Port of the read half of
//! `src/vanillaPackFilesCacheFormat.ts`: `indexVanillaPackFilesCache` (the record directory),
//! `inspectVanillaPackFilesCache`, `decodeVanillaPackFilesCacheRecord` and `decodeVanillaPackFilesCache`.
//!
//! The writer in `whmm-backend` emits the same v4 format; **the format does not change**: `WH3AssetHost.exe` reads
//! this file too (`docs/WH3_ASSET_HOST.md`). Like the TypeScript store the whole (decompressed) file is held in memory, the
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

/// Encodes decoded entries in JavaScript object insertion order, matching `encodeVanillaPackFilesCache`.
/// The returned bytes are the uncompressed WVFC v4 stream; callers apply zstd level 1.
pub fn encode(entries: &[(String, Entry)]) -> Result<Vec<u8>, String> {
    if entries.len() > MAX_ENTRY_COUNT as usize {
        return Err("cache contains too many entries".to_string());
    }
    let mut writer = Writer::default();
    writer.bytes(MAGIC);
    writer.u32(FORMAT_VERSION);
    writer.u32(entries.len() as u32);
    let mut total_files = 0u64;
    for (path, entry) in entries {
        let (kind, size, mtime, body) = match entry {
            Entry::Expanded(e) => (
                ENTRY_EXPANDED,
                e.size,
                e.last_changed_local,
                EntryBody::Expanded(e),
            ),
            Entry::NamesOnly(e) => (
                ENTRY_NAMES_ONLY,
                e.size,
                e.last_changed_local,
                EntryBody::NamesOnly(e),
            ),
        };
        writer.u8(kind);
        let length_offset = writer.len();
        writer.u32(0);
        let record_offset = writer.len();
        writer.string(path)?;
        writer.u64(as_safe_u64(size, "entry size")?);
        writer.double(mtime)?;
        match body {
            EntryBody::NamesOnly(e) => {
                writer.u32(checked_count(e.packed_file_names.len(), "name count")?);
                total_files += e.packed_file_names.len() as u64;
                if total_files > MAX_TOTAL_FILE_COUNT {
                    return Err("cache contains too many files".to_string());
                }
                let mut previous = "";
                for name in &e.packed_file_names {
                    write_front_coded(&mut writer, previous, name)?;
                    previous = name;
                }
            }
            EntryBody::Expanded(e) => encode_expanded(&mut writer, e, &mut total_files)?,
        }
        let length = writer.len() - record_offset;
        writer.patch_u32(length_offset, checked_count(length, "record length")?);
    }
    Ok(writer.bytes)
}

/// Applies refreshed entries like assigning properties on the hydrated JS `entries` object: an existing exact key
/// keeps its position, while a new key is appended. Entries not refreshed (including foreign games and legacy
/// names-only records) are retained verbatim.
pub fn merge(
    existing: Vec<(String, Entry)>,
    refreshed: Vec<(String, Entry)>,
) -> Vec<(String, Entry)> {
    let order: Vec<String> = existing.iter().map(|(path, _)| path.clone()).collect();
    merge_with_order(order, existing, refreshed)
}

/// Like [`merge`], while retaining directory positions for malformed records that could not be decoded. A refreshed
/// entry fills its original slot; an unrefreshed malformed record is omitted from the resulting cache.
pub fn merge_with_order(
    existing_order: Vec<String>,
    existing: Vec<(String, Entry)>,
    refreshed: Vec<(String, Entry)>,
) -> Vec<(String, Entry)> {
    let mut decoded: HashMap<String, Entry> = existing.into_iter().collect();
    let mut entries: Vec<(String, Option<Entry>)> = existing_order
        .into_iter()
        .map(|path| {
            let entry = decoded.remove(&path);
            (path, entry)
        })
        .collect();
    let mut positions = HashMap::with_capacity(entries.len() + refreshed.len());
    for (index, (path, _)) in entries.iter().enumerate() {
        positions.entry(path.clone()).or_insert(index);
    }
    for (path, entry) in refreshed {
        if let Some(&index) = positions.get(&path) {
            entries[index].1 = Some(entry);
        } else {
            positions.insert(path.clone(), entries.len());
            entries.push((path, Some(entry)));
        }
    }
    entries
        .into_iter()
        .filter_map(|(path, entry)| entry.map(|entry| (path, entry)))
        .collect()
}

/// Checks the one record-level condition that `encodeVanillaPackFilesCache` derives from `readPack` rather than
/// validating while parsing: payload offsets must be contiguous. It is used to skip only a bad pack in a batch.
pub fn validate_entry(entry: &Entry) -> Result<(), String> {
    let Entry::Expanded(e) = entry else {
        return Ok(());
    };
    if e.pack_file_count as usize != e.packed_files.len() {
        return Err("pack file count mismatch".into());
    }
    let mut expected = e.packed_files.first().map_or(0.0, |f| f.start_pos);
    as_safe_u64(expected, "first start position")?;
    for file in &e.packed_files {
        if as_safe_u64(file.start_pos, "start position")? as f64 != expected {
            return Err(format!(
                "non-contiguous packed-file offsets for {}",
                file.name
            ));
        }
        expected += f64::from(file.file_size);
        as_safe_u64(expected, "packed-file start position")?;
    }
    Ok(())
}

enum EntryBody<'a> {
    Expanded(&'a ExpandedEntry),
    NamesOnly(&'a NamesOnlyEntry),
}

#[derive(Default)]
struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    fn len(&self) -> usize {
        self.bytes.len()
    }
    fn patch_u32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    fn bytes(&mut self, value: &[u8]) {
        self.bytes.extend_from_slice(value);
    }
    fn u8(&mut self, value: u8) {
        self.bytes.push(value);
    }
    fn u32(&mut self, value: u32) {
        self.bytes(&value.to_le_bytes());
    }
    fn i32(&mut self, value: i32) {
        self.bytes(&value.to_le_bytes());
    }
    fn u64(&mut self, value: u64) {
        self.bytes(&value.to_le_bytes());
    }
    fn double(&mut self, value: f64) -> Result<(), String> {
        if !value.is_finite() {
            return Err("non-finite double".to_string());
        }
        self.bytes(&value.to_le_bytes());
        Ok(())
    }
    fn string(&mut self, value: &str) -> Result<(), String> {
        if value.len() > MAX_STRING_BYTES as usize {
            return Err("cache string too large".to_string());
        }
        self.u32(value.len() as u32);
        self.bytes(value.as_bytes());
        Ok(())
    }
}

fn checked_count(value: usize, what: &str) -> Result<u32, String> {
    u32::try_from(value).map_err(|_| format!("{what} out of range"))
}

fn as_safe_u64(value: f64, what: &str) -> Result<u64, String> {
    if !value.is_finite() || value < 0.0 || value.fract() != 0.0 || value > MAX_SAFE_INTEGER as f64
    {
        return Err(format!("{what} is not a safe unsigned integer"));
    }
    Ok(value as u64)
}

fn write_front_coded(writer: &mut Writer, previous: &str, value: &str) -> Result<(), String> {
    let mut shared_bytes = previous
        .as_bytes()
        .iter()
        .zip(value.as_bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while shared_bytes > 0
        && (!previous.is_char_boundary(shared_bytes) || !value.is_char_boundary(shared_bytes))
    {
        shared_bytes -= 1;
    }
    let prefix = previous[..shared_bytes].encode_utf16().count();
    writer.u32(checked_count(prefix, "front-coded prefix")?);
    writer.string(&value[shared_bytes..])
}

fn encode_expanded(
    writer: &mut Writer,
    entry: &ExpandedEntry,
    total_files: &mut u64,
) -> Result<(), String> {
    if entry.header.len() > 1024 {
        return Err("invalid pack header length".to_string());
    }
    if entry.header_buffer.len() > 1024 * 1024 {
        return Err("invalid pack header buffer length".to_string());
    }
    if entry.dependency_packs.len() > 100_000 {
        return Err("invalid dependency count".to_string());
    }
    writer.u32(checked_count(entry.header.len(), "header length")?);
    writer.bytes(&entry.header);
    writer.i32(entry.byte_mask);
    writer.u32(entry.ref_file_count);
    writer.u32(entry.pack_file_index_size);
    writer.u32(entry.pack_file_count);
    writer.u32(checked_count(
        entry.header_buffer.len(),
        "header buffer length",
    )?);
    writer.bytes(&entry.header_buffer);
    writer.u32(checked_count(
        entry.dependency_packs.len(),
        "dependency count",
    )?);
    for dependency in &entry.dependency_packs {
        writer.string(dependency)?;
    }
    writer.u32(checked_count(entry.packed_files.len(), "file count")?);
    let non_wem = entry
        .packed_files
        .iter()
        .filter(|f| {
            !f.name
                .as_bytes()
                .get(f.name.len().saturating_sub(4)..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".wem"))
        })
        .count();
    writer.u32(checked_count(non_wem, "non-WEM count")?);
    if entry.pack_file_count as usize != entry.packed_files.len() {
        return Err("pack file count mismatch".to_string());
    }
    *total_files += entry.packed_files.len() as u64;
    if *total_files > MAX_TOTAL_FILE_COUNT {
        return Err("cache contains too many files".to_string());
    }
    let first = entry.packed_files.first().map_or(0.0, |f| f.start_pos);
    let mut expected = as_safe_u64(first, "first start position")?;
    writer.u64(expected);
    let mut previous = "";
    for file in &entry.packed_files {
        if as_safe_u64(file.start_pos, "start position")? != expected {
            return Err(format!(
                "non-contiguous packed-file offsets for {}",
                file.name
            ));
        }
        write_front_coded(writer, previous, &file.name)?;
        writer.u32(file.file_size);
        writer.u8(u8::from(file.is_compressed));
        expected = expected
            .checked_add(u64::from(file.file_size))
            .filter(|n| *n <= MAX_SAFE_INTEGER)
            .ok_or_else(|| {
                "packed-file start position is not a safe unsigned integer".to_string()
            })?;
        previous = &file.name;
    }
    Ok(())
}

/// `.wem` test of `isWemPath` (`path.toLowerCase().endsWith(".wem")`): the lower-casing can only matter for
/// ASCII letters here, no other character lower-cases to `w`, `e`, `m` or `.`.
fn is_wem(units: &[u16]) -> bool {
    let n = units.len();
    n >= 4 && units[n - 4] == 0x2e && [(units[n - 3], b'w'), (units[n - 2], b'e'), (units[n - 1], b'm')].iter().all(|&(u, c)| u == u16::from(c) || u == u16::from(c - 32))
}

#[cfg(test)]
mod writer_tests {
    use super::*;

    fn expanded(files: Vec<PackedFile>) -> Entry {
        Entry::Expanded(ExpandedEntry {
            size: 12.0,
            last_changed_local: 1700000000123.5,
            header: b"PFH5header".to_vec(),
            byte_mask: 65,
            ref_file_count: 2,
            pack_file_index_size: 24,
            pack_file_count: files.len() as u32,
            header_buffer: vec![1, 2, 3, 4],
            dependency_packs: vec!["base.pack".into()],
            packed_files: files,
        })
    }

    fn file(name: &str, size: u32, start_pos: u64, compressed: bool) -> PackedFile {
        PackedFile {
            name: name.into(),
            file_size: size,
            start_pos: start_pos as f64,
            is_compressed: compressed,
        }
    }

    #[test]
    fn encoder_round_trips_with_existing_reader_and_handles_surrogate_prefix_and_wem() {
        let record = expanded(vec![
            file("😀.wem", 5, 128, true),
            file("😁.wem", 7, 133, false),
            file("😁/data.bin", 2, 140, true),
        ]);
        let bytes = encode(&[("C:/game/😀.pack".into(), record.clone())]).unwrap();
        let cache = VanillaPackFilesCache::open_bytes(bytes).unwrap();
        let decoded = cache.decode_all().unwrap();
        assert_eq!(decoded, [("C:/game/😀.pack".into(), record)]);
        let Entry::Expanded(e) = &decoded[0].1 else {
            panic!("expanded")
        };
        assert_eq!(
            e.packed_files
                .iter()
                .filter(|f| !is_wem(&f.name.encode_utf16().collect::<Vec<_>>()))
                .count(),
            1
        );
    }

    #[test]
    fn encoder_rejects_non_contiguous_offsets() {
        let record = expanded(vec![
            file("first", 5, 128, false),
            file("second", 7, 134, false),
        ]);
        let error = encode(&[("p".into(), record)]).unwrap_err();
        assert!(error.contains("non-contiguous packed-file offsets for second"));
    }

    #[test]
    fn encoder_and_zstd_bytes_match_typescript_golden() {
        // Generated with src/vanillaPackFilesCacheFormat.ts and @mongodb-js/zstd 1. The adjacent two
        // astral names share a UTF-16 high surrogate; TS backs the prefix up rather than splitting the pair.
        let expanded = Entry::Expanded(ExpandedEntry {
            size: 512.0,
            last_changed_local: 1700000000123.5,
            header: b"PFH5".to_vec(),
            byte_mask: 65,
            ref_file_count: 2,
            pack_file_index_size: 24,
            pack_file_count: 3,
            header_buffer: vec![1, 2, 3, 4],
            dependency_packs: vec!["base.pack".into()],
            packed_files: vec![
                file("audio/😀.wem", 13, 256, true),
                file("audio/😁.wem", 7, 269, false),
                file("db\\foo", 3, 276, true),
            ],
        });
        let legacy = Entry::NamesOnly(NamesOnlyEntry {
            size: 17.0,
            last_changed_local: 1700000000000.0,
            packed_file_names: vec!["legacy/a".into(), "legacy/b".into()],
        });
        let records = vec![
            ("C:/WH3/😀.pack".into(), expanded),
            ("legacy.pack".into(), legacy),
        ];
        let raw = encode(&records).unwrap();
        assert_eq!(
            raw.as_slice(),
            include_bytes!("../../testdata/wvfc-ts-golden.raw")
        );
        assert_eq!(
            crate::zstd_codec::compress(&raw, 1).unwrap().as_slice(),
            include_bytes!("../../testdata/wvfc-ts-golden.zst"),
        );
    }

    #[test]
    fn merge_keeps_unknown_entries_and_order_and_replaces_in_place() {
        let old = vec![
            (
                "foreign/one.pack".into(),
                expanded(vec![file("a", 1, 0, false)]),
            ),
            (
                "legacy.pack".into(),
                Entry::NamesOnly(NamesOnlyEntry {
                    size: 7.0,
                    last_changed_local: 1.0,
                    packed_file_names: vec!["legacy".into()],
                }),
            ),
            (
                "vanilla.pack".into(),
                expanded(vec![file("old", 1, 0, false)]),
            ),
        ];
        let refreshed = vec![
            (
                "vanilla.pack".into(),
                expanded(vec![file("new", 1, 0, false)]),
            ),
            ("new.pack".into(), expanded(vec![file("new", 1, 0, false)])),
        ];
        let merged = merge(old, refreshed);
        assert_eq!(
            merged
                .iter()
                .map(|(path, _)| path.as_str())
                .collect::<Vec<_>>(),
            [
                "foreign/one.pack",
                "legacy.pack",
                "vanilla.pack",
                "new.pack"
            ]
        );
        assert!(matches!(merged[1].1, Entry::NamesOnly(_)));
        let Entry::Expanded(e) = &merged[2].1 else {
            panic!("expanded")
        };
        assert_eq!(e.packed_files[0].name, "new");
    }

    #[test]
    fn ts_wvfc_fixtures_keep_record_order_and_merge_shape() {
        let fixture_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../test/fixtures/cacheParity/wvfc");
        let records: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_root.join("records/golden.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(records["recordKinds"][0], "expanded");
        assert_eq!(records["recordKinds"][1], "namesOnly");
        let merge_fixture: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(fixture_root.join("writer-merge/golden.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            merge_fixture["records"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["path"].as_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "another-game/foreign.pack",
                "existing-mod.pack",
                "new-vanilla.pack",
                "vanilla.pack",
            ]
        );
    }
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
