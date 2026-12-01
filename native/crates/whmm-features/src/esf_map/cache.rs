//! The campaign map's cache (S3e part 2): the undecorated payload and its images, in memory and on disk, and the
//! content-addressed image files the `whmm://map-cache/` protocol serves.
//!
//! The key is the selection's outcome (the winning files and every file it depends on, with size and mtime), the
//! vanilla pack index identity, the campaign, the game, the data folder and the app version: not the mod list, so a
//! toggle of a mod that holds no map asset or startpos keeps it. The decoration (factions, climates, provinces,
//! settlement types) is not part of it: it depends on the buildings model and runs per call.
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use whmm_core::zstd_codec;

use super::decorate::{DecorInput, ImageRef};
use super::loader::{InputFile, MapPlan, MapPng};
use super::sha256::sha256_hex;
use crate::ancillaries::cache::write_atomic;
use crate::cache::PackIdentity;

/// Bump whenever the payload or the map extraction rules change.
pub const MAP_CACHE_VERSION: u32 = 1;
const MAGIC: &[u8; 12] = b"WHMM-ESF-MAP";
/// Image files unused for this long are removed after a build.
const IMAGE_RETENTION: Duration = Duration::from_secs(90 * 24 * 60 * 60);

/// A cached map: the loader's payload text (images `null`), what the decoration reads of it, and the image files.
pub struct MapEntry {
    pub key: String,
    pub payload_json: String,
    pub input: DecorInput,
    pub background: Option<ImageRef>,
    pub background_text: Option<ImageRef>,
}

/// Size and mtime of a file as the key writes them, not its path: the pack index lives in the user data folder, which
/// a copy of the profile or another install path changes without changing what it says. The text is the same for the
/// same file whoever takes it, so a stamp taken before the file was opened (see `whmm-backend`'s index resolve step)
/// equals `identity_text` of that file.
pub fn identity_text(path: &str) -> String {
    match PackIdentity::of(path) {
        Some(identity) => format!("{}:{}", identity.size, identity.mtime_ms),
        None => "-1:-1".to_string(),
    }
}

/// The cache key of a planned load. `vanilla_index_stamp` is the stamp (`size:mtime`, see `crate::cache::stamp_text`)
/// of the vanilla pack index file taken BEFORE the index that was really used was opened; `None` when none was used.
pub fn cache_key(game_id: &str, data_folder: &str, vanilla_index_stamp: Option<&str>, app_version: &str, plan: &MapPlan) -> String {
    let inputs: Vec<String> = plan
        .inputs
        .iter()
        .map(|i: &InputFile| format!("{}|{}|{}|{}", i.kind, i.path.to_lowercase(), i.size.map_or(-1, |s| s as i64), i.mtime_ms.unwrap_or(-1.0)))
        .collect();
    serde_json::json!({
        "version": MAP_CACHE_VERSION,
        "app": app_version,
        "game": game_id,
        "dataFolder": std::path::absolute(data_folder).map(|p| p.to_string_lossy().to_lowercase()).unwrap_or_else(|_| data_folder.to_lowercase()),
        "wvpi": vanilla_index_stamp,
        "campaign": plan.campaign_key(),
        "winners": plan.winners(),
        "inputs": inputs,
    })
    .to_string()
}

// ---------------------------------------------------------------------------------------------------------------
// image files

fn image_path(dir: &Path, hash: &str) -> std::path::PathBuf {
    dir.join(format!("{hash}.png"))
}

/// Stores a PNG under its SHA-256 (an existing file is kept: files are immutable and shared by every map signature)
/// and returns the reference.
pub fn store_image(dir: &Path, png: &MapPng) -> Result<ImageRef, String> {
    let hash = sha256_hex(&png.png);
    fs::create_dir_all(dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let path = image_path(dir, &hash);
    if !path.exists() {
        write_atomic(&path.to_string_lossy(), &png.png)?;
    }
    Ok(ImageRef { width: png.width as u32, height: png.height as u32, hash })
}

/// Marks the images as used now (the retention clock) and says whether every file is there.
pub fn touch_images(dir: &Path, images: &[&ImageRef]) -> bool {
    let now = SystemTime::now();
    images.iter().all(|image| {
        let path = image_path(dir, &image.hash);
        match fs::OpenOptions::new().write(true).open(&path) {
            Ok(file) => {
                let _ = file.set_modified(now);
                true
            }
            Err(_) => path.exists(),
        }
    })
}

fn is_image_file_name(name: &str) -> Option<&str> {
    let hash = name.strip_suffix(".png")?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))).then_some(hash)
}

/// Removes the directories of the pre content-addressed cache and the image files nobody used for 90 days; the images
/// in `keep` stay. Best effort.
pub fn cleanup_images(dir: &Path, keep: &HashSet<String>, now: SystemTime) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            let _ = fs::remove_dir_all(&path);
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(hash) = is_image_file_name(&name) else { continue };
        if keep.contains(hash) {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|m| m.modified()) else { continue };
        if now.duration_since(modified).unwrap_or_default() >= IMAGE_RETENTION {
            let _ = fs::remove_file(&path);
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// the disk entry

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Header {
    key: String,
    background: Option<ImageRef>,
    background_text: Option<ImageRef>,
}

/// `magic | header length (u32 LE) | header JSON | zstd(payload JSON)`.
pub fn write_entry(path: &str, entry: &MapEntry) {
    let header = Header { key: entry.key.clone(), background: entry.background.clone(), background_text: entry.background_text.clone() };
    let result = serde_json::to_vec(&header).map_err(|e| e.to_string()).and_then(|header| {
        let payload = zstd_codec::compress(entry.payload_json.as_bytes(), 3)?;
        let mut bytes = Vec::with_capacity(MAGIC.len() + 4 + header.len() + payload.len());
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&header);
        bytes.extend_from_slice(&payload);
        if let Some(parent) = Path::new(path).parent() {
            let _ = fs::create_dir_all(parent);
        }
        write_atomic(path, &bytes)
    });
    if let Err(message) = result {
        log::warn!("campaign map cache: cannot write {path}: {message}");
    }
}

/// The entry of `key` from the file, or `None` for a missing, damaged or other-key file (the key is read before the
/// payload is decompressed). The images are not checked.
pub fn read_entry(path: &str, key: &str) -> Option<MapEntry> {
    let bytes = fs::read(path).ok()?;
    let rest = bytes.strip_prefix(MAGIC.as_slice())?;
    let len = u32::from_le_bytes(rest.get(..4)?.try_into().ok()?) as usize;
    let header: Header = serde_json::from_slice(rest.get(4..4 + len)?).ok()?;
    if header.key != key {
        return None;
    }
    let payload = zstd_codec::decompress(rest.get(4 + len..)?).ok()?;
    let payload_json = String::from_utf8(payload).ok()?;
    let input = DecorInput::parse(&payload_json).ok()?;
    Some(MapEntry { key: header.key, payload_json, input, background: header.background, background_text: header.background_text })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_taken_from_metadata_reads_like_the_identity_text_of_the_file() {
        let dir = temp("stamp-text");
        let path = dir.join("index.bin");
        fs::write(&path, b"abc").unwrap();
        let meta = fs::metadata(&path).unwrap();
        let stamp = crate::cache::stamp_text(meta.len(), meta.modified().unwrap()).unwrap();
        assert_eq!(stamp, identity_text(&path.to_string_lossy()));
        assert!(stamp.starts_with("3:"));
    }

    fn temp(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("whmm-map-cache-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn png(bytes: &[u8]) -> MapPng {
        MapPng { width: 2, height: 1, png: bytes.to_vec() }
    }

    const PAYLOAD: &str = r#"{"campaignKey":"c","areas":[],"markers":[]}"#;

    #[test]
    fn images_are_stored_by_their_sha256_and_kept_when_present() {
        let dir = temp("store").join("images");
        let first = store_image(&dir, &png(b"abc")).unwrap();
        assert_eq!(first.hash, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!((first.width, first.height), (2, 1));
        assert_eq!(fs::read(dir.join(format!("{}.png", first.hash))).unwrap(), b"abc");
        // an existing file is not rewritten (content addressed files are immutable)
        let file = dir.join(format!("{}.png", first.hash));
        let before = fs::metadata(&file).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        store_image(&dir, &png(b"abc")).unwrap();
        assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), before);
        // touching marks use, and reports a missing file
        assert!(touch_images(&dir, &[&first]));
        assert!(fs::metadata(&file).unwrap().modified().unwrap() > before);
        let missing = ImageRef { width: 1, height: 1, hash: "0".repeat(64) };
        assert!(!touch_images(&dir, &[&first, &missing]));
    }

    #[test]
    fn cleanup_removes_old_unused_images_and_old_directories_only() {
        let dir = temp("cleanup");
        let keep = store_image(&dir, &png(b"keep")).unwrap();
        let recent = store_image(&dir, &png(b"recent")).unwrap();
        let old = store_image(&dir, &png(b"old")).unwrap();
        fs::write(dir.join("notes.txt"), "x").unwrap();
        fs::create_dir_all(dir.join("signature-dir")).unwrap();
        let later = SystemTime::now() + IMAGE_RETENTION + Duration::from_secs(60);
        // `recent` is touched at `later - 1 day`: model it by cleaning up at a time only `keep` and `old` are past
        let file = |image: &ImageRef| dir.join(format!("{}.png", image.hash));
        fs::OpenOptions::new().write(true).open(file(&recent)).unwrap().set_modified(later - Duration::from_secs(86_400)).unwrap();
        cleanup_images(&dir, &HashSet::from([keep.hash.clone()]), later);
        assert!(file(&keep).exists(), "referenced images stay");
        assert!(file(&recent).exists(), "used within 90 days");
        assert!(!file(&old).exists(), "unused for 90 days");
        assert!(dir.join("notes.txt").exists(), "other files are left alone");
        assert!(!dir.join("signature-dir").exists(), "the directories of the pre content-addressed cache go");
    }

    #[test]
    fn the_disk_entry_round_trips_and_only_answers_its_own_key() {
        let dir = temp("entry");
        let path = dir.join("map.bin").to_string_lossy().into_owned();
        let image = ImageRef { width: 4, height: 2, hash: "ab".repeat(32) };
        let entry = MapEntry {
            key: "key-1".into(),
            payload_json: PAYLOAD.into(),
            input: DecorInput::parse(PAYLOAD).unwrap(),
            background: Some(image.clone()),
            background_text: None,
        };
        write_entry(&path, &entry);
        let read = read_entry(&path, "key-1").unwrap();
        assert_eq!(read.payload_json, PAYLOAD);
        assert_eq!(read.input.campaign_key, "c");
        assert_eq!(read.background.as_ref().map(|i| i.hash.clone()), Some(image.hash));
        assert!(read.background_text.is_none());
        assert!(read_entry(&path, "key-2").is_none(), "another key");
        assert!(read_entry(&dir.join("absent.bin").to_string_lossy(), "key-1").is_none());
        // damaged files are a miss, never a panic
        let bytes = fs::read(&path).unwrap();
        for cut in [0, 5, 12, 14, bytes.len() / 2, bytes.len() - 1] {
            fs::write(&path, &bytes[..cut]).unwrap();
            assert!(read_entry(&path, "key-1").is_none(), "truncated at {cut}");
        }
        let mut flipped = bytes.clone();
        *flipped.last_mut().unwrap() ^= 0xff;
        fs::write(&path, flipped).unwrap();
        let _ = read_entry(&path, "key-1");
    }
}
