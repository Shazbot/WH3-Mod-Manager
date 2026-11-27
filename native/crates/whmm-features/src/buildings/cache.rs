//! The vanilla Buildings core cache (S3d-2): the vanilla [`Source`] (table files and the loc entries captured from the
//! vanilla loc) and the building frame, before any mod, in one zstd-compressed JSON file, a new format
//! (`WHMM-BUILDINGS-CORE`). Valid for the same magic, [`CACHE_VERSION`], game, app version, schema hash and vanilla
//! packs (the table packs, the frame pack, then the vanilla loc cache; resolved path, size, mtime); anything else, or a
//! corrupt file, is a miss. Mods are never part of it. Written with temp file + rename. Bump [`CACHE_VERSION`]
//! whenever the extraction rules or the shape of the core change.
use super::extract::Source;
use crate::ancillaries::cache::write_atomic;
use crate::skills::cache::CoreKey;
use serde::{Deserialize, Serialize};
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-BUILDINGS-CORE";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 3;

/// The vanilla half of a build.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Core {
    pub source: Source,
    /// The vanilla construction-panel frame (base64 PNG).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub building_frame: Option<String>,
}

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
    core: &'a Core,
}

#[derive(Deserialize)]
struct FileIn {
    #[serde(flatten)]
    header: Header,
    core: Core,
}

/// The cached vanilla core, if the file exists and matches `key`.
pub fn load(path: &str, key: &CoreKey) -> Option<Core> {
    let bytes = std::fs::read(path).ok()?;
    let json = zstd_codec::decompress(&bytes).ok()?;
    let file: FileIn = serde_json::from_slice(&json).ok()?;
    if file.header.magic != CACHE_MAGIC || file.header.version != CACHE_VERSION || file.header.key != *key {
        return None;
    }
    file.core.source.is_valid().then_some(file.core)
}

/// Writes the cache (temp file + rename).
pub fn save(path: &str, key: &CoreKey, core: &Core) -> Result<(), String> {
    let out = FileOut { header: Header { magic: CACHE_MAGIC.to_string(), version: CACHE_VERSION, key: key.clone() }, core };
    let json = serde_json::to_vec(&out).map_err(|e| e.to_string())?;
    write_atomic(path, &zstd_codec::compress(&json, ZSTD_LEVEL)?)
}
