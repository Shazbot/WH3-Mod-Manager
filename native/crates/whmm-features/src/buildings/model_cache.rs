//! The finished Buildings model on disk (S3d-2): the built data, the icon facts, the icon plan and the icon bytes for
//! ONE build signature (the latest), plus the merged table files and texts the data was built from, in one file, a new
//! format (`WHMM-BUILDINGS-MODEL`, version [`CACHE_VERSION`]). A warm start reads it before any table work. The key is
//! the build signature (game, language, schema hash, `db.pack`, frame pack, loc cache, the startpos rows and every
//! mod's path, order, size and mtime) and the app version; another magic or version, or a corrupt file, is a miss.
//! Written with temp file + rename. Bump [`CACHE_VERSION`] when the shape of the data or the assembly rules change.
//!
//! Layout: `u32` header length, the zstd JSON header (key, icon facts, icon plan, icon sizes), `u32` data length, the
//! zstd JSON text of the built data (a hit that only serves the text never parses it: [`PackedBlob`]), `u32` source
//! length, the zstd JSON of the merged tables and texts (only a rebuild with pending rows needs them: [`PackedBlob`]),
//! then the icon bytes one after the other (the sizes are in the header).
use super::extract::BUILDINGS_TABLES;
use super::icons::IconFacts;
use super::JsRecord;
use crate::ancillaries::cache::write_atomic;
use crate::icons::IconLoad;
use crate::unit_viewer::extract::Chunk;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use whmm_core::zstd_codec;

pub const CACHE_MAGIC: &str = "WHMM-BUILDINGS-MODEL";
pub const CACHE_VERSION: u32 = 1;
const ZSTD_LEVEL: i32 = 1;

/// An icon the plan names, with its bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct IconBytes {
    pub path: String,
    /// Shared with the icon registry.
    pub bytes: Arc<[u8]>,
}

/// zstd bytes of a JSON document, decoded on demand.
#[derive(Debug, Clone)]
pub struct PackedBlob(Vec<u8>);

impl PackedBlob {
    pub fn pack(json: &[u8]) -> Result<PackedBlob, String> {
        Ok(PackedBlob(zstd_codec::compress(json, ZSTD_LEVEL)?))
    }

    /// The JSON bytes, `None` when the blob is damaged.
    pub fn decode(&self) -> Option<Vec<u8>> {
        zstd_codec::decompress(&self.0).ok()
    }
}

/// The rows and texts a model was built from.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sources {
    pub tables: Vec<Vec<Chunk>>,
    pub localizations: HashMap<String, String>,
}

impl Sources {
    pub fn is_valid(&self) -> bool {
        self.tables.len() == BUILDINGS_TABLES.len()
            && self.tables.iter().flatten().all(|c| c.cols.len() == c.data.len() && c.data.iter().all(|d| d.len() == c.rows))
    }

    pub fn decode(blob: &PackedBlob) -> Option<Sources> {
        let sources: Sources = serde_json::from_slice(&blob.decode()?).ok()?;
        sources.is_valid().then_some(sources)
    }
}

#[derive(Serialize)]
struct SourcesOut<'a> {
    tables: &'a [Vec<Chunk>],
    localizations: &'a HashMap<String, String>,
}

/// What a hit gives back.
#[derive(Debug)]
pub struct CachedModel {
    pub facts: IconFacts,
    /// The merged `slot_templates_tables` rows (`readSaveForMap`).
    pub slot_templates: Vec<JsRecord<String>>,
    pub icon_load_plan: Vec<IconLoad>,
    pub icons: Vec<IconBytes>,
    pub data: PackedBlob,
    pub sources: PackedBlob,
}

#[derive(Serialize)]
struct HeaderOut<'a> {
    magic: &'a str,
    version: u32,
    signature: &'a str,
    app_version: &'a str,
    facts: &'a IconFacts,
    slot_templates: &'a [JsRecord<String>],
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
    facts: IconFacts,
    slot_templates: Vec<JsRecord<String>>,
    icon_load_plan: Vec<IconLoad>,
    icons: Vec<(String, usize)>,
}

fn read_u32(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn section(bytes: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let len = read_u32(bytes, at)?;
    let start = at.checked_add(4)?;
    let end = start.checked_add(len)?;
    Some((bytes.get(start..end)?, end))
}

/// The cached model, if the file exists and matches `signature` and `app_version`.
pub fn load(path: &str, signature: &str, app_version: &str) -> Option<CachedModel> {
    let bytes = std::fs::read(path).ok()?;
    let (header_bytes, header_end) = section(&bytes, 0)?;
    let json = zstd_codec::decompress(header_bytes).ok()?;
    // The header starts with these four fields (`HeaderOut`'s order): another signature is a miss without parsing the
    // rest.
    let prefix = serde_json::to_string(&HeaderKey { magic: CACHE_MAGIC, version: CACHE_VERSION, signature, app_version }).ok()?;
    if !json.starts_with(&prefix.as_bytes()[..prefix.len() - 1]) {
        return None;
    }
    let header: HeaderIn = serde_json::from_slice(&json).ok()?;
    if header.magic != CACHE_MAGIC || header.version != CACHE_VERSION || header.signature != signature || header.app_version != app_version {
        return None;
    }
    let (data, after_data) = section(&bytes, header_end)?;
    let (sources, mut offset) = section(&bytes, after_data)?;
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
        facts: header.facts,
        slot_templates: header.slot_templates,
        icon_load_plan: header.icon_load_plan,
        icons,
        data: PackedBlob(data.to_vec()),
        sources: PackedBlob(sources.to_vec()),
    })
}

/// Writes the cache (temp file + rename). `data_json` is the JSON text of the built data.
#[allow(clippy::too_many_arguments)]
pub fn save(
    path: &str,
    signature: &str,
    app_version: &str,
    facts: &IconFacts,
    slot_templates: &[JsRecord<String>],
    data_json: &str,
    tables: &[Vec<Chunk>],
    localizations: &HashMap<String, String>,
    icon_load_plan: &[IconLoad],
    icons: &[IconBytes],
) -> Result<(), String> {
    let header = HeaderOut {
        magic: CACHE_MAGIC,
        version: CACHE_VERSION,
        signature,
        app_version,
        facts,
        slot_templates,
        icon_load_plan,
        icons: icons.iter().map(|i| (i.path.as_str(), i.bytes.len())).collect(),
    };
    let header_packed = zstd_codec::compress(&serde_json::to_vec(&header).map_err(|e| e.to_string())?, ZSTD_LEVEL)?;
    let data_packed = PackedBlob::pack(data_json.as_bytes())?.0;
    let sources_packed = PackedBlob::pack(&serde_json::to_vec(&SourcesOut { tables, localizations }).map_err(|e| e.to_string())?)?.0;
    let mut out: Vec<u8> = Vec::with_capacity(12 + header_packed.len() + data_packed.len() + sources_packed.len() + icons.iter().map(|i| i.bytes.len()).sum::<usize>());
    for part in [&header_packed, &data_packed, &sources_packed] {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part);
    }
    for icon in icons {
        out.extend_from_slice(&icon.bytes);
    }
    write_atomic(path, &out)
}
