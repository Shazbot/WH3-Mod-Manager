//! The mod folder watchers (`runScanTail`'s watcher part, `onNewPackFound`, `onPackDeleted`, `onPackChangedOnDisk`,
//! `isKnownUnchangedPack` and `checkForMissedChanges`).
//!
//! One [`WatcherSet`] watches the content, downloads, data and custom folders of one (game, folders) generation. The
//! [`WatcherOwner`] holds the one live set: a newer set replaces the older one, whose watchers are cancelled. The newest
//! scan run that is still current installs its set after the TypeScript scan tail (`scanTail` hook) has finished.
//!
//! The C3 rules, unchanged:
//! - an event counts only while its set is the live one and the app is still on the set's game and folders;
//! - every handler takes the [`Scope`] (game and folders) it started with, and checks it again after each step that
//!   waited, so nested handlers share one validity check and an old game's event publishes nothing;
//! - `onPackDeleted` unlinks a data link only when the app still is on the scope's game and data folder, in one step
//!   with the check (no wait in between), and only a link that points at the deleted pack;
//! - the background re-scan after the watchers are ready never deletes a link.
//!
//! Viewer-stale events go straight to the webview.
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch as tokio_watch;
use tokio::task::JoinHandle;
use whmm_core::json::{Json, JsonObject};

use super::epic;
use super::scan::{is_workshop, pack_path_key, text};
use super::state::{AppState, Inner};
use crate::backend::CancelToken;
use crate::mod_files::{remove_data_link_pointing_at, DataLinkOutcome};
use crate::pack_headers::{self, PackHeadersScanArgs};
use crate::watch::{
    watch_run, WatchEventItem, WatchEventKind, WatchOut, WatchRootArgs, WatchSettleArgs,
    WatchStartArgs,
};

/// How long closing a set waits for its watchers to stop.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// `awaitWriteFinish`: a file counts once its size stayed the same this long.
const DEFAULT_STABILITY_MS: u32 = 2000;
/// Longest wait after the last image event before the thumbnails are read again.
const THUMBNAIL_QUIET_MS: u32 = 300;
/// Images that never pause are refreshed this many quiet delays after the first one waiting.
const THUMBNAIL_MAX_QUIET_DELAYS: u32 = 10;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Watched {
    Content,
    Downloads,
    Data,
    Custom,
}

impl Watched {
    fn name(self) -> &'static str {
        match self {
            Self::Content => "content",
            Self::Downloads => "downloads",
            Self::Data => "data",
            Self::Custom => "custom mod folders",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Kind {
    Add,
    Change,
    Unlink,
}

pub(super) struct SetEvent {
    pub(super) watched: Watched,
    pub(super) kind: Kind,
    pub(super) path: String,
    pub(super) is_directory: bool,
}

/// The image files waiting for a thumbnail refresh, each once, in the order first seen. The refresh is due when they
/// pause for `quiet`, and at the latest `max_age` after the first one.
struct ImageBatch {
    quiet: Duration,
    max_age: Duration,
    paths: Vec<String>,
    seen: HashSet<String>,
    first: tokio::time::Instant,
    due: tokio::time::Instant,
}

impl ImageBatch {
    fn new(quiet: Duration) -> Self {
        let now = tokio::time::Instant::now();
        let max_age = quiet * THUMBNAIL_MAX_QUIET_DELAYS;
        Self { quiet, max_age, paths: Vec::new(), seen: HashSet::new(), first: now, due: now }
    }

    fn push(&mut self, path: String, now: tokio::time::Instant) {
        if self.paths.is_empty() {
            self.first = now;
        }
        if self.seen.insert(path.clone()) {
            self.paths.push(path);
        }
        self.due = (now + self.quiet).min(self.first + self.max_age);
    }

    fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    fn take(&mut self) -> Vec<String> {
        self.seen.clear();
        std::mem::take(&mut self.paths)
    }
}

/// The game and folders a handler started with; it is valid while the app still has them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub(crate) game: String,
    pub(crate) data_folder: String,
    pub(crate) content_folder: String,
    pub(crate) custom_folders: Vec<String>,
}

impl Inner {
    /// The folders `game` has right now: data, content, the custom folder paths.
    fn watch_folders(&self, game: &str) -> (String, String, Vec<String>) {
        let folders = self
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|all| all.get(game));
        let get = |key: &str| text(folders.and_then(|folders| folders.get(key)));
        let custom = folders
            .and_then(Json::as_obj)
            .map(|folders| epic::mod_folders(folders).into_iter().map(|(_, path)| path).collect())
            .unwrap_or_default();
        (get("dataFolder"), get("contentFolder"), custom)
    }

    pub(super) fn current_game_name(&self) -> &str {
        self.fields
            .get("currentGame")
            .and_then(Json::as_str)
            .unwrap_or("wh3")
    }

    fn scope_is_valid(&self, scope: &Scope) -> bool {
        let (data, content, custom) = self.watch_folders(&scope.game);
        self.current_game_name() == scope.game
            && data == scope.data_folder
            && content == scope.content_folder
            && custom == scope.custom_folders
    }
}

/// One generation of watchers.
pub(crate) struct WatcherSet {
    id: u64,
    pub(crate) game: String,
    data_folder: String,
    content_folder: String,
    custom_folders: Vec<String>,
    token: CancelToken,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    /// Set when the set leaves the owner.
    retired: tokio_watch::Sender<bool>,
    /// One per watcher whose `ready` is waited for (content, data, custom; not downloads).
    ready: Vec<tokio_watch::Receiver<bool>>,
}

impl WatcherSet {
    #[cfg(test)]
    pub(crate) fn id(&self) -> u64 {
        self.id
    }

    fn scope(&self) -> Scope {
        Scope {
            game: self.game.clone(),
            data_folder: self.data_folder.clone(),
            content_folder: self.content_folder.clone(),
            custom_folders: self.custom_folders.clone(),
        }
    }
}

/// Holds the one live watcher set.
#[derive(Default)]
pub(crate) struct WatcherOwner {
    active: Mutex<Option<Arc<WatcherSet>>>,
    next_id: AtomicU64,
    legacy_in_flight: Mutex<HashSet<String>>,
    /// Off in this crate's own tests, which would otherwise leave directory handles open; tests of the watchers turn it on.
    disabled: std::sync::atomic::AtomicBool,
    stability_ms: AtomicU32,
}

impl WatcherOwner {
    pub(crate) fn new() -> Self {
        let owner = Self::default();
        owner.disabled.store(cfg!(test), Ordering::SeqCst);
        owner
            .stability_ms
            .store(DEFAULT_STABILITY_MS, Ordering::SeqCst);
        owner
    }

    #[cfg(test)]
    pub(crate) fn enable_with_stability(&self, stability_ms: u32) {
        self.disabled.store(false, Ordering::SeqCst);
        self.stability_ms.store(stability_ms, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn take_for_test_peek(&self) -> Option<Arc<WatcherSet>> {
        self.active().clone()
    }

    fn is_disabled(&self) -> bool {
        self.disabled.load(Ordering::SeqCst)
    }

    fn active(&self) -> std::sync::MutexGuard<'_, Option<Arc<WatcherSet>>> {
        self.active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Removes the live set from the owner at once; the caller closes it. Its waiters learn it is retired.
    pub(crate) fn take(&self) -> Option<Arc<WatcherSet>> {
        let set = self.active().take();
        if let Some(set) = &set {
            set.retired.send_replace(true);
        }
        set
    }

    /// Cancels the watchers of `set` and waits (a short while) until they ended.
    pub(crate) async fn close(set: &Arc<WatcherSet>) {
        set.token.cancel();
        let tasks = std::mem::take(
            &mut *set
                .tasks
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        );
        for task in tasks {
            if tokio::time::timeout(CLOSE_WAIT, task).await.is_err() {
                log::warn!(
                    "a mod folder watcher did not stop within {} s",
                    CLOSE_WAIT.as_secs()
                );
            }
        }
    }

    /// Makes `set` the live set. Another live set would be a bug, so it is cancelled rather than leaked.
    fn install(&self, set: Arc<WatcherSet>) {
        let stale = {
            let mut active = self.active();
            active.replace(set)
        };
        if let Some(stale) = stale {
            stale.retired.send_replace(true);
            stale.token.cancel();
        }
    }

    fn is_active(&self, set: &WatcherSet) -> bool {
        self.active()
            .as_ref()
            .is_some_and(|active| active.id == set.id)
    }

    /// True once every waited-for watcher is ready and the set still is the live one; false if the set is taken first.
    pub(crate) async fn when_ready(&self, set: &Arc<WatcherSet>) -> bool {
        let mut retired = set.retired.subscribe();
        let ready = async {
            for receiver in &set.ready {
                let mut receiver = receiver.clone();
                let _ = receiver.wait_for(|ready| *ready).await;
            }
        };
        tokio::select! {
            () = ready => self.is_active(set),
            _ = retired.wait_for(|retired| *retired) => false,
        }
    }
}

/// Receives what one watch request reports and hands the events to the set's handler task.
struct SetOut {
    watched: Watched,
    events: UnboundedSender<SetEvent>,
    ready: tokio_watch::Sender<bool>,
    roots: usize,
    ready_roots: AtomicUsize,
}

impl SetOut {
    fn mark_ready(&self) {
        self.ready.send_replace(true);
    }
}

impl WatchOut for SetOut {
    fn ready(&self, _root_id: &str) {
        if self.ready_roots.fetch_add(1, Ordering::SeqCst) + 1 >= self.roots {
            self.mark_ready();
        }
    }

    fn events(&self, _root_id: &str, events: Vec<WatchEventItem>) {
        for item in events {
            // The app listens to no directory events.
            let kind = match item.kind {
                WatchEventKind::Added => Kind::Add,
                WatchEventKind::Changed => Kind::Change,
                WatchEventKind::Removed => Kind::Unlink,
                WatchEventKind::AddedDir | WatchEventKind::RemovedDir => continue,
            };
            let path = String::from_utf16_lossy(&item.path_units);
            let _ = self.events.send(SetEvent {
                watched: self.watched,
                kind,
                path,
                is_directory: item.is_directory,
            });
        }
    }

    fn error(&self, _root_id: &str, code: String, message: String) {
        // Without an error listener a watcher error used to abort the pending "add" (e.g. EBUSY while Explorer is still
        // copying a pack); it is only logged.
        log::info!("{} watcher error: {code} {message}", self.watched.name());
    }
}

fn is_legacy_bin(path: &str) -> bool {
    path.to_lowercase().ends_with("_legacy.bin")
}

/// A thumbnail candidate in the data or a custom folder. These never take the pack handlers.
fn is_image_event(event: &SetEvent) -> bool {
    let lower = event.path.to_lowercase();
    matches!(event.watched, Watched::Data | Watched::Custom)
        && !event.is_directory
        && (lower.ends_with(".png") || lower.ends_with(".jpg"))
}

/// Images of backups and of our own upload folders (hard links of the mod's image) are nobody's thumbnail.
fn is_ignored_image(path: &str) -> bool {
    path.contains("whmm_backups")
        || Path::new(path)
            .components()
            .any(|part| part.as_os_str().to_string_lossy().starts_with("whmm_uploads_"))
}

fn root(
    index: usize,
    path: &Path,
    depth: u32,
    follow_symlinks: bool,
    stability_ms: u32,
) -> WatchRootArgs {
    WatchRootArgs {
        root_id: index.to_string(),
        path_units: crate::watch::units_of(path),
        depth,
        follow_symlinks,
        settle: Some(WatchSettleArgs {
            stability_ms,
            poll_ms: 100,
        }),
    }
}

struct Plan {
    watched: Watched,
    roots: Vec<WatchRootArgs>,
    ignore_substrings: Vec<String>,
    file_extensions: Vec<String>,
}

/// The downloads folder beside the content folder (the same text replacement the TypeScript did).
fn downloads_folder(content_folder: &str) -> String {
    content_folder
        .replace('\\', "/")
        .replace("//", "/")
        .replacen("/content/", "/downloads/", 1)
}

impl AppState {
    /// The game and folders the app has right now.
    pub(crate) fn capture_scope(&self) -> Scope {
        self.read(|inner| {
            let game = inner.current_game_name().to_owned();
            let (data_folder, content_folder, custom_folders) = inner.watch_folders(&game);
            Scope {
                game,
                data_folder,
                content_folder,
                custom_folders,
            }
        })
    }

    pub(crate) fn scope_is_valid(&self, scope: &Scope) -> bool {
        self.read(|inner| inner.scope_is_valid(scope))
    }

    /// True while `set` is the live set and the app still is on its game and folders.
    pub(crate) fn watcher_is_live(&self, set: &WatcherSet) -> bool {
        self.watchers.is_active(set) && self.scope_is_valid(&set.scope())
    }

    /// Stops the watchers (quit): the live set leaves the owner and its watchers end.
    pub(crate) async fn close_watchers(&self) {
        self.close_saves_watcher().await;
        if let Some(set) = self.watchers.take() {
            WatcherOwner::close(&set).await;
        }
    }

    fn plans(set_data: &str, content: &str, custom: &[String], epic_mods: Option<&str>, stability_ms: u32) -> Vec<Plan> {
        let mod_filters = || (vec!["whmm_backups".to_owned()], vec![".pack".to_owned()]);
        let (ignore, extensions) = mod_filters();
        let mut plans = vec![
            Plan {
                watched: Watched::Content,
                // An Epic game has no content (or downloads) folder to watch.
                roots: (!content.is_empty()).then(|| root(0, Path::new(content), 1, true, stability_ms)).into_iter().collect(),
                ignore_substrings: ignore.clone(),
                file_extensions: vec![".pack".to_owned(), "_legacy.bin".to_owned()],
            },
            Plan {
                watched: Watched::Downloads,
                roots: (!content.is_empty())
                    .then(|| root(0, Path::new(&downloads_folder(content)), 1, true, stability_ms))
                    .into_iter()
                    .collect(),
                ignore_substrings: ignore.clone(),
                file_extensions: extensions.clone(),
            },
        ];
        // Data and custom folders also report the images a mod's thumbnail comes from.
        let with_images = || vec![".pack".to_owned(), ".png".to_owned(), ".jpg".to_owned()];
        let data_roots: Vec<_> = [
            Path::new(set_data).to_path_buf(),
            Path::new(set_data).join("modding"),
        ]
        .into_iter()
        .filter(|folder| folder.exists())
        .enumerate()
        .map(|(index, folder)| root(index, &folder, 0, false, stability_ms))
        .collect();
        plans.push(Plan {
            watched: Watched::Data,
            roots: data_roots,
            ignore_substrings: ignore.clone(),
            file_extensions: with_images(),
        });
        let custom_roots: Vec<_> = custom
            .iter()
            .filter(|folder| Path::new(folder.as_str()).exists())
            .enumerate()
            .map(|(index, folder)| {
                let depth = if epic_mods == Some(folder.as_str()) { 2 } else { 1 };
                root(index, Path::new(folder), depth, false, stability_ms)
            })
            .collect();
        if !custom_roots.is_empty() {
            plans.push(Plan {
                watched: Watched::Custom,
                roots: custom_roots,
                ignore_substrings: ignore,
                file_extensions: with_images(),
            });
        }
        plans
    }

    /// Installs the watchers of the run's game, once the TypeScript tail of the scan has finished. A newer scan or a
    /// switch to another game since the run started means nothing is installed. `first_scan` is the run's listing before
    /// the subscription filter; with it, one background re-scan runs once the watchers are ready.
    pub(crate) async fn install_watchers(
        self: &Arc<Self>,
        run: u64,
        game: &str,
        first_scan: Option<Vec<JsonObject>>,
    ) {
        if self.watchers.is_disabled() || !self.read(|inner| inner.scan_is_current(run, game)) {
            return;
        }
        // The old set leaves the owner before it is awaited, so a late close can never touch a newer set.
        if let Some(previous) = self.watchers.take() {
            WatcherOwner::close(&previous).await;
        }
        // From here to the install there is no wait: the check holds and no other run can create a set.
        let installed = self.read(|inner| {
            if !inner.scan_is_current(run, game) {
                return None;
            }
            let (data, content, custom) = inner.watch_folders(game);
            let folders = inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_obj);
            let epic_mods = folders.and_then(epic::mods_folder);
            if data.is_empty() || (content.is_empty() && !folders.is_some_and(epic::is_epic)) {
                return None;
            }
            Some(self.start_set(game, data, content, custom, epic_mods))
        });
        let Some(set) = installed else { return };
        if let Some(first) = first_scan {
            let state = self.clone();
            let game = game.to_owned();
            tokio::spawn(
                async move { state.check_for_missed_changes(run, &game, set, first).await },
            );
        }
    }

    /// Creates the watchers of one set and installs it. Called under the state lock.
    fn start_set(
        self: &Arc<Self>,
        game: &str,
        data: String,
        content: String,
        custom: Vec<String>,
        epic_mods: Option<String>,
    ) -> Arc<WatcherSet> {
        log::info!("content folder: {content}");
        let id = self.watchers.next_id.fetch_add(1, Ordering::SeqCst) + 1;
        let token = CancelToken::new();
        let (retired, _) = tokio_watch::channel(false);
        let (events_tx, events_rx) = unbounded_channel();
        let plans = Self::plans(
            &data,
            &content,
            &custom,
            epic_mods.as_deref(),
            self.watchers.stability_ms.load(Ordering::SeqCst),
        );
        let mut tasks = Vec::new();
        let mut ready = Vec::new();
        for plan in plans {
            let (ready_tx, ready_rx) = tokio_watch::channel(false);
            if plan.watched != Watched::Downloads {
                ready.push(ready_rx);
            }
            let out = Arc::new(SetOut {
                watched: plan.watched,
                events: events_tx.clone(),
                ready: ready_tx,
                roots: plan.roots.len(),
                ready_roots: AtomicUsize::new(0),
            });
            if plan.roots.is_empty() {
                out.mark_ready();
                continue;
            }
            if plan.watched == Watched::Downloads {
                log::info!("downloads folder: {}", downloads_folder(&content));
            }
            let args = WatchStartArgs {
                roots: plan.roots,
                atomic_ms: 100,
                polling: None,
                ignore_substrings: plan.ignore_substrings,
                file_extensions: plan.file_extensions,
            };
            let name = plan.watched.name();
            let task_token = token.clone();
            tasks.push(tokio::spawn(async move {
                let handle: Arc<dyn WatchOut> = out.clone();
                match watch_run(args, task_token, handle).await {
                    Ok(()) => {}
                    Err(error) if error.code == "CANCELLED" => {}
                    Err(error) => log::info!("{name} watcher error: {}", error.message),
                }
                // A watcher that could not start is an error, then ready, so nobody waits for it forever.
                out.mark_ready();
            }));
        }
        let set = Arc::new(WatcherSet {
            id,
            game: game.to_owned(),
            data_folder: data,
            content_folder: content,
            custom_folders: custom,
            token,
            tasks: Mutex::new(tasks),
            retired,
            ready,
        });
        let state = self.clone();
        let consumer_set = set.clone();
        tokio::spawn(async move { state.consume_events(consumer_set, events_rx).await });
        self.watchers.install(set.clone());
        set
    }

    pub(super) async fn consume_events(
        self: Arc<Self>,
        set: Arc<WatcherSet>,
        mut events: UnboundedReceiver<SetEvent>,
    ) {
        // Image events are collected until they pause (or have waited too long). The refresh runs between pack events, so
        // it sees their result.
        let stability = self.watchers.stability_ms.load(Ordering::SeqCst);
        let quiet = Duration::from_millis(u64::from(stability.saturating_mul(2).min(THUMBNAIL_QUIET_MS)));
        let mut images = ImageBatch::new(quiet);
        loop {
            // Before further events, so a backlog cannot postpone a batch that is due.
            if !images.is_empty() && tokio::time::Instant::now() >= images.due {
                self.refresh_thumbnails(&set, images.take()).await;
                continue;
            }
            let event = tokio::select! {
                biased;
                event = events.recv() => event,
                () = tokio::time::sleep_until(images.due), if !images.is_empty() => continue,
            };
            let Some(event) = event else { break };
            if is_image_event(&event) {
                if !is_ignored_image(&event.path) && self.watcher_is_live(&set) {
                    images.push(event.path, tokio::time::Instant::now());
                }
                continue;
            }
            if self.watcher_event_is_ignored(&set, &event) || !self.watcher_is_live(&set) {
                continue;
            }
            self.handle_watcher_event(&set, event).await;
        }
    }

    /// Gives the listed mods that could use one of the `touched` images their thumbnail of now, and tells the renderer
    /// about those that changed or whose image file was touched.
    async fn refresh_thumbnails(self: &Arc<Self>, set: &WatcherSet, touched: Vec<String>) {
        if !self.watcher_is_live(set) {
            return;
        }
        let listed: Vec<JsonObject> = self.read(|inner| {
            let all = inner.fields.get("allMods").and_then(Json::as_arr);
            all.into_iter()
                .flatten()
                .filter_map(|mod_| match mod_ {
                    Json::Obj(mod_) => Some(mod_.clone()),
                    _ => None,
                })
                .collect()
        });
        let data_folder = set.data_folder.clone();
        let updates = tokio::task::spawn_blocking(move || {
            super::mods::thumbnail_updates(&data_folder, listed, &touched)
        });
        let Ok(updates) = updates.await else { return };
        let scope = set.scope();
        let changed = self.txn(|tx| {
            let mut changed = Vec::new();
            if !tx.inner.scope_is_valid(&scope) {
                return changed;
            }
            let mut all = tx.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default();
            // The first mod listed at each path.
            let mut listed_at = HashMap::new();
            for (index, listed) in all.iter().enumerate() {
                if let Json::Obj(known) = listed {
                    listed_at.entry(pack_path_key(&text(known.get("path")))).or_insert(index);
                }
            }
            for update in updates {
                let Some(&index) = listed_at.get(&pack_path_key(&update.path)) else { continue };
                let Some(Json::Obj(known)) = all.get_mut(index) else { continue };
                if text(known.get("imgPath")) == update.img_path && !update.touched {
                    continue;
                }
                known.insert("imgPath", Json::from(update.img_path.as_str()));
                changed.push(json!({
                    "path": text(known.get("path")),
                    "imgPath": update.img_path,
                    "imgVersion": update.img_version,
                }));
                if !update.img_path.is_empty() {
                    tx.inner.mod_thumbnails.insert(update.img_path);
                }
            }
            if !changed.is_empty() {
                tx.set("allMods", Json::Arr(all));
            }
            changed
        });
        if !changed.is_empty() {
            self.send_to_main("setModThumbnails", &changed);
        }
    }

    /// The app's ignore rules, applied to every event.
    fn watcher_event_is_ignored(&self, set: &WatcherSet, event: &SetEvent) -> bool {
        let path = &event.path;
        if path.contains("whmm_backups") {
            return true;
        }
        let not_a_pack = !event.is_directory && !path.ends_with(".pack");
        match event.watched {
            Watched::Content => not_a_pack && !is_legacy_bin(path),
            Watched::Downloads | Watched::Custom => not_a_pack,
            Watched::Data => not_a_pack || self.is_vanilla_data_pack(set, path),
        }
    }

    /// Vanilla packs are never mods: a raw rename during the initial scan can make a watcher report a pack that already
    /// exists, and a game update reports a change; either would otherwise list the vanilla pack as a mod.
    fn is_vanilla_data_pack(&self, set: &WatcherSet, path: &str) -> bool {
        let file = Path::new(path);
        let in_data_folder = file.parent().is_some_and(|parent| {
            match (
                std::path::absolute(parent),
                std::path::absolute(&set.data_folder),
            ) {
                (Ok(parent), Ok(data)) => parent == data,
                _ => false,
            }
        });
        let name = file
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        in_data_folder
            && self.read(|inner| {
                inner.current_game_name() == set.game
                    && inner.all_vanilla_pack_names.contains(&name)
            })
    }

    async fn handle_watcher_event(self: &Arc<Self>, set: &Arc<WatcherSet>, event: SetEvent) {
        let scope = self.capture_scope();
        let path = event.path.as_str();
        match (event.watched, event.kind) {
            (Watched::Content, Kind::Add) => {
                log::info!("NEW CONTENT ADD {path}");
                if is_legacy_bin(path) {
                    // the created .pack link fires its own add event
                    if let Some(folder) = Path::new(path).parent() {
                        let id = folder
                            .file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.ensure_legacy_pack(&folder.to_string_lossy(), &id)
                            .await;
                    }
                    return;
                }
                self.pack_found_by_watcher(path, false, &scope).await;
            }
            (Watched::Content, Kind::Unlink) => {
                log::info!("NEW CONTENT UNLINK {path}");
                if !is_legacy_bin(path) {
                    self.pack_deleted(path, true, &scope).await;
                }
            }
            (Watched::Content, Kind::Change) => {
                log::info!("NEW CONTENT CHANGE {path}");
                if !is_legacy_bin(path) {
                    self.pack_changed_on_disk(path, false, &scope).await;
                }
            }
            // A short connection to Steam, as Electron made; the Workshop copy in the content folder is what lists the mod.
            (Watched::Downloads, Kind::Add) => {
                log::info!("NEW DOWNLOADS ADD {path}");
                self.spawn_steam(&set.game, vec!["justRun".to_owned()]);
            }
            (Watched::Downloads, Kind::Unlink) => log::info!("NEW DOWNLOADS UNLINK {path}"),
            (Watched::Downloads, Kind::Change) => {}
            (Watched::Data, Kind::Add) => {
                log::info!("dataWatcher add: {path}");
                self.pack_found_by_watcher(path, true, &scope).await;
            }
            (Watched::Data, Kind::Unlink) => self.pack_deleted(path, false, &scope).await,
            (Watched::Data, Kind::Change) => {
                log::info!("data pack changed: {path}");
                self.pack_changed_on_disk(path, false, &scope).await;
            }
            (Watched::Custom, Kind::Add) => self.pack_found_by_watcher(path, true, &scope).await,
            (Watched::Custom, Kind::Unlink) => self.pack_deleted(path, false, &scope).await,
            (Watched::Custom, Kind::Change) => self.pack_changed_on_disk(path, true, &scope).await,
        }
    }

    /// A watcher's "add": nothing happens for a pack the list already knows unchanged.
    async fn pack_found_by_watcher(
        self: &Arc<Self>,
        path: &str,
        from_watcher: bool,
        scope: &Scope,
    ) {
        if self.is_known_unchanged_pack(path).await || !self.scope_is_valid(scope) {
            return;
        }
        self.pack_found(path, from_watcher, scope).await;
    }

    /// Makes the packs of a legacy (Shogun 2) Workshop item, which downloads as `<ugchandle>_legacy.bin`.
    async fn ensure_legacy_pack(self: &Arc<Self>, folder: &str, workshop_id: &str) {
        let key = pack_path_key(folder);
        if !self
            .watchers
            .legacy_in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(key.clone())
        {
            return;
        }
        let listed = folder.to_owned();
        let names: Vec<String> = tokio::task::spawn_blocking(move || {
            std::fs::read_dir(listed)
                .map(|entries| {
                    entries
                        .flatten()
                        .map(|entry| entry.file_name().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default()
        })
        .await
        .unwrap_or_default();
        let bin: Option<String> = if names
            .iter()
            .any(|name| name.to_lowercase().ends_with(".pack"))
        {
            None
        } else {
            names.into_iter().find(|name| is_legacy_bin(name))
        };
        if let Some(bin) = bin {
            self.materialize_legacy_pack(folder, workshop_id, &bin)
                .await;
        }
        self.watchers
            .legacy_in_flight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&key);
    }

    // ---- The handlers ---------------------------------------------------------------------------------------------

    /// The mod of a pack path, built from the folder the path is in.
    pub(crate) async fn build_mod_object(self: &Arc<Self>, path: &str) -> Option<JsonObject> {
        let source = self.scan_source(&self.current_game())?;
        let path = path.to_owned();
        let built = tokio::task::spawn_blocking(move || {
            let mut log = Vec::new();
            let result =
                super::mods::build_one(&source, &path, &std::collections::HashMap::new(), &mut log);
            (result, log)
        })
        .await
        .ok()?;
        for line in built.1 {
            log::info!("{line}");
        }
        let built = built.0.ok().flatten()?;
        if let Some(image) = built
            .get("imgPath")
            .and_then(Json::as_str)
            .filter(|image| !image.is_empty())
        {
            let image = image.to_owned();
            self.txn(|tx| tx.inner.mod_thumbnails.insert(image));
        }
        Some(built)
    }

    /// `onNewPackFound`: builds the mod, reads its header, lists it and tells the renderer.
    pub(crate) async fn pack_found(
        self: &Arc<Self>,
        path: &str,
        from_watcher: bool,
        scope: &Scope,
    ) {
        let message = format!("MOD ADDED: {path}");
        log::info!("{message}");
        self.send_to_main("handleLog", &message);
        let built = self.build_mod_object(path).await;
        if !self.scope_is_valid(scope) {
            return;
        }
        let Some(mut mod_) = built else { return };
        if let Some(header) = self
            .read_pack_header(&scope.game, &text(mod_.get("path")))
            .await
        {
            if !self.scope_is_valid(scope) {
                return;
            }
            mod_.insert("isMovie", Json::Bool(header.is_movie));
            mod_.insert("hasStartpos", Json::Bool(header.has_startpos));
            mod_.insert(
                "dependencyPacks",
                Json::Arr(
                    header
                        .dependency_packs
                        .iter()
                        .map(|name| Json::from(name.as_str()))
                        .collect(),
                ),
            );
        }
        if !self.scope_is_valid(scope) {
            return;
        }
        // Keep main's list current until the renderer's next saveConfig; `is_known_unchanged_pack` reads it.
        // Only the disk stats are refreshed: the renderer owns fields like isEnabled.
        self.upsert_listed_mod(mod_.clone());
        self.send_to_main("addMod", &Json::Obj(mod_.clone()));
        // we get "add" from the data watcher if it's a symlink on app launch, ignore that case
        if !from_watcher || !matches!(mod_.get("isSymbolicLink"), Some(Json::Bool(true))) {
            self.send_to_main(
                "addToast",
                &json!({ "type": "success", "messages": ["loc:addedMod", text(mod_.get("name"))], "startTime": super::log::now_ms() }),
            );
        }
        if is_workshop(&mod_) {
            self.workshop_pack_added(&scope.game, &text(mod_.get("workshopId")));
        }
    }

    async fn read_pack_header(
        self: &Arc<Self>,
        game: &str,
        path: &str,
    ) -> Option<pack_headers::PackHeaderData> {
        let user_data = self.facts().map(|facts| facts.user_data_dir)?;
        let args = PackHeadersScanArgs {
            game: game.to_owned(),
            user_data_path: user_data,
            paths: vec![path.to_owned()],
        };
        match tokio::task::spawn_blocking(move || pack_headers::scan(args)).await {
            Ok(Ok(result)) => {
                let header = result
                    .headers
                    .into_iter()
                    .find(|header| header.path == path);
                if header.is_none() {
                    log::info!("Native pack header scan returned no entry for {path}");
                }
                header
            }
            Ok(Err(error)) => {
                log::info!("{}", error.message);
                None
            }
            Err(error) => {
                log::info!("{error}");
                None
            }
        }
    }

    /// `onPackDeleted`: takes the pack out of the list and tells the renderer. `from_content` is a Workshop pack that left
    /// the content folder: the link to it in the data folder goes too, when it points at the deleted pack.
    pub(crate) async fn pack_deleted(
        self: &Arc<Self>,
        path: &str,
        from_content: bool,
        scope: &Scope,
    ) {
        self.packs.invalidate(path);
        // The pack's customizable entry, its cache record, its analysis and the cached flow outputs go too.
        self.forget_written_pack(path).await;
        if !self.scope_is_valid(scope) {
            return;
        }
        self.remove_listed_mod(path);
        let message = format!("MOD REMOVED: {path}");
        log::info!("{message}");
        self.send_to_main("handleLog", &message);
        self.send_to_main("removeMod", &path);
        if !self.scope_is_valid(scope) {
            return;
        }
        if from_content && !scope.data_folder.is_empty() {
            // One step from this check to the unlink: after a switch the link of that name is another game's.
            let outcome = self.read(|inner| {
                if inner.current_game_name() != scope.game
                    || inner.watch_folders(&scope.game).0 != scope.data_folder
                {
                    return None;
                }
                let data: Vec<u16> = scope.data_folder.encode_utf16().collect();
                let deleted: Vec<u16> = path.encode_utf16().collect();
                Some(remove_data_link_pointing_at(&data, &deleted))
            });
            match outcome {
                None => return,
                Some(DataLinkOutcome::Removed) => self.send_to_main("removeMod", &path),
                // Only a link that points at the deleted pack goes; a link of that name to another pack stays.
                Some(DataLinkOutcome::Refused(reason)) => log::info!(
                    "data link {} kept: {reason}",
                    Path::new(&scope.data_folder)
                        .join(Path::new(path).file_name().unwrap_or_default())
                        .display()
                ),
                Some(DataLinkOutcome::Failed { message, .. }) => {
                    log::info!("deleted content pack doesn't have a symbolic link in data");
                    log::info!("{message}");
                }
            }
        }
    }

    /// The disk reports events for packs that did not change (e.g. a read updating the last-access time on Windows).
    /// The listed mod's stats come from `lstat`, so a pack with the listed size and time did not change.
    pub(crate) async fn is_known_unchanged_pack(&self, path: &str) -> bool {
        let key = pack_path_key(path);
        let known = self.read(|inner| {
            inner
                .fields
                .get("allMods")
                .and_then(Json::as_arr)
                .and_then(|all| {
                    all.iter()
                        .find(|listed| pack_path_key(&text(listed.get("path"))) == key)
                        .cloned()
                })
        });
        let Some(known) = known else { return false };
        let (Some(Json::Num(time)), Some(Json::Num(size))) =
            (known.get("lastChangedLocal"), known.get("size"))
        else {
            return false;
        };
        if *size < 0.0 {
            return false;
        }
        let (path, size, time) = (path.to_owned(), *size, *time);
        tokio::task::spawn_blocking(move || match std::fs::symlink_metadata(path) {
            Ok(stats) => {
                stats.len() as f64 == size
                    && stats.modified().ok().and_then(whmm_core::js::node_mtime_ms) == Some(time)
            }
            Err(_) => false,
        })
        .await
        .unwrap_or(false)
    }

    /// `onPackChangedOnDisk`: lists the pack again.
    pub(crate) async fn pack_changed_on_disk(
        self: &Arc<Self>,
        path: &str,
        from_watcher: bool,
        scope: &Scope,
    ) {
        if self.is_known_unchanged_pack(path).await || !self.scope_is_valid(scope) {
            return;
        }
        let viewer_aliases = self.viewer_aliases_for_path(path);
        let path_key = super::scan::physical_pack_path_key(path);
        for alias in viewer_aliases
            .iter()
            .filter(|alias| super::scan::physical_pack_path_key(alias) != path_key)
        {
            self.packs.invalidate(alias);
            self.forget_written_pack(alias).await;
            if !self.scope_is_valid(scope) {
                return;
            }
        }
        self.pack_deleted(path, false, scope).await;
        if !self.scope_is_valid(scope) {
            return;
        }
        // The viewer is told the pack is stale, except when this exact file identity came from our writer.
        if !self.take_matching_programmatic_pack_write(path) {
            let viewer_paths = if viewer_aliases.is_empty() {
                vec![path]
            } else {
                viewer_aliases.iter().map(String::as_str).collect()
            };
            for viewer_path in viewer_paths {
                self.sink.emit_window(
                    crate::events::WindowTarget::Viewer,
                    "viewerPackChangedOnDisk",
                    json!(viewer_path).to_string(),
                );
            }
        }
        // Also after the viewer step, whichever way it went.
        if !self.scope_is_valid(scope) {
            return;
        }
        self.pack_found(path, from_watcher, scope).await;
    }

    /// Once, after the watchers of a new set are ready: lists the mods again and handles what the first scan missed,
    /// because the watchers ignore what existed when they started and the scan can be older than a change.
    /// Compared against the first scan before the subscription filter, so a filtered pack is never added back.
    async fn check_for_missed_changes(
        self: &Arc<Self>,
        run: u64,
        game: &str,
        set: Arc<WatcherSet>,
        first_scan: Vec<JsonObject>,
    ) {
        if !self.watchers.when_ready(&set).await {
            return;
        }
        let still_valid =
            || self.read(|inner| inner.scan_is_current(run, game)) && self.watcher_is_live(&set);
        if !still_valid() {
            return;
        }
        let scope = self.capture_scope();
        let Some(source) = self.scan_source(game) else {
            return;
        };
        let second_scan = match self.build_mods(&source).await {
            Ok(built) => built.mods,
            Err(error) => {
                log::info!("Mod list check after the watchers started failed: {error}");
                return;
            }
        };
        let keyed = |mods: &[JsonObject]| {
            mods.iter()
                .map(|mod_| (pack_path_key(&text(mod_.get("path"))), mod_.clone()))
                .collect::<Vec<_>>()
        };
        let (first, second) = (keyed(&first_scan), keyed(&second_scan));
        let first_by_key: std::collections::HashMap<&str, &JsonObject> = first
            .iter()
            .map(|(key, mod_)| (key.as_str(), mod_))
            .collect();
        let second_keys: HashSet<&str> = second.iter().map(|(key, _)| key.as_str()).collect();
        let is_listed = |key: &str| {
            self.read(|inner| {
                inner
                    .fields
                    .get("allMods")
                    .and_then(Json::as_arr)
                    .is_some_and(|all| {
                        all.iter()
                            .any(|listed| pack_path_key(&text(listed.get("path"))) == key)
                    })
            })
        };
        for (key, mod_) in &second {
            if !still_valid() {
                return;
            }
            let path = text(mod_.get("path"));
            match first_by_key.get(key.as_str()) {
                None => {
                    if self.is_known_unchanged_pack(&path).await {
                        continue;
                    }
                    if !still_valid() {
                        return;
                    }
                    self.pack_found(&path, true, &scope).await;
                }
                Some(before) => {
                    let changed = before.get("size") != mod_.get("size")
                        || before.get("lastChangedLocal") != mod_.get("lastChangedLocal");
                    if changed && is_listed(key) {
                        self.pack_changed_on_disk(&path, true, &scope).await;
                    }
                }
            }
        }
        for (key, mod_) in &first {
            if second_keys.contains(key.as_str()) {
                continue;
            }
            if !still_valid() {
                return;
            }
            if !is_listed(key) {
                continue;
            }
            let path = text(mod_.get("path"));
            let probe = path.clone();
            let gone = tokio::task::spawn_blocking(move || matches!(std::fs::symlink_metadata(probe), Err(error) if error.kind() == std::io::ErrorKind::NotFound)).await.unwrap_or(false);
            if !gone {
                continue;
            }
            // Never from the content folder: this check must not delete a symbolic link.
            if still_valid() && is_listed(key) {
                self.pack_deleted(&path, false, &scope).await;
            }
        }
    }
}

#[cfg(test)]
mod image_batch_tests {
    use super::*;

    fn batch() -> (ImageBatch, tokio::time::Instant) {
        (ImageBatch::new(Duration::from_millis(200)), tokio::time::Instant::now())
    }

    #[test]
    fn repeats_are_kept_once_in_first_seen_order_and_postpone_the_quiet_delay() {
        let (mut batch, start) = batch();
        for (at, path) in [(0, "b.png"), (50, "a.png"), (100, "b.png"), (150, "A.png"), (300, "a.png")] {
            batch.push(path.to_string(), start + Duration::from_millis(at));
        }
        assert_eq!(batch.due, start + Duration::from_millis(500));
        assert_eq!(batch.take(), ["b.png", "a.png", "A.png"]);
        assert!(batch.is_empty());
        batch.push("b.png".to_string(), start);
        assert_eq!(batch.take(), ["b.png"], "a taken batch forgets what it saw");
    }

    #[test]
    fn images_that_never_pause_are_due_at_the_maximum_age() {
        let (mut batch, start) = batch();
        for step in 0..100 {
            batch.push("a.png".to_string(), start + Duration::from_millis(step * 100));
        }
        assert_eq!(batch.due, start + Duration::from_secs(2));
        batch.take();
        batch.push("a.png".to_string(), start + Duration::from_secs(20));
        assert_eq!(batch.due, start + Duration::from_millis(20_200), "the age starts again with the next batch");
    }
}
