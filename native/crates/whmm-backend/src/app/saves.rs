//! Game saves (`gameSaves.ts`, `getSaveFiles`, `setupSavesWatcher`, `getPacksInSave` and the `requestSaves`,
//! `getPacksInSave` and `getListOfPacksInSave` handlers of the TypeScript main process).
//!
//! The saves folder is `<appData>/The Creative Assembly/<Game>/save_games`: `appData` is the Roaming known folder on
//! Windows (what Electron's `app.getPath("appData")` returns), and the Proton prefix of the game's Steam library on
//! Linux. [`SavesOwner`] holds the list the saves watcher keeps (`savesPopulated` carries it) and the one live watcher:
//! a newer setup (game switch) replaces the older one, whose callbacks then do nothing.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};

use serde::Serialize;
use tokio::task::JoinHandle;

use super::games;
use super::state::AppState;
use crate::backend::CancelToken;
use crate::watch::{watch_run, WatchEventItem, WatchEventKind, WatchOut, WatchRootArgs, WatchStartArgs};

/// How long closing the watcher waits for it to stop.
const CLOSE_WAIT: Duration = Duration::from_secs(2);
/// How long a setup waits for the watcher's first scan.
const READY_WAIT: Duration = Duration::from_secs(5);

/// One entry of the saves folder, as the renderer's `GameSave`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Save {
    pub(crate) name: String,
    /// Modification time in milliseconds since the epoch, -1 when it could not be read.
    pub(crate) last_changed: f64,
}

struct SavesWatcher {
    token: CancelToken,
    task: JoinHandle<()>,
}

impl SavesWatcher {
    async fn close(self) {
        self.token.cancel();
        if tokio::time::timeout(CLOSE_WAIT, self.task).await.is_err() {
            log::warn!("the saves watcher did not stop within {} s", CLOSE_WAIT.as_secs());
        }
    }
}

#[derive(Default)]
struct SavesInner {
    saves: Vec<Save>,
    /// The game the watcher is set up for; `None` until the first scan sets it up.
    watched_game: Option<String>,
    watcher: Option<SavesWatcher>,
}

#[derive(Default)]
pub(crate) struct SavesOwner {
    inner: Mutex<SavesInner>,
    /// Bumped on every setup and on close; callbacks of a replaced watcher see a stale value and do nothing.
    generation: AtomicU64,
    /// Off in this crate's own tests (open directory handles break temp-dir cleanup on Windows); tests of the saves turn it on.
    disabled: AtomicBool,
    #[cfg(test)]
    folder_override: Mutex<Option<PathBuf>>,
}

impl SavesOwner {
    pub(crate) fn new() -> Self {
        let owner = Self::default();
        owner.disabled.store(cfg!(test), Ordering::SeqCst);
        owner
    }

    fn lock(&self) -> MutexGuard<'_, SavesInner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A game switch that clears the packs also makes the next scan set the watcher up again.
    pub(crate) fn forget_watched_game(&self) {
        self.lock().watched_game = None;
    }

    /// Records `game` as the watched one. False when it already is.
    fn mark_watched(&self, game: &str) -> bool {
        let mut inner = self.lock();
        if inner.watched_game.as_deref() == Some(game) {
            return false;
        }
        inner.watched_game = Some(game.to_owned());
        true
    }

    fn is_watched(&self, game: &str) -> bool {
        self.lock().watched_game.as_deref() == Some(game)
    }

    #[cfg(test)]
    pub(crate) fn enable(&self) {
        self.disabled.store(false, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn override_folder(&self, folder: &Path) {
        *self.folder_override.lock().unwrap() = Some(folder.to_path_buf());
    }

    #[cfg(test)]
    pub(crate) fn current(&self) -> Vec<Save> {
        self.lock().saves.clone()
    }
}

// ---- The folder ------------------------------------------------------------------------------------------------

/// The Roaming `appData` folder of the user (`app.getPath("appData")`).
fn roaming_app_data(home: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(known) = windows_roaming_app_data() {
            return known;
        }
        if let Some(env) = std::env::var_os("APPDATA").filter(|value| !value.is_empty()) {
            return PathBuf::from(env);
        }
        home.join("AppData").join("Roaming")
    }
    #[cfg(not(windows))]
    {
        if cfg!(target_os = "macos") {
            home.join("Library").join("Application Support")
        } else {
            std::env::var_os("XDG_CONFIG_HOME").filter(|value| !value.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".config"))
        }
    }
}

#[cfg(windows)]
fn windows_roaming_app_data() -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_RoamingAppData, SHGetKnownFolderPath};
    let mut raw: *mut u16 = std::ptr::null_mut();
    // SAFETY: `raw` receives a CoTaskMem string that is freed below; no token (the current user).
    let result = unsafe { SHGetKnownFolderPath(&FOLDERID_RoamingAppData, 0, std::ptr::null_mut(), &mut raw) };
    if result < 0 || raw.is_null() {
        if !raw.is_null() {
            // SAFETY: allocated by `SHGetKnownFolderPath`.
            unsafe { CoTaskMemFree(raw.cast()) };
        }
        return None;
    }
    // SAFETY: on success `raw` is a NUL-terminated UTF-16 string.
    let path = unsafe {
        let mut length = 0usize;
        while *raw.add(length) != 0 {
            length += 1;
        }
        let units = std::slice::from_raw_parts(raw, length);
        let path = PathBuf::from(std::ffi::OsString::from_wide(units));
        CoTaskMemFree(raw.cast());
        path
    };
    Some(path)
}

fn home_dir() -> PathBuf {
    let key = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(key).filter(|value| !value.is_empty()).map(PathBuf::from).unwrap_or_default()
}

/// The Archive Folder name each game saves under (`gameToAppDataFolderName`).
fn app_data_folder_name(game: &str) -> &'static str {
    match game {
        "wh2" => "Warhammer2",
        "wh3" => "Warhammer3",
        "threeKingdoms" => "ThreeKingdoms",
        "attila" => "Attila",
        "troy" => "Troy",
        "pharaoh" => "Pharaoh",
        "dynasties" => "PharaohDynasties",
        "rome2" => "Rome2",
        "shogun2" => "Shogun2",
        "thrones" => "ThronesofBritannia",
        _ => "Warhammer3",
    }
}

/// The saves folder of `game` from its parts: `app_data` is the Roaming folder, `proton` the Linux case (the game's
/// Steam library `steamapps` folder, when one is known).
fn saves_folder_in(game: &str, app_data: &Path, linux: Option<LinuxPrefix<'_>>) -> PathBuf {
    let root = match linux {
        None => app_data.to_path_buf(),
        Some(linux) => {
            let steam_id = games::game(game).map_or("1142710", |info| info.steam_id);
            let prefix = match linux.steam_apps_folder {
                Some(steam_apps) => Path::new(steam_apps).join("compatdata").join(steam_id).join("pfx"),
                None => linux.home.join(".local").join("share").join("Steam").join("steamapps").join("compatdata").join(steam_id).join("pfx"),
            };
            prefix.join("drive_c").join("users").join("steamuser").join("AppData").join("Roaming")
        }
    };
    root.join("The Creative Assembly").join(app_data_folder_name(game)).join("save_games")
}

/// [`saves_folder_in`] for the tests: `linux_home` set means the Proton layout.
#[cfg(test)]
pub(crate) fn saves_folder_in_for_test(game: &str, app_data: &Path, linux_home: Option<&Path>, steam_apps: Option<&str>) -> PathBuf {
    saves_folder_in(game, app_data, linux_home.map(|home| LinuxPrefix { home, steam_apps_folder: steam_apps }))
}

struct LinuxPrefix<'a> {
    home: &'a Path,
    steam_apps_folder: Option<&'a str>,
}

// ---- Reading ---------------------------------------------------------------------------------------------------

fn modified_ms(path: &Path) -> Option<f64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => after.as_secs_f64() * 1000.0,
        Err(before) => -(before.duration().as_secs_f64() * 1000.0),
    })
}

/// Every entry of `folder` (folders too, like `readdirSync`) with its modification time. An unreadable folder gives none.
fn read_saves(folder: &Path) -> Vec<Save> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => {
            log::error!("{error}");
            return Vec::new();
        }
    };
    let mut saves: Vec<Save> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if saves.iter().any(|save| save.name == name) {
            continue;
        }
        let last_changed = modified_ms(&folder.join(&name)).unwrap_or(-1.0);
        saves.push(Save { name, last_changed });
    }
    saves
}

/// The pack names a save lists: every `\0name.pack` of its bytes read as 7-bit ASCII (`/\0[^\0]+?\.pack/g`, without the
/// leading NUL).
pub(crate) fn pack_names_in(bytes: &[u8]) -> Vec<String> {
    // Node's "ascii" decoding drops the high bit, so a 0x80 byte counts as a NUL too.
    let at = |index: usize| bytes[index] & 0x7f;
    let mut names = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        if at(start) != 0 {
            start += 1;
            continue;
        }
        // From this NUL: one or more non-NUL characters up to the first ".pack".
        let first = start + 1;
        let mut end = first;
        let mut stop = None;
        while end < bytes.len() && at(end) != 0 {
            if end >= first + 5 && (0..5).all(|offset| at(end - 4 + offset) == b".pack"[offset]) {
                stop = Some(end + 1);
                break;
            }
            end += 1;
        }
        match stop {
            Some(stop) => {
                names.push((first..stop).map(|index| char::from(at(index))).collect());
                start = stop;
            }
            // A later NUL (or none) may start a match of its own.
            None => start = end.max(start + 1),
        }
    }
    names
}

/// Acceptance seam: appends every published payload (`<channel>\t<json>` per line) to the file named by `WHMM_DUMP_SAVES`.
fn dump_payload(channel: &str, json: &str) {
    use std::io::Write;
    if let Some(path) = std::env::var_os("WHMM_DUMP_SAVES").filter(|path| !path.is_empty()) {
        if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(file, "{channel}\t{json}");
        }
    }
}

fn is_save_event(item: &WatchEventItem) -> bool {
    !item.is_directory && !matches!(item.kind, WatchEventKind::AddedDir | WatchEventKind::RemovedDir)
}

/// The last segment of a path of either separator style (`path.win32.basename`).
fn base_name(path: &str) -> &str {
    path.rsplit(['\\', '/']).next().unwrap_or(path)
}

// ---- The state side --------------------------------------------------------------------------------------------

impl AppState {
    /// The saves folder of `game` (async: on Linux the game's Steam library is looked up once).
    pub(crate) async fn saves_folder(self: &Arc<Self>, game: &str) -> PathBuf {
        #[cfg(test)]
        if let Some(folder) = self.saves.folder_override.lock().unwrap().clone() {
            return folder;
        }
        let home = home_dir();
        if cfg!(target_os = "linux") {
            let steam_apps = self.steam_apps_folder(game).await;
            return saves_folder_in(game, &roaming_app_data(&home), Some(LinuxPrefix { home: &home, steam_apps_folder: steam_apps.as_deref() }));
        }
        saves_folder_in(game, &roaming_app_data(&home), None)
    }

    /// `getSaveFiles`: lists the saves folder of `game` and makes that the list the watcher keeps.
    async fn get_save_files(self: &Arc<Self>, game: &str) -> Vec<Save> {
        let folder = self.saves_folder(game).await;
        let saves = tokio::task::spawn_blocking(move || read_saves(&folder)).await.unwrap_or_default();
        self.saves.lock().saves = saves.clone();
        saves
    }

    fn publish_saves(&self, saves: &[Save]) {
        dump_payload("savesPopulated", &serde_json::to_string(saves).unwrap_or_default());
        self.send_to_main("savesPopulated", &saves);
    }

    /// `requestSaves`: tells the main window the saves of the current game.
    pub(crate) async fn request_saves(self: &Arc<Self>) {
        let game = self.current_game();
        let saves = self.get_save_files(&game).await;
        self.publish_saves(&saves);
    }

    /// `getPacksInSave`: the pack names a save of the current game lists.
    pub(crate) async fn packs_in_save(self: &Arc<Self>, save_name: &str) -> Vec<String> {
        log::info!("Getting packs from save: {save_name}");
        let game = self.current_game();
        let folder = self.saves_folder(&game).await;
        let name = Path::new(save_name);
        // A save is a file of the saves folder: nothing that leaves it.
        let mut parts = name.components();
        let single = matches!((parts.next(), parts.next()), (Some(std::path::Component::Normal(_)), None));
        if !single {
            log::warn!("{save_name} is not a save of the saves folder");
            return Vec::new();
        }
        let path = folder.join(name);
        match tokio::task::spawn_blocking(move || std::fs::read(path)).await {
            Ok(Ok(bytes)) => {
                let names = pack_names_in(&bytes);
                log::info!("mods in save: {names:?}");
                names
            }
            Ok(Err(error)) => {
                log::info!("{error}");
                Vec::new()
            }
            Err(_) => Vec::new(),
        }
    }

    /// The `packsInSave` event of `getPacksInSave`.
    pub(crate) async fn send_packs_in_save(self: &Arc<Self>, save_name: &str) {
        let packs = self.packs_in_save(save_name).await;
        dump_payload("packsInSave", &serde_json::to_string(&packs).unwrap_or_default());
        self.send_to_main("packsInSave", &packs);
    }

    /// Sets the saves watcher up for `game` once per game (the scan's tail) and tells the window the saves.
    pub(crate) async fn start_saves(self: &Arc<Self>, game: &str) {
        if self.saves.disabled.load(Ordering::SeqCst) || !self.saves.mark_watched(game) {
            return;
        }
        let saves = self.get_save_files(game).await;
        self.setup_saves_watcher(game).await;
        // A switch since then made another game the watched one: its own setup tells the window.
        if self.saves.is_watched(game) {
            self.publish_saves(&saves);
            // Acceptance seam: also answers `getPacksInSave` for the save named by `WHMM_DUMP_SAVES_PACKS`.
            if let Some(name) = std::env::var("WHMM_DUMP_SAVES_PACKS").ok().filter(|name| !name.is_empty()) {
                self.send_packs_in_save(&name).await;
            }
        }
    }

    /// `setupSavesWatcher`: replaces the watcher by one on the saves folder of `game`.
    pub(crate) async fn setup_saves_watcher(self: &Arc<Self>, game: &str) {
        let generation = self.saves.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let previous = self.saves.lock().watcher.take();
        if let Some(previous) = previous {
            previous.close().await;
        }
        let folder = self.saves_folder(game).await;
        let Some(mut ready) = self.install_saves_watcher(generation, &folder) else { return };
        // The watcher counts once its first scan is done, so a save written right after the setup is not missed.
        let _ = tokio::time::timeout(READY_WAIT, ready.wait_for(|ready| *ready)).await;
    }

    /// Starts the watcher of setup `generation` unless a newer setup (or a close) came first.
    fn install_saves_watcher(self: &Arc<Self>, generation: u64, folder: &Path) -> Option<tokio::sync::watch::Receiver<bool>> {
        let mut inner = self.saves.lock();
        // A newer setup started while this one waited: it owns the watcher.
        if generation != self.saves.generation.load(Ordering::SeqCst) {
            return None;
        }
        let token = CancelToken::new();
        let (ready_tx, ready_rx) = tokio::sync::watch::channel(false);
        let out: Arc<dyn WatchOut> = Arc::new(SavesOut { state: self.clone(), generation, folder: folder.to_path_buf(), ready: ready_tx.clone() });
        let args = WatchStartArgs {
            roots: vec![WatchRootArgs { root_id: "0".to_owned(), path_units: crate::watch::units_of(folder), depth: 0, follow_symlinks: true, settle: None }],
            atomic_ms: 100,
            polling: None,
            ignore_substrings: Vec::new(),
            file_extensions: vec![".save".to_owned()],
        };
        let task_token = token.clone();
        let task = tokio::spawn(async move {
            match watch_run(args, task_token, out).await {
                Ok(()) => {}
                Err(error) if error.code == "CANCELLED" => {}
                Err(error) => log::info!("saves watcher error: {}", error.message),
            }
            // A watcher that could not start is logged, then ready, so nobody waits for it.
            ready_tx.send_replace(true);
        });
        inner.watcher = Some(SavesWatcher { token, task });
        Some(ready_rx)
    }

    /// Closes the saves watcher and makes a setup still in progress give up (quit).
    pub(crate) async fn close_saves_watcher(&self) {
        self.saves.generation.fetch_add(1, Ordering::SeqCst);
        let watcher = self.saves.lock().watcher.take();
        if let Some(watcher) = watcher {
            watcher.close().await;
        }
    }
}

/// Receives what the saves watcher reports and keeps the list (the callbacks of `setupSavesWatcher`).
struct SavesOut {
    state: Arc<AppState>,
    generation: u64,
    folder: PathBuf,
    ready: tokio::sync::watch::Sender<bool>,
}

impl WatchOut for SavesOut {
    fn ready(&self, _root_id: &str) {
        self.ready.send_replace(true);
    }

    fn events(&self, _root_id: &str, events: Vec<WatchEventItem>) {
        for item in events.iter().filter(|item| is_save_event(item)) {
            let path = String::from_utf16_lossy(&item.path_units);
            let name = base_name(&path).to_owned();
            // The list and its publication move together, so two callbacks never publish out of order.
            let mut inner = self.state.saves.lock();
            if self.generation != self.state.saves.generation.load(Ordering::SeqCst) {
                return;
            }
            match item.kind {
                WatchEventKind::Added | WatchEventKind::Changed => {
                    let last_changed = modified_ms(Path::new(&path)).or_else(|| modified_ms(&self.folder.join(&name)));
                    match inner.saves.iter_mut().find(|save| save.name == name) {
                        Some(existing) => {
                            if let Some(last_changed) = last_changed {
                                existing.last_changed = last_changed;
                            }
                        }
                        None => inner.saves.push(Save { name: name.clone(), last_changed: last_changed.unwrap_or(-1.0) }),
                    }
                    log::info!("Save {}: {path}", if item.kind == WatchEventKind::Added { "added" } else { "changed" });
                }
                WatchEventKind::Removed => {
                    inner.saves.retain(|save| save.name != name);
                    log::info!("Save removed: {path}");
                }
                WatchEventKind::AddedDir | WatchEventKind::RemovedDir => continue,
            }
            let saves = inner.saves.clone();
            self.state.publish_saves(&saves);
        }
    }

    fn error(&self, _root_id: &str, _code: String, message: String) {
        log::info!("saves watcher error: {message}");
    }
}
