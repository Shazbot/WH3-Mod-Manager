//! The finished ancillaries model on disk (S3d-1): the built data, the captured texts, the origins, the icon plan and
//! the icon bytes for ONE build signature (the latest), in one file, a new format (`WHMM-ANCILLARIES-MODEL`, version
//! [`CACHE_VERSION`]). A warm start reads it before any table work. The key is the build signature (game, language,
//! schema hash, `db.pack`, loc cache and every mod's path, order, size and mtime) and the app version; another magic or
//! version, or a corrupt file, is a miss. Written with temp file + rename. Bump [`CACHE_VERSION`] when the shape of
//! [`AncillariesData`] or the assembly rules change.
//!
//! Layout: `u32` header length, the zstd JSON header (key, data, texts, origins, icon plan, icon sizes), `u32` table
//! blob length, the zstd JSON table files (only pending rows need them, so a hit does not decode them: [`PackedTables`]),
//! then the icon bytes one after the other (the sizes are in the header).
use super::assemble::AncillariesData;
use super::cache::write_atomic;
use super::extract::ANCILLARY_TABLES;
use crate::icons::IconLoad;
use crate::unit_viewer::extract::Chunk;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-ANCILLARIES-MODEL";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 1;

/// An icon the plan names, with its bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct IconBytes {
    pub path: String,
    /// Shared with the icon registry.
    pub bytes: Arc<[u8]>,
}

/// The table files of a loaded model, still compressed.
#[derive(Debug, Clone)]
pub struct PackedTables(Vec<u8>);

impl PackedTables {
    pub fn pack(tables: &[Vec<Chunk>]) -> Result<PackedTables, String> {
        let json = serde_json::to_vec(tables).map_err(|e| e.to_string())?;
        Ok(PackedTables(zstd_codec::compress(&json, ZSTD_LEVEL)?))
    }

    /// The table files, `None` when the blob is damaged.
    pub fn decode(&self) -> Option<Vec<Vec<Chunk>>> {
        let json = zstd_codec::decompress(&self.0).ok()?;
        let tables: Vec<Vec<Chunk>> = serde_json::from_slice(&json).ok()?;
        let valid = tables.len() == ANCILLARY_TABLES.len()
            && tables.iter().flatten().all(|c| c.cols.len() == c.data.len() && c.data.iter().all(|d| d.len() == c.rows));
        valid.then_some(tables)
    }
}

/// What a hit gives back.
#[derive(Debug)]
pub struct CachedModel {
    pub data: AncillariesData,
    pub localizations: HashMap<String, String>,
    pub origins: HashMap<String, String>,
    pub icon_load_plan: Vec<IconLoad>,
    pub icons: Vec<IconBytes>,
    pub tables: PackedTables,
}

#[derive(Serialize)]
struct HeaderOut<'a> {
    magic: &'a str,
    version: u32,
    signature: &'a str,
    app_version: &'a str,
    data: &'a AncillariesData,
    localizations: &'a HashMap<String, String>,
    origins: &'a HashMap<String, String>,
    icon_load_plan: &'a [IconLoad],
    icons: Vec<(&'a str, usize)>,
}

/// The leading fields of the header (the same order and names as [`HeaderOut`]).
#[derive(Serialize)]
struct HeaderKey<'a> {
    magic: &'a str,
    version: u32,
    signature: &'a str,
    app_version: &'a str,
}

#[derive(Deserialize)]
struct HeaderIn {
    magic: String,
    version: u32,
    signature: String,
    app_version: String,
    data: AncillariesData,
    localizations: HashMap<String, String>,
    origins: HashMap<String, String>,
    icon_load_plan: Vec<IconLoad>,
    icons: Vec<(String, usize)>,
}

fn read_u32(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The cached model, if the file exists and matches `signature` and `app_version`.
pub fn load(path: &str, signature: &str, app_version: &str) -> Option<CachedModel> {
    let bytes = std::fs::read(path).ok()?;
    let header_len = read_u32(&bytes, 0)?;
    let header_end = 4usize.checked_add(header_len)?;
    let json = zstd_codec::decompress(bytes.get(4..header_end)?).ok()?;
    // The header starts with these four fields (`HeaderOut`'s order): another signature is a miss without parsing the
    // rest (about 100 ms for a stale file, the case of every mod toggle).
    let prefix = serde_json::to_string(&HeaderKey { magic: CACHE_MAGIC, version: CACHE_VERSION, signature, app_version }).ok()?;
    if !json.starts_with(&prefix.as_bytes()[..prefix.len() - 1]) {
        return None;
    }
    let header: HeaderIn = serde_json::from_slice(&json).ok()?;
    if header.magic != CACHE_MAGIC || header.version != CACHE_VERSION || header.signature != signature || header.app_version != app_version {
        return None;
    }
    let tables_len = read_u32(&bytes, header_end)?;
    let tables_start = header_end.checked_add(4)?;
    let tables_end = tables_start.checked_add(tables_len)?;
    let tables = PackedTables(bytes.get(tables_start..tables_end)?.to_vec());
    let mut offset = tables_end;
    let mut icons = Vec::with_capacity(header.icons.len());
    for (path, len) in header.icons {
        let end = offset.checked_add(len)?;
        icons.push(IconBytes { path, bytes: bytes.get(offset..end)?.into() });
        offset = end;
    }
    if offset != bytes.len() {
        return None;
    }
    Some(CachedModel {
        data: header.data,
        localizations: header.localizations,
        origins: header.origins,
        icon_load_plan: header.icon_load_plan,
        icons,
        tables,
    })
}

/// Writes the cache (temp file + rename).
#[allow(clippy::too_many_arguments)]
pub fn save(
    path: &str,
    signature: &str,
    app_version: &str,
    data: &AncillariesData,
    localizations: &HashMap<String, String>,
    origins: &HashMap<String, String>,
    tables: &[Vec<Chunk>],
    icon_load_plan: &[IconLoad],
    icons: &[IconBytes],
) -> Result<(), String> {
    let header = HeaderOut {
        magic: CACHE_MAGIC,
        version: CACHE_VERSION,
        signature,
        app_version,
        data,
        localizations,
        origins,
        icon_load_plan,
        icons: icons.iter().map(|i| (i.path.as_str(), i.bytes.len())).collect(),
    };
    let header_packed = zstd_codec::compress(&serde_json::to_vec(&header).map_err(|e| e.to_string())?, ZSTD_LEVEL)?;
    let tables_packed = PackedTables::pack(tables)?.0;
    let mut out: Vec<u8> = Vec::with_capacity(8 + header_packed.len() + tables_packed.len() + icons.iter().map(|i| i.bytes.len()).sum::<usize>());
    out.extend_from_slice(&(header_packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&header_packed);
    out.extend_from_slice(&(tables_packed.len() as u32).to_le_bytes());
    out.extend_from_slice(&tables_packed);
    for icon in icons {
        out.extend_from_slice(&icon.bytes);
    }
    write_atomic(path, &out)
}
