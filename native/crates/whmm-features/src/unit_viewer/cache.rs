//! The vanilla unit viewer core cache (S3c): the folded vanilla [`RawUnits`] (before any mod) in one zstd-compressed
//! JSON file, a new format. Valid for the same magic, [`CACHE_VERSION`], game, app version, schema hash and vanilla
//! table packs (resolved path, size, mtime); anything else, or a corrupt file, is a miss. Mods are never part of it,
//! so toggling one keeps it. Written with temp file + rename. Bump [`CACHE_VERSION`] whenever the extraction rules or
//! the shape of `RawUnits` change.
use super::extract::RawUnits;
use crate::skills::cache::CoreKey;
use serde::{Deserialize, Serialize};
use std::path::Path;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-UNITS-CORE";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;

#[derive(Serialize, Deserialize)]
struct Header {
    magic: String,
    version: u32,
    key: CoreKey,
}

#[derive(Serialize)]
struct FileOut<'a> {
    #[serde(flatten)]
    header: Header,
    core: &'a RawUnits,
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(flatten)]
    header: Header,
    core: RawUnits,
}

/// The cached vanilla core, if the file exists and matches `key` (and holds one chunk list per table).
pub fn load(path: &str, key: &CoreKey) -> Option<RawUnits> {
    let bytes = std::fs::read(path).ok()?;
    let json = zstd_codec::decompress(&bytes).ok()?;
    let file: FileIn = serde_json::from_slice(&json).ok()?;
    if file.header.magic != CACHE_MAGIC || file.header.version != CACHE_VERSION || file.header.key != *key {
        return None;
    }
    let valid = file.core.tables.len() == super::extract::UNIT_VIEWER_TABLES.len()
        && file.core.tables.iter().flatten().all(|c| c.cols.len() == c.data.len() && c.data.iter().all(|d| d.len() == c.rows));
    valid.then_some(file.core)
}

/// Writes the cache (temp file + rename).
pub fn save(path: &str, key: &CoreKey, core: &RawUnits) -> Result<(), String> {
    let out = FileOut { header: Header { magic: CACHE_MAGIC.to_string(), version: CACHE_VERSION, key: key.clone() }, core };
    let json = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
    let packed = zstd_codec::compress(&json, ZSTD_LEVEL)?;
    let target = Path::new(path);
    if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    static NEXT_TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let tmp = format!("{path}.tmp-{}-{}", std::process::id(), NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let written = std::fs::write(&tmp, &packed).and_then(|()| std::fs::rename(&tmp, target));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.to_string());
    }
    Ok(())
}
