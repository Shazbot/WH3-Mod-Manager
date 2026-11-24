//! Persistent per-pack analysis cache (S1b-3a).
//!
//! Caches the output of [`crate::analysis::analyse_pack`] (errors, listeners, removed listeners, missing file
//! references, warnings): the part of the check that dominates a repeat run (the XML batches). Tables and the
//! cross-pack results are never cached. An entry is valid for the same absolute path, size and mtime. The file is a
//! zstd-compressed JSON document whose header (magic, [`ANALYSIS_CACHE_VERSION`], game, app version) must match
//! the run; anything else, or a corrupt file, reads as an empty cache. The cache never fails a check.
//!
//! Bump [`ANALYSIS_CACHE_VERSION`] whenever `analyse_pack` (or the Lua / XML checkers it calls) can give a different
//! result for the same bytes.
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use whmm_core::zstd_codec;

use crate::analysis::PackAnalysis;

pub const ANALYSIS_CACHE_MAGIC: &str = "WHMM-COMPAT-ANALYSIS";
pub const ANALYSIS_CACHE_VERSION: u32 = 1;
/// Least recently used entries beyond this many are dropped on save.
pub const MAX_ENTRIES: usize = 500;
/// A hit only counts as "something changed" when its `lastUsed` is older than this, so a warm run does not rewrite
/// the file just to touch timestamps.
const TOUCH_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;
const ZSTD_LEVEL: i32 = 3;

/// What identifies one pack file on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct PackIdentity {
    /// Normalised absolute path (case preserved: the pack name inside the results comes from it).
    pub key: String,
    pub size: u64,
    pub mtime_ms: f64,
}

impl PackIdentity {
    /// Stats the file. `None` when the file cannot be stat'ed (it is then never cached).
    pub fn of(path: &str) -> Option<PackIdentity> {
        let meta = std::fs::metadata(path).ok()?;
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        let key = std::path::absolute(path).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| path.to_string());
        Some(PackIdentity { key, size: meta.len(), mtime_ms: modified.as_nanos() as f64 / 1e6 })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    size: u64,
    mtime_ms: f64,
    last_used: u64,
    analysis: PackAnalysis,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CacheFile {
    magic: String,
    version: u32,
    game: String,
    app_version: Option<String>,
    entries: BTreeMap<String, Entry>,
}

/// What happened to one pack in a run, for [`AnalysisCache::apply`].
pub enum Outcome {
    /// The cached analysis was used.
    Hit,
    /// The pack was analysed; the result is to be stored.
    Miss(PackAnalysis),
}

pub struct AnalysisCache {
    path: String,
    game: String,
    app_version: Option<String>,
    entries: BTreeMap<String, Entry>,
    dirty: bool,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl AnalysisCache {
    /// Reads the file. A missing, unreadable, corrupt or mismatching file gives an empty cache.
    pub fn load(path: &str, game: &str, app_version: Option<&str>) -> AnalysisCache {
        let entries = Self::read(path, game, app_version).unwrap_or_default();
        AnalysisCache { path: path.to_string(), game: game.to_string(), app_version: app_version.map(str::to_string), entries, dirty: false }
    }

    fn read(path: &str, game: &str, app_version: Option<&str>) -> Option<BTreeMap<String, Entry>> {
        let bytes = std::fs::read(path).ok()?;
        let json = zstd_codec::decompress(&bytes).ok()?;
        let file: CacheFile = serde_json::from_slice(&json).ok()?;
        if file.magic != ANALYSIS_CACHE_MAGIC
            || file.version != ANALYSIS_CACHE_VERSION
            || file.game != game
            || file.app_version.as_deref() != app_version
        {
            return None;
        }
        Some(file.entries)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The cached analysis when path, size and mtime all match.
    pub fn lookup(&self, id: &PackIdentity) -> Option<&PackAnalysis> {
        let entry = self.entries.get(&id.key)?;
        (entry.size == id.size && entry.mtime_ms == id.mtime_ms).then_some(&entry.analysis)
    }

    /// Folds the outcomes of a finished run in: misses are stored (replacing a stale entry), hits refresh `lastUsed`.
    /// Call only for a run that completed.
    pub fn apply(&mut self, results: Vec<(PackIdentity, Outcome)>, now: u64) {
        for (id, outcome) in results {
            match outcome {
                Outcome::Hit => {
                    if let Some(entry) = self.entries.get_mut(&id.key) {
                        if now.saturating_sub(entry.last_used) >= TOUCH_INTERVAL_MS {
                            self.dirty = true;
                        }
                        entry.last_used = now;
                    }
                }
                Outcome::Miss(analysis) => {
                    self.entries.insert(id.key, Entry { size: id.size, mtime_ms: id.mtime_ms, last_used: now, analysis });
                    self.dirty = true;
                }
            }
        }
        self.prune();
    }

    /// Drops the least recently used entries beyond [`MAX_ENTRIES`] (ties: the later path goes first).
    fn prune(&mut self) {
        if self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let mut order: Vec<(u64, &String)> = self.entries.iter().map(|(k, e)| (e.last_used, k)).collect();
        order.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let drop: Vec<String> = order[MAX_ENTRIES..].iter().map(|(_, k)| (*k).clone()).collect();
        for key in drop {
            self.entries.remove(&key);
        }
        self.dirty = true;
    }

    /// Writes the file (temp file, then rename) when something changed. Returns whether it wrote.
    pub fn save(&mut self) -> Result<bool, String> {
        if !self.dirty {
            return Ok(false);
        }
        let file = CacheFile {
            magic: ANALYSIS_CACHE_MAGIC.to_string(),
            version: ANALYSIS_CACHE_VERSION,
            game: self.game.clone(),
            app_version: self.app_version.clone(),
            entries: std::mem::take(&mut self.entries),
        };
        let json = serde_json::to_vec(&file);
        self.entries = file.entries;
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
    use crate::result::FileAnalysisError;

    fn temp_file(name: &str) -> String {
        let dir = std::env::temp_dir().join(format!("whmm-analysis-cache-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&dir);
        dir.to_string_lossy().into_owned()
    }

    fn id(key: &str, size: u64, mtime_ms: f64) -> PackIdentity {
        PackIdentity { key: key.to_string(), size, mtime_ms }
    }

    fn analysis(msg: &str) -> PackAnalysis {
        let mut a = PackAnalysis::default();
        a.errors.push((
            "ui\\a.xml".to_string(),
            FileAnalysisError { msg: msg.to_string(), line_num: Some(3), col_num: None, pack_name: "p.pack".into(), pack_file_name: "ui\\a.xml".into() },
        ));
        a.removed_listeners.push("l".to_string());
        a
    }

    fn msg(a: &PackAnalysis) -> &str {
        &a.errors[0].1.msg
    }

    fn write_file(path: &str, file: &CacheFile) {
        std::fs::write(path, zstd_codec::compress(&serde_json::to_vec(file).unwrap(), 3).unwrap()).unwrap();
    }

    #[test]
    fn hit_after_save_and_reload() {
        let path = temp_file("hit");
        let mut cache = AnalysisCache::load(&path, "wh3", Some("1.0"));
        assert!(cache.is_empty());
        cache.apply(vec![(id("/a.pack", 10, 5.5), Outcome::Miss(analysis("one")))], 1000);
        assert!(cache.is_dirty());
        assert_eq!(cache.save(), Ok(true));
        let again = AnalysisCache::load(&path, "wh3", Some("1.0"));
        assert_eq!(msg(again.lookup(&id("/a.pack", 10, 5.5)).unwrap()), "one");
        assert_eq!(again.lookup(&id("/a.pack", 10, 5.5)).unwrap().errors[0].1.line_num, Some(3));
        assert_eq!(again.lookup(&id("/a.pack", 10, 5.5)).unwrap().errors[0].1.col_num, None);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn miss_after_size_mtime_or_path_change() {
        let mut cache = AnalysisCache::load(&temp_file("miss"), "wh3", None);
        cache.apply(vec![(id("/a.pack", 10, 5.5), Outcome::Miss(analysis("one")))], 1000);
        assert!(cache.lookup(&id("/a.pack", 10, 5.5)).is_some());
        assert!(cache.lookup(&id("/a.pack", 11, 5.5)).is_none());
        assert!(cache.lookup(&id("/a.pack", 10, 5.6)).is_none());
        assert!(cache.lookup(&id("/A.pack", 10, 5.5)).is_none());
        // a changed pack replaces the stale entry under the same key
        cache.apply(vec![(id("/a.pack", 11, 6.0), Outcome::Miss(analysis("two")))], 2000);
        assert_eq!(cache.len(), 1);
        assert_eq!(msg(cache.lookup(&id("/a.pack", 11, 6.0)).unwrap()), "two");
    }

    #[test]
    fn header_mismatch_reads_as_empty() {
        let path = temp_file("header");
        let entry = Entry { size: 1, mtime_ms: 1.0, last_used: 1, analysis: analysis("x") };
        let make = |magic: &str, version: u32, game: &str, app: Option<&str>| CacheFile {
            magic: magic.to_string(),
            version,
            game: game.to_string(),
            app_version: app.map(str::to_string),
            entries: BTreeMap::from([("/a.pack".to_string(), entry.clone())]),
        };
        write_file(&path, &make(ANALYSIS_CACHE_MAGIC, ANALYSIS_CACHE_VERSION, "wh3", Some("1.0")));
        assert_eq!(AnalysisCache::load(&path, "wh3", Some("1.0")).len(), 1);
        assert_eq!(AnalysisCache::load(&path, "wh2", Some("1.0")).len(), 0);
        assert_eq!(AnalysisCache::load(&path, "wh3", Some("1.1")).len(), 0);
        assert_eq!(AnalysisCache::load(&path, "wh3", None).len(), 0);
        write_file(&path, &make("OTHER", ANALYSIS_CACHE_VERSION, "wh3", Some("1.0")));
        assert_eq!(AnalysisCache::load(&path, "wh3", Some("1.0")).len(), 0);
        write_file(&path, &make(ANALYSIS_CACHE_MAGIC, ANALYSIS_CACHE_VERSION + 1, "wh3", Some("1.0")));
        assert_eq!(AnalysisCache::load(&path, "wh3", Some("1.0")).len(), 0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn corrupt_or_unreadable_file_reads_as_empty() {
        let path = temp_file("corrupt");
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty()); // missing
        std::fs::write(&path, b"not zstd at all").unwrap();
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty());
        std::fs::write(&path, zstd_codec::compress(b"{\"magic\": 12", 3).unwrap()).unwrap();
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty()); // valid zstd, broken JSON
        std::fs::write(&path, zstd_codec::compress(b"[1, 2, 3]", 3).unwrap()).unwrap();
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty()); // valid JSON, wrong shape
        std::fs::write(&path, b"").unwrap();
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty());
        // a good file cut in half
        let mut good = AnalysisCache::load(&path, "wh3", None);
        good.apply(vec![(id("/a.pack", 1, 1.0), Outcome::Miss(analysis("x")))], 1);
        good.save().unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
        assert!(AnalysisCache::load(&path, "wh3", None).is_empty());
        // the cache recovers by being overwritten
        good.apply(vec![(id("/b.pack", 1, 1.0), Outcome::Miss(analysis("y")))], 2);
        good.save().unwrap();
        assert_eq!(AnalysisCache::load(&path, "wh3", None).len(), 2);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn prunes_least_recently_used_beyond_the_cap() {
        let path = temp_file("prune");
        let mut cache = AnalysisCache::load(&path, "wh3", None);
        let results: Vec<_> =
            (0..MAX_ENTRIES + 10).map(|i| (id(&format!("/p{i:04}.pack"), 1, 1.0), Outcome::Miss(analysis("x")))).collect();
        // distinct last-used times, oldest first
        for (i, r) in results.into_iter().enumerate() {
            cache.apply(vec![r], 1000 + i as u64);
        }
        assert_eq!(cache.len(), MAX_ENTRIES);
        for i in 0..10 {
            assert!(cache.lookup(&id(&format!("/p{i:04}.pack"), 1, 1.0)).is_none(), "oldest {i} must be gone");
        }
        assert!(cache.lookup(&id("/p0010.pack", 1, 1.0)).is_some());
        // a hit refreshes the entry so it outlives newer ones
        cache.apply(vec![(id("/p0010.pack", 1, 1.0), Outcome::Hit)], 1_000_000);
        cache.apply(vec![(id("/new.pack", 1, 1.0), Outcome::Miss(analysis("x")))], 1_000_001);
        assert!(cache.lookup(&id("/p0010.pack", 1, 1.0)).is_some());
        assert!(cache.lookup(&id("/p0011.pack", 1, 1.0)).is_none());
        cache.save().unwrap();
        assert_eq!(AnalysisCache::load(&path, "wh3", None).len(), MAX_ENTRIES);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_clean_run_does_not_write() {
        let path = temp_file("clean");
        let mut cache = AnalysisCache::load(&path, "wh3", None);
        cache.apply(vec![(id("/a.pack", 1, 1.0), Outcome::Miss(analysis("x")))], 1000);
        assert_eq!(cache.save(), Ok(true));
        let mut warm = AnalysisCache::load(&path, "wh3", None);
        warm.apply(vec![(id("/a.pack", 1, 1.0), Outcome::Hit)], 2000); // recent: timestamps are not worth a write
        assert!(!warm.is_dirty());
        assert_eq!(warm.save(), Ok(false));
        warm.apply(vec![(id("/a.pack", 1, 1.0), Outcome::Hit)], 2000 + TOUCH_INTERVAL_MS);
        assert!(warm.is_dirty());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn identity_reads_size_and_mtime() {
        let path = temp_file("identity");
        std::fs::write(&path, b"abc").unwrap();
        let a = PackIdentity::of(&path).unwrap();
        assert_eq!(a.size, 3);
        assert!(a.mtime_ms > 0.0);
        assert_eq!(PackIdentity::of(&path), Some(a));
        assert!(PackIdentity::of(&format!("{path}.missing")).is_none());
        let _ = std::fs::remove_file(&path);
    }
}
