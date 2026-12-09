//! The persistent Visuals file-list cache (S17-1b): `userData/visuals/files-cache-<game>.bin`, one zstd-compressed JSON
//! file, modelled on the unit list's `units-cache-<game>.bin` (S3a).
//!
//! It keeps, per pack, the names that have a searchable extension (original spelling, pack name order), so a repeat
//! session reads no pack that has not changed. The *vanilla* half (`variants*.pack`, `data.pack`) is kept apart from the
//! per-mod entries, so enabling a mod costs one index read. An entry is valid for the same lower-cased resolved path,
//! size and mtime (milliseconds, from the nanoseconds); that identity is all that is checked, the schema and `db.pack`
//! are not part of it. The header (magic, [`CACHE_VERSION`], game, app version) must match; anything else, or a corrupt
//! file, reads as empty. Mods are an LRU of [`MAX_MOD_ENTRIES`]; vanilla entries that a run did not use are dropped on
//! save. The file is only written when something changed, through a temp file and a rename. The cache never fails a run.
//!
//! The old `visuals/vanilla.bin` and `visuals/mods/` are neither read nor written.
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use whmm_core::zstd_codec;
use whmm_features::cache::PackIdentity;

pub const CACHE_MAGIC: &str = "WHMM-VISUALS-FILES";
pub const CACHE_VERSION: u32 = 1;
pub const MAX_MOD_ENTRIES: usize = 100;
/// A hit only counts as a change when `lastUsed` is older than this, so a warm run does not rewrite the file.
pub const TOUCH_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
const ZSTD_LEVEL: i32 = 3;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    size: u64,
    mtime_ms: f64,
    last_used: u64,
    /// The pack's searchable names.
    names: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    magic: String,
    version: u32,
    game: String,
    app_version: String,
    vanilla: BTreeMap<String, Entry>,
    mods: BTreeMap<String, Entry>,
}

pub struct FilesCache {
    path: String,
    game: String,
    app_version: String,
    vanilla: BTreeMap<String, Entry>,
    mods: BTreeMap<String, Entry>,
    /// Vanilla keys this run looked up or stored; the others are dropped on save.
    used_vanilla: RefCell<HashSet<String>>,
    dirty: bool,
}

fn current(entry: &Entry, id: &PackIdentity) -> bool {
    entry.size == id.size && entry.mtime_ms == id.mtime_ms
}

impl FilesCache {
    /// Reads the file. A missing, unreadable, corrupt or mismatching file gives an empty cache.
    pub fn load(path: &str, game: &str, app_version: &str) -> FilesCache {
        let (vanilla, mods) = Self::read(path, game, app_version).map(|f| (f.vanilla, f.mods)).unwrap_or_default();
        FilesCache {
            path: path.to_string(),
            game: game.to_string(),
            app_version: app_version.to_string(),
            vanilla,
            mods,
            used_vanilla: RefCell::default(),
            dirty: false,
        }
    }

    fn read(path: &str, game: &str, app_version: &str) -> Option<CacheFile> {
        let bytes = std::fs::read(path).ok()?;
        let json = zstd_codec::decompress(&bytes).ok()?;
        let file: CacheFile = serde_json::from_slice(&json).ok()?;
        (file.magic == CACHE_MAGIC
            && file.version == CACHE_VERSION
            && file.game == game
            && file.app_version == app_version)
            .then_some(file)
    }

    #[cfg(test)]
    pub fn mod_count(&self) -> usize {
        self.mods.len()
    }

    #[cfg(test)]
    pub fn vanilla_count(&self) -> usize {
        self.vanilla.len()
    }

    #[cfg(test)]
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The names a current vanilla entry holds. Marks the entry used.
    pub fn vanilla(&self, id: &PackIdentity) -> Option<&[String]> {
        self.used_vanilla.borrow_mut().insert(id.key.clone());
        self.vanilla.get(&id.key).filter(|entry| current(entry, id)).map(|entry| entry.names.as_slice())
    }

    pub fn mod_entry(&self, id: &PackIdentity) -> Option<&[String]> {
        self.mods.get(&id.key).filter(|entry| current(entry, id)).map(|entry| entry.names.as_slice())
    }

    pub fn store_vanilla(&mut self, id: &PackIdentity, names: Vec<String>, now: u64) {
        self.used_vanilla.get_mut().insert(id.key.clone());
        self.vanilla.insert(id.key.clone(), Entry { size: id.size, mtime_ms: id.mtime_ms, last_used: now, names });
        self.dirty = true;
    }

    pub fn store_mod(&mut self, id: &PackIdentity, names: Vec<String>, now: u64) {
        self.mods.insert(id.key.clone(), Entry { size: id.size, mtime_ms: id.mtime_ms, last_used: now, names });
        self.dirty = true;
    }

    /// Marks a reused mod entry as used now. Only a stale stamp (older than a day) counts as a change.
    pub fn touch_mod(&mut self, id: &PackIdentity, now: u64) {
        if let Some(entry) = self.mods.get_mut(&id.key) {
            if now.saturating_sub(entry.last_used) >= TOUCH_INTERVAL_MS {
                self.dirty = true;
            }
            entry.last_used = now;
        }
    }

    /// Drops the least recently used mod entries beyond [`MAX_MOD_ENTRIES`] (ties: the later path goes first) and
    /// the vanilla entries this run did not use.
    fn prune(&mut self) {
        let before = self.vanilla.len();
        let used = self.used_vanilla.get_mut();
        self.vanilla.retain(|key, _| used.contains(key));
        if self.vanilla.len() != before {
            self.dirty = true;
        }
        if self.mods.len() <= MAX_MOD_ENTRIES {
            return;
        }
        let mut order: Vec<(u64, &String)> = self.mods.iter().map(|(k, e)| (e.last_used, k)).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let drop: Vec<String> = order[MAX_MOD_ENTRIES..].iter().map(|(_, k)| (*k).clone()).collect();
        for key in drop {
            self.mods.remove(&key);
        }
        self.dirty = true;
    }

    /// Writes the file (temp file, then rename) when something changed. Returns whether it wrote.
    pub fn save(&mut self) -> Result<bool, String> {
        self.prune();
        if !self.dirty {
            return Ok(false);
        }
        let file = CacheFile {
            magic: CACHE_MAGIC.to_string(),
            version: CACHE_VERSION,
            game: self.game.clone(),
            app_version: self.app_version.clone(),
            vanilla: std::mem::take(&mut self.vanilla),
            mods: std::mem::take(&mut self.mods),
        };
        let json = serde_json::to_vec(&file);
        self.vanilla = file.vanilla;
        self.mods = file.mods;
        let packed = zstd_codec::compress(&json.map_err(|e| e.to_string())?, ZSTD_LEVEL)?;
        let target = Path::new(&self.path);
        if let Some(parent) = target.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        static NEXT_TMP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let tmp = format!(
            "{}.tmp-{}-{}",
            self.path,
            std::process::id(),
            NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        );
        let written = std::fs::write(&tmp, &packed).and_then(|()| std::fs::rename(&tmp, target));
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        self.dirty = false;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("whmm-visuals-files-cache-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("files-cache-wh3.bin").to_string_lossy().into_owned()
    }

    fn id(key: &str, size: u64, mtime_ms: f64) -> PackIdentity {
        PackIdentity { key: key.to_string(), size, mtime_ms }
    }

    fn names(name: &str) -> Vec<String> {
        vec![name.to_string()]
    }

    #[test]
    fn round_trip_and_identity_invalidation() {
        let path = temp_file("round");
        let mut cache = FilesCache::load(&path, "wh3", "1.0");
        assert!(!cache.is_dirty());
        cache.store_vanilla(&id("v", 10, 1.0), names("v.dds"), 100);
        cache.store_mod(&id("m", 5, 2.0), names("m.dds"), 100);
        assert!(cache.save().unwrap());
        assert!(!cache.save().unwrap(), "unchanged: no write");

        let loaded = FilesCache::load(&path, "wh3", "1.0");
        assert_eq!(loaded.vanilla(&id("v", 10, 1.0)).unwrap(), ["v.dds"]);
        assert_eq!(loaded.mod_entry(&id("m", 5, 2.0)).unwrap(), ["m.dds"]);
        // size, mtime and path changes all miss (stale size, stale mtime)
        assert!(loaded.vanilla(&id("v", 11, 1.0)).is_none());
        assert!(loaded.vanilla(&id("v", 10, 1.5)).is_none());
        assert!(loaded.vanilla(&id("other", 10, 1.0)).is_none());
        assert!(loaded.mod_entry(&id("m", 6, 2.0)).is_none());
        assert!(loaded.mod_entry(&id("m", 5, 2.0000001)).is_none());
        assert!(loaded.mod_entry(&id("m2", 5, 2.0)).is_none());
    }

    #[test]
    fn header_mismatches_read_as_empty() {
        let path = temp_file("header");
        let mut cache = FilesCache::load(&path, "wh3", "1.0");
        cache.store_vanilla(&id("v", 10, 1.0), names("v.dds"), 100);
        cache.store_mod(&id("m", 5, 2.0), names("m.dds"), 100);
        cache.save().unwrap();
        for (game, app) in [("wh2", "1.0"), ("wh3", "2.0"), ("wh3", "")] {
            let other = FilesCache::load(&path, game, app);
            assert!(other.vanilla_count() == 0 && other.mod_count() == 0, "{game} {app}");
        }
        assert_eq!(FilesCache::load(&path, "wh3", "1.0").mod_count(), 1);
    }

    #[test]
    fn corrupt_files_read_as_empty() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"not zstd").unwrap();
        assert_eq!(FilesCache::load(&path, "wh3", "x").mod_count(), 0);
        let packed = zstd_codec::compress(b"{\"magic\":\"WHMM-VISUALS-FILES\"}", 3).unwrap();
        std::fs::write(&path, packed).unwrap();
        assert_eq!(FilesCache::load(&path, "wh3", "x").mod_count(), 0);
        // a valid zstd of a wrong version
        let wrong = format!(
            "{{\"magic\":\"{CACHE_MAGIC}\",\"version\":99,\"game\":\"wh3\",\"appVersion\":\"x\",\"vanilla\":{{}},\"mods\":{{}}}}"
        );
        std::fs::write(&path, zstd_codec::compress(wrong.as_bytes(), 3).unwrap()).unwrap();
        assert_eq!(FilesCache::load(&path, "wh3", "x").mod_count(), 0);
        // and the bad file is replaced by the next save
        let mut cache = FilesCache::load(&path, "wh3", "x");
        cache.store_mod(&id("m", 1, 1.0), names("m.dds"), 1);
        assert!(cache.save().unwrap());
        assert_eq!(FilesCache::load(&path, "wh3", "x").mod_count(), 1);
    }

    #[test]
    fn lru_keeps_the_newest_hundred_mods() {
        let path = temp_file("lru");
        let mut cache = FilesCache::load(&path, "wh3", "x");
        for i in 0..(MAX_MOD_ENTRIES + 5) {
            cache.store_mod(&id(&format!("m{i:03}"), 1, 1.0), names("u.dds"), 1000 + i as u64);
        }
        cache.save().unwrap();
        assert_eq!(cache.mod_count(), MAX_MOD_ENTRIES);
        let loaded = FilesCache::load(&path, "wh3", "x");
        assert_eq!(loaded.mod_count(), MAX_MOD_ENTRIES);
        assert!(loaded.mod_entry(&id("m000", 1, 1.0)).is_none(), "the oldest went first");
        assert!(loaded.mod_entry(&id("m004", 1, 1.0)).is_none());
        assert!(loaded.mod_entry(&id("m005", 1, 1.0)).is_some());
        assert!(loaded.mod_entry(&id("m104", 1, 1.0)).is_some());
    }

    #[test]
    fn touching_only_dirties_a_stale_stamp() {
        let path = temp_file("touch");
        let mut cache = FilesCache::load(&path, "wh3", "x");
        cache.store_mod(&id("m", 1, 1.0), names("u.dds"), 1000);
        cache.save().unwrap();
        cache.touch_mod(&id("m", 1, 1.0), 2000);
        assert!(!cache.is_dirty(), "a recent stamp stays clean");
        cache.touch_mod(&id("m", 1, 1.0), 2000 + TOUCH_INTERVAL_MS - 1);
        assert!(!cache.is_dirty(), "just under a day (since the last touch) stays clean");
        cache.touch_mod(&id("m", 1, 1.0), 2000 + 2 * TOUCH_INTERVAL_MS);
        assert!(cache.is_dirty());
        assert!(cache.save().unwrap());
    }

    #[test]
    fn unused_vanilla_entries_are_dropped_on_save() {
        let path = temp_file("vanilla");
        let mut cache = FilesCache::load(&path, "wh3", "x");
        cache.store_vanilla(&id("a", 1, 1.0), names("a.dds"), 1);
        cache.store_vanilla(&id("b", 1, 1.0), names("b.dds"), 1);
        cache.save().unwrap();
        let mut next = FilesCache::load(&path, "wh3", "x");
        assert!(next.vanilla(&id("a", 1, 1.0)).is_some());
        assert!(next.save().unwrap(), "b was not used: dropped");
        let loaded = FilesCache::load(&path, "wh3", "x");
        assert_eq!(loaded.vanilla_count(), 1);
    }
}
