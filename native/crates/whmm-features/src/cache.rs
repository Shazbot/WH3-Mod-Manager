//! The persistent Visuals contribution cache (S3a): a new format, one zstd-compressed JSON file.
//!
//! The cache keeps what a pack contributes to the unit list, so a repeat run reads no pack that has not changed:
//! the game's `db.pack` (the *vanilla* half, kept apart so toggling mods never drops it) and every enabled mod
//! (tables and locs; least recently used beyond [`MAX_MOD_ENTRIES`] are dropped on save). An entry is valid for the
//! same lower cased resolved path, size and mtime. The header (magic, [`CACHE_VERSION`], game, app version, schema
//! hash) must match the run; anything else, or a corrupt file, reads as empty. The cache never fails a run.
//!
//! Bump [`CACHE_VERSION`] whenever the extraction rules or the cached shape change.
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whmm_core::zstd_codec;

use crate::input::LocEntries;
use crate::visuals::TableContribution;

pub const CACHE_MAGIC: &str = "WHMM-VISUALS-UNITS";
pub const CACHE_VERSION: u32 = 1;
pub const MAX_MOD_ENTRIES: usize = 100;
/// A hit only counts as a change when `lastUsed` is older than this, so a warm run does not rewrite the file.
const TOUCH_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
const ZSTD_LEVEL: i32 = 3;

/// What identifies one pack file on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct PackIdentity {
    /// Lower cased resolved path.
    pub key: String,
    pub size: u64,
    pub mtime_ms: f64,
}

impl PackIdentity {
    /// Stats the file; `None` when it cannot be stat'ed (it is then never cached).
    pub fn of(path: &str) -> Option<PackIdentity> {
        let meta = std::fs::metadata(path).ok()?;
        let mtime_ms = mtime_ms_of(meta.modified().ok()?)?;
        let key = std::path::absolute(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string());
        Some(PackIdentity { key: key.to_lowercase(), size: meta.len(), mtime_ms })
    }
}

/// The mtime as `PackIdentity::mtime_ms` holds it (milliseconds since the epoch, from the nanoseconds).
pub fn mtime_ms_of(modified: SystemTime) -> Option<f64> {
    Some(modified.duration_since(UNIX_EPOCH).ok()?.as_nanos() as f64 / 1e6)
}

/// A file's stamp as the campaign map's cache key writes it (`size:mtimeMs`), from a size and mtime already read.
pub fn stamp_text(size: u64, modified: SystemTime) -> Option<String> {
    Some(format!("{}:{}", size, mtime_ms_of(modified)?))
}

/// 64 bit FNV-1a of the schema file, as the header's schema hash.
pub fn schema_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    size: u64,
    mtime_ms: f64,
    last_used: u64,
    pub tables: TableContribution,
    /// Mods only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locs: Option<LocEntries>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    magic: String,
    version: u32,
    game: String,
    app_version: Option<String>,
    schema_hash: String,
    vanilla: Option<(String, Entry)>,
    mods: BTreeMap<String, Entry>,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub struct VisualsCache {
    path: String,
    game: String,
    app_version: Option<String>,
    schema_hash: String,
    vanilla: Option<(String, Entry)>,
    mods: BTreeMap<String, Entry>,
    dirty: bool,
}

impl VisualsCache {
    /// Reads the file. A missing, unreadable, corrupt or mismatching file gives an empty cache.
    pub fn load(path: &str, game: &str, app_version: Option<&str>, schema_hash: &str) -> VisualsCache {
        let file = Self::read(path, game, app_version, schema_hash);
        let (vanilla, mods) = file.map(|f| (f.vanilla, f.mods)).unwrap_or_default();
        VisualsCache {
            path: path.to_string(),
            game: game.to_string(),
            app_version: app_version.map(str::to_string),
            schema_hash: schema_hash.to_string(),
            vanilla,
            mods,
            dirty: false,
        }
    }

    fn read(path: &str, game: &str, app_version: Option<&str>, schema_hash: &str) -> Option<CacheFile> {
        let bytes = std::fs::read(path).ok()?;
        let json = zstd_codec::decompress(&bytes).ok()?;
        let file: CacheFile = serde_json::from_slice(&json).ok()?;
        (file.magic == CACHE_MAGIC
            && file.version == CACHE_VERSION
            && file.game == game
            && file.app_version.as_deref() == app_version
            && file.schema_hash == schema_hash)
            .then_some(file)
    }

    pub fn mod_count(&self) -> usize {
        self.mods.len()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn current(entry: &Entry, id: &PackIdentity) -> bool {
        entry.size == id.size && entry.mtime_ms == id.mtime_ms
    }

    pub fn vanilla(&self, id: &PackIdentity) -> Option<&Entry> {
        self.vanilla.as_ref().filter(|(key, entry)| *key == id.key && Self::current(entry, id)).map(|(_, e)| e)
    }

    pub fn mod_entry(&self, id: &PackIdentity) -> Option<&Entry> {
        self.mods.get(&id.key).filter(|entry| Self::current(entry, id) && entry.locs.is_some())
    }

    pub fn store_vanilla(&mut self, id: &PackIdentity, tables: TableContribution, now: u64) {
        let entry = Entry { size: id.size, mtime_ms: id.mtime_ms, last_used: now, tables, locs: None };
        self.vanilla = Some((id.key.clone(), entry));
        self.dirty = true;
    }

    pub fn store_mod(&mut self, id: &PackIdentity, tables: TableContribution, locs: LocEntries, now: u64) {
        let entry = Entry { size: id.size, mtime_ms: id.mtime_ms, last_used: now, tables, locs: Some(locs) };
        self.mods.insert(id.key.clone(), entry);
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

    /// Drops the least recently used mod entries beyond [`MAX_MOD_ENTRIES`] (ties: the later path goes first).
    pub fn prune(&mut self) {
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
            schema_hash: self.schema_hash.clone(),
            vanilla: self.vanilla.take(),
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
        let tmp = format!("{}.tmp-{}-{}", self.path, std::process::id(), NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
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
        let dir = std::env::temp_dir().join(format!("whmm-visuals-cache-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("units-cache.bin").to_string_lossy().into_owned()
    }

    fn id(key: &str, size: u64, mtime_ms: f64) -> PackIdentity {
        PackIdentity { key: key.to_string(), size, mtime_ms }
    }

    fn contribution(unit: &str) -> TableContribution {
        TableContribution { land_units: vec![unit.to_string()], ..Default::default() }
    }

    #[test]
    fn round_trip_and_identity_invalidation() {
        let path = temp_file("round");
        let mut cache = VisualsCache::load(&path, "wh3", Some("1.0"), "abc");
        assert!(!cache.is_dirty());
        cache.store_vanilla(&id("db", 10, 1.0), contribution("v"), 100);
        cache.store_mod(&id("m", 5, 2.0), contribution("m"), vec![("k".into(), "v".into())], 100);
        assert!(cache.save().unwrap());
        assert!(!cache.save().unwrap(), "unchanged: no write");

        let loaded = VisualsCache::load(&path, "wh3", Some("1.0"), "abc");
        assert_eq!(loaded.vanilla(&id("db", 10, 1.0)).unwrap().tables.land_units, vec!["v"]);
        assert_eq!(loaded.mod_entry(&id("m", 5, 2.0)).unwrap().locs.as_ref().unwrap().len(), 1);
        // size, mtime and path changes all miss
        assert!(loaded.vanilla(&id("db", 11, 1.0)).is_none());
        assert!(loaded.vanilla(&id("db", 10, 1.5)).is_none());
        assert!(loaded.vanilla(&id("other", 10, 1.0)).is_none());
        assert!(loaded.mod_entry(&id("m", 6, 2.0)).is_none());
        assert!(loaded.mod_entry(&id("m", 5, 2.1)).is_none());
        // header mismatches read as empty
        for (game, app, schema) in [("wh2", Some("1.0"), "abc"), ("wh3", Some("2.0"), "abc"), ("wh3", None, "abc"), ("wh3", Some("1.0"), "zzz")] {
            let other = VisualsCache::load(&path, game, app, schema);
            assert!(other.vanilla(&id("db", 10, 1.0)).is_none() && other.mod_count() == 0, "{game} {app:?} {schema}");
        }
    }

    #[test]
    fn corrupt_files_read_as_empty() {
        let path = temp_file("corrupt");
        std::fs::write(&path, b"not zstd").unwrap();
        assert_eq!(VisualsCache::load(&path, "wh3", None, "x").mod_count(), 0);
        let packed = zstd_codec::compress(b"{\"magic\":\"WHMM-VISUALS-UNITS\"}", 3).unwrap();
        std::fs::write(&path, packed).unwrap();
        assert_eq!(VisualsCache::load(&path, "wh3", None, "x").mod_count(), 0);
    }

    #[test]
    fn lru_keeps_the_newest_hundred_mods() {
        let path = temp_file("lru");
        let mut cache = VisualsCache::load(&path, "wh3", None, "x");
        for i in 0..(MAX_MOD_ENTRIES + 5) {
            cache.store_mod(&id(&format!("m{i:03}"), 1, 1.0), contribution("u"), Vec::new(), 1000 + i as u64);
        }
        cache.save().unwrap();
        assert_eq!(cache.mod_count(), MAX_MOD_ENTRIES);
        let loaded = VisualsCache::load(&path, "wh3", None, "x");
        assert_eq!(loaded.mod_count(), MAX_MOD_ENTRIES);
        assert!(loaded.mod_entry(&id("m000", 1, 1.0)).is_none(), "the oldest went first");
        assert!(loaded.mod_entry(&id("m104", 1, 1.0)).is_some());
    }

    #[test]
    fn touching_only_dirties_a_stale_stamp() {
        let path = temp_file("touch");
        let mut cache = VisualsCache::load(&path, "wh3", None, "x");
        cache.store_mod(&id("m", 1, 1.0), contribution("u"), Vec::new(), 1000);
        cache.save().unwrap();
        cache.touch_mod(&id("m", 1, 1.0), 2000);
        assert!(!cache.is_dirty());
        cache.touch_mod(&id("m", 1, 1.0), 2000 + TOUCH_INTERVAL_MS);
        assert!(cache.is_dirty());
    }
}
