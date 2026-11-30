//! Reader for the vanilla localisation cache (`WLCC`). Port of `src/vanillaLocCache/read.ts` and `format.ts`.
//!
//! The format has no checksums, so TypeScript accepts any file whose header is valid and whose sections fit,
//! and reads garbage from a damaged one. This port keeps that: `open` is a miss exactly where
//! `openVanillaLocCache` returns `undefined`, and everything else is decoded with the same lenient arithmetic
//! (missing bytes read as 0, value ranges are clamped to the file like a `subarray`). Keys and lookups work on
//! UTF-16 code units, so binary search agrees with JavaScript string comparison on every key.
use std::path::Path;

use crate::vanilla_db_cache::decode::{front_coded_entries, front_coded_step};
use crate::vanilla_db_cache::reader::{ByteSource, FileSource, MemorySource, OpenFailure};
use crate::vanilla_db_cache::FRONT_CODED_CHECKPOINT_INTERVAL;

pub const HEADER_BYTES: usize = 36;
pub const FORMAT_VERSION: u32 = 4;
pub const UNKNOWN_ROW_INDEX: u32 = 0xffff_ffff;
const NO_SOURCE: u16 = 0xffff;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Header {
    count: u32,
    key_bytes_length: u32,
    checkpoint_count: u32,
    value_blob_length: u32,
    source_bytes_length: u32,
    source_checkpoint_count: u32,
    source_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocEntry {
    pub key: String,
    pub value: String,
    pub rank: u32,
    pub source_label: Option<String>,
    pub row_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocEntryInfo {
    pub value: String,
    pub source_label: Option<String>,
    pub row_index: u32,
}

pub struct VanillaLocCache {
    source: Box<dyn ByteSource>,
    count: u32,
    key_bytes: Vec<u8>,
    key_checkpoints: Vec<u32>,
    value_offsets: Vec<u32>,
    value_blob_offset: u64,
    source_labels: Vec<String>,
    source_ids: Vec<u16>,
    row_indices: Vec<u32>,
    complete_provenance: bool,
}

fn u32_at(bytes: &[u8], index: usize) -> u32 {
    u32::from_le_bytes(bytes[index * 4..index * 4 + 4].try_into().expect("4 bytes"))
}

/// A section read; a short read means the file changed under us, which TypeScript would not notice either.
fn read_section(source: &dyn ByteSource, offset: u64, len: u64) -> Result<Vec<u8>, OpenFailure> {
    let len = usize::try_from(len).map_err(|_| OpenFailure::miss("section larger than memory"))?;
    source.read_at(offset, len).map_err(|_| OpenFailure::miss("file shorter than its header says"))
}

impl VanillaLocCache {
    pub fn open_path(path: &Path) -> Result<Self, OpenFailure> {
        let source = FileSource::open(path).map_err(|e| OpenFailure::Io(e.to_string()))?;
        Self::open(Box::new(source))
    }

    pub fn open_bytes(bytes: Vec<u8>) -> Result<Self, OpenFailure> {
        Self::open(Box::new(MemorySource(bytes)))
    }

    /// `openVanillaLocCache`.
    pub fn open(source: Box<dyn ByteSource>) -> Result<Self, OpenFailure> {
        let head_len = (source.size() as usize).min(HEADER_BYTES);
        let head = read_section(source.as_ref(), 0, head_len as u64)?;
        if head.len() < HEADER_BYTES || &head[0..4] != b"WLCC" {
            return Err(OpenFailure::miss("not a WLCC cache"));
        }
        if u32_at(&head, 1) != FORMAT_VERSION {
            return Err(OpenFailure::miss("unsupported WLCC format version"));
        }
        let header = Header {
            count: u32_at(&head, 2),
            key_bytes_length: u32_at(&head, 3),
            checkpoint_count: u32_at(&head, 4),
            value_blob_length: u32_at(&head, 5),
            source_bytes_length: u32_at(&head, 6),
            source_checkpoint_count: u32_at(&head, 7),
            source_count: u32_at(&head, 8),
        };

        let count = u64::from(header.count);
        let key_bytes_offset = HEADER_BYTES as u64;
        let checkpoints_offset = key_bytes_offset + u64::from(header.key_bytes_length);
        let value_offsets_offset = checkpoints_offset + u64::from(header.checkpoint_count) * 4;
        let value_blob_offset = value_offsets_offset + (count + 1) * 4;
        let source_bytes_offset = value_blob_offset + u64::from(header.value_blob_length);
        let source_checkpoints_offset = source_bytes_offset + u64::from(header.source_bytes_length);
        let source_ids_offset = source_checkpoints_offset + u64::from(header.source_checkpoint_count) * 4;
        let row_indices_offset = source_ids_offset + count * 2;
        let required_size = row_indices_offset + count * 4;
        if source.size() < required_size {
            return Err(OpenFailure::miss("file truncated"));
        }

        let key_bytes = read_section(source.as_ref(), key_bytes_offset, u64::from(header.key_bytes_length))?;
        let checkpoint_bytes = read_section(source.as_ref(), checkpoints_offset, u64::from(header.checkpoint_count) * 4)?;
        let offset_bytes = read_section(source.as_ref(), value_offsets_offset, (count + 1) * 4)?;
        let source_bytes = read_section(source.as_ref(), source_bytes_offset, u64::from(header.source_bytes_length))?;
        let source_id_bytes = read_section(source.as_ref(), source_ids_offset, count * 2)?;
        let row_index_bytes = read_section(source.as_ref(), row_indices_offset, count * 4)?;

        let key_checkpoints: Vec<u32> = (0..header.checkpoint_count as usize).map(|i| u32_at(&checkpoint_bytes, i)).collect();
        let value_offsets: Vec<u32> = (0..=header.count as usize).map(|i| u32_at(&offset_bytes, i)).collect();
        let source_ids: Vec<u16> = source_id_bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let row_indices: Vec<u32> = (0..header.count as usize).map(|i| u32_at(&row_index_bytes, i)).collect();

        // Ids are u16 with 0xffff meaning none, so labels past 65534 can never be referenced. Decoding only that
        // many is exact and keeps a hostile `sourceCount` from looping for billions of entries.
        let label_count = (header.source_count as usize).min(NO_SOURCE as usize);
        let mut source_labels: Vec<String> = Vec::with_capacity(label_count.min(source_bytes.len() + 1));
        front_coded_entries(&source_bytes, label_count, |_, units| source_labels.push(String::from_utf16_lossy(units)));
        // `sourceCount` entries exist as far as the loop is concerned; ids at or past it are `undefined`.
        let known_labels = (header.source_count as usize).min(source_labels.len());
        source_labels.truncate(known_labels);

        let label_of = |id: u16| -> Option<&String> {
            if id == NO_SOURCE { None } else { source_labels.get(id as usize) }
        };
        let complete_provenance =
            (0..header.count as usize).all(|i| label_of(source_ids[i]).is_some() && row_indices[i] != UNKNOWN_ROW_INDEX);

        Ok(Self {
            source,
            count: header.count,
            key_bytes,
            key_checkpoints,
            value_offsets,
            value_blob_offset,
            source_labels,
            source_ids,
            row_indices,
            complete_provenance,
        })
    }

    pub fn count(&self) -> u32 {
        self.count
    }

    pub fn has_complete_provenance(&self) -> bool {
        self.complete_provenance
    }

    fn source_label(&self, rank: usize) -> Option<String> {
        let id = self.source_ids[rank];
        if id == NO_SOURCE { None } else { self.source_labels.get(id as usize).cloned() }
    }

    // -- front coded keys (`readFrontCodedEntry`, `findFrontCodedLowerBound`, `findFrontCodedRank`) -------------

    fn checkpoint(&self, chunk: usize) -> Option<usize> {
        self.key_checkpoints.get(chunk).map(|&c| c as usize)
    }

    /// The value at a rank, decoded from the start of its chunk.
    fn key_at(&self, rank: usize) -> Vec<u16> {
        let chunk_start = rank / FRONT_CODED_CHECKPOINT_INTERVAL * FRONT_CODED_CHECKPOINT_INTERVAL;
        let mut offset = self.checkpoint(chunk_start / FRONT_CODED_CHECKPOINT_INTERVAL);
        let mut value = Vec::new();
        for _ in chunk_start..=rank {
            offset = front_coded_step(&self.key_bytes, offset, &mut value);
        }
        value
    }

    fn lower_bound(&self, target: &[u16]) -> usize {
        let count = self.count as usize;
        if count == 0 {
            return 0;
        }
        let mut low_chunk = 0usize;
        let mut high_chunk = self.key_checkpoints.len();
        while low_chunk < high_chunk {
            let mid = (low_chunk + high_chunk) >> 1;
            let chunk_start_value = self.key_at(mid * FRONT_CODED_CHECKPOINT_INTERVAL);
            if chunk_start_value.as_slice() < target {
                low_chunk = mid + 1;
            } else {
                high_chunk = mid;
            }
        }
        let search_chunk = low_chunk.saturating_sub(1);
        let scan_start = search_chunk * FRONT_CODED_CHECKPOINT_INTERVAL;
        let scan_end = count.min(scan_start + FRONT_CODED_CHECKPOINT_INTERVAL);
        let mut offset = self.checkpoint(search_chunk);
        let mut value = Vec::new();
        for rank in scan_start..scan_end {
            offset = front_coded_step(&self.key_bytes, offset, &mut value);
            if value.as_slice() >= target {
                return rank;
            }
        }
        scan_end
    }

    fn find_rank(&self, key: &[u16]) -> Option<usize> {
        let rank = self.lower_bound(key);
        if rank >= self.count as usize {
            return None;
        }
        (self.key_at(rank) == key).then_some(rank)
    }

    // -- values ----------------------------------------------------------------------------------------------------

    /// `decodeValueAt`: the range is clamped to the file like `Uint8Array.subarray` (a negative length is empty).
    fn value_at(&self, rank: usize) -> Result<String, String> {
        let start = u64::from(self.value_offsets[rank]);
        let end = u64::from(self.value_offsets[rank + 1]);
        if end <= start {
            return Ok(String::new());
        }
        let position = self.value_blob_offset + start;
        let size = self.source.size();
        if position >= size {
            return Ok(String::new());
        }
        let length = (end - start).min(size - position) as usize;
        let bytes = self.source.read_at(position, length).map_err(|e| format!("vanilla loc cache read failed: {e}"))?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    /// `get`: `Ok(None)` when the key is not in the cache.
    pub fn get(&self, key: &str) -> Result<Option<String>, String> {
        self.get_utf16(&key.encode_utf16().collect::<Vec<_>>())
    }

    /// Looks up the original UTF-16 code units, including lone surrogates.
    pub fn get_utf16(&self, key: &[u16]) -> Result<Option<String>, String> {
        match self.find_rank(key) {
            Some(rank) => self.value_at(rank).map(Some),
            None => Ok(None),
        }
    }

    /// `getEntry`.
    pub fn get_entry(&self, key: &str) -> Result<Option<LocEntryInfo>, String> {
        let Some(rank) = self.find_rank(&key.encode_utf16().collect::<Vec<_>>()) else { return Ok(None) };
        Ok(Some(LocEntryInfo {
            value: self.value_at(rank)?,
            source_label: self.source_label(rank),
            row_index: self.row_indices[rank],
        }))
    }

    /// `forEachEntry`: one linear walk in rank order (keys decode forward from byte 0, values are read in batches of at
    /// most `batch_bytes`). `visit(key, value, rank, source label, row index)` returns `false` to stop. `entries` decodes
    /// from the start for every page, so it is quadratic over a whole walk; this one is linear.
    pub fn for_each_entry(
        &self,
        batch_bytes: u64,
        mut visit: impl FnMut(&[u16], &str, u32, Option<&str>, u32) -> bool,
    ) -> Result<(), String> {
        let count = self.count as usize;
        if count == 0 {
            return Ok(());
        }
        let safe_batch = batch_bytes.max(1);
        let mut key_offset = Some(0usize);
        let mut key: Vec<u16> = Vec::new();
        let mut batch_start = 0usize;
        while batch_start < count {
            let mut batch_end = batch_start + 1;
            while batch_end < count
                && i64::from(self.value_offsets[batch_end + 1]) - i64::from(self.value_offsets[batch_start]) <= safe_batch as i64
            {
                batch_end += 1;
            }
            // One contiguous read when the batch's offsets are ascending and inside the file; otherwise value by value.
            let slice = &self.value_offsets[batch_start..=batch_end];
            let first = u64::from(slice[0]);
            let last = u64::from(slice[slice.len() - 1]);
            let ascending = slice.windows(2).all(|w| w[0] <= w[1]);
            let blob = if ascending && self.value_blob_offset + last <= self.source.size() {
                Some(self.source.read_at(self.value_blob_offset + first, (last - first) as usize).map_err(|e| format!("vanilla loc cache read failed: {e}"))?)
            } else {
                None
            };
            for rank in batch_start..batch_end {
                key_offset = front_coded_step(&self.key_bytes, key_offset, &mut key);
                let value = match &blob {
                    Some(bytes) => {
                        let start = (u64::from(self.value_offsets[rank]) - first) as usize;
                        let stop = (u64::from(self.value_offsets[rank + 1]) - first) as usize;
                        String::from_utf8_lossy(&bytes[start..stop]).into_owned()
                    }
                    None => self.value_at(rank)?,
                };
                let id = self.source_ids[rank];
                let label = if id == NO_SOURCE { None } else { self.source_labels.get(id as usize).map(String::as_str) };
                if !visit(&key, &value, rank as u32, label, self.row_indices[rank]) {
                    return Ok(());
                }
            }
            batch_start = batch_end;
        }
        Ok(())
    }

    /// Entries `[offset, offset + limit)` in key order (the order `forEachEntry` visits).
    pub fn entries(&self, offset: usize, limit: usize) -> Result<Vec<LocEntry>, String> {
        let count = self.count as usize;
        let end = offset.saturating_add(limit).min(count);
        if offset >= end {
            return Ok(Vec::new());
        }
        // Keys decode forward from byte 0 like `iterateFrontCodedEntries`, not from a checkpoint, so a damaged
        // checkpoint table cannot make a page differ from the full walk.
        let mut key_offset = Some(0usize);
        let mut key: Vec<u16> = Vec::new();

        // One contiguous read when the page's value offsets are ascending and inside the blob.
        let slice = &self.value_offsets[offset..=end];
        let blob = if slice.windows(2).all(|w| w[0] <= w[1]) {
            let first = u64::from(slice[0]);
            let last = u64::from(slice[slice.len() - 1]);
            let position = self.value_blob_offset + first;
            (position + (last - first) <= self.source.size())
                .then(|| self.source.read_at(position, (last - first) as usize).ok().map(|bytes| (first, bytes)))
                .flatten()
        } else {
            None
        };

        let mut out = Vec::with_capacity(end - offset);
        for rank in 0..end {
            key_offset = front_coded_step(&self.key_bytes, key_offset, &mut key);
            if rank < offset {
                continue;
            }
            let value = match &blob {
                Some((first, bytes)) => {
                    let start = (u64::from(self.value_offsets[rank]) - first) as usize;
                    let stop = (u64::from(self.value_offsets[rank + 1]) - first) as usize;
                    String::from_utf8_lossy(&bytes[start..stop]).into_owned()
                }
                None => self.value_at(rank)?,
            };
            out.push(LocEntry {
                key: String::from_utf16_lossy(&key),
                value,
                rank: rank as u32,
                source_label: self.source_label(rank),
                row_index: self.row_indices[rank],
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla_db_cache::{build_front_coded_block, checkpoint_bytes};

    fn units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// (key, value, source label, row index); sorted by UTF-16 code units here.
    fn assemble(entries: &[(&str, &str, Option<&str>, u32)]) -> Vec<u8> {
        let mut sorted: Vec<_> = entries.to_vec();
        sorted.sort_by_key(|(key, ..)| units(key));
        let keys: Vec<Vec<u16>> = sorted.iter().map(|(k, ..)| units(k)).collect();
        let key_block = build_front_coded_block(&keys);
        let mut labels: Vec<Vec<u16>> = sorted.iter().filter_map(|(_, _, l, _)| l.map(units)).collect();
        labels.sort();
        labels.dedup();
        let label_block = build_front_coded_block(&labels);
        let value_blob: usize = sorted.iter().map(|(_, v, ..)| v.len()).sum();
        let mut out = b"WLCC".to_vec();
        for n in [
            4,
            sorted.len() as u32,
            key_block.bytes.len() as u32,
            key_block.checkpoints.len() as u32,
            value_blob as u32,
            label_block.bytes.len() as u32,
            label_block.checkpoints.len() as u32,
            labels.len() as u32,
        ] {
            out.extend_from_slice(&n.to_le_bytes());
        }
        out.extend_from_slice(&key_block.bytes);
        out.extend_from_slice(&checkpoint_bytes(&key_block.checkpoints));
        let mut cursor = 0u32;
        for (_, value, ..) in &sorted {
            out.extend_from_slice(&cursor.to_le_bytes());
            cursor += value.len() as u32;
        }
        out.extend_from_slice(&cursor.to_le_bytes());
        for (_, value, ..) in &sorted {
            out.extend_from_slice(value.as_bytes());
        }
        out.extend_from_slice(&label_block.bytes);
        out.extend_from_slice(&checkpoint_bytes(&label_block.checkpoints));
        for (_, _, label, _) in &sorted {
            let id = label.map_or(0xffff, |l| labels.iter().position(|x| *x == units(l)).unwrap() as u16);
            out.extend_from_slice(&id.to_le_bytes());
        }
        for (.., row) in &sorted {
            out.extend_from_slice(&row.to_le_bytes());
        }
        out
    }

    const ASTRAL: &str = "\u{1F600}";
    const BMP_HIGH: &str = "\u{FF61}";

    #[test]
    fn hand_computed_two_entry_cache() {
        // keys "a", "b"; values "x", "yz"; no sources (id 0xffff), unknown rows
        let mut bytes = b"WLCC".to_vec();
        for n in [4u32, 2, 6, 1, 3, 0, 0, 0] {
            bytes.extend_from_slice(&n.to_le_bytes());
        }
        bytes.extend_from_slice(&[0, 1, b'a', 0, 1, b'b']); // keys: shared 0 each (no sharing at chunk start; "b" shares nothing)
        bytes.extend_from_slice(&0u32.to_le_bytes()); // checkpoint
        for o in [0u32, 1, 3] {
            bytes.extend_from_slice(&o.to_le_bytes());
        }
        bytes.extend_from_slice(b"xyz");
        bytes.extend_from_slice(&[0xff, 0xff, 0xff, 0xff]); // ids
        bytes.extend_from_slice(&[0xff; 8]); // rows
        let cache = VanillaLocCache::open_bytes(bytes).unwrap();
        assert_eq!(cache.count(), 2);
        assert!(!cache.has_complete_provenance());
        assert_eq!(cache.get("a").unwrap().as_deref(), Some("x"));
        assert_eq!(cache.get("b").unwrap().as_deref(), Some("yz"));
        assert_eq!(cache.get("c").unwrap(), None);
        let entry = cache.get_entry("b").unwrap().unwrap();
        assert_eq!((entry.source_label, entry.row_index), (None, UNKNOWN_ROW_INDEX));
    }

    #[test]
    fn for_each_entry_walks_linearly_in_rank_order_with_any_batch_size() {
        let mut entries: Vec<(String, String, Option<&str>, u32)> = vec![
            (format!("astral_{ASTRAL}"), "a\u{feff}stral".into(), Some("p\0a.loc"), 1),
            (format!("bmp_{BMP_HIGH}"), "bmp".into(), None, 2),
            ("empty_value".into(), "".into(), Some("p\0b.loc"), 4),
        ];
        for i in 0..40 {
            entries.push((format!("k{i:03}"), format!("value {i}"), Some("p\0c.loc"), 10 + i));
        }
        let borrowed: Vec<(&str, &str, Option<&str>, u32)> =
            entries.iter().map(|(k, v, l, r)| (k.as_str(), v.as_str(), *l, *r)).collect();
        let cache = VanillaLocCache::open_bytes(assemble(&borrowed)).unwrap();
        let expected = cache.entries(0, usize::MAX).unwrap();
        assert_eq!(expected.len(), entries.len());
        for batch in [1u64, 7, 64, 1 << 20] {
            let mut seen = Vec::new();
            cache
                .for_each_entry(batch, |key, value, rank, label, row| {
                    seen.push(LocEntry {
                        key: String::from_utf16_lossy(key),
                        value: value.to_string(),
                        rank,
                        source_label: label.map(str::to_string),
                        row_index: row,
                    });
                    true
                })
                .unwrap();
            assert_eq!(seen, expected, "batch {batch}");
        }
        // returning false stops the walk
        let mut count = 0;
        cache.for_each_entry(16, |_, _, _, _, _| { count += 1; count < 5 }).unwrap();
        assert_eq!(count, 5);
        // a BOM in a value is kept (the TypeScript decoder uses ignoreBOM)
        assert!(expected.iter().any(|e| e.value == "a\u{feff}stral"));
    }

    #[test]
    fn lookups_agree_with_utf16_order_for_every_key() {
        let mut entries: Vec<(String, String, Option<&str>, u32)> = vec![
            ("shared_key".into(), "v".into(), Some("p\0a.loc"), 0),
            (format!("astral_{ASTRAL}"), "astral".into(), Some("p\0a.loc"), 1),
            (format!("bmp_{BMP_HIGH}"), "bmp".into(), Some("p\0b.loc"), 2),
            ("unicode_ключ_日本".into(), "値 ✓ ñ".into(), Some("p\0b.loc"), 3),
            ("empty_value".into(), "".into(), Some("p\0b.loc"), 4),
        ];
        for i in 0..300 {
            entries.push((format!("many_prefix_{:04}_{i}", i / 3), format!("v{i}"), Some("p\0c.loc"), 10 + i));
        }
        let borrowed: Vec<(&str, &str, Option<&str>, u32)> =
            entries.iter().map(|(k, v, l, r)| (k.as_str(), v.as_str(), *l, *r)).collect();
        let cache = VanillaLocCache::open_bytes(assemble(&borrowed)).unwrap();
        assert_eq!(cache.count() as usize, entries.len());
        assert!(cache.has_complete_provenance());
        for (key, value, label, row) in &entries {
            let entry = cache.get_entry(key).unwrap().unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(&entry.value, value);
            assert_eq!(entry.source_label.as_deref(), *label);
            assert_eq!(entry.row_index, *row);
        }
        for absent in ["", "zzz", "astral_", "bmp_", "many_prefix_0000", "shared_key\u{0}", "\u{FFFF}"] {
            assert_eq!(cache.get(absent).unwrap(), None, "{absent:?}");
        }
        // iteration is UTF-16 sorted: U+FF61 sorts before the surrogate pair
        let page = cache.entries(0, 10_000).unwrap();
        let keys: Vec<Vec<u16>> = page.iter().map(|e| units(&e.key)).collect();
        assert!(keys.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(page.len(), entries.len());
        // pagination agrees with the full walk
        let mut stitched = Vec::new();
        let mut offset = 0;
        loop {
            let chunk = cache.entries(offset, 70).unwrap();
            if chunk.is_empty() {
                break;
            }
            offset += chunk.len();
            stitched.extend(chunk);
        }
        assert_eq!(stitched, page);
        assert!(page.iter().enumerate().all(|(i, e)| e.rank as usize == i));
    }

    #[test]
    fn misses_match_open_vanilla_loc_cache() {
        let good = assemble(&[("a", "x", Some("s"), 0)]);
        assert!(VanillaLocCache::open_bytes(good.clone()).is_ok());
        for bytes in [vec![], vec![0; 36], good[..35].to_vec(), good[..good.len() - 1].to_vec(), {
            let mut v = good.clone();
            v[4] = 3;
            v
        }] {
            assert!(matches!(VanillaLocCache::open_bytes(bytes), Err(OpenFailure::Miss(_))));
        }
    }

    #[test]
    fn incomplete_provenance_is_reported() {
        let cache = VanillaLocCache::open_bytes(assemble(&[("a", "x", Some("s"), 0), ("b", "y", None, 1)])).unwrap();
        assert!(!cache.has_complete_provenance());
        let cache = VanillaLocCache::open_bytes(assemble(&[("a", "x", Some("s"), UNKNOWN_ROW_INDEX)])).unwrap();
        assert!(!cache.has_complete_provenance());
    }

    #[test]
    fn empty_cache_opens() {
        let cache = VanillaLocCache::open_bytes(assemble(&[])).unwrap();
        assert_eq!(cache.count(), 0);
        assert!(cache.has_complete_provenance());
        assert_eq!(cache.get("a").unwrap(), None);
        assert!(cache.entries(0, 10).unwrap().is_empty());
    }
}
