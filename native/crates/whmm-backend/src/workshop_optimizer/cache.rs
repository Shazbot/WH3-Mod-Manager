//! The persistent store of optimized packs (S20-1a), a port of `cache.ts`.
//!
//! It lives next to the staging folder, in `<game folder>\whmm_optimized_mods`, so "Clean up after game exit" and
//! "Clear copied mods" do not touch it. An entry is the final pack (optimized and compressed by the host) plus a small
//! JSON file; restoring one is a hard link into the staging folder (a copy when linking fails), so the entry is
//! read-only (`0o444`, the read-only attribute on Windows) and nothing may ever write a staged file in place.
//!
//! Layout under `root`:
//! ```text
//! entries/<key>.pack, entries/<key>.json   a result
//! entries/<key>.failed.json                the host failed for this key
//! aliases/<exactKey>.txt                   exact key -> narrow key
//! reports/<pack name>.report.txt           the latest host report per mod
//! tmp/                                     host output
//! logs/                                    host logs of failed runs
//! host-cache/                              the host's own cacheDirectory (probe scans)
//! ```
//!
//! The on-disk formats are unchanged: JSON text without whitespace, keys in the order TypeScript wrote them
//! (`sourceName, sourcePath, profile, hostVersion, outputVersion, relevantConsumers, summary, key, size, createdAt,
//! lastUsed`), numbers as `Number#toString`, JSON and alias files written through `<file>.<uuid>.tmp` plus a rename.
//! Entry files are read as raw [`Json`] and a lookup rewrites only `lastUsed`, so unknown fields survive.
//!
//! Differences from the TypeScript, all invisible: `write_alias` is atomic (audit 14 #6); directory listings are
//! sorted in UTF-16 order (Node's order is the file system's; for the lowercase hex names used here they agree), so
//! ties in the eviction order are deterministic; one mutex per cache root (a registry keyed by the normalized root)
//! serializes every operation and holds the pins, so two handles on the same root see the same pins. The
//! TypeScript guard `isOptimizerCacheBusy` stays outside.
//!
//! Every other quirk of audit section 14 is kept: a lookup that drops an entry whose pack changed size also removes
//! its failure marker (#7), housekeeping marks a young pack-less entry as removed for alias pruning (#8), and so on.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use whmm_core::js::{cmp_utf16, lower, node_mtime_ms, number_to_string, to_fixed};
use whmm_core::json::{Json, JsonObject};

use super::js_trim;
use super::key::js_round;

pub(crate) const DEFAULT_OPTIMIZER_CACHE_BUDGET_BYTES: f64 = 12.0 * 1024.0 * 1024.0 * 1024.0;
pub(crate) const DEFAULT_OPTIMIZER_MAX_ENTRIES_PER_SOURCE: f64 = 1.0;
/// An entry not used for this long, and a failure marker this old, are removed by housekeeping.
pub(crate) const OPTIMIZER_CACHE_EXPIRY_MS: f64 = 30.0 * 24.0 * 60.0 * 60.0 * 1000.0;
/// Files younger than this are never treated as orphans: a job may be about to write their partner file.
const ORPHAN_GRACE_MS: f64 = 10.0 * 60.0 * 1000.0;
const ALIAS_GRACE_MS: f64 = 60.0 * 60.0 * 1000.0;
const MAX_ALIASES: usize = 400;
/// `cleanTemp`'s default age.
pub(crate) const DEFAULT_CLEAN_TEMP_MS: f64 = 15.0 * 60.0 * 1000.0;

/// Milliseconds since the Unix epoch (`Date.now`); tests inject a fixed one.
pub(crate) type Clock = Arc<dyn Fn() -> f64 + Send + Sync>;

pub(crate) fn system_clock() -> Clock {
    Arc::new(|| SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_millis() as f64))
}

// ---------------------------------------------------------------------------------------------------------------
// Small helpers

/// `/^[0-9a-f]{16,64}$/`.
pub(crate) fn safe_key(key: &str) -> bool {
    (16..=64).contains(&key.len()) && key.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// A path as the cache compares source paths: `\` separators, lowercase.
fn comparable(path: &str) -> String {
    lower(&path.replace('/', "\\"))
}

/// `nodePath.basename` (both separators, trailing separators ignored).
fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed.rsplit(['/', '\\']).next().unwrap_or("")
}

fn read_json(path: &Path) -> Option<Json> {
    let bytes = fs::read(path).ok()?;
    Json::parse(&String::from_utf8_lossy(&bytes)).ok()
}

fn modified_ms(path: &Path) -> Option<f64> {
    node_mtime_ms(fs::metadata(path).ok()?.modified().ok()?)
}

/// Sorted names of a directory (UTF-16 order), `None` when it cannot be listed.
fn list_names(directory: &Path) -> Option<Vec<String>> {
    let mut names: Vec<String> = fs::read_dir(directory).ok()?.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    names.sort_by(|first, second| cmp_utf16(first, second));
    Some(names)
}

/// Whether an error is one the TypeScript treats as "in use" (`EBUSY`, `EPERM`, `EACCES`, `ENOTEMPTY`).
fn is_busy(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::PermissionDenied {
        return true;
    }
    match error.raw_os_error() {
        #[cfg(windows)]
        Some(code) => matches!(code, 5 | 32 | 33 | 145),
        #[cfg(not(windows))]
        Some(code) => matches!(code, 1 | 13 | 16 | 39),
        None => false,
    }
}

/// The read-only flag that keeps an accidental in-place write from succeeding.
fn make_read_only(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o444))
    }
    #[cfg(not(unix))]
    {
        let mut permissions = fs::metadata(path)?.permissions();
        permissions.set_readonly(true);
        fs::set_permissions(path, permissions)
    }
}

fn clear_read_only(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

/// `fs.rm(path, { force: true })` for one file: a missing file is fine, and a read-only one is made writable first
/// (libuv does the same on Windows).
fn remove_file_force(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && clear_read_only(path).is_ok() => match fs::remove_file(path) {
            Err(retry) if retry.kind() != io::ErrorKind::NotFound => Err(retry),
            _ => Ok(()),
        },
        Err(error) => Err(error),
    }
}

fn clear_read_only_tree(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else { return };
    if metadata.is_dir() {
        if let Ok(children) = fs::read_dir(path) {
            for child in children.flatten() {
                clear_read_only_tree(&child.path());
            }
        }
    } else if cfg!(windows) || !metadata.is_symlink() {
        // Elsewhere than on Windows the change would reach what a link points at.
        let _ = clear_read_only(path);
    }
}

/// `fs.rm(path, { recursive: true, force: true })`.
fn remove_all(path: &Path) -> io::Result<()> {
    let attempt = || match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
        Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    };
    match attempt() {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
            clear_read_only_tree(path);
            attempt()
        }
        other => other,
    }
}

fn uuid() -> String {
    whmm_native_patches::helper::host::random_uuid()
}

/// `<path>.<uuid>.tmp`, then a rename; the temporary file never survives.
fn write_atomically(path: &Path, text: &str) -> io::Result<()> {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{}.tmp", uuid()));
    let temporary = PathBuf::from(name);
    let result = fs::write(&temporary, text).and_then(|()| fs::rename(&temporary, path));
    let _ = fs::remove_file(&temporary);
    result
}

fn write_json_atomically(path: &Path, value: &Json) -> io::Result<()> {
    write_atomically(path, &value.to_json_string())
}

fn js_max(first: f64, second: f64) -> f64 {
    if first.is_nan() || second.is_nan() {
        f64::NAN
    } else {
        first.max(second)
    }
}

fn number_of(value: Option<&Json>) -> f64 {
    match value {
        Some(Json::Num(number)) => *number,
        _ => f64::NAN,
    }
}

fn string_of(value: Option<&Json>) -> &str {
    value.and_then(Json::as_str).unwrap_or("")
}

// ---------------------------------------------------------------------------------------------------------------
// Types

/// An entry's JSON file as read (`OptimizerCacheEntryMeta`): the raw object, with the typed fields as accessors.
/// Missing or mistyped numbers read as NaN, like the `undefined` the TypeScript compares.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EntryMeta(pub Json);

impl EntryMeta {
    pub(crate) fn key(&self) -> &str {
        string_of(self.0.get("key"))
    }
    pub(crate) fn size(&self) -> f64 {
        number_of(self.0.get("size"))
    }
    pub(crate) fn created_at(&self) -> f64 {
        number_of(self.0.get("createdAt"))
    }
    pub(crate) fn last_used(&self) -> f64 {
        number_of(self.0.get("lastUsed"))
    }
    pub(crate) fn source_name(&self) -> &str {
        string_of(self.0.get("sourceName"))
    }
    pub(crate) fn source_path(&self) -> &str {
        string_of(self.0.get("sourcePath"))
    }
    pub(crate) fn profile(&self) -> &str {
        string_of(self.0.get("profile"))
    }
    pub(crate) fn to_json(&self) -> Json {
        self.0.clone()
    }
}

/// What `commit` is given (`Omit<OptimizerCacheEntryMeta, "key" | "size" | "createdAt" | "lastUsed">`). Optional
/// fields a host omitted stay out of the JSON, like an `undefined` under `JSON.stringify`.
#[derive(Clone, Debug, Default)]
pub(crate) struct CommitMeta {
    pub source_name: String,
    pub source_path: String,
    pub profile: String,
    pub host_version: Option<String>,
    pub output_version: Option<f64>,
    pub relevant_consumers: Option<Vec<String>>,
    /// The host's summary object, passed through as reported.
    pub summary: Option<Json>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CacheHit {
    pub pack_path: PathBuf,
    pub meta: EntryMeta,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HousekeepingReason {
    MissingSource,
    Expired,
    OverBudget,
    PerSourceCap,
    OrphanFiles,
}

impl HousekeepingReason {
    pub(crate) const ALL: [HousekeepingReason; 5] = [
        HousekeepingReason::MissingSource,
        HousekeepingReason::Expired,
        HousekeepingReason::OverBudget,
        HousekeepingReason::PerSourceCap,
        HousekeepingReason::OrphanFiles,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            HousekeepingReason::MissingSource => "missing source",
            HousekeepingReason::Expired => "expired",
            HousekeepingReason::OverBudget => "over budget",
            HousekeepingReason::PerSourceCap => "per-source cap",
            HousekeepingReason::OrphanFiles => "orphan files",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct RemovedCount {
    pub count: f64,
    pub bytes: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct HousekeepingResult {
    pub removed: [RemovedCount; 5],
    /// Files that could not be deleted now (still open, e.g. a staged hard link of a running game).
    pub skipped: f64,
}

impl HousekeepingResult {
    pub(crate) fn removed(&self, reason: HousekeepingReason) -> RemovedCount {
        self.removed[reason.index()]
    }

    /// `{"removed":{<reason>:{count,bytes},...},"skipped":n}`.
    pub(crate) fn to_json(&self) -> Json {
        let mut removed = JsonObject::new();
        for reason in HousekeepingReason::ALL {
            let value = self.removed(reason);
            let mut item = JsonObject::new();
            item.insert("count", Json::Num(value.count));
            item.insert("bytes", Json::Num(value.bytes));
            removed.insert(reason.label(), Json::Obj(item));
        }
        let mut object = JsonObject::new();
        object.insert("removed", Json::Obj(removed));
        object.insert("skipped", Json::Num(self.skipped));
        Json::Obj(object)
    }

    fn add(&mut self, reason: HousekeepingReason, bytes: f64) {
        let slot = &mut self.removed[reason.index()];
        slot.count += 1.0;
        slot.bytes += bytes;
    }
}

fn format_bytes(bytes: f64) -> String {
    let gib = 1024.0f64.powi(3);
    let mib = 1024.0f64.powi(2);
    if bytes >= gib {
        format!("{} GB", to_fixed(bytes / gib, 1))
    } else if bytes >= mib {
        format!("{} MB", number_to_string(js_round(bytes / mib)))
    } else {
        let kib = js_round(bytes / 1024.0);
        format!("{} KB", number_to_string(if kib.is_nan() || kib > 1.0 { kib } else { 1.0 }))
    }
}

/// One log line for a housekeeping run, or `None` when it removed nothing.
pub(crate) fn format_housekeeping_line(result: &HousekeepingResult) -> Option<String> {
    let parts: Vec<String> = HousekeepingReason::ALL
        .iter()
        .filter(|reason| result.removed(**reason).count > 0.0)
        .map(|reason| {
            let value = result.removed(*reason);
            format!("{} {} ({})", reason.label(), number_to_string(value.count), format_bytes(value.bytes))
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let count: f64 = result.removed.iter().map(|value| value.count).sum();
    let bytes: f64 = result.removed.iter().map(|value| value.bytes).sum();
    let mut line = format!("Optimizer cache housekeeping: removed {} item(s), {}: {}", number_to_string(count), format_bytes(bytes), parts.join(", "));
    if result.skipped > 0.0 {
        line.push_str(&format!("; {} in use, retried next time", number_to_string(result.skipped)));
    }
    Some(line)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CacheInfo {
    pub size: f64,
    pub entry_count: usize,
    pub has_contents: bool,
}

pub(crate) struct CacheOptions {
    pub root: PathBuf,
    pub budget_bytes: Option<f64>,
    pub max_entries_per_source: Option<f64>,
    pub now: Option<Clock>,
}

impl CacheOptions {
    pub(crate) fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into(), budget_bytes: None, max_entries_per_source: None, now: None }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Per-root state

/// Keys used by the launch in progress; never evicted. Shared by every handle on one root.
#[derive(Default)]
struct CacheState {
    pinned: HashSet<String>,
}

type SharedState = Arc<Mutex<CacheState>>;

/// The registry that gives every handle on one cache root the same mutex and pins (S20-1b shares it).
fn state_registry() -> &'static Mutex<HashMap<String, Weak<Mutex<CacheState>>>> {
    static REGISTRY: OnceLock<Mutex<HashMap<String, Weak<Mutex<CacheState>>>>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The registry key of a root: separators and case are normalized, trailing separators dropped.
pub(crate) fn normalized_root_key(root: &Path) -> String {
    let text = comparable(&root.to_string_lossy());
    let trimmed = text.trim_end_matches('\\');
    if trimmed.is_empty() { text } else { trimmed.to_string() }
}

fn shared_state(root: &Path) -> SharedState {
    let mut registry = state_registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry.retain(|_, weak| weak.strong_count() > 0);
    let key = normalized_root_key(root);
    if let Some(existing) = registry.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    let created: SharedState = Arc::new(Mutex::new(CacheState::default()));
    registry.insert(key, Arc::downgrade(&created));
    created
}

/// The number of live per-root states (a test seam for the registry).
#[cfg(test)]
pub(crate) fn live_state_count() -> usize {
    let mut registry = state_registry().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    registry.retain(|_, weak| weak.strong_count() > 0);
    registry.len()
}

// ---------------------------------------------------------------------------------------------------------------
// The cache

pub(crate) struct WorkshopOptimizerCache {
    root: PathBuf,
    budget_bytes: f64,
    max_entries_per_source: f64,
    now: Clock,
    state: SharedState,
    /// A path suffix whose next pack deletion fails as if the file were in use (the `EBUSY` of the housekeeping tests).
    #[cfg(test)]
    fail_pack_removal_once: Mutex<Option<String>>,
}

impl WorkshopOptimizerCache {
    pub(crate) fn new(options: CacheOptions) -> Self {
        let state = shared_state(&options.root);
        Self {
            root: options.root,
            budget_bytes: options.budget_bytes.unwrap_or(DEFAULT_OPTIMIZER_CACHE_BUDGET_BYTES),
            max_entries_per_source: options.max_entries_per_source.unwrap_or(DEFAULT_OPTIMIZER_MAX_ENTRIES_PER_SOURCE),
            now: options.now.unwrap_or_else(system_clock),
            state,
            #[cfg(test)]
            fail_pack_removal_once: Mutex::new(None),
        }
    }

    /// Whether both handles hold the same per-root state (mutex and pins).
    #[cfg(test)]
    pub(crate) fn shares_state_with(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.state, &other.state)
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
    pub(crate) fn entries_directory(&self) -> PathBuf {
        self.root.join("entries")
    }
    pub(crate) fn aliases_directory(&self) -> PathBuf {
        self.root.join("aliases")
    }
    pub(crate) fn reports_directory(&self) -> PathBuf {
        self.root.join("reports")
    }
    pub(crate) fn temp_directory(&self) -> PathBuf {
        self.root.join("tmp")
    }
    pub(crate) fn host_cache_directory(&self) -> PathBuf {
        self.root.join("host-cache")
    }
    pub(crate) fn logs_directory(&self) -> PathBuf {
        self.root.join("logs")
    }

    fn pack_path(&self, key: &str) -> PathBuf {
        self.entries_directory().join(format!("{key}.pack"))
    }
    fn meta_path(&self, key: &str) -> PathBuf {
        self.entries_directory().join(format!("{key}.json"))
    }
    fn failure_path(&self, key: &str) -> PathBuf {
        self.entries_directory().join(format!("{key}.failed.json"))
    }

    pub(crate) fn now(&self) -> f64 {
        (self.now)()
    }

    fn lock(&self) -> MutexGuard<'_, CacheState> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn ensure_directories(&self) -> io::Result<()> {
        for directory in [
            self.entries_directory(),
            self.aliases_directory(),
            self.reports_directory(),
            self.temp_directory(),
            self.host_cache_directory(),
        ] {
            fs::create_dir_all(directory)?;
        }
        Ok(())
    }

    /// Never evict the entries this launch uses.
    pub(crate) fn pin(&self, key: &str) {
        self.lock().pinned.insert(key.to_string());
    }

    pub(crate) fn unpin_all(&self) {
        self.lock().pinned.clear();
    }

    pub(crate) fn lookup(&self, key: &str) -> Option<CacheHit> {
        if !safe_key(key) {
            return None;
        }
        let mut state = self.lock();
        let mut meta = read_json(&self.meta_path(key))?;
        if meta.get("key").and_then(Json::as_str) != Some(key) {
            return None;
        }
        let pack_ok = fs::metadata(self.pack_path(key)).is_ok_and(|stats| stats.is_file() && stats.len() as f64 == number_of(meta.get("size")));
        if !pack_ok {
            self.remove(key);
            return None;
        }
        meta.as_obj_mut()?.insert("lastUsed", Json::Num(self.now()));
        state.pinned.insert(key.to_string());
        let _ = write_json_atomically(&self.meta_path(key), &meta);
        // Removing a staged link clears the read-only flag it shares with the entry; put it back.
        let _ = make_read_only(&self.pack_path(key));
        Some(CacheHit { pack_path: self.pack_path(key), meta: EntryMeta(meta) })
    }

    pub(crate) fn lookup_failure(&self, key: &str) -> Option<Json> {
        if !safe_key(key) {
            return None;
        }
        let _state = self.lock();
        read_json(&self.failure_path(key))
    }

    pub(crate) fn record_failure(&self, key: &str, message: &str, source: Option<(&str, &str)>) -> io::Result<()> {
        let _state = self.lock();
        self.ensure_directories()?;
        let mut object = JsonObject::new();
        object.insert("key", Json::from(key));
        object.insert("message", Json::from(message));
        object.insert("createdAt", Json::Num(self.now()));
        if let Some((name, path)) = source {
            object.insert("sourceName", Json::from(name));
            object.insert("sourcePath", Json::from(path));
        }
        write_json_atomically(&self.failure_path(key), &Json::Obj(object))
    }

    pub(crate) fn new_temp_path(&self, pack_name: &str) -> PathBuf {
        self.temp_directory().join(format!("{}-{pack_name}", uuid()))
    }

    /// Moves a finished pack into the cache (atomic rename) and enforces the bounds.
    pub(crate) fn commit(&self, key: &str, temporary_pack_path: &Path, meta: &CommitMeta, report_source_path: Option<&Path>) -> io::Result<PathBuf> {
        let mut state = self.lock();
        self.ensure_directories()?;
        let stats = fs::metadata(temporary_pack_path)?;
        // Files in one batch can finish in the same millisecond. Keep the newest result ahead of older entries for
        // this source when the one-entry limit is enforced after unpinning.
        let source_key = comparable(&meta.source_path);
        let previous_time = self
            .list_entries_locked()
            .iter()
            .filter(|entry| comparable(entry.source_path()) == source_key)
            .fold(0.0, |latest, entry| js_max(js_max(latest, entry.created_at()), entry.last_used()));
        let committed_at = js_max(self.now(), previous_time + 1.0);
        let final_path = self.pack_path(key);
        remove_file_force(&final_path)?;
        fs::rename(temporary_pack_path, &final_path)?;
        // The entry is shared with staged hard links: make an accidental in-place write fail.
        let _ = make_read_only(&final_path);
        let mut entry = JsonObject::new();
        entry.insert("sourceName", Json::from(meta.source_name.as_str()));
        entry.insert("sourcePath", Json::from(meta.source_path.as_str()));
        entry.insert("profile", Json::from(meta.profile.as_str()));
        if let Some(version) = &meta.host_version {
            entry.insert("hostVersion", Json::from(version.as_str()));
        }
        if let Some(version) = meta.output_version {
            entry.insert("outputVersion", Json::Num(version));
        }
        if let Some(consumers) = &meta.relevant_consumers {
            entry.insert("relevantConsumers", Json::Arr(consumers.iter().map(|path| Json::from(path.as_str())).collect()));
        }
        if let Some(summary) = &meta.summary {
            entry.insert("summary", summary.clone());
        }
        entry.insert("key", Json::from(key));
        entry.insert("size", Json::Num(stats.len() as f64));
        entry.insert("createdAt", Json::Num(committed_at));
        entry.insert("lastUsed", Json::Num(committed_at));
        write_json_atomically(&self.meta_path(key), &Json::Obj(entry))?;
        let _ = remove_file_force(&self.failure_path(key));
        state.pinned.insert(key.to_string());
        if let Some(report) = report_source_path {
            self.store_report_locked(&meta.source_name, report);
        }
        self.evict_locked(&mut state);
        Ok(final_path)
    }

    pub(crate) fn store_report(&self, pack_name: &str, report_path: &Path) {
        let _state = self.lock();
        self.store_report_locked(pack_name, report_path);
    }

    fn store_report_locked(&self, pack_name: &str, report_path: &Path) {
        // The report is a convenience; a missing one never fails the launch.
        if fs::create_dir_all(self.reports_directory()).is_ok() {
            let _ = fs::copy(report_path, self.report_path_for(pack_name));
        }
    }

    pub(crate) fn report_path_for(&self, pack_name: &str) -> PathBuf {
        self.reports_directory().join(format!("{}.report.txt", basename(pack_name)))
    }

    pub(crate) fn list_report_names(&self) -> Vec<String> {
        let _state = self.lock();
        self.list_report_names_locked()
    }

    fn list_report_names_locked(&self) -> Vec<String> {
        list_names(&self.reports_directory())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|name| name.strip_suffix(".report.txt").map(str::to_string))
            .collect()
    }

    pub(crate) fn resolve_alias(&self, exact_key: &str) -> Option<String> {
        if !safe_key(exact_key) {
            return None;
        }
        let _state = self.lock();
        let bytes = fs::read(self.aliases_directory().join(format!("{exact_key}.txt"))).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let narrow = js_trim(&text);
        safe_key(narrow).then(|| narrow.to_string())
    }

    /// Atomic (the TypeScript wrote in place).
    pub(crate) fn write_alias(&self, exact_key: &str, narrow_key: &str) -> io::Result<()> {
        if !safe_key(exact_key) || !safe_key(narrow_key) {
            return Ok(());
        }
        let _state = self.lock();
        fs::create_dir_all(self.aliases_directory())?;
        write_atomically(&self.aliases_directory().join(format!("{exact_key}.txt")), narrow_key)
    }

    /// Removes the pack, its JSON file and its failure marker.
    fn remove(&self, key: &str) {
        for path in [self.pack_path(key), self.meta_path(key), self.failure_path(key)] {
            let _ = remove_file_force(&path);
        }
    }

    pub(crate) fn list_entries(&self) -> Vec<EntryMeta> {
        let _state = self.lock();
        self.list_entries_locked()
    }

    fn list_entries_locked(&self) -> Vec<EntryMeta> {
        let Some(names) = list_names(&self.entries_directory()) else {
            return Vec::new();
        };
        let mut entries = Vec::new();
        for name in names {
            if !name.ends_with(".json") || name.ends_with(".failed.json") {
                continue;
            }
            if let Some(meta) = read_json(&self.entries_directory().join(&name)) {
                if meta.as_obj().is_some() && safe_key(string_of(meta.get("key"))) {
                    entries.push(EntryMeta(meta));
                }
            }
        }
        entries
    }

    /// At most N entries per original source pack, then least-recently-used first until under budget. Returns the
    /// removed keys.
    pub(crate) fn evict(&self) -> Vec<String> {
        let mut state = self.lock();
        self.evict_locked(&mut state)
    }

    fn evict_locked(&self, state: &mut CacheState) -> Vec<String> {
        let mut removed = Vec::new();
        self.enforce_bounds(state, &mut HousekeepingResult::default(), &mut removed);
        if !removed.is_empty() {
            self.prune_aliases(&removed.iter().cloned().collect());
        }
        removed
    }

    fn enforce_bounds(&self, state: &CacheState, result: &mut HousekeepingResult, removed_keys: &mut Vec<String>) {
        // `second.lastUsed - first.lastUsed || second.createdAt - first.createdAt` (a missing number sorts as 0).
        let finite = |value: f64| if value.is_nan() { 0.0 } else { value };
        let mut entries = self.list_entries_locked();
        entries.sort_by(|first, second| {
            finite(second.last_used())
                .partial_cmp(&finite(first.last_used()))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(finite(second.created_at()).partial_cmp(&finite(first.created_at())).unwrap_or(std::cmp::Ordering::Equal))
        });

        let mut per_source: HashMap<String, f64> = HashMap::new();
        let mut survivors: Vec<EntryMeta> = Vec::new();
        for entry in entries {
            let source_key = comparable(entry.source_path());
            let count = per_source.get(&source_key).copied().unwrap_or(0.0);
            if count >= self.max_entries_per_source && !state.pinned.contains(entry.key()) && self.remove_entry(&entry, HousekeepingReason::PerSourceCap, result) {
                removed_keys.push(entry.key().to_string());
                continue;
            }
            per_source.insert(source_key, count + 1.0);
            survivors.push(entry);
        }

        let mut total: f64 = survivors.iter().map(EntryMeta::size).sum();
        for entry in survivors.iter().rev() {
            if total <= self.budget_bytes {
                break;
            }
            if state.pinned.contains(entry.key()) {
                continue;
            }
            if self.remove_entry(entry, HousekeepingReason::OverBudget, result) {
                removed_keys.push(entry.key().to_string());
                total -= entry.size();
            }
        }
    }

    fn remove_pack_file(&self, path: &Path) -> io::Result<()> {
        #[cfg(test)]
        {
            let mut pending = self.fail_pack_removal_once.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending.as_deref().is_some_and(|suffix| path.to_string_lossy().ends_with(suffix)) {
                *pending = None;
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "EBUSY"));
            }
        }
        remove_file_force(path)
    }

    /// Makes the next deletion of a pack whose path ends with `suffix` fail with a busy error.
    #[cfg(test)]
    pub(crate) fn fail_next_pack_removal(&self, suffix: &str) {
        *self.fail_pack_removal_once.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(suffix.to_string());
    }

    /// Deletes an entry (the pack first). A pack that cannot be deleted because something has it open, such as a hard
    /// link in the staging folder of a running game, is skipped whole and counted: the next run tries again.
    fn remove_entry(&self, entry: &EntryMeta, reason: HousekeepingReason, result: &mut HousekeepingResult) -> bool {
        let key = entry.key();
        if let Err(error) = self.remove_pack_file(&self.pack_path(key)) {
            result.skipped += 1.0;
            if is_busy(&error) {
                // Deleting clears the read-only flag it shares with the staged link; put it back.
                let _ = make_read_only(&self.pack_path(key));
            }
            return false;
        }
        let _ = remove_file_force(&self.meta_path(key));
        let _ = remove_file_force(&self.failure_path(key));
        result.add(reason, entry.size());
        true
    }

    fn remove_orphan_file(&self, path: &Path, result: &mut HousekeepingResult, bytes: Option<f64>) {
        let outcome = (|| -> io::Result<f64> {
            let size = match bytes {
                Some(size) => size,
                None => fs::metadata(path)?.len() as f64,
            };
            remove_file_force(path)?;
            Ok(size)
        })();
        match outcome {
            Ok(size) => result.add(HousekeepingReason::OrphanFiles, size),
            Err(error) if is_busy(&error) => result.skipped += 1.0,
            Err(_) => {}
        }
    }

    /// Keeps the cache from growing without bound. In order: entries whose source pack is gone, entries not used for
    /// 30 days, the per-source cap and the size budget, then files that belong to no remaining entry (reports, host
    /// logs, failure markers of gone or expired sources, aliases, half entries). Entries pinned by the current launch
    /// or background job are never removed. The caller makes sure no staging or background job is using the cache.
    pub(crate) fn housekeep(&self, source_exists: &dyn Fn(&str) -> bool) -> HousekeepingResult {
        let state = self.lock();
        let mut result = HousekeepingResult::default();
        let mut removed_keys: Vec<String> = Vec::new();
        let cutoff = self.now() - OPTIMIZER_CACHE_EXPIRY_MS;
        for entry in self.list_entries_locked() {
            let key = entry.key().to_string();
            if state.pinned.contains(&key) {
                continue;
            }
            if !self.pack_path(&key).exists() {
                // Half an entry (the pack was deleted or never finished moving in).
                if self.now() - entry.created_at() > ORPHAN_GRACE_MS {
                    self.remove_orphan_file(&self.meta_path(&key), &mut result, Some(0.0));
                }
                removed_keys.push(key);
                continue;
            }
            let reason = if !source_exists(entry.source_path()) {
                Some(HousekeepingReason::MissingSource)
            } else if entry.last_used() < cutoff {
                Some(HousekeepingReason::Expired)
            } else {
                None
            };
            if let Some(reason) = reason {
                if self.remove_entry(&entry, reason, &mut result) {
                    removed_keys.push(key);
                }
            }
        }

        self.enforce_bounds(&state, &mut result, &mut removed_keys);

        let entries = self.list_entries_locked();
        let entry_keys: HashSet<String> = entries.iter().map(|entry| entry.key().to_string()).collect();
        let mut live_names: HashSet<String> = entries.iter().map(|entry| lower(basename(entry.source_name()))).collect();

        // Entries directory: failure markers, half entries.
        for name in list_names(&self.entries_directory()).unwrap_or_default() {
            let path = self.entries_directory().join(&name);
            let Ok(stats) = fs::metadata(&path) else { continue };
            if !stats.is_file() {
                continue;
            }
            if name.ends_with(".failed.json") {
                let failure = read_json(&path);
                let gone = match failure.as_ref().and_then(|failure| failure.get("sourcePath")) {
                    Some(source) if source.is_truthy() => !source_exists(&source.to_js_string()),
                    _ => false,
                };
                let expired = failure.as_ref().is_some_and(|failure| number_of(failure.get("createdAt")) < cutoff);
                if !failure.as_ref().is_some_and(Json::is_truthy) || expired || gone {
                    self.remove_orphan_file(&path, &mut result, Some(stats.len() as f64));
                } else if let Some(source_name) = failure.as_ref().and_then(|failure| failure.get("sourceName")).filter(|name| name.is_truthy()) {
                    live_names.insert(lower(basename(&source_name.to_js_string())));
                }
                continue;
            }

            let key = name.strip_suffix(".pack").or_else(|| name.strip_suffix(".json")).unwrap_or(&name).to_string();
            if name.ends_with(".tmp") || key == name {
                continue;
            }
            let partner = if name.ends_with(".pack") { self.meta_path(&key) } else { self.pack_path(&key) };
            let modified = stats.modified().ok().and_then(node_mtime_ms).unwrap_or(0.0);
            if !entry_keys.contains(&key) && self.now() - modified > ORPHAN_GRACE_MS && !state.pinned.contains(&key) && !partner.exists() {
                self.remove_orphan_file(&path, &mut result, Some(stats.len() as f64));
            }
        }

        // Reports and host logs of mods that have no entry and no failure marker any more.
        for (directory, suffix) in [(self.reports_directory(), ".report.txt"), (self.logs_directory(), ".host.log")] {
            for name in list_names(&directory).unwrap_or_default() {
                if !name.ends_with(suffix) {
                    continue;
                }
                let path = directory.join(&name);
                let Ok(stats) = fs::metadata(&path) else { continue };
                let modified = stats.modified().ok().and_then(node_mtime_ms).unwrap_or(0.0);
                if !stats.is_file() || self.now() - modified <= ORPHAN_GRACE_MS {
                    continue;
                }
                if !live_names.contains(&lower(&name[..name.len() - suffix.len()])) {
                    self.remove_orphan_file(&path, &mut result, Some(stats.len() as f64));
                }
            }
        }

        // Aliases that lead nowhere.
        for name in list_names(&self.aliases_directory()).unwrap_or_default() {
            let path = self.aliases_directory().join(&name);
            let Ok(stats) = fs::metadata(&path) else { continue };
            let modified = stats.modified().ok().and_then(node_mtime_ms).unwrap_or(0.0);
            if !stats.is_file() || self.now() - modified <= ALIAS_GRACE_MS {
                continue;
            }
            let target = fs::read(&path).map(|bytes| js_trim(&String::from_utf8_lossy(&bytes)).to_string()).unwrap_or_default();
            let has_target = entry_keys.contains(&target) || self.failure_path(&target).exists();
            if !has_target {
                self.remove_orphan_file(&path, &mut result, Some(stats.len() as f64));
            }
        }

        if !removed_keys.is_empty() {
            self.prune_aliases(&removed_keys.iter().cloned().collect());
        }
        result
    }

    /// Housekeeping with the default source check: a pack is missing when its file is gone while its drive is there
    /// (an unplugged drive must not empty the cache).
    pub(crate) fn housekeep_default(&self) -> HousekeepingResult {
        self.housekeep(&default_source_exists)
    }

    /// Deletes the aliases that point at removed keys, then keeps only the newest 400. Best effort: the first error
    /// ends it, like the TypeScript's single try block.
    fn prune_aliases(&self, removed_keys: &HashSet<String>) {
        let outcome = (|| -> io::Result<()> {
            let directory = self.aliases_directory();
            let names = list_names(&directory).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let mut kept: Vec<(String, f64)> = Vec::new();
            for name in names {
                let path = directory.join(&name);
                let Ok(bytes) = fs::read(&path) else { continue };
                let target = js_trim(&String::from_utf8_lossy(&bytes)).to_string();
                if removed_keys.contains(&target) {
                    remove_file_force(&path)?;
                } else {
                    kept.push((name, node_mtime_ms(fs::metadata(&path)?.modified()?).unwrap_or(0.0)));
                }
            }
            kept.sort_by(|first, second| second.1.partial_cmp(&first.1).unwrap_or(std::cmp::Ordering::Equal));
            for (name, _) in kept.into_iter().skip(MAX_ALIASES) {
                remove_file_force(&directory.join(name))?;
            }
            Ok(())
        })();
        // Aliases are only a shortcut.
        let _ = outcome;
    }

    /// Removes host output left by a crashed run. Only files untouched for `older_than_ms` go: a background job may
    /// be writing here while a launch starts.
    pub(crate) fn clean_temp(&self, older_than_ms: f64) {
        let _state = self.lock();
        let _ = fs::create_dir_all(self.temp_directory());
        let Some(names) = list_names(&self.temp_directory()) else { return };
        let cutoff = self.now() - older_than_ms;
        for name in names {
            let path = self.temp_directory().join(name);
            let Ok(stats) = fs::metadata(&path) else { continue };
            let modified = stats.modified().ok().and_then(node_mtime_ms).unwrap_or(0.0);
            if modified < cutoff {
                let _ = remove_all(&path);
            }
        }
    }

    pub(crate) fn get_info(&self) -> CacheInfo {
        let _state = self.lock();
        let entries = self.list_entries_locked();
        let size = entries.iter().map(EntryMeta::size).sum();
        CacheInfo { size, entry_count: entries.len(), has_contents: !entries.is_empty() || !self.list_report_names_locked().is_empty() }
    }

    /// Removes every result, alias, report and temp file (the host's own cache directory too).
    pub(crate) fn clear(&self) -> io::Result<()> {
        let mut state = self.lock();
        remove_all(&self.root)?;
        state.pinned.clear();
        Ok(())
    }
}

/// The cache used to live in the app's user data folder. It is not migrated (the results are not reusable there);
/// the folder is removed once. Returns whether it existed.
pub(crate) fn remove_legacy_user_data_cache(user_data_path: &Path) -> io::Result<bool> {
    let legacy = user_data_path.join("workshop-optimizer");
    if !legacy.exists() {
        return Ok(false);
    }
    remove_all(&legacy)?;
    Ok(true)
}

/// The root of `path` as `nodePath.parse(path).root`, or `None` when it has none (a relative path).
fn drive_root(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut root = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => root.push(component.as_os_str()),
            _ => break,
        }
    }
    (!root.as_os_str().is_empty()).then_some(root)
}

/// A pack is missing when its file is gone while its drive is there.
pub(crate) fn default_source_exists(path: &str) -> bool {
    let path = Path::new(path);
    if path.exists() {
        return true;
    }
    let root = drive_root(path).unwrap_or_else(|| path.to_path_buf());
    !root.exists()
}
