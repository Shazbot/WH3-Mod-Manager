//! `cacheService.ts`: one bounded memory cache per process, and the check of the cache folders. Of the disk caches only
//! the visual references are kept ([`crate::references::disk`]): for tables and localization a fresh process is faster
//! without one than Node is with it (docs/HEADLESS.md "Automation caches").
//!
//! The cache keeps what is a pure function of one pack file: its index, decoded DB and loc tables, the references of XML
//! assets and the texture slots of models. A key is the identity of the file as `stat` reports it when the request opens
//! the pack (path, device, file id, size, mtime, ctime) with the payload limit, so a changed or replaced file never
//! gives an old result. The parsers are those of the running program, so they need no revision in the key. No lock is
//! held while anything is read or decoded, and only what was loaded without an error is kept.
use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use whmm_platform::file_identity::RawStat;
use whmm_core::pack::{PackEntry, PackIndex};

use crate::error::{fs_error, AutomationError, Code, Result};
use crate::object;
use crate::policy::FilesystemPolicy;
use crate::value::Value;

pub const DEFAULT_MEMORY_MIB: u64 = 128;
const MAX_READERS: u64 = 8;
/// What an entry costs besides its value: the key, the two map slots and the allocation headers.
const ENTRY_OVERHEAD: u64 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Index,
    Table,
    Extraction,
    Model,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    path: Arc<str>,
    dev: u64,
    ino: u64,
    size: u64,
    mtime_ns: i128,
    ctime_ns: i128,
    kind: Kind,
    /// The entry of the pack; 0 for the index.
    entry: u32,
    limit: u64,
}

impl Key {
    pub fn new(path: &str, stat: &RawStat, kind: Kind, entry: u32, limit: u64) -> Self {
        Self {
            path: path.into(),
            dev: stat.dev,
            ino: stat.ino,
            size: stat.size,
            mtime_ns: stat.mtime_ns,
            ctime_ns: stat.ctime_ns,
            kind,
            entry,
            limit,
        }
    }

    fn same_file(&self, other: &Key) -> bool {
        (self.dev, self.ino, self.size, self.mtime_ns, self.ctime_ns)
            == (
                other.dev,
                other.ino,
                other.size,
                other.mtime_ns,
                other.ctime_ns,
            )
    }
}

struct Entry {
    value: Arc<dyn Any + Send + Sync>,
    bytes: u64,
    used: u64,
}

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    /// The keys by last use, oldest first.
    order: BTreeMap<u64, Key>,
    clock: u64,
    retained: u64,
    counts: [usize; 4],
    hits: [u64; 4],
    misses: [u64; 4],
    source_fallbacks: u64,
    disk_hits: u64,
    persistent_writes: u64,
}

impl State {
    fn remove(&mut self, key: &Key) {
        if let Some(entry) = self.entries.remove(key) {
            self.order.remove(&entry.used);
            self.retained -= entry.bytes;
            self.counts[key.kind as usize] -= 1;
        }
    }
}

/// Shared by the requests of a process. The least recently used values are evicted first.
pub struct MemoryCache {
    limit: u64,
    /// Also keep what a scan over every asset reads. A process that answers one request would only raise its peak by it.
    keep_scans: bool,
    state: Mutex<State>,
}

impl MemoryCache {
    pub fn new(memory_mib: u64, keep_scans: bool) -> Self {
        Self {
            limit: memory_mib.saturating_mul(1024 * 1024),
            keep_scans,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn keeps_scans(&self) -> bool {
        self.keep_scans
    }

    pub fn retained_bytes(&self) -> u64 {
        self.state().retained
    }

    pub fn get<T: Any + Send + Sync>(&self, key: &Key) -> Option<Arc<T>> {
        let state = &mut *self.state();
        state.clock += 1;
        let kind = key.kind as usize;
        let found = state.entries.get_mut(key).and_then(|entry| {
            let value = entry.value.clone().downcast::<T>().ok()?;
            let last = std::mem::replace(&mut entry.used, state.clock);
            Some((value, last))
        });
        match found {
            Some((value, last)) => {
                if let Some(key) = state.order.remove(&last) {
                    state.order.insert(state.clock, key);
                }
                state.hits[kind] += 1;
                Some(value)
            }
            None => {
                state.misses[kind] += 1;
                None
            }
        }
    }

    /// `bytes` is an estimate of what the value holds. A value larger than the whole cache is not kept.
    pub fn insert<T: Any + Send + Sync>(&self, key: Key, value: Arc<T>, bytes: u64) {
        self.admit(key, value, bytes, true);
    }

    /// For a scan over every asset, which only takes free room: a scan larger than the cache would otherwise evict
    /// what it kept itself before the next one could use it, along with everything else.
    pub fn insert_if_room<T: Any + Send + Sync>(&self, key: Key, value: Arc<T>, bytes: u64) {
        self.admit(key, value, bytes, false);
    }

    fn admit<T: Any + Send + Sync>(&self, key: Key, value: Arc<T>, bytes: u64, evict: bool) {
        let bytes = bytes.saturating_add(ENTRY_OVERHEAD);
        if bytes > self.limit {
            return;
        }
        let mut evicted = Vec::new();
        {
            let state = &mut *self.state();
            // A new index of a changed file: nothing kept of the old one can be asked for again.
            if key.kind == Kind::Index {
                let stale: Vec<Key> = state
                    .entries
                    .keys()
                    .filter(|old| old.path == key.path && !old.same_file(&key))
                    .cloned()
                    .collect();
                for old in stale {
                    state.remove(&old);
                }
            }
            state.remove(&key);
            if !evict && state.retained + bytes > self.limit {
                return;
            }
            while state.retained + bytes > self.limit {
                let Some((_, oldest)) = state.order.first_key_value() else {
                    break;
                };
                let oldest = oldest.clone();
                evicted.extend(state.entries.get(&oldest).map(|entry| entry.value.clone()));
                state.remove(&oldest);
            }
            state.clock += 1;
            let used = state.clock;
            state.retained += bytes;
            state.counts[key.kind as usize] += 1;
            state.order.insert(used, key.clone());
            state.entries.insert(key, Entry { value, bytes, used });
        }
        // Freed outside the lock.
        drop(evicted);
    }

    /// A table was decoded from its pack.
    pub fn count_source_fallback(&self) {
        self.state().source_fallbacks += 1;
    }

    /// References that memory missed and a file on disk had.
    pub fn count_disk_hit(&self) {
        self.state().disk_hits += 1;
    }

    pub fn count_persistent_writes(&self, files: u64) {
        self.state().persistent_writes += files;
    }

    /// `AutomationCacheStats`, in the field order of the Node tools. There are no readers: no DB or loc disk caches.
    pub fn stats(&self) -> Value {
        let state = self.state();
        let counts = |values: [u64; 4]| {
            object!(
                "packIndexes" => values[Kind::Index as usize],
                "typedTables" => values[Kind::Table as usize],
                "dbReaders" => 0,
                "locReaders" => 0,
            )
        };
        let visual =
            |values: [u64; 4]| values[Kind::Extraction as usize] + values[Kind::Model as usize];
        let mut entries = counts(state.counts.map(|count| count as u64));
        entries.set("visuals", visual(state.counts.map(|count| count as u64)));
        object!(
            "enabled" => true,
            "memoryLimitBytes" => self.limit,
            "retainedBytes" => state.retained,
            "readerCount" => 0,
            "maxReaders" => MAX_READERS,
            "entries" => entries,
            "hits" => counts(state.hits),
            "misses" => counts(state.misses),
            "sourceFallbacks" => state.source_fallbacks,
            "persistentWrites" => state.persistent_writes,
            "visuals" => object!(
                "catalogHits" => 0,
                "referenceHits" => visual(state.hits) + state.disk_hits,
                "referenceMisses" => visual(state.misses) - state.disk_hits,
                "sourceParses" => visual(state.misses) - state.disk_hits,
                "persistentWrites" => state.persistent_writes,
            ),
        )
    }

    /// The statistics of a process without a cache.
    pub fn disabled_stats() -> Value {
        let counts =
            || object!("packIndexes" => 0, "typedTables" => 0, "dbReaders" => 0, "locReaders" => 0);
        object!(
            "enabled" => false,
            "memoryLimitBytes" => 0,
            "retainedBytes" => 0,
            "readerCount" => 0,
            "maxReaders" => 0,
            "entries" => counts(),
            "hits" => counts(),
            "misses" => counts(),
            "sourceFallbacks" => 0,
            "persistentWrites" => 0,
        )
    }
}

/// A conservative size of a pack index in memory. The path is left out: it is a fixed cost, and counting it would make
/// the statistics depend on where the pack lies.
pub fn index_bytes(index: &PackIndex) -> u64 {
    let dependencies: usize = index.dependencies.iter().map(|name| name.len() + 48).sum();
    let entries: usize = index
        .entries
        .iter()
        .map(|entry| std::mem::size_of::<PackEntry>() + entry.name.len() + 16)
        .sum();
    (1024 + index.dependency_bytes.len() + index.trailing_bytes.len() + dependencies + entries)
        as u64
}

/// `validateConfiguredPaths`.
pub fn validate_configured_paths(
    policy: &FilesystemPolicy,
    cache_dir: Option<&str>,
    whmm_cache_dir: Option<&str>,
) -> Result<()> {
    let not_a_directory = |flag: &str, value: &str| {
        AutomationError::new(
            Code::IoAccess,
            format!("{flag} must be a directory: {value}"),
        )
    };
    if let Some(dir) = cache_dir.filter(|dir| !dir.is_empty()) {
        let dir = &crate::policy::resolve(dir);
        let canonical = policy.assert_read_target_path(dir)?;
        match std::fs::metadata(&canonical) {
            Ok(meta) if !meta.is_dir() => return Err(not_a_directory("--cache-dir", dir)),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(fs_error(&e, "stat", &canonical)),
        }
    }
    if let Some(dir) = whmm_cache_dir.filter(|dir| !dir.is_empty()) {
        let dir = &crate::policy::resolve(dir);
        let canonical = policy.assert_read_path(dir)?;
        let meta = std::fs::metadata(&canonical).map_err(|e| fs_error(&e, "stat", &canonical))?;
        if !meta.is_dir() {
            return Err(not_a_directory("--whmm-cache-dir", dir));
        }
    }
    Ok(())
}

/// `defaultCliCacheDirectory`.
pub fn default_cache_directory(env: impl Fn(&str) -> Option<String>, home: &str) -> String {
    let join = |base: PathBuf, parts: &[&str]| {
        parts
            .iter()
            .fold(base, |path, part| path.join(part))
            .to_string_lossy()
            .into_owned()
    };
    if cfg!(windows) {
        let local = env("LOCALAPPDATA").filter(|v| !v.is_empty());
        return match local {
            Some(local) => join(local.into(), &["wh3mm"]),
            None => join(home.into(), &["AppData", "Local", "wh3mm"]),
        };
    }
    if cfg!(target_os = "macos") {
        return join(home.into(), &["Library", "Caches", "wh3mm"]);
    }
    match env("XDG_CACHE_HOME").filter(|v| v.starts_with('/')) {
        Some(root) => join(root.into(), &["wh3mm"]),
        None => join(home.into(), &[".cache", "wh3mm"]),
    }
}
