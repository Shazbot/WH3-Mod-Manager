//! Builder for the vanilla localisation cache (`WLCC`). Port of `readExactVanillaLocEntries`
//! (`src/vanillaLocCache/exactSource.ts`) and `buildVanillaLocCacheBytes` (`build.ts`).
//!
//! The format has no compression step, so Rust returns the whole file. TypeScript still decides
//! the pack set and the per-pack file order (ICU collation) and passes both in.

pub mod reader;

use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

use crate::codec_bench::default_threads;
use crate::db::{parse_loc_table, CellValue};
use crate::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use crate::vanilla_db_cache::{build_front_coded_block, checkpoint_bytes};

const MAGIC: &[u8; 4] = b"WLCC";
const VERSION: u32 = 4;
const HEADER_BYTES: usize = 36;
const MAX_LOGICAL_PAYLOAD_BYTES: u64 = 256 * 1024 * 1024;

/// One loc pack and its loc entry names in the order TypeScript chose.
#[derive(Debug, Clone)]
pub struct LocPackSpec {
    /// Resolved pack path: used to open the pack and as the source label prefix.
    pub path: String,
    pub entries: Vec<String>,
}

#[derive(Debug)]
pub enum LocBuildError {
    Canceled,
    Failed(String),
}

pub struct LocBuildOutput {
    pub bytes: Vec<u8>,
    /// Winning keys.
    pub count: usize,
}

struct Row {
    key: Vec<u16>,
    value: Vec<u16>,
    row_index: u32,
}

struct FileRows {
    label: String,
    rows: Vec<Row>,
}

fn read_file(reader: &PackReader, index: usize, name: &str, pack_path: &str) -> Result<FileRows, String> {
    let payload = reader.read_payload(index, MAX_LOGICAL_PAYLOAD_BYTES).map_err(|e| e.0)?;
    let parsed = parse_loc_table(&payload).map_err(|e| e.0)?;
    let mut rows = Vec::with_capacity(parsed.rows.len());
    for (row_index, row) in parsed.rows.iter().enumerate() {
        let (Some(CellValue::StringU16(key)), Some(CellValue::StringU16(value))) =
            (row.first().map(|c| &c.value), row.get(1).map(|c| &c.value))
        else {
            return Err(format!("Invalid LOC row {row_index} in {name} from {pack_path}"));
        };
        rows.push(Row { key: key.clone(), value: value.clone(), row_index: row_index as u32 });
    }
    Ok(FileRows { label: format!("{pack_path}\0{name}"), rows })
}

fn well_formed(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).all(|r| r.is_ok())
}

fn u16_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.encode_utf16().cmp(b.encode_utf16())
}

pub fn build_vanilla_loc_cache(
    game: PackGame,
    packs: &[LocPackSpec],
    threads: Option<usize>,
    cancel: &AtomicBool,
) -> Result<LocBuildOutput, LocBuildError> {
    let fail = |m: String| LocBuildError::Failed(m);
    let mut readers = Vec::with_capacity(packs.len());
    // (reader index, entry index, entry name)
    let mut jobs: Vec<(usize, usize, &str)> = Vec::new();
    for (pack_index, pack) in packs.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(LocBuildError::Canceled);
        }
        let reader = PackReader::open(&pack.path, game, DEFAULT_MAX_INDEX_BYTES).map_err(|e| fail(e.0))?;
        let mut by_name: HashMap<&str, usize> = HashMap::new();
        for (i, entry) in reader.index().entries.iter().enumerate() {
            by_name.entry(entry.name.as_str()).or_insert(i);
        }
        for name in &pack.entries {
            let Some(&index) = by_name.get(name.as_str()) else {
                return Err(fail(format!("Pack {} has no entry {name}", pack.path)));
            };
            jobs.push((pack_index, index, name));
        }
        drop(by_name);
        readers.push(reader);
    }

    let pool = rayon::ThreadPoolBuilder::new()
        .num_threads(threads.unwrap_or_else(default_threads).clamp(1, jobs.len().max(1)))
        .thread_name(|i| format!("whmm-loccache-{i}"))
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let files: Vec<FileRows> = pool.install(|| {
        jobs.par_iter()
            .map(|(pack_index, index, name)| {
                if cancel.load(Ordering::Relaxed) {
                    return Err(LocBuildError::Canceled);
                }
                read_file(&readers[*pack_index], *index, name, &packs[*pack_index].path).map_err(LocBuildError::Failed)
            })
            .collect::<Result<Vec<_>, LocBuildError>>()
    })?;
    drop(readers);

    // Last wins. Strings must be well formed UTF-16, empty keys included (TypeScript throws before skipping them).
    let mut labels: Vec<&str> = Vec::new();
    let mut by_key: HashMap<&[u16], (&[u16], usize, u32)> = HashMap::new();
    for (label_id, file) in files.iter().enumerate() {
        labels.push(&file.label);
        for row in &file.rows {
            if !well_formed(&row.key) || !well_formed(&row.value) {
                return Err(fail("Vanilla loc cache strings must contain well-formed UTF-16".to_string()));
            }
            if !row.key.is_empty() {
                by_key.insert(&row.key, (&row.value, label_id, row.row_index));
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(LocBuildError::Canceled);
    }

    let mut keys: Vec<&[u16]> = by_key.keys().copied().collect();
    keys.sort_unstable();
    let key_block = build_front_coded_block(&keys);

    let used_labels: BTreeSet<usize> = keys.iter().map(|k| by_key[k].1).collect();
    let mut source_labels: Vec<&str> = used_labels.iter().map(|i| labels[*i]).collect();
    source_labels.sort_by(|a, b| u16_cmp(a, b));
    source_labels.dedup();
    let source_units: Vec<Vec<u16>> = source_labels.iter().map(|s| s.encode_utf16().collect()).collect();
    let source_block = build_front_coded_block(&source_units);
    let source_id: HashMap<&str, usize> = source_labels.iter().enumerate().map(|(i, s)| (*s, i)).collect();

    let count = keys.len();
    let values: Vec<String> = keys.iter().map(|k| String::from_utf16_lossy(by_key[k].0)).collect();
    let value_blob_length: usize = values.iter().map(String::len).sum();

    let key_checkpoints = checkpoint_bytes(&key_block.checkpoints);
    let source_checkpoints = checkpoint_bytes(&source_block.checkpoints);
    let mut out = Vec::with_capacity(
        HEADER_BYTES
            + key_block.bytes.len()
            + key_checkpoints.len()
            + (count + 1) * 4
            + value_blob_length
            + source_block.bytes.len()
            + source_checkpoints.len()
            + count * 6,
    );
    out.extend_from_slice(MAGIC);
    for n in [
        VERSION,
        count as u32,
        key_block.bytes.len() as u32,
        key_block.checkpoints.len() as u32,
        value_blob_length as u32,
        source_block.bytes.len() as u32,
        source_block.checkpoints.len() as u32,
        source_labels.len() as u32,
    ] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&key_block.bytes);
    out.extend_from_slice(&key_checkpoints);
    let mut cursor = 0u32;
    for value in &values {
        out.extend_from_slice(&cursor.to_le_bytes());
        cursor = cursor.wrapping_add(value.len() as u32);
    }
    out.extend_from_slice(&cursor.to_le_bytes());
    for value in &values {
        out.extend_from_slice(value.as_bytes());
    }
    out.extend_from_slice(&source_block.bytes);
    out.extend_from_slice(&source_checkpoints);
    for key in &keys {
        let id = source_id[labels[by_key[key].1]];
        out.extend_from_slice(&(id as u16).to_le_bytes());
    }
    for key in &keys {
        out.extend_from_slice(&by_key[key].2.to_le_bytes());
    }
    Ok(LocBuildOutput { bytes: out, count })
}
