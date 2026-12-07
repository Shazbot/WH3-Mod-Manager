//! Blocking filesystem work of the watcher: stat, directory scans, traversal filters and the shared `notify` handle.
//! Everything here runs on `spawn_blocking`, never on the command's async task.
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

/// What the watcher knows about one entry. `is_dir`/`is_file` are what `stat` reports when links are followed and
/// what `lstat` reports otherwise; `is_symlink` is always the `lstat` answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Info {
    pub is_dir: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    pub size: u64,
    pub mtime_ms: f64,
    pub ino: Option<u64>,
}

impl Info {
    /// Same observation: kind, size, mtime and (when both sides know it) file identity.
    pub fn same_as(&self, other: &Info) -> bool {
        self.is_dir == other.is_dir
            && self.is_symlink == other.is_symlink
            && self.size == other.size
            && self.mtime_ms == other.mtime_ms
            && match (self.ino, other.ino) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

fn mtime_ms(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

/// `ENOENT`/`ENOTDIR` (and their Windows spellings): the path is simply not there.
pub(super) fn is_missing(error: &io::Error) -> bool {
    if error.kind() == io::ErrorKind::NotFound {
        return true;
    }
    #[cfg(windows)]
    {
        // ERROR_DIRECTORY: a path component is a file.
        matches!(error.raw_os_error(), Some(267))
    }
    #[cfg(not(windows))]
    {
        matches!(error.raw_os_error(), Some(20))
    }
}

pub(super) fn error_code(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::PermissionDenied => "EPERM".to_string(),
        io::ErrorKind::NotFound => "ENOENT".to_string(),
        _ => error.raw_os_error().map_or_else(|| "EIO".to_string(), |code| format!("OS_{code}")),
    }
}

/// Traversal filters, applied before an entry is tracked or entered.
#[derive(Debug, Clone, Default)]
pub(super) struct Filters {
    pub ignore_substrings: Vec<String>,
    /// Lower case; empty means every file.
    pub file_extensions: Vec<String>,
}

impl Filters {
    pub fn ignored(&self, path: &Path) -> bool {
        if self.ignore_substrings.is_empty() {
            return false;
        }
        let text = path.to_string_lossy();
        self.ignore_substrings.iter().any(|needle| text.contains(needle.as_str()))
    }

    pub fn extension_ok(&self, path: &Path) -> bool {
        if self.file_extensions.is_empty() {
            return true;
        }
        let text = path.to_string_lossy().to_lowercase();
        self.file_extensions.iter().any(|ext| text.ends_with(ext.as_str()))
    }
}

/// `Info` of a path from its `lstat` metadata. Returns the info and whether `lstat` says directory (links are not).
fn info_from_meta(path: &Path, meta: &std::fs::Metadata, follow: bool, want_ino: bool) -> (Info, bool) {
    let file_type = meta.file_type();
    let lstat_dir = file_type.is_dir();
    let is_symlink = file_type.is_symlink();
    let mut info = Info {
        is_dir: lstat_dir,
        is_file: file_type.is_file(),
        is_symlink,
        size: meta.len(),
        mtime_ms: mtime_ms(meta),
        ino: None,
    };
    if is_symlink && follow {
        // A dangling link keeps its own `lstat` facts.
        if let Ok(target) = std::fs::metadata(path) {
            info.is_dir = target.is_dir();
            info.is_file = target.is_file();
            info.size = target.len();
            info.mtime_ms = mtime_ms(&target);
        }
    }
    if want_ino && !is_symlink && !lstat_dir {
        info.ino = crate::file_identity::stat(path).ok().map(|raw| raw.ino);
    }
    (info, lstat_dir)
}

/// The outcome of looking at one path.
pub(super) enum Observed {
    Missing,
    /// Ignored by a traversal filter.
    Filtered,
    Present(Info),
    Failed(io::Error),
}

/// `lstat` (plus `stat` for a followed link) with the traversal filters applied. `is_root` exempts the root itself.
pub(super) fn observe(path: &Path, follow: bool, filters: &Filters, is_root: bool) -> Observed {
    if !is_root && filters.ignored(path) {
        return Observed::Filtered;
    }
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if is_missing(&error) => return Observed::Missing,
        Err(error) => return Observed::Failed(error),
    };
    let (info, lstat_dir) = info_from_meta(path, &meta, follow, true);
    if !is_root && !lstat_dir && !filters.extension_ok(path) {
        return Observed::Filtered;
    }
    Observed::Present(info)
}

/// Why a settle poll could not stat a file.
pub(super) enum StatFailure {
    Missing,
    Failed(String, String),
}

/// `fs.promises.stat` of the settle poll: follows links.
pub(super) fn stat_size_mtime(path: &Path) -> Result<(u64, f64), StatFailure> {
    match std::fs::metadata(path) {
        Ok(meta) => Ok((meta.len(), mtime_ms(&meta))),
        Err(error) if is_missing(&error) => Err(StatFailure::Missing),
        Err(error) => Err(StatFailure::Failed(error_code(&error), error.to_string())),
    }
}

/// The one `notify` watcher, shared by the roots. A directory is watched while at least one root owns it.
pub(super) struct WatchSet {
    inner: Mutex<WatchInner>,
}

struct WatchInner {
    watcher: Option<RecommendedWatcher>,
    owners: HashMap<PathBuf, HashSet<usize>>,
}

impl WatchSet {
    pub fn new(watcher: Option<RecommendedWatcher>) -> Self {
        Self { inner: Mutex::new(WatchInner { watcher, owners: HashMap::new() }) }
    }

    /// Watches `path` (non-recursive) for `owner`. Idempotent per owner.
    pub fn add(&self, owner: usize, path: &Path) -> Result<(), notify::Error> {
        let Ok(mut inner) = self.inner.lock() else { return Ok(()) };
        let first = {
            let owners = inner.owners.entry(path.to_path_buf()).or_default();
            if owners.contains(&owner) {
                return Ok(());
            }
            let first = owners.is_empty();
            owners.insert(owner);
            first
        };
        if first {
            if let Some(watcher) = inner.watcher.as_mut() {
                if let Err(error) = watcher.watch(path, RecursiveMode::NonRecursive) {
                    if let Some(owners) = inner.owners.get_mut(path) {
                        owners.remove(&owner);
                        if owners.is_empty() {
                            inner.owners.remove(path);
                        }
                    }
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    pub fn remove(&self, owner: usize, path: &Path) {
        let Ok(mut inner) = self.inner.lock() else { return };
        let Some(owners) = inner.owners.get_mut(path) else { return };
        if !owners.remove(&owner) || !owners.is_empty() {
            return;
        }
        inner.owners.remove(path);
        if let Some(watcher) = inner.watcher.as_mut() {
            let _ = watcher.unwatch(path);
        }
    }

    /// Drops the watcher; no callback runs afterwards.
    pub fn close(&self) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.watcher = None;
            inner.owners.clear();
        }
    }
}

/// Settings of one scan.
pub(super) struct ScanCtx<'a> {
    pub owner: usize,
    pub root: &'a Path,
    pub depth: u32,
    pub follow: bool,
    pub filters: &'a Filters,
    /// `None` for polling mode.
    pub set: Option<&'a WatchSet>,
    pub stop: &'a AtomicBool,
}

/// Result of a scan: the entries found, in parent-first order, and non-fatal errors as `(code, message)`.
#[derive(Default)]
pub(super) struct Scan {
    pub entries: Vec<(PathBuf, Info)>,
    pub errors: Vec<(String, String)>,
}

/// Lists `dir` (level `dir_level`, the root is 0) and every directory below it up to the root's depth. Each visited
/// directory is watched **before** it is listed, so nothing created in between is missed.
pub(super) fn scan_dir(ctx: &ScanCtx, dir: &Path, dir_level: u32, scan: &mut Scan) -> io::Result<()> {
    if let Some(set) = ctx.set {
        if let Err(error) = set.add(ctx.owner, dir) {
            scan.errors.push(("WATCH_FAILED".to_string(), format!("{}: {error}", dir.display())));
        }
    }
    let reader = std::fs::read_dir(dir)?;
    let child_level = dir_level + 1;
    let mut subdirs = Vec::new();
    for entry in reader {
        if ctx.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if ctx.filters.ignored(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let (info, lstat_dir) = info_from_meta(&path, &meta, ctx.follow, true);
        if !lstat_dir && !ctx.filters.extension_ok(&path) {
            continue;
        }
        if info.is_dir && child_level <= ctx.depth {
            subdirs.push(path.clone());
        }
        scan.entries.push((path, info));
    }
    for sub in subdirs {
        if let Err(error) = scan_dir(ctx, &sub, child_level, scan) {
            if !is_missing(&error) {
                scan.errors.push((error_code(&error), format!("{}: {error}", sub.display())));
            }
        }
    }
    Ok(())
}

/// Scans a directory of the tree; a missing or unreadable directory yields an empty scan plus the error.
pub(super) fn scan_from(ctx: &ScanCtx, dir: &Path, dir_level: u32) -> Scan {
    let mut scan = Scan::default();
    if let Err(error) = scan_dir(ctx, dir, dir_level, &mut scan) {
        if !is_missing(&error) {
            scan.errors.push((error_code(&error), format!("{}: {error}", dir.display())));
        }
    }
    scan
}

/// Polling mode: the files directly in `root`, no watching. A missing root is an empty folder.
pub(super) fn poll_root(root: &Path, filters: &Filters) -> Scan {
    let mut scan = Scan::default();
    let reader = match std::fs::read_dir(root) {
        Ok(reader) => reader,
        Err(error) => {
            if !is_missing(&error) {
                scan.errors.push((error_code(&error), format!("{}: {error}", root.display())));
            }
            return scan;
        }
    };
    for entry in reader.flatten() {
        let path = entry.path();
        if filters.ignored(&path) || !filters.extension_ok(&path) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let (info, _) = info_from_meta(&path, &meta, true, false);
        if !info.is_dir {
            scan.entries.push((path, info));
        }
    }
    scan
}

/// What `attach` found.
pub(super) enum Attach {
    /// The root does not exist; the nearest existing ancestors are watched instead.
    Anchored(Vec<PathBuf>),
    /// The root exists and was scanned (anchors, if any, can be released).
    Scanned(Scan, Vec<PathBuf>),
}

/// Scans the root if it exists. Otherwise walks up to the nearest existing ancestor and watches it, re-checking after
/// each watch so a folder created in between is not missed.
pub(super) fn attach(ctx: &ScanCtx) -> Attach {
    let root = ctx.root;
    let mut anchors: Vec<PathBuf> = Vec::new();
    loop {
        if ctx.stop.load(Ordering::Relaxed) {
            return Attach::Anchored(anchors);
        }
        let mut current = root.to_path_buf();
        while !std::fs::metadata(&current).map(|meta| meta.is_dir()).unwrap_or(false) {
            if !current.pop() {
                return Attach::Anchored(anchors);
            }
        }
        if current == root {
            return Attach::Scanned(scan_from(ctx, root, 0), anchors);
        }
        if let Some(set) = ctx.set {
            let _ = set.add(ctx.owner, &current);
        }
        if !anchors.contains(&current) {
            anchors.push(current.clone());
        }
        let child = root
            .strip_prefix(&current)
            .ok()
            .and_then(|rest| rest.components().next())
            .map(|component| current.join(component.as_os_str()));
        match child {
            Some(child) if std::fs::symlink_metadata(&child).is_ok() => continue,
            _ => return Attach::Anchored(anchors),
        }
    }
}
