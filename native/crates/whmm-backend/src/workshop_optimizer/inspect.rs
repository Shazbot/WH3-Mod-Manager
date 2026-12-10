//! Pack inspection for the Workshop optimizer (S20-1a), ported from `packInspection.ts`.
//!
//! [`pack_has_optimizable_visuals`] deliberately does not use `whmm_core::pack::read_pack_index_from`: the TypeScript
//! reader is lenient in ways that reader is not (compression flags above 1, empty names, entries of 2 GiB or more),
//! never reads the dependency block or any byte after the packed-file index, and has its own order of checks. A wrong
//! `false` silently stops optimizing a mod, so this mirrors the TypeScript rules exactly:
//!
//! - the 28-byte header is read zero-padded (a short read is not an error by itself);
//! - the signature must be ASCII `PFH5`; the dependency and packed-file index regions must end inside the file;
//! - every entry is `u32 size`, a 4-byte hash when mask bit `0x40` is set, one compression byte (any value),
//!   then a NUL-terminated name (UTF-8, lossy); each payload must end inside the file; the index must be consumed
//!   exactly;
//! - any error (and a file that cannot be read) answers `false`; the whole index is validated before any name counts.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use whmm_core::js::{lower, node_mtime_ms};
use whmm_core::sha256::{sha256_hex, Sha256Hasher};

const PFH5_HEADER_BYTES: u64 = 28;
const FILENAME_HASH_MASK: u32 = 0x40;

/// Reads up to `buffer.len()` bytes at `offset`; bytes past the end of the file stay zero (a Node `Buffer.alloc`).
fn read_zero_padded(file: &mut File, offset: u64, buffer: &mut [u8]) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    let mut filled = 0;
    while filled < buffer.len() {
        let read = file.read(&mut buffer[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
}

fn is_optimizable_name(name: &[u8]) -> bool {
    let name = lower(&String::from_utf8_lossy(name));
    name.ends_with(".variantmeshdefinition") || name.ends_with(".wsmodel")
}

/// `None` is any error of the TypeScript reader (it answers `false` then).
fn inspect(path: &Path) -> Option<bool> {
    let mut file = File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let mut header = [0u8; PFH5_HEADER_BYTES as usize];
    read_zero_padded(&mut file, 0, &mut header).ok()?;
    if &header[0..4] != b"PFH5" {
        return None;
    }
    let mask = u32_at(&header, 4);
    let dependency_size = u64::from(u32_at(&header, 12));
    let file_count = u32_at(&header, 16);
    let index_size = u64::from(u32_at(&header, 20));
    let data_start = PFH5_HEADER_BYTES + dependency_size + index_size;
    if data_start > size {
        return None;
    }

    let mut index = Vec::new();
    index.try_reserve_exact(usize::try_from(index_size).ok()?).ok()?;
    index.resize(index_size as usize, 0u8);
    read_zero_padded(&mut file, PFH5_HEADER_BYTES + dependency_size, &mut index).ok()?;

    let has_hash = mask & FILENAME_HASH_MASK != 0;
    let mut position = 0usize;
    let mut payload_offset = data_start;
    let mut found = false;
    for _ in 0..file_count {
        if position + 4 > index.len() {
            return None;
        }
        let file_size = u64::from(u32_at(&index, position));
        position += 4;
        if has_hash {
            if position + 4 > index.len() {
                return None;
            }
            position += 4;
        }
        if position + 1 > index.len() {
            return None;
        }
        position += 1; // compression flag: any value is accepted
        let name_end = position + index[position..].iter().position(|byte| *byte == 0)?;
        let name = &index[position..name_end];
        position = name_end + 1;
        let payload_end = payload_offset + file_size;
        if payload_end > size {
            return None;
        }
        payload_offset = payload_end;
        if !found && is_optimizable_name(name) {
            found = true;
        }
    }
    (position == index.len()).then_some(found)
}

/// True when the pack's index lists a `.variantmeshdefinition` or `.wsmodel`: only those mods have unit visuals the
/// optimizer can change. Reads the header and the file index, never file data. An unreadable or non-PFH5 pack is not
/// eligible.
pub(crate) fn pack_has_optimizable_visuals(path: &Path) -> bool {
    inspect(path).unwrap_or(false)
}

/// Lowercase hex SHA-256 of a file, streamed in 1 MiB chunks.
pub(crate) fn hash_file_sha256(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256Hasher::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize_hex())
}

/// `Math.round(stats.mtimeMs)` as the game identity spells it.
fn rounded_mtime(modified: std::time::SystemTime) -> f64 {
    super::key::js_round(node_mtime_ms(modified).unwrap_or(0.0))
}

/// Name, size and modification time of every vanilla pack: a game patch changes it. Each part is
/// `"<lower basename>|<size>|<rounded mtimeMs>"`, or `"<path>|missing"` when the pack cannot be read; the parts are
/// sorted in UTF-16 code unit order (`Array#sort`) and joined with `\n`.
pub(crate) fn compute_game_identity(vanilla_pack_paths: &[PathBuf]) -> String {
    let mut parts: Vec<String> = Vec::with_capacity(vanilla_pack_paths.len());
    for pack_path in vanilla_pack_paths {
        let text = pack_path.to_string_lossy();
        match std::fs::metadata(pack_path) {
            Ok(stats) => {
                let basename = text.replace('\\', "/");
                let basename = basename.rsplit('/').next().unwrap_or("");
                let mtime = stats.modified().map(rounded_mtime).unwrap_or(0.0);
                parts.push(format!(
                    "{}|{}|{}",
                    lower(basename),
                    stats.len(),
                    whmm_core::js::number_to_string(mtime)
                ));
            }
            Err(_) => parts.push(format!("{text}|missing")),
        }
    }
    parts.sort_by(|first, second| whmm_core::js::cmp_utf16(first, second));
    sha256_hex(parts.join("\n").as_bytes())[..32].to_string()
}
