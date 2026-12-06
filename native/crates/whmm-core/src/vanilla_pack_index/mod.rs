//! Reader for the vanilla pack index (`WVPI`): which vanilla pack wins for each vanilla file path. Port of the read
//! half of `src/vanillaPackIndex/format.ts` (`decodeVanillaPackIndex`, `isVanillaPackIndexCurrent` and the queries)
//! and of the pure helpers in `select.ts`. The builder and encoder preserve the same v2 wire format.
//!
//! The decoded layout stays resident the way TypeScript holds it: one front-coded byte block (binary searchable,
//! never expanded), the checkpoint array, one `u16` pack id per rank and the pack names. Paths are UTF-16 code unit
//! sequences because TypeScript compares and slices JS strings; results cross to JSON as well formed strings.
use std::path::Path;

use serde_json::Value;

use crate::vanilla_db_cache::reader::OpenFailure;

pub mod block;
pub mod build;
pub mod query;
#[cfg(test)]
mod tests;

pub use block::FrontCodedBlock;
pub use query::*;

const MAGIC: u32 = 0x5756_5049;
pub const FORMAT_VERSION: u32 = 2;
pub const HEADER_BYTES: usize = 32;

/// `VanillaPackIndexIdentity`, as asked for by `isVanillaPackIndexCurrent`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackIndexIdentity {
    pub game: String,
    pub data_folder: String,
    pub manifest_size: f64,
    pub manifest_mtime_ms: f64,
    pub pack_count: f64,
}

pub struct VanillaPackIndex {
    /// The identity JSON as stored (any JSON value is accepted, like `JSON.parse`).
    identity: Value,
    block: FrontCodedBlock,
    pack_id_by_rank: Vec<u16>,
    pack_names: Vec<String>,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

/// `normalizeVanillaPackPath` on code units: `/` becomes `\`, then JS `toLowerCase()`.
pub fn normalize_path(path: &str) -> Vec<u16> {
    lower_units(&path.replace('/', "\\").encode_utf16().collect::<Vec<u16>>())
}

/// JS `String.prototype.toLowerCase` over code units. Lone surrogates pass through untouched (and, being neither
/// cased nor case-ignorable, they end the final-sigma context like the spec says), so well formed runs are
/// lowercased on their own.
pub fn lower_units(units: &[u16]) -> Vec<u16> {
    if units.iter().all(|&u| u < 0x80) {
        return units.iter().map(|&u| if (0x41..=0x5a).contains(&u) { u + 32 } else { u }).collect();
    }
    let mut out = Vec::with_capacity(units.len());
    let mut run = String::new();
    let flush = |run: &mut String, out: &mut Vec<u16>| {
        if !run.is_empty() {
            out.extend(run.to_lowercase().encode_utf16());
            run.clear();
        }
    };
    for decoded in char::decode_utf16(units.iter().copied()) {
        match decoded {
            Ok(c) => run.push(c),
            Err(lone) => {
                flush(&mut run, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// A string for JSON: lone surrogates cannot cross, they become U+FFFD.
pub fn units_to_string(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

impl VanillaPackIndex {
    /// Reads the file the store writes: zstd of the encoded index. A missing file is a miss (TypeScript's store
    /// treats "missing or unreadable" as the normal first run), a file that does not decompress is a miss.
    pub fn open_path(path: &Path) -> Result<Self, OpenFailure> {
        let compressed = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(OpenFailure::miss("file not found")),
            Err(e) => return Err(OpenFailure::Io(e.to_string())),
        };
        let bytes = crate::zstd_codec::decompress(&compressed).map_err(|e| OpenFailure::miss(format!("zstd: {e}")))?;
        Self::open_bytes(&bytes)
    }

    /// `decodeVanillaPackIndex` on the uncompressed bytes.
    pub fn open_bytes(bytes: &[u8]) -> Result<Self, OpenFailure> {
        let miss = |reason: &str| Err(OpenFailure::miss(reason));
        if bytes.len() < HEADER_BYTES {
            return miss("shorter than the header");
        }
        if u32_at(bytes, 0) != MAGIC {
            return miss("not a WVPI index");
        }
        if u32_at(bytes, 4) != FORMAT_VERSION {
            return miss("unsupported WVPI format version");
        }
        let identity_length = u32_at(bytes, 8) as usize;
        let count = u32_at(bytes, 12);
        let block_length = u32_at(bytes, 16) as usize;
        let checkpoint_length = u32_at(bytes, 20) as usize;
        let pack_id_length = u32_at(bytes, 24) as usize;
        let pack_name_length = u32_at(bytes, 28) as usize;

        let mut at = HEADER_BYTES;
        let mut region = |length: usize| -> Result<&[u8], OpenFailure> {
            let end = at.checked_add(length).filter(|&end| end <= bytes.len());
            let end = end.ok_or_else(|| OpenFailure::miss("truncated"))?;
            let slice = &bytes[at..end];
            at = end;
            Ok(slice)
        };
        let identity_bytes = region(identity_length)?;
        let block_bytes = region(block_length)?;
        let checkpoint_bytes = region(checkpoint_length)?;
        let pack_id_bytes = region(pack_id_length)?;
        let pack_name_bytes = region(pack_name_length)?;

        let identity: Value = serde_json::from_str(&String::from_utf8_lossy(identity_bytes))
            .map_err(|e| OpenFailure::miss(format!("identity is not JSON: {e}")))?;
        // `new Uint32Array(buffer)` / `new Uint16Array(buffer)` throw unless the length is a multiple of the width.
        if !checkpoint_length.is_multiple_of(4) || !pack_id_length.is_multiple_of(2) {
            return miss("typed array region is not a multiple of its element size");
        }
        let checkpoints: Vec<u32> = checkpoint_bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect();
        let pack_id_by_rank: Vec<u16> = pack_id_bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        let names_text = String::from_utf8_lossy(pack_name_bytes);
        let pack_names: Vec<String> = if names_text.is_empty() { Vec::new() } else { names_text.split('\n').map(String::from).collect() };

        if pack_id_by_rank.len() != count as usize {
            return miss("pack id count does not match the path count");
        }
        Ok(Self {
            identity,
            block: FrontCodedBlock { bytes: block_bytes.to_vec(), checkpoints, count: count as usize },
            pack_id_by_rank,
            pack_names,
        })
    }

    pub fn file_count(&self) -> usize {
        self.block.count
    }

    pub fn pack_names(&self) -> &[String] {
        &self.pack_names
    }

    pub fn identity_json(&self) -> &Value {
        &self.identity
    }

    pub fn block(&self) -> &FrontCodedBlock {
        &self.block
    }

    /// `isVanillaPackIndexCurrent` (strict equality on each field). An identity that is not an object makes
    /// TypeScript throw; here it is simply not current.
    pub fn is_current(&self, wanted: &PackIndexIdentity) -> bool {
        let stored = &self.identity;
        let text = |key: &str, expected: &str| stored.get(key).and_then(Value::as_str) == Some(expected);
        let number = |key: &str, expected: f64| stored.get(key).and_then(Value::as_f64) == Some(expected);
        text("game", &wanted.game)
            && text("dataFolder", &wanted.data_folder)
            && number("manifestSize", wanted.manifest_size)
            && number("manifestMtimeMs", wanted.manifest_mtime_ms)
            && number("packCount", wanted.pack_count)
    }

    /// The pack name a rank resolves to (`packNames[packIdByRank[rank]]`), `None` for an id that names no pack.
    pub(crate) fn pack_name_at(&self, rank: usize) -> Option<&str> {
        self.pack_names.get(*self.pack_id_by_rank.get(rank)? as usize).map(String::as_str)
    }

    pub(crate) fn pack_id_at(&self, rank: usize) -> u16 {
        self.pack_id_by_rank[rank]
    }
}
