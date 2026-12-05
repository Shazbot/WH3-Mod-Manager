//! `indexNativePatchPack` of `startGame` (`src/ipcMainListeners.ts`): one pack as the planner sees it, with its entries in
//! FILE order (the TS index is read with `skipSorting`; never use a name-sorted index here).
//!
//! The memoisation by path identity and the priority raise on re-use belong to the caller (the plan input builder). An
//! error from here is a plain pack error (D-NP-INDEX-ERROR), never a `NativePatchPackageError`.
use std::fs;

use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};

use crate::decode::PackedFile;

/// `NativePatchPack` (planner.ts): an indexed pack with its launch priority.
#[derive(Debug, Clone, PartialEq)]
pub struct NativePatchPack {
    pub path: String,
    pub entries: Vec<PackedFile>,
    pub priority: i64,
    pub display_name: Option<String>,
}

/// `pathIdentity`: resolved, and lower-cased on Windows.
pub fn path_identity(path: &str) -> String {
    let resolved = whmm_core::pack::resolve_path(path);
    if cfg!(windows) {
        resolved.to_lowercase()
    } else {
        resolved
    }
}

pub fn index_native_patch_pack(path: &str, priority: i64) -> Result<NativePatchPack, String> {
    if !fs::metadata(path).map(|meta| meta.is_file()).unwrap_or(false) {
        return Err(format!("Final WH3 pack is missing: {path}"));
    }
    let reader = PackReader::open(path, PackGame::Wh3, DEFAULT_MAX_INDEX_BYTES).map_err(|error| error.0)?;
    let index = reader.index();
    if usize::try_from(index.header.file_count).ok() != Some(index.entries.len()) {
        return Err(format!("Could not read the complete pack index for {path}"));
    }
    let size = fs::metadata(path).map_err(|error| error.to_string())?.len();
    let mut entries = Vec::with_capacity(index.entries.len());
    for entry in &index.entries {
        if entry.start_pos + u64::from(entry.file_size) > size {
            return Err(format!("Invalid packed-file index range for {} in {path}", entry.name));
        }
        entries.push(PackedFile {
            name: entry.name.clone(),
            file_size: f64::from(entry.file_size),
            start_pos: entry.start_pos as f64,
            is_compressed: entry.is_compressed,
        });
    }
    Ok(NativePatchPack { path: path.to_string(), entries, priority, display_name: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> String {
        std::env::temp_dir().join(format!("whmm-index-{}-{name}", std::process::id())).to_string_lossy().into_owned()
    }

    #[test]
    fn a_missing_path_or_a_directory_is_a_missing_pack() {
        let missing = temp("missing.pack");
        assert_eq!(index_native_patch_pack(&missing, 0).unwrap_err(), format!("Final WH3 pack is missing: {missing}"));
        let directory = std::env::temp_dir().to_string_lossy().into_owned();
        assert_eq!(index_native_patch_pack(&directory, 0).unwrap_err(), format!("Final WH3 pack is missing: {directory}"));
    }

    #[test]
    fn a_file_that_is_not_a_pack_is_a_pack_error() {
        let path = temp("not-a-pack.pack");
        fs::write(&path, b"this is not a pack").unwrap();
        let error = index_native_patch_pack(&path, 0).unwrap_err();
        assert!(!error.is_empty());
        assert!(!error.starts_with("Final WH3 pack is missing"));
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn entries_come_in_file_order_with_the_priority() {
        // A real PFH5 pack with two entries whose names are not in name order.
        let mut index = Vec::new();
        for (name, size) in [("zeta.txt", 3u32), ("alpha.txt", 2u32)] {
            index.extend_from_slice(&size.to_le_bytes());
            index.push(0);
            index.extend_from_slice(name.as_bytes());
            index.push(0);
        }
        let mut bytes = b"PFH5".to_vec();
        for value in [0i32, 0, 0, 2, index.len() as i32] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&[0u8; 4]);
        bytes.extend_from_slice(&index);
        bytes.extend_from_slice(b"abcde");
        let path = temp("order.pack");
        fs::write(&path, &bytes).unwrap();
        let pack = index_native_patch_pack(&path, -3).unwrap();
        assert_eq!(pack.priority, -3);
        let names: Vec<&str> = pack.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, ["zeta.txt", "alpha.txt"]);
        assert_eq!((pack.entries[1].start_pos, pack.entries[1].file_size), (bytes.len() as f64 - 2.0, 2.0));
        // a truncated pack: the index ends beyond the file
        fs::write(&path, &bytes[..bytes.len() - 3]).unwrap();
        assert!(index_native_patch_pack(&path, 0).is_err());
        let _ = fs::remove_file(&path);
    }
}
