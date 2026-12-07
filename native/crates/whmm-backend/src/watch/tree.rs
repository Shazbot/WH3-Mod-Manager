//! The state of one watched root and the rules that turn observations into events. Pure and synchronous: callers
//! pass the observations and the clock, so the rules are unit tested without a filesystem.
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::fsops::{Info, StatFailure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutKind {
    Added,
    Changed,
    Removed,
    AddedDir,
    RemovedDir,
}

#[derive(Debug, Clone)]
pub(super) struct Out {
    pub kind: OutKind,
    pub path: PathBuf,
    pub info: Info,
}

/// How an observation is applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    /// Initial scan: record, emit nothing (`ignoreInitial`).
    Initial,
    /// Part of a scan whose children are already listed: emit, do not ask for another scan.
    Listing,
    /// A filesystem event: emit, and ask for a scan of a new directory.
    Event,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Settle {
    pub stability: Duration,
    pub poll: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PendingKind {
    Added,
    Changed,
}

struct Pending {
    kind: PendingKind,
    last_change: Instant,
    prev_size: Option<u64>,
    next_poll: Instant,
}

struct Held {
    until: Instant,
    info: Info,
}

pub(super) struct RootState {
    pub id: String,
    pub path: PathBuf,
    pub depth: u32,
    pub follow: bool,
    settle: Option<Settle>,
    atomic: Duration,
    /// Set after the initial scan; settling only applies afterwards.
    pub ready: bool,
    /// The root exists and is being watched (otherwise its nearest ancestor is).
    pub attached: bool,
    pub anchors: Vec<PathBuf>,
    entries: HashMap<PathBuf, Info>,
    pending: HashMap<PathBuf, Pending>,
    held: HashMap<PathBuf, Held>,
    pub out: Vec<Out>,
    pub errors: Vec<(String, String)>,
    /// New directories (and their level) that need a scan.
    pub scan_requests: Vec<(PathBuf, u32)>,
    /// Directories that disappeared; their watches can go.
    pub unwatch: Vec<PathBuf>,
}

impl RootState {
    pub fn new(id: String, path: PathBuf, depth: u32, follow: bool, settle: Option<Settle>, atomic: Duration) -> Self {
        Self {
            id,
            path,
            depth,
            follow,
            settle,
            atomic,
            ready: false,
            attached: false,
            anchors: Vec::new(),
            entries: HashMap::new(),
            pending: HashMap::new(),
            held: HashMap::new(),
            out: Vec::new(),
            errors: Vec::new(),
            scan_requests: Vec::new(),
            unwatch: Vec::new(),
        }
    }

    /// 0 for the root, 1 for its children; `None` outside the root.
    pub fn level(&self, path: &Path) -> Option<u32> {
        path.strip_prefix(&self.path).ok().map(|rest| rest.components().count() as u32)
    }

    /// Is `path` the root or one of its ancestors (the chain a missing root is waiting on)?
    pub fn in_chain(&self, path: &Path) -> bool {
        self.path.starts_with(path)
    }

    /// Refreshes `lastChange` of a settling path: any further trigger postpones it.
    pub fn touch(&mut self, path: &Path, now: Instant) {
        if let Some(pending) = self.pending.get_mut(path) {
            pending.last_change = now;
        }
    }

    /// Applies "this path exists and looks like `info`".
    pub fn present(&mut self, path: PathBuf, info: Info, now: Instant, mode: Mode) {
        let Some(level) = self.level(&path) else { return };
        if level == 0 || level > self.depth + 1 {
            return;
        }
        let silent = mode == Mode::Initial;
        match self.entries.get(&path).copied() {
            Some(old) if old.is_dir != info.is_dir => {
                self.missing(path.clone(), now, mode);
                self.present(path, info, now, mode);
            }
            Some(old) => {
                if info.is_dir || old.same_as(&info) {
                    return;
                }
                self.entries.insert(path.clone(), info);
                if !silent {
                    self.file_event(OutKind::Changed, path, info, now);
                }
            }
            None => {
                self.entries.insert(path.clone(), info);
                if info.is_dir {
                    if !silent {
                        self.out.push(Out { kind: OutKind::AddedDir, path: path.clone(), info });
                    }
                    if mode == Mode::Event && level <= self.depth {
                        self.scan_requests.push((path, level));
                    }
                } else {
                    // A path that reappears inside the atomic window is a change, not a remove and an add.
                    let kind = if self.held.remove(&path).is_some() { OutKind::Changed } else { OutKind::Added };
                    if !silent {
                        self.file_event(kind, path, info, now);
                    }
                }
            }
        }
    }

    /// Applies "this path is gone".
    pub fn missing(&mut self, path: PathBuf, now: Instant, mode: Mode) {
        let Some(old) = self.entries.remove(&path) else { return };
        if old.is_dir {
            let mut below: Vec<PathBuf> = self.entries.keys().filter(|key| key.starts_with(&path)).cloned().collect();
            below.sort_by_key(|key| Reverse(key.components().count()));
            for key in below {
                self.missing(key, now, mode);
            }
            self.unwatch.push(path.clone());
            if mode != Mode::Initial {
                self.out.push(Out { kind: OutKind::RemovedDir, path, info: old });
            }
            return;
        }
        let was_pending = self.pending.remove(&path);
        // An add that never settled was never reported, so its removal is not either.
        if mode == Mode::Initial || matches!(was_pending, Some(Pending { kind: PendingKind::Added, .. })) {
            return;
        }
        self.removed(path, old, now);
    }

    fn removed(&mut self, path: PathBuf, info: Info, now: Instant) {
        if self.atomic.is_zero() {
            self.out.push(Out { kind: OutKind::Removed, path, info });
        } else {
            self.held.insert(path, Held { until: now + self.atomic, info });
        }
    }

    fn file_event(&mut self, kind: OutKind, path: PathBuf, info: Info, now: Instant) {
        match self.settle {
            Some(settle) if self.ready => {
                let pending_kind = if kind == OutKind::Added { PendingKind::Added } else { PendingKind::Changed };
                match self.pending.get_mut(&path) {
                    Some(pending) => pending.last_change = now,
                    None => {
                        self.pending.insert(
                            path,
                            Pending { kind: pending_kind, last_change: now, prev_size: None, next_poll: now + settle.poll },
                        );
                    }
                }
            }
            _ => self.out.push(Out { kind, path, info }),
        }
    }

    /// Every entry of a scan whose children are listed too: record or report each. Nothing is removed.
    pub fn apply_found(&mut self, found: Vec<(PathBuf, Info)>, now: Instant, mode: Mode) {
        for (path, info) in found {
            self.present(path, info, now, mode);
        }
    }

    /// A complete listing of the root: also reports what is no longer there (polling, rescans).
    pub fn apply_listing(&mut self, found: Vec<(PathBuf, Info)>, now: Instant, mode: Mode) {
        let listed: std::collections::HashSet<&PathBuf> = found.iter().map(|(path, _)| path).collect();
        let gone: Vec<PathBuf> = self.entries.keys().filter(|key| !listed.contains(key)).cloned().collect();
        for path in gone {
            self.missing(path, now, mode);
        }
        self.apply_found(found, now, mode);
    }

    /// The root directory itself disappeared: report everything as removed and wait on its ancestors again.
    pub fn lose_root(&mut self, now: Instant) {
        let mut all: Vec<PathBuf> = self.entries.keys().cloned().collect();
        all.sort_by_key(|key| Reverse(key.components().count()));
        for path in all {
            self.missing(path, now, Mode::Event);
        }
        self.unwatch.push(self.path.clone());
        self.attached = false;
    }

    /// Emits the removals whose atomic window is over.
    pub fn expire_held(&mut self, now: Instant) {
        let due: Vec<PathBuf> = self.held.iter().filter(|(_, held)| held.until <= now).map(|(p, _)| p.clone()).collect();
        for path in due {
            if let Some(held) = self.held.remove(&path) {
                self.out.push(Out { kind: OutKind::Removed, path, info: held.info });
            }
        }
    }

    /// The paths whose settle poll is due.
    pub fn due_polls(&self, now: Instant) -> Vec<PathBuf> {
        self.pending.iter().filter(|(_, p)| p.next_poll <= now).map(|(path, _)| path.clone()).collect()
    }

    /// The earliest moment something needs attention.
    pub fn next_deadline(&self) -> Option<Instant> {
        let polls = self.pending.values().map(|pending| pending.next_poll);
        let holds = self.held.values().map(|held| held.until);
        polls.chain(holds).min()
    }

    /// Result of one settle poll (`stat`, following links).
    pub fn apply_poll(&mut self, path: PathBuf, result: Result<(u64, f64), StatFailure>, now: Instant) {
        let Some(settle) = self.settle else { return };
        let Some(pending) = self.pending.get_mut(&path) else { return };
        match result {
            Ok((size, mtime_ms)) => {
                if pending.prev_size.is_some_and(|previous| previous != size) {
                    pending.last_change = now;
                }
                pending.prev_size = Some(size);
                if now.duration_since(pending.last_change) < settle.stability {
                    pending.next_poll = now + settle.poll;
                    return;
                }
                let kind = if pending.kind == PendingKind::Added { OutKind::Added } else { OutKind::Changed };
                self.pending.remove(&path);
                let Some(known) = self.entries.get(&path).copied() else { return };
                let mut fresh = known;
                fresh.size = size;
                fresh.mtime_ms = mtime_ms;
                // A link keeps its own facts in the tree; the event carries the target's size and time.
                if !known.is_symlink || self.follow {
                    self.entries.insert(path.clone(), fresh);
                }
                self.out.push(Out { kind, path, info: fresh });
            }
            Err(StatFailure::Missing) => {
                let kind = pending.kind;
                self.pending.remove(&path);
                let old = self.entries.remove(&path);
                if let (PendingKind::Changed, Some(old)) = (kind, old) {
                    self.removed(path, old, now);
                }
            }
            Err(StatFailure::Failed(code, message)) => {
                self.pending.remove(&path);
                self.errors.push((code, format!("{}: {message}", path.display())));
            }
        }
    }
}
