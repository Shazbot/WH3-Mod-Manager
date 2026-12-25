//! The watcher core (S11-4a): one long-lived main-only command, `watch_start`, that watches roots with `notify`
//! (or polls one folder) and reports `added`/`changed`/`removed` the way the chokidar 6 watchers of the app did.
//!
//! The `notify` callback only pushes into a channel. The command future owns the state ([`tree::RootState`]), decides
//! every event by looking at the path (`lstat`/`stat` on `spawn_blocking`) and comparing with what it tracks, and
//! drives the settle (`awaitWriteFinish`) and atomic timers from one sleep. Cancelling the request drops the watcher
//! before the command returns, so nothing outlives it.
mod fsops;
mod tree;

#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, Watcher};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver};

use crate::backend::CancelToken;
#[cfg(any(test, feature = "test-harness"))]
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::events::BackendEvent;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

use fsops::{Attach, Filters, Observed, ScanCtx, WatchSet};
use tree::{Mode, Out, OutKind, RootState, Settle};

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchSettleArgs {
    pub stability_ms: u32,
    pub poll_ms: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchRootArgs {
    /// Echoed on every event of the root.
    pub root_id: String,
    pub path_units: Vec<u16>,
    /// The root is level 0; files up to level `depth + 1` are reported.
    pub depth: u32,
    pub follow_symlinks: bool,
    /// `awaitWriteFinish`; `null` delivers events unsettled.
    pub settle: Option<WatchSettleArgs>,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchPollingArgs {
    pub interval_ms: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchStartArgs {
    pub roots: Vec<WatchRootArgs>,
    /// How long a removal is held to see whether the path comes back (one `changed`); 0 disables.
    pub atomic_ms: u32,
    /// Polling mode (no `notify`): the root folder is re-read every interval.
    pub polling: Option<WatchPollingArgs>,
    /// Entries whose full path contains one of these (case-sensitive) are never tracked or entered.
    #[serde(default)]
    pub ignore_substrings: Vec<String>,
    /// Lower-case suffixes; a file (or link) must end with one of them. Empty means every file.
    #[serde(default)]
    pub file_extensions: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchStartResult {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum WatchEventKind {
    Added,
    Changed,
    Removed,
    AddedDir,
    RemovedDir,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchEventItem {
    pub kind: WatchEventKind,
    pub path_units: Vec<u16>,
    pub is_directory: bool,
    pub is_file: bool,
    pub is_symlink: bool,
    #[specta(type = f64)]
    pub size: u64,
    pub mtime_ms: f64,
}

#[cfg(any(test, feature = "test-harness"))]
/// Once per root, after its initial scan (also for a root that does not exist yet).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchReady {
    pub request_id: String,
    pub root_id: String,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for WatchReady {
    const NAME: &'static str = "watch_ready";
}

#[cfg(any(test, feature = "test-harness"))]
/// A batch of events of one root, in the order they were decided.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchEvents {
    pub request_id: String,
    pub root_id: String,
    pub events: Vec<WatchEventItem>,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for WatchEvents {
    const NAME: &'static str = "watch_events";
}

#[cfg(any(test, feature = "test-harness"))]
/// A non-fatal problem (the chokidar `error` event): the watcher keeps running.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WatchError {
    pub request_id: String,
    pub root_id: String,
    pub code: String,
    pub message: String,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for WatchError {
    const NAME: &'static str = "watch_error";
}

/// UTF-16 units of the path, as Windows writes it.
pub(crate) fn units_of(path: &Path) -> Vec<u16> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().encode_utf16().collect()
    }
}

fn event_item(out: &Out) -> WatchEventItem {
    WatchEventItem {
        kind: match out.kind {
            OutKind::Added => WatchEventKind::Added,
            OutKind::Changed => WatchEventKind::Changed,
            OutKind::Removed => WatchEventKind::Removed,
            OutKind::AddedDir => WatchEventKind::AddedDir,
            OutKind::RemovedDir => WatchEventKind::RemovedDir,
        },
        path_units: units_of(&out.path),
        is_directory: out.info.is_dir,
        is_file: out.info.is_file,
        is_symlink: out.info.is_symlink,
        size: out.info.size,
        mtime_ms: out.info.mtime_ms,
    }
}

/// Where a watch run reports to: the events of a `watch_start` request, or an in-process owner (the app's mod folder
/// watchers). Called from the run's task; keep it quick.
pub(crate) trait WatchOut: Send + Sync {
    fn ready(&self, root_id: &str);
    fn events(&self, root_id: &str, events: Vec<WatchEventItem>);
    fn error(&self, root_id: &str, code: String, message: String);
}

#[cfg(any(test, feature = "test-harness"))]
/// The events of one `watch_start` request.
struct RequestOut {
    ctx: CommandContext,
    request_id: String,
}

#[cfg(any(test, feature = "test-harness"))]
impl WatchOut for RequestOut {
    fn ready(&self, root_id: &str) {
        self.ctx.emit(&WatchReady { request_id: self.request_id.clone(), root_id: root_id.to_owned() });
    }
    fn events(&self, root_id: &str, events: Vec<WatchEventItem>) {
        self.ctx.emit(&WatchEvents { request_id: self.request_id.clone(), root_id: root_id.to_owned(), events });
    }
    fn error(&self, root_id: &str, code: String, message: String) {
        self.ctx.emit(&WatchError { request_id: self.request_id.clone(), root_id: root_id.to_owned(), code, message });
    }
}

#[cfg(any(test, feature = "test-harness"))]
/// Watches the roots until the request is cancelled, then returns `Err(CANCELLED)`. Needs a request id: it names the
/// watch for cancellation and scopes its events.
#[specta::specta]
pub async fn watch_start(ctx: CommandContext, args: WatchStartArgs) -> Result<WatchStartResult, CommandError> {
    let Some(request_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args("watch_start needs a request id"));
    };
    let token = ctx.cancel_token();
    let out: Arc<dyn WatchOut> = Arc::new(RequestOut { ctx, request_id });
    watch_run(args, token, out).await.map(|()| WatchStartResult {})
}

/// The watch of `watch_start` without a command: runs until `token` is cancelled (then `Err(CANCELLED)`), reporting to
/// `out`. Nothing is reported once the token is cancelled, and the watcher is dropped before this returns.
pub(crate) async fn watch_run(args: WatchStartArgs, token: CancelToken, out: Arc<dyn WatchOut>) -> Result<(), CommandError> {
    let mut states = Vec::new();
    let mut ids = HashSet::new();
    let atomic = Duration::from_millis(u64::from(args.atomic_ms));
    for root in &args.roots {
        let path = crate::game_paths::path_from_units(&root.path_units)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| CommandError::invalid_args(format!("Watch root {} needs an absolute path", root.root_id)))?;
        if !ids.insert(root.root_id.clone()) {
            return Err(CommandError::invalid_args(format!("Duplicate watch root id {}", root.root_id)));
        }
        let settle = root.settle.as_ref().filter(|_| args.polling.is_none()).map(|settle| Settle {
            stability: Duration::from_millis(u64::from(settle.stability_ms)),
            poll: Duration::from_millis(u64::from(settle.poll_ms.max(1))),
        });
        let atomic = if args.polling.is_some() { Duration::ZERO } else { atomic };
        states.push(RootState::new(root.root_id.clone(), path, root.depth, root.follow_symlinks, settle, atomic));
    }
    let filters = Filters {
        ignore_substrings: args.ignore_substrings,
        file_extensions: args.file_extensions.into_iter().map(|ext| ext.to_lowercase()).collect(),
    };
    let polling = args.polling.map(|polling| Duration::from_millis(u64::from(polling.interval_ms.max(1))));

    let (tx, rx) = unbounded_channel();
    let watcher = if polling.is_some() {
        None
    } else {
        let sender = tx.clone();
        let watcher = RecommendedWatcher::new(
            move |event| {
                let _ = sender.send(event);
            },
            notify::Config::default(),
        )
        .map_err(|error| CommandError::internal(format!("Could not start the file watcher: {error}")))?;
        Some(watcher)
    };
    let set = Arc::new(WatchSet::new(watcher));
    let mut run = Run { token, out, roots: states, set: set.clone(), stop: Arc::new(AtomicBool::new(false)), filters: Arc::new(filters), polling };
    let result = run.run(rx).await;
    // Drop the watcher before returning; `tx` lives until here so a polling run's receiver never reports closed.
    set.close();
    drop(tx);
    result
}

struct Run {
    token: CancelToken,
    out: Arc<dyn WatchOut>,
    roots: Vec<RootState>,
    set: Arc<WatchSet>,
    stop: Arc<AtomicBool>,
    filters: Arc<Filters>,
    polling: Option<Duration>,
}

type Notified = notify::Result<notify::Event>;

impl Run {
    /// Runs a blocking job; if the request is cancelled meanwhile the job is asked to stop and awaited.
    async fn blocking<T: Send + 'static>(&self, job: impl FnOnce() -> T + Send + 'static) -> Result<T, CommandError> {
        let mut handle = tokio::task::spawn_blocking(job);
        tokio::select! {
            joined = &mut handle => joined.map_err(|error| CommandError::internal(format!("watch task failed: {error}"))),
            _ = self.token.cancelled() => {
                self.stop.store(true, Ordering::Relaxed);
                let _ = handle.await;
                Err(CommandError::cancelled())
            }
        }
    }

    /// Sends what the roots decided. Nothing is sent once the request is cancelled.
    fn flush(&mut self) {
        let cancelled = self.token.is_cancelled();
        for (index, root) in self.roots.iter_mut().enumerate() {
            for path in std::mem::take(&mut root.unwatch) {
                self.set.remove(index, &path);
            }
            let out = std::mem::take(&mut root.out);
            let errors = std::mem::take(&mut root.errors);
            if cancelled {
                continue;
            }
            if !out.is_empty() {
                self.out.events(&root.id, out.iter().map(event_item).collect());
            }
            for (code, message) in errors {
                self.out.error(&root.id, code, message);
            }
        }
    }

    /// Scans the root if it exists, or watches its nearest ancestor. `mode` is `Initial` for the first scan.
    async fn attach(&mut self, index: usize, mode: Mode) -> Result<(), CommandError> {
        let root_path = self.roots[index].path.clone();
        let (depth, follow) = (self.roots[index].depth, self.roots[index].follow);
        let (set, stop, filters, polling) = (self.set.clone(), self.stop.clone(), self.filters.clone(), self.polling.is_some());
        let result = self
            .blocking(move || {
                let ctx = ScanCtx { owner: index, root: &root_path, depth, follow, filters: &filters, set: if polling { None } else { Some(&set) }, stop: &stop };
                if polling {
                    let exists = std::fs::metadata(&root_path).map(|meta| meta.is_dir()).unwrap_or(false);
                    let scan = if exists { fsops::poll_root(&root_path, &filters) } else { fsops::Scan::default() };
                    Attach::Scanned(scan, Vec::new())
                } else {
                    fsops::attach(&ctx)
                }
            })
            .await?;
        let now = Instant::now();
        let root = &mut self.roots[index];
        match result {
            Attach::Anchored(anchors) => {
                for anchor in anchors {
                    if !root.anchors.contains(&anchor) {
                        root.anchors.push(anchor);
                    }
                }
            }
            Attach::Scanned(scan, anchors) => {
                root.attached = true;
                root.errors.extend(scan.errors);
                let mode = if mode == Mode::Initial { mode } else { Mode::Listing };
                root.apply_found(scan.entries, now, mode);
                for anchor in anchors.into_iter().chain(std::mem::take(&mut root.anchors)) {
                    self.set.remove(index, &anchor);
                }
            }
        }
        Ok(())
    }

    /// Scans the directories the roots found new; repeats until nothing new turns up.
    async fn scan_new_dirs(&mut self) -> Result<(), CommandError> {
        loop {
            let mut requests: Vec<(usize, PathBuf, u32)> = Vec::new();
            for (index, root) in self.roots.iter_mut().enumerate() {
                requests.extend(std::mem::take(&mut root.scan_requests).into_iter().map(|(path, level)| (index, path, level)));
            }
            if requests.is_empty() {
                return Ok(());
            }
            for (index, dir, level) in requests {
                let (root_path, depth, follow) = (self.roots[index].path.clone(), self.roots[index].depth, self.roots[index].follow);
                let (set, stop, filters) = (self.set.clone(), self.stop.clone(), self.filters.clone());
                let found = dir.clone();
                let (changed, scan) = self
                    .blocking(move || {
                        let ctx = ScanCtx { owner: index, root: &root_path, depth, follow, filters: &filters, set: Some(&set), stop: &stop };
                        // A junction is created as an empty folder first. Look again before and after the scan, so a
                        // folder that turned into a link is not mistaken for one and its contents are not reported.
                        let is_folder = |seen: &Observed| matches!(seen, Observed::Present(info) if info.is_dir);
                        let before = fsops::observe(&dir, follow, &filters, false);
                        if !is_folder(&before) {
                            return (Some(before), fsops::Scan::default());
                        }
                        let scan = fsops::scan_from(&ctx, &dir, level);
                        let after = fsops::observe(&dir, follow, &filters, false);
                        if is_folder(&after) {
                            return (None, scan);
                        }
                        set.remove(index, &dir);
                        for (path, info) in &scan.entries {
                            if info.is_dir {
                                set.remove(index, path);
                            }
                        }
                        (Some(after), fsops::Scan::default())
                    })
                    .await?;
                let now = Instant::now();
                let root = &mut self.roots[index];
                match changed {
                    Some(Observed::Missing) => root.missing(found, now, Mode::Event),
                    Some(Observed::Present(info)) => root.present(found, info, now, Mode::Event),
                    Some(Observed::Failed(error)) => root.errors.push((fsops::error_code(&error), format!("{}: {error}", found.display()))),
                    // A path a filter now rejects (a folder that became a link) is no longer tracked.
                    Some(Observed::Filtered) => root.missing(found, now, Mode::Event),
                    None => {}
                }
                root.errors.extend(scan.errors);
                root.apply_found(scan.entries, now, Mode::Listing);
            }
        }
    }

    async fn run(&mut self, mut rx: UnboundedReceiver<Notified>) -> Result<(), CommandError> {
        for index in 0..self.roots.len() {
            self.attach(index, Mode::Initial).await?;
            self.roots[index].ready = true;
            if !self.token.is_cancelled() {
                self.out.ready(&self.roots[index].id);
            }
        }
        self.flush();
        let mut next_poll = self.polling.map(|interval| Instant::now() + interval);
        loop {
            let deadline = self.roots.iter().filter_map(RootState::next_deadline).chain(next_poll).min();
            tokio::select! {
                biased;
                _ = self.token.cancelled() => return Err(CommandError::cancelled()),
                message = rx.recv() => {
                    let Some(first) = message else { return Err(CommandError::internal("the file watcher stopped")) };
                    let mut batch = vec![first];
                    while batch.len() < 4096 {
                        match rx.try_recv() {
                            Ok(next) => batch.push(next),
                            Err(_) => break,
                        }
                    }
                    self.on_notify(batch).await?;
                }
                _ = async {
                    match deadline {
                        Some(at) => tokio::time::sleep_until(tokio::time::Instant::from_std(at)).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    self.on_timer(&mut next_poll).await?;
                }
            }
            if self.token.is_cancelled() {
                return Err(CommandError::cancelled());
            }
        }
    }

    async fn on_timer(&mut self, next_poll: &mut Option<Instant>) -> Result<(), CommandError> {
        let now = Instant::now();
        for root in &mut self.roots {
            root.expire_held(now);
        }
        if let (Some(interval), Some(at)) = (self.polling, *next_poll) {
            if at <= now {
                self.poll_roots().await?;
                *next_poll = Some(Instant::now() + interval);
            }
        }
        let mut due: Vec<(usize, PathBuf)> = Vec::new();
        for (index, root) in self.roots.iter().enumerate() {
            due.extend(root.due_polls(now).into_iter().map(|path| (index, path)));
        }
        if !due.is_empty() {
            let stats = self
                .blocking(move || {
                    due.into_iter().map(|(index, path)| { let result = fsops::stat_size_mtime(&path); (index, path, result) }).collect::<Vec<_>>()
                })
                .await?;
            let now = Instant::now();
            for (index, path, result) in stats {
                self.roots[index].apply_poll(path, result, now);
            }
        }
        self.flush();
        Ok(())
    }

    async fn poll_roots(&mut self) -> Result<(), CommandError> {
        for index in 0..self.roots.len() {
            let (root_path, filters) = (self.roots[index].path.clone(), self.filters.clone());
            let scan = self.blocking(move || fsops::poll_root(&root_path, &filters)).await?;
            let root = &mut self.roots[index];
            root.errors.extend(scan.errors);
            root.apply_listing(scan.entries, Instant::now(), Mode::Listing);
        }
        Ok(())
    }

    async fn on_notify(&mut self, batch: Vec<Notified>) -> Result<(), CommandError> {
        let mut paths: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut rescan = false;
        for message in batch {
            match message {
                Ok(event) => {
                    if event.need_rescan() {
                        rescan = true;
                    }
                    if matches!(event.kind, EventKind::Access(_)) {
                        continue;
                    }
                    for path in event.paths {
                        if seen.insert(path.clone()) {
                            paths.push(path);
                        }
                    }
                }
                Err(error) => {
                    rescan = true;
                    for root in &mut self.roots {
                        root.errors.push(("WATCH_ERROR".to_string(), error.to_string()));
                    }
                }
            }
        }
        if rescan {
            self.rescan().await?;
        }
        self.reconcile(paths).await?;
        self.scan_new_dirs().await?;
        // Roots waiting on their ancestors (or just lost) look again.
        for index in 0..self.roots.len() {
            if !self.roots[index].attached && self.roots[index].ready && self.polling.is_none() && self.chain_triggered(index, &seen) {
                self.attach(index, Mode::Event).await?;
            }
        }
        self.scan_new_dirs().await?;
        self.flush();
        Ok(())
    }

    fn chain_triggered(&self, index: usize, seen: &HashSet<PathBuf>) -> bool {
        seen.iter().any(|path| self.roots[index].in_chain(path))
    }

    /// Looks at every path an event named, for each root it falls into, and applies what is there.
    async fn reconcile(&mut self, paths: Vec<PathBuf>) -> Result<(), CommandError> {
        let mut jobs: Vec<(usize, PathBuf, bool, bool)> = Vec::new();
        for (index, root) in self.roots.iter_mut().enumerate() {
            if !root.attached {
                continue;
            }
            for path in &paths {
                if let Some(level) = root.level(path) {
                    if level <= root.depth + 1 {
                        jobs.push((index, path.clone(), root.follow, level == 0));
                    }
                }
            }
        }
        if jobs.is_empty() {
            return Ok(());
        }
        let filters = self.filters.clone();
        let observed = self
            .blocking(move || {
                jobs.into_iter()
                    .map(|(index, path, follow, is_root)| {
                        let seen = fsops::observe(&path, follow, &filters, is_root);
                        (index, path, is_root, seen)
                    })
                    .collect::<Vec<_>>()
            })
            .await?;
        let now = Instant::now();
        for (index, path, is_root, seen) in observed {
            let root = &mut self.roots[index];
            root.touch(&path, now);
            match seen {
                Observed::Missing if is_root => root.lose_root(now),
                Observed::Present(_) | Observed::Filtered if is_root => {}
                Observed::Missing | Observed::Filtered => root.missing(path, now, Mode::Event),
                Observed::Present(info) => root.present(path, info, now, Mode::Event),
                Observed::Failed(error) => root.errors.push((fsops::error_code(&error), format!("{}: {error}", path.display()))),
            }
        }
        Ok(())
    }

    /// The watcher lost track (buffer overflow, error): list every root again and report the differences.
    async fn rescan(&mut self) -> Result<(), CommandError> {
        for index in 0..self.roots.len() {
            if !self.roots[index].attached {
                continue;
            }
            let (root_path, depth, follow) = (self.roots[index].path.clone(), self.roots[index].depth, self.roots[index].follow);
            let (set, stop, filters) = (self.set.clone(), self.stop.clone(), self.filters.clone());
            let scan = self
                .blocking(move || {
                    let ctx = ScanCtx { owner: index, root: &root_path, depth, follow, filters: &filters, set: Some(&set), stop: &stop };
                    fsops::scan_from(&ctx, &root_path, 0)
                })
                .await?;
            let root = &mut self.roots[index];
            root.errors.extend(scan.errors);
            root.apply_listing(scan.entries, Instant::now(), Mode::Listing);
        }
        Ok(())
    }
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![watch_start]
}
