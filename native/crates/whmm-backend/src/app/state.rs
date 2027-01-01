//! `AppState`: the main-process state that Rust owns (T1). Every change goes through [`AppState::txn`]: the closure
//! mutates the mirrored fields, and when it changed any, the version is bumped once and the delta (plus the window
//! events the closure queued) is emitted before the lock is released. Event order therefore equals version order, and a
//! check-then-publish (the newest scan, the game switch) is atomic, which TypeScript got from being single threaded.
//!
//! The mirrored fields are one ordered JSON object (`fields`) with the `appData` field names. Each remembers the version
//! that last changed it, so [`AppState::changes_since`] can hand a caller everything it may have missed: the mirror
//! never loses a field when a command result overtakes an event (see `src/appStateMirror.ts`).
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Instant, SystemTime};

use serde::{Deserialize, Serialize};
use whmm_core::json::{Json, JsonObject};

use super::games::GAMES;
use super::log::{AppLog, DEFAULT_MAX_SIZE, DEV_MAX_SIZE};
use super::platform;
use crate::error::CommandError;
use crate::events::{EventSink, WindowTarget};

/// What the shell knows before Rust can ask: handed to [`AppState::init`] once per process.
#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlatformFacts {
    pub is_dev: bool,
    pub app_version: String,
    /// `%APPDATA%\wh3mm` (the `user_data` resolver of the Tauri shell).
    pub user_data_dir: String,
    /// Folder of the running executable (the legacy second copy of `config.json` lives there on Windows).
    #[serde(default)]
    pub exe_dir: String,
    /// `process.argv.slice(1)` / `std::env::args().skip(1)`.
    #[serde(default)]
    pub start_args: Vec<String>,
    /// The OS locale (`en-US`); Rust asks the OS when the shell has none (Tauri).
    #[serde(default)]
    pub os_locale: Option<String>,
    /// The folder with the bundled `schema_<game>.json.zst` files (`WHMM_SCHEMA_DIR`,
    /// else `<exe>/schema`). Empty when unknown: the feature inputs then fail with a message that names it.
    #[serde(default)]
    pub schema_dir: String,
    /// Where asset URLs point: `http://whmm.localhost` in the app (`<base>/<host>/<path>`), empty for
    /// `whmm://<host>/<path>`. Process-wide (`whmm_features::asset_url::set_base`), set once by `init`.
    #[serde(default)]
    pub asset_url_base: String,
    /// The shell's resource folder; empty means `<exe>/resources`.
    #[serde(default)]
    pub resources_dir: String,
    /// A built app: only the bundled tools are used.
    #[serde(default)]
    pub is_packaged: bool,
}

/// A versioned set of changed `appData` fields (whole new values, `appData` names). The snapshot has every field.
#[derive(Debug, Clone, PartialEq)]
pub struct AppStateDelta {
    pub version: u64,
    pub changes: JsonObject,
}

impl AppStateDelta {
    pub fn to_json(&self) -> Json {
        let mut object = JsonObject::new();
        object.insert("version", Json::Num(self.version as f64));
        object.insert("changes", Json::Obj(self.changes.clone()));
        Json::Obj(object)
    }

    pub fn to_json_string(&self) -> String {
        self.to_json().to_json_string()
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let json = Json::parse(text).map_err(|e| e.to_string())?;
        let version = match json.get("version") {
            Some(Json::Num(version)) => *version as u64,
            _ => return Err("delta without a version".into()),
        };
        let changes = json
            .get("changes")
            .and_then(Json::as_obj)
            .cloned()
            .ok_or("delta without changes")?;
        Ok(Self { version, changes })
    }
}

pub(crate) struct Inner {
    version: u64,
    field_versions: HashMap<String, u64>,
    /// The mirrored fields, `appData` names.
    pub(crate) fields: JsonObject,
    pub(crate) facts: Option<PlatformFacts>,
    /// Set by `sendApiExists`: main-window events before it are dropped (the renderer has no listeners yet).
    pub(crate) main_ready: bool,
    pub(crate) has_read_config: bool,
    /// The `.pack` names of the game's manifest, as the newest scan published them.
    pub(crate) all_vanilla_pack_names: Vec<String>,
    /// The newest config the renderer sent, or the one read at start (`lastAcceptedConfig`).
    pub(crate) last_accepted_config: Option<Json>,
    pub(crate) switch_requests: u64,
    pub(crate) last_activated: u64,
    pub(crate) last_session_key: Option<String>,
    pub(crate) session_key_known: bool,
    /// The number of the newest mod scan; only that run may publish.
    pub(crate) scan_generation: u64,
    /// First-run import callbacks per game: `(game, mods to import)`.
    pub(crate) scan_pending: Vec<(String, Vec<String>)>,
    /// Runs that have finished (the newest ones).
    pub(crate) scan_finished: std::collections::HashSet<u64>,
    /// The images the asset protocol may serve as mod thumbnails.
    pub(crate) mod_thumbnails: std::collections::HashSet<String>,
    /// Set by the test seam: nothing goes online.
    pub(crate) offline: bool,
    /// What the config read last asked of the Workshop staging cleanup (`enabled`, game folder), until the shell-less
    /// (Tauri) config read has run it.
    pub(crate) staging_cleanup_check: Option<(bool, Option<String>)>,
    /// The `--game` of the start arguments has been applied or ignored.
    pub(crate) launch_game_taken: bool,
    /// The main page takes game requests of later launches; otherwise the latest one waits here.
    pub(crate) game_requests_ready: bool,
    pub(crate) pending_game_request: Option<String>,
}

/// One state transaction: field changes plus queued window events.
pub(crate) struct Txn<'a> {
    pub(crate) inner: &'a mut Inner,
    changes: JsonObject,
    windows: Vec<(WindowTarget, String, String)>,
}

impl Txn<'_> {
    /// Sets a mirrored field; returns whether the value changed.
    pub(crate) fn set(&mut self, key: &str, value: Json) -> bool {
        if self.inner.fields.get(key) == Some(&value) {
            return false;
        }
        self.inner.fields.insert(key, value.clone());
        self.changes.insert(key, value);
        true
    }

    pub(crate) fn set_bool(&mut self, key: &str, value: bool) -> bool {
        self.set(key, Json::Bool(value))
    }

    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        self.inner.fields.get(key)
    }

    pub(crate) fn get_str(&self, key: &str) -> String {
        self.inner
            .fields
            .get(key)
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    pub(crate) fn get_bool(&self, key: &str) -> bool {
        matches!(self.inner.fields.get(key), Some(Json::Bool(true)))
    }

    /// Queues `channel` for the main window; dropped while the renderer has not said hello.
    pub(crate) fn send_main<T: Serialize>(&mut self, channel: &str, payload: &T) {
        if !self.inner.main_ready {
            return;
        }
        self.send_window(WindowTarget::Main, channel, payload);
    }

    /// Queues `channel` for a window (no readiness gate: the secondary windows say hello on their own).
    pub(crate) fn send_window<T: Serialize>(
        &mut self,
        target: WindowTarget,
        channel: &str,
        payload: &T,
    ) {
        if let Ok(json) = serde_json::to_string(payload) {
            self.windows.push((target, channel.to_owned(), json));
        }
    }
}

pub(crate) struct AppState {
    pub(crate) sink: Arc<dyn EventSink>,
    /// The same open-pack registry used by commands, so watchers can detach physical path aliases synchronously.
    pub(crate) packs: Arc<crate::packs::PackRegistry>,
    inner: Mutex<Inner>,
    log: OnceLock<Arc<AppLog>>,
    poll_started: AtomicBool,
    mounted: Arc<AtomicBool>,
    started: OnceLock<Instant>,
    pub(crate) config_io: super::config_store::ConfigIo,
    #[cfg(test)]
    pub(crate) hooks: super::test_hooks::Hooks,
    /// Trusted startup-configured Steam sidecar. Set only by the Tauri host, never from renderer input.
    pub(crate) steam_sidecar: OnceLock<std::path::PathBuf>,
    /// The `ProgramData` folder tests read Epic installs from (see `epic_program_data`).
    #[cfg(any(test, feature = "test-harness"))]
    pub(crate) epic_program_data_override: OnceLock<std::path::PathBuf>,
    /// The sidecar processes that run now.
    pub(crate) sidecars: crate::steam_worker::Sidecars,
    /// The app update in progress (at most one).
    pub(crate) update: Arc<super::update::UpdateSlot>,
    /// Workshop actions run natively (Tauri): download waits, the resubscribe queue and the running repair.
    pub(crate) workshop: super::workshop::WorkshopHost,
    /// The game launch in progress (T6a1), cancelled on quit.
    pub(crate) launch: super::launch::LaunchHost,
    /// The control server's snapshot, refreshed from here on every relevant change.
    control: OnceLock<Arc<crate::app_control::hub::Hub>>,
    /// The live mod folder watchers.
    pub(crate) watchers: super::watchers::WatcherOwner,
    pub(crate) saves: super::saves::SavesOwner,
    /// The open game log, the log list watcher and the error-count cache.
    pub(crate) game_logs: super::game_logs::GameLogHost,
    /// The customizable mods map the renderer shows.
    pub(crate) customizable: super::customizable::CustomizableOwner,
    pub(crate) compatibility: super::compatibility::CompatibilityOwner,
    pub(crate) global_search: super::global_search::SearchOwner,
    /// What the main window learned of the packs `readMods` read.
    pub(crate) analysis: super::readmods::PackAnalysis,
    /// The feature inputs layer: request generations, index confirmations, the cache generation (T3a).
    pub(crate) feature: super::feature::FeatureHost,
    pub(crate) esf_requests: super::map::EsfRequests,
    /// Wakes the callers waiting for the newest scan.
    pub(crate) scan_done: tokio::sync::Notify,
    /// Workshop metadata waiting to be sent (`setModData` is debounced): the queue and the number of the last addition.
    pub(crate) mod_data: Mutex<(Vec<Json>, u64)>,
    /// Viewer window lifetime and tab state are process-wide so the shell can replay them after reload.
    pub(crate) viewer: Mutex<super::ViewerSessions>,
    /// Exact identities of recent app writes, consumed by the corresponding filesystem event only.
    programmatic_pack_writes: Mutex<HashMap<String, (u64, Option<SystemTime>)>>,
}

/// The mirrored fields the control server's snapshot is built from.
const CONTROL_FIELDS: [&str; 5] = [
    "currentGame",
    "gamesToGameFolderPaths",
    "isAppControlEnabled",
    "isWH3Running",
    "enabledMods",
];

fn initial_fields() -> JsonObject {
    let mut folder_paths = JsonObject::new();
    let mut game_config = JsonObject::new();
    for game in GAMES {
        folder_paths.insert(game.id, Json::Obj(super::config::empty_game_folder_paths()));
        game_config.insert(game.id, super::config::empty_game_config());
    }
    let empty_array = || Json::Arr(vec![]);
    let mut fields = JsonObject::new();
    for (key, value) in [
        ("startArgs", empty_array()),
        ("isAdmin", false.into()),
        ("canCreateSymbolicLinks", false.into()),
        ("isWH3Running", false.into()),
        ("currentGame", "wh3".into()),
        ("gamesToGameFolderPaths", Json::Obj(folder_paths)),
        ("gamesToSteamAppsFolderPaths", Json::Obj(JsonObject::new())),
        ("gameToConfig", Json::Obj(game_config)),
        ("currentLanguage", Json::Null),
        ("isUsingEnglishLocalizations", false.into()),
        ("isFeaturesForModdersEnabled", false.into()),
        ("moddersPrefix", "".into()),
        ("isRigidModelV2CompressionEnabled", true.into()),
        ("compressModsOnUpload", true.into()),
        ("isShowingSkillNodeSetNames", false.into()),
        ("isShowingSkillsRankPanel", false.into()),
        ("isShowingSkillDbKeys", false.into()),
        ("hideRepeatedKeyPrefixes", true.into()),
        ("isGroupingSkillSetsByCulture", true.into()),
        ("isShowingHiddenSkills", true.into()),
        ("isShowingHiddenModifiersInsideSkills", true.into()),
        ("isCheckingSkillRequirements", true.into()),
        ("isViewerKeyColumnFirst", true.into()),
        ("isViewerKeyColumnPinned", true.into()),
        ("isViewerShowingNames", false.into()),
        ("viewerTableTextSize", viewer_table_text_size(None).into()),
        ("skillTreesDisplayMode", "window".into()),
        ("technologyTreesDisplayMode", "window".into()),
        ("isChangingGameProcessPriority", false.into()),
        ("isAppControlEnabled", true.into()),
        ("isCompatCheckingVanillaPacks", false.into()),
        ("recentPackPaths", empty_array()),
        ("loadOrderRules", empty_array()),
        ("disabledModLoadOrderRules", empty_array()),
        ("loadOrderRuleDisabledPacks", empty_array()),
        ("allMods", empty_array()),
        ("enabledMods", empty_array()),
        ("modLoadOrderRules", Json::Obj(JsonObject::new())),
        ("subscribedModIds", empty_array()),
        ("gameUpdates", empty_array()),
        ("allVanillaPackNames", empty_array()),
        ("scanRunId", Json::Num(0.0)),
    ] {
        fields.insert(key, value);
    }
    fields
}

impl AppState {
    #[cfg(test)]
    pub(crate) fn new(sink: Arc<dyn EventSink>) -> Self {
        Self::with_packs(sink, Arc::new(crate::packs::PackRegistry::default()))
    }

    pub(crate) fn with_packs(
        sink: Arc<dyn EventSink>,
        packs: Arc<crate::packs::PackRegistry>,
    ) -> Self {
        Self {
            sink,
            packs,
            inner: Mutex::new(Inner {
                version: 0,
                field_versions: HashMap::new(),
                fields: initial_fields(),
                facts: None,
                main_ready: false,
                has_read_config: false,
                all_vanilla_pack_names: Vec::new(),
                last_accepted_config: None,
                switch_requests: 0,
                last_activated: 0,
                last_session_key: None,
                session_key_known: false,
                scan_generation: 0,
                scan_pending: Vec::new(),
                scan_finished: Default::default(),
                mod_thumbnails: Default::default(),
                offline: false,
                staging_cleanup_check: None,
                launch_game_taken: false,
                game_requests_ready: false,
                pending_game_request: None,
            }),
            log: OnceLock::new(),
            poll_started: AtomicBool::new(false),
            mounted: Arc::new(AtomicBool::new(false)),
            started: OnceLock::new(),
            config_io: Default::default(),
            #[cfg(test)]
            hooks: Default::default(),
            steam_sidecar: OnceLock::new(),
            #[cfg(any(test, feature = "test-harness"))]
            epic_program_data_override: OnceLock::new(),
            sidecars: Default::default(),
            update: Arc::default(),
            workshop: Default::default(),
            launch: Default::default(),
            control: OnceLock::new(),
            watchers: super::watchers::WatcherOwner::new(),
            saves: super::saves::SavesOwner::new(),
            game_logs: Default::default(),
            customizable: Default::default(),
            compatibility: Default::default(),
            global_search: Default::default(),
            analysis: Default::default(),
            feature: Default::default(),
            esf_requests: Default::default(),
            scan_done: Default::default(),
            mod_data: Mutex::new((Vec::new(), 0)),
            viewer: Mutex::new(super::ViewerSessions::default()),
            programmatic_pack_writes: Mutex::new(HashMap::new()),
        }
    }

    /// Connects the control server's hub (once, when the backend is built) and gives it its first snapshot.
    pub(crate) fn attach_control(&self, hub: Arc<crate::app_control::hub::Hub>) {
        if self.control.set(hub).is_ok() {
            self.refresh_control(&self.lock());
        }
    }

    /// The packs open in any viewer window.
    pub(crate) fn viewer_open_paths(&self) -> Vec<String> {
        self.viewer.lock().unwrap_or_else(|p| p.into_inner()).open_paths()
    }

    /// Open viewer paths that currently resolve to the same physical pack as a watcher event.
    pub(crate) fn viewer_aliases_for_path(&self, path: &str) -> Vec<String> {
        let changed_key = super::scan::physical_pack_path_key(path);
        let viewers = self.viewer.lock().unwrap_or_else(|p| p.into_inner());
        // Every spelling a window holds, as each page matches its own.
        let mut aliases: Vec<String> = Vec::new();
        for open in viewers.0.values().flat_map(|session| &session.snapshot.open_pack_paths) {
            if super::scan::physical_pack_path_key(open) == changed_key && !aliases.contains(open) {
                aliases.push(open.clone());
            }
        }
        aliases
    }

    /// Record the exact file identity produced by a successful pack writer.
    pub(crate) fn note_programmatic_pack_write(&self, path: &str) {
        let Ok(metadata) = std::fs::metadata(path) else {
            return;
        };
        self.programmatic_pack_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                super::scan::physical_pack_path_key(path),
                (metadata.len(), metadata.modified().ok()),
            );
    }

    /// Consume a write stamp only if the filesystem event still describes that exact write. A later external edit
    /// therefore remains visible even when the app previously wrote the same path.
    pub(crate) fn take_matching_programmatic_pack_write(&self, path: &str) -> bool {
        let key = super::scan::physical_pack_path_key(path);
        let expected = self
            .programmatic_pack_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&key);
        let Some(expected) = expected else {
            return false;
        };
        std::fs::metadata(path)
            .is_ok_and(|metadata| (metadata.len(), metadata.modified().ok()) == expected)
    }

    /// Rebuilds the control snapshot from the mirrored fields (everything `status` reports except `ready`).
    fn refresh_control(&self, inner: &Inner) {
        let Some(hub) = self.control.get() else {
            return;
        };
        let game = inner
            .fields
            .get("currentGame")
            .and_then(Json::as_str)
            .unwrap_or_default()
            .to_owned();
        let game_path = inner
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|all| all.get(&game))
            .and_then(|paths| paths.get("gamePath"))
            .and_then(Json::as_str)
            .filter(|path| !path.is_empty())
            .map(std::path::PathBuf::from);
        hub.apply_app_fields(crate::app_control::hub::AppState {
            app_version: inner
                .facts
                .as_ref()
                .map(|facts| facts.app_version.clone())
                .unwrap_or_default(),
            ready: false,
            control_enabled: matches!(
                inner.fields.get("isAppControlEnabled"),
                Some(Json::Bool(true))
            ),
            process_name: super::games::process_name(&game)
                .unwrap_or_default()
                .to_owned(),
            game,
            game_path,
            is_game_running: matches!(inner.fields.get("isWH3Running"), Some(Json::Bool(true))),
            enabled_mod_count: match inner.fields.get("enabledMods") {
                Some(Json::Arr(mods)) => mods.len() as u32,
                _ => 0,
            },
        });
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Runs `f` under the lock; records the new version of the changed fields and emits the queued window events before
    /// unlocking.
    pub(crate) fn txn<R>(&self, f: impl FnOnce(&mut Txn<'_>) -> R) -> R {
        let mut guard = self.lock();
        let mut txn = Txn {
            inner: &mut guard,
            changes: JsonObject::new(),
            windows: Vec::new(),
        };
        let result = f(&mut txn);
        let Txn {
            changes, windows, ..
        } = txn;
        if !changes.is_empty() {
            guard.version += 1;
            let version = guard.version;
            for key in changes.keys() {
                guard.field_versions.insert(key.clone(), version);
            }
            // The technology data is built with the language and the English option.
            if ["currentLanguage", "isUsingEnglishLocalizations"].iter().any(|key| changes.contains_key(key)) {
                self.feature.tech.drop_current();
            }
            if CONTROL_FIELDS.iter().any(|key| changes.contains_key(key)) {
                self.refresh_control(&guard);
            }
        }
        for (target, channel, json) in windows {
            self.sink.emit_window(target, &channel, json);
        }
        result
    }

    /// Reads under the lock.
    pub(crate) fn read<R>(&self, f: impl FnOnce(&Inner) -> R) -> R {
        f(&self.lock())
    }

    fn snapshot_of(inner: &Inner) -> AppStateDelta {
        AppStateDelta {
            version: inner.version,
            changes: inner.fields.clone(),
        }
    }

    /// Every mirrored field with the current version (the init snapshot).
    #[cfg(test)]
    pub(crate) fn snapshot(&self) -> AppStateDelta {
        Self::snapshot_of(&self.lock())
    }

    /// The fields that changed after `since`, with the current version. A caller that applies it (the mirror) cannot
    /// miss a field whose own event is still in flight: that event, now older than the mirror, is dropped as stale.
    pub(crate) fn changes_since(&self, since: u64) -> AppStateDelta {
        let inner = self.lock();
        let mut changes = JsonObject::new();
        for (key, value) in inner.fields.iter() {
            if inner.field_versions.get(key).copied().unwrap_or(0) > since {
                changes.insert(key.clone(), value.clone());
            }
        }
        AppStateDelta {
            version: inner.version,
            changes,
        }
    }

    pub(crate) fn log(&self) -> Option<&Arc<AppLog>> {
        self.log.get()
    }

    pub(crate) fn facts(&self) -> Option<PlatformFacts> {
        self.lock().facts.clone()
    }

    /// Records `facts`, detects admin and symlink rights, opens the log file and returns the full snapshot. Once per process.
    pub(crate) fn init(&self, facts: PlatformFacts) -> Result<AppStateDelta, CommandError> {
        let is_admin = platform::is_admin();
        let can_symlink =
            platform::can_create_symbolic_links(is_admin, platform::developer_mode_enabled);
        self.init_with(facts, is_admin, can_symlink)
    }

    pub(crate) fn init_with(
        &self,
        facts: PlatformFacts,
        is_admin: bool,
        can_symlink: bool,
    ) -> Result<AppStateDelta, CommandError> {
        let mut guard = self.lock();
        if guard.facts.is_some() {
            return Err(CommandError::invalid_args(
                "The app state is already initialised",
            ));
        }
        let max_size = if facts.is_dev {
            DEV_MAX_SIZE
        } else {
            DEFAULT_MAX_SIZE
        };
        match AppLog::open(std::path::Path::new(&facts.user_data_dir), max_size) {
            Ok(log) => {
                let _ = self.log.set(Arc::new(log));
            }
            Err(error) => eprintln!(
                "whmm: the log file could not be opened under {}: {error}",
                facts.user_data_dir
            ),
        }
        let language = super::lang::default_language(
            facts
                .os_locale
                .clone()
                .or_else(platform::os_locale)
                .as_deref(),
        );
        guard.fields.insert(
            "startArgs",
            Json::Arr(
                facts
                    .start_args
                    .iter()
                    .map(|arg| Json::from(arg.as_str()))
                    .collect(),
            ),
        );
        guard.fields.insert("isAdmin", is_admin.into());
        guard
            .fields
            .insert("canCreateSymbolicLinks", can_symlink.into());
        guard.fields.insert("currentLanguage", language.into());
        whmm_features::asset_url::set_base(&facts.asset_url_base);
        guard.facts = Some(facts);
        guard.version = 1;
        self.refresh_control(&guard);
        let snapshot = Self::snapshot_of(&guard);
        drop(guard);
        let _ = self.started.set(Instant::now());
        if let Some(log) = self.log() {
            log.write_now("info", &format!("isAdmin: {is_admin}"));
            log.write_now("info", &format!("canCreateSymbolicLinks: {can_symlink}"));
        }
        self.start_mount_watchdog();
        Ok(snapshot)
    }

    #[cfg(test)]
    /// Test seam (`app_test_boot`, only with `WHMM_TEST_STATE=1`): initialises the state if nobody did, with the
    /// main window ready, then sets the given mirrored fields. Returns every field with the current version.
    pub(crate) fn test_boot(
        &self,
        user_data_dir: &str,
        fields: &JsonObject,
    ) -> Result<AppStateDelta, CommandError> {
        if self.facts().is_none() {
            let mut facts = PlatformFacts {
                is_dev: false,
                app_version: "0.0.0-test".into(),
                user_data_dir: user_data_dir.to_owned(),
                exe_dir: String::new(),
                start_args: Vec::new(),
                os_locale: Some("en-US".into()),
                schema_dir: std::env::var("WHMM_SCHEMA_DIR").unwrap_or_default(),
                asset_url_base: String::new(),
                resources_dir: String::new(),
                is_packaged: false,
            };
            facts.exe_dir = String::new();
            self.init_with(facts, true, true)?;
        } else if !user_data_dir.is_empty() {
            // A test that boots again (another folder, another schema folder) moves the facts the captures read.
            let mut inner = self.lock();
            if let Some(facts) = inner.facts.as_mut() {
                facts.user_data_dir = user_data_dir.to_owned();
                if let Ok(schema_dir) = std::env::var("WHMM_SCHEMA_DIR") {
                    if !schema_dir.is_empty() {
                        facts.schema_dir = schema_dir;
                    }
                }
            }
        }
        self.txn(|tx| {
            tx.inner.main_ready = true;
            tx.inner.offline = true;
            for (key, value) in fields.iter() {
                if key == "hasReadConfig" {
                    tx.inner.has_read_config = value.is_truthy();
                } else if tx.inner.fields.contains_key(key) {
                    if key == "allVanillaPackNames" {
                        // The scan keeps the names beside the field; the feature capture reads them from there.
                        tx.inner.all_vanilla_pack_names = value
                            .as_arr()
                            .map(|names| {
                                names
                                    .iter()
                                    .filter_map(|name| name.as_str().map(str::to_owned))
                                    .collect()
                            })
                            .unwrap_or_default();
                    }
                    tx.set(key, value.clone());
                }
            }
        });
        Ok(self.changes_since(0))
    }

    /// Logs once when the main renderer has not reported its React mount within ten seconds.
    fn start_mount_watchdog(&self) {
        let mounted = self.mounted.clone();
        let log = self.log().cloned();
        let spawned = std::thread::Builder::new().name("whmm-mount-watchdog".into()).spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(10));
            if !mounted.load(Ordering::SeqCst) {
                if let Some(log) = log {
                    log.write_now("info", "[startup] Main renderer did not report a React mount within 10 seconds");
                }
            }
        });
        if let Err(error) = spawned {
            eprintln!("whmm: could not start the mount watchdog: {error}");
        }
    }

    pub(crate) fn renderer_main_mounted(&self) {
        if self.mounted.swap(true, Ordering::SeqCst) {
            return;
        }
        let elapsed = self
            .started
            .get()
            .map(|at| at.elapsed().as_millis())
            .unwrap_or(0);
        if let Some(log) = self.log() {
            log.write_now(
                "info",
                &format!("[startup] Main renderer React mounted after {elapsed}ms"),
            );
        }
    }

    /// `sendApiExists`: the renderer's listeners exist. Sends the start-up facts. The first call also starts the game poll.
    pub(crate) fn send_api_exists(&self) -> Result<(), CommandError> {
        let Some(facts) = self.facts() else {
            return Err(CommandError::internal(
                "The app state was not initialised before sendApiExists",
            ));
        };
        // The renderer starts over with an empty customizable mods map.
        self.customizable.forget_sent();
        self.txn(|tx| {
            tx.inner.main_ready = true;
            let start_args = tx.get("startArgs").cloned().unwrap_or(Json::Arr(vec![]));
            let (is_admin, can_symlink) = (
                tx.get_bool("isAdmin"),
                tx.get_bool("canCreateSymbolicLinks"),
            );
            let skills = skills_view_options(tx);
            tx.send_main("handleLog", &"API now exists");
            tx.send_main("setIsDev", &facts.is_dev);
            tx.send_main("setStartArgs", &start_args);
            tx.send_main("setIsAdmin", &is_admin);
            tx.send_main("setCanCreateSymbolicLinks", &can_symlink);
            tx.send_main("setSkillsViewOptions", &skills);
            let viewer_table = viewer_table_options(tx);
            tx.send_main("setViewerTableOptions", &viewer_table);
        });
        Ok(())
    }

    /// What the skills or technology window gets when it says it listens (`skillsAreReady` and
    /// `techTreesAreReady`): the start-up facts, and for the skills window the view options.
    pub(crate) fn send_tree_window_startup(&self, target: WindowTarget) {
        self.txn(|tx| {
            let text = |tx: &Txn<'_>, key: &str| tx.get(key).cloned().unwrap_or(Json::Null);
            let start_args = tx.get("startArgs").cloned().unwrap_or(Json::Arr(vec![]));
            let language = text(tx, "currentLanguage");
            let modders = tx.get_bool("isFeaturesForModdersEnabled");
            let prefix = text(tx, "moddersPrefix");
            tx.send_window(target, "setStartArgs", &start_args);
            tx.send_window(target, "setCurrentLanguage", &language);
            tx.send_window(target, "setIsFeaturesForModdersEnabled", &modders);
            tx.send_window(target, "setModdersPrefix", &prefix);
            if target == WindowTarget::Skills {
                let options = skills_view_options(tx);
                tx.send_window(target, "setSkillsViewOptions", &options);
            }
        });
    }

    /// True once: the caller starts the game poll.
    pub(crate) fn claim_poll(&self) -> bool {
        !self.poll_started.swap(true, Ordering::SeqCst)
    }

    pub(crate) fn current_game(&self) -> String {
        self.read(|inner| {
            inner
                .fields
                .get("currentGame")
                .and_then(Json::as_str)
                .unwrap_or("wh3")
                .to_owned()
        })
    }

    pub(crate) fn fields_snapshot(&self) -> JsonObject {
        self.lock().fields.clone()
    }

    pub(crate) fn game_priority_enabled(&self) -> bool {
        self.read(|inner| matches!(inner.fields.get("isChangingGameProcessPriority"), Some(Json::Bool(true))))
    }

    pub(crate) fn is_game_running(&self) -> bool {
        self.read(|inner| matches!(inner.fields.get("isWH3Running"), Some(Json::Bool(true))))
    }

    /// Records whether the game runs. A change is mirrored and sent to the main window; returns whether it changed.
    pub(crate) fn set_game_running(&self, running: bool) -> bool {
        self.txn(|tx| {
            if !tx.set_bool("isWH3Running", running) {
                return false;
            }
            tx.send_main("setIsWH3Running", &running);
            true
        })
    }

    /// Sends a main-window event with no state change.
    pub(crate) fn send_to_main<T: Serialize>(&self, channel: &str, payload: &T) {
        self.txn(|tx| tx.send_main(channel, payload));
    }

    /// A warning toast (and log line) for the main window, like `reportConfigProblem`.
    pub(crate) fn report_config_problem(&self, messages: &[String]) {
        let toast = serde_json::json!({
            "type": "warning",
            "messages": messages,
            "startTime": super::log::now_ms(),
        });
        self.txn(|tx| {
            for message in messages {
                tx.send_main("handleLog", message);
            }
            tx.send_main("addToast", &toast);
        });
    }
}

/// A stored or received DB viewer text size as a whole number of pixels in range; 14 when there is none.
pub(crate) fn viewer_table_text_size(value: Option<&Json>) -> f64 {
    value
        .and_then(|value| match value {
            Json::Num(size) => Some(*size),
            _ => None,
        })
        .filter(|size| size.is_finite())
        .map_or(14.0, |size| size.round().clamp(12.0, 18.0))
}

/// The DB viewer table options, as the renderer's `ViewerTableOptions`.
pub(crate) fn viewer_table_options(tx: &Txn<'_>) -> serde_json::Value {
    serde_json::json!({
        "isViewerKeyColumnFirst": tx.get_bool("isViewerKeyColumnFirst"),
        "isViewerKeyColumnPinned": tx.get_bool("isViewerKeyColumnPinned"),
        "isViewerShowingNames": tx.get_bool("isViewerShowingNames"),
        "viewerTableTextSize": viewer_table_text_size(tx.get("viewerTableTextSize")) as u32,
    })
}

/// The eight skills-view flags, as the renderer's `SkillsViewOptions`.
pub(crate) fn skills_view_options(tx: &Txn<'_>) -> serde_json::Value {
    let flag = |key: &str| tx.get_bool(key);
    serde_json::json!({
        "isShowingSkillNodeSetNames": flag("isShowingSkillNodeSetNames"),
        "isShowingSkillsRankPanel": flag("isShowingSkillsRankPanel"),
        "isShowingSkillDbKeys": flag("isShowingSkillDbKeys"),
        "hideRepeatedKeyPrefixes": flag("hideRepeatedKeyPrefixes"),
        "isGroupingSkillSetsByCulture": flag("isGroupingSkillSetsByCulture"),
        "isShowingHiddenSkills": flag("isShowingHiddenSkills"),
        "isShowingHiddenModifiersInsideSkills": flag("isShowingHiddenModifiersInsideSkills"),
        "isCheckingSkillRequirements": flag("isCheckingSkillRequirements"),
    })
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex as StdMutex;

    /// Records every sink call in order: `("window:main", channel, json)`, `("event", name, json)`.
    #[derive(Default)]
    pub struct Recorder(pub StdMutex<Vec<(String, String, String)>>);

    impl EventSink for Recorder {
        fn emit(&self, name: &str, json: String) {
            self.0
                .lock()
                .unwrap()
                .push(("event".into(), name.into(), json));
        }
        fn emit_window(&self, target: WindowTarget, channel: &str, json: String) {
            self.0.lock().unwrap().push((
                format!("window:{}", target.as_str()),
                channel.into(),
                json,
            ));
        }
    }

    pub fn state() -> (AppState, Arc<Recorder>) {
        let recorder = Arc::new(Recorder::default());
        (AppState::new(recorder.clone()), recorder)
    }

    pub fn facts(dir: &std::path::Path) -> PlatformFacts {
        PlatformFacts {
            is_dev: false,
            app_version: "9.9.9".into(),
            user_data_dir: dir.to_string_lossy().into_owned(),
            exe_dir: dir.join("exe").to_string_lossy().into_owned(),
            start_args: vec!["-nogpu".into(), "x".into()],
            os_locale: Some("de-DE".into()),
            schema_dir: dir.join("schema").to_string_lossy().into_owned(),
            asset_url_base: String::new(),
            resources_dir: String::new(),
            is_packaged: false,
        }
    }

    pub fn temp_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "whmm-appstate-{tag}-{}-{:?}-{}",
            std::process::id(),
            std::thread::current().id(),
            super::super::log::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    impl AppState {
        pub fn init_for_test(
            &self,
            dir: &std::path::Path,
            is_admin: bool,
            can_symlink: bool,
        ) -> AppStateDelta {
            self.init_with(facts(dir), is_admin, can_symlink).unwrap()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    fn recorded(recorder: &Recorder) -> Vec<(String, String, String)> {
        recorder.0.lock().unwrap().clone()
    }

    #[test]
    fn init_returns_a_versioned_snapshot_and_refuses_a_second_init() {
        let dir = temp_dir("init");
        let (state, _) = state();
        let snapshot = state.init_for_test(&dir, true, true);
        assert_eq!(snapshot.version, 1);
        assert_eq!(snapshot.changes.get("isAdmin"), Some(&Json::Bool(true)));
        assert_eq!(
            snapshot.changes.get("canCreateSymbolicLinks"),
            Some(&Json::Bool(true))
        );
        assert_eq!(
            snapshot.changes.get("isWH3Running"),
            Some(&Json::Bool(false))
        );
        assert_eq!(
            snapshot.changes.get("startArgs").unwrap().to_json_string(),
            r#"["-nogpu","x"]"#
        );
        assert_eq!(
            snapshot.changes.get("currentLanguage"),
            Some(&Json::from("de"))
        );
        assert_eq!(
            snapshot.changes.get("currentGame"),
            Some(&Json::from("wh3"))
        );
        assert!(state.init_with(facts(&dir), false, false).is_err());
        assert!(dir.join("logs").join("main.log").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn send_api_exists_sends_the_start_up_facts_in_order_after_init() {
        let dir = temp_dir("hello");
        let (state, recorder) = state();
        assert!(state.send_api_exists().is_err(), "needs init first");
        state.init_for_test(&dir, false, true);
        state.send_api_exists().unwrap();
        let events = recorded(&recorder);
        let channels: Vec<_> = events
            .iter()
            .map(|(_, channel, _)| channel.as_str())
            .collect();
        assert_eq!(
            channels,
            [
                "handleLog",
                "setIsDev",
                "setStartArgs",
                "setIsAdmin",
                "setCanCreateSymbolicLinks",
                "setSkillsViewOptions",
                "setViewerTableOptions"
            ]
        );
        assert_eq!(events[2].2, r#"["-nogpu","x"]"#);
        assert_eq!(events[3].2, "false");
        assert!(events[5].2.contains(r#""isShowingHiddenSkills":true"#));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn main_window_events_are_dropped_until_the_renderer_said_hello() {
        let dir = temp_dir("gate");
        let (state, recorder) = state();
        state.init_for_test(&dir, true, true);
        assert!(state.set_game_running(true));
        let events = recorded(&recorder);
        assert!(events.is_empty(), "no window event: {events:?}");
        state.send_api_exists().unwrap();
        recorder.0.lock().unwrap().clear();
        assert!(state.set_game_running(false));
        let events = recorded(&recorder);
        assert_eq!(events.len(), 1);
        assert_eq!(
            events[0],
            (
                "window:main".into(),
                "setIsWH3Running".into(),
                "false".into()
            )
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn an_unchanged_value_emits_nothing_and_keeps_the_version() {
        let dir = temp_dir("same");
        let (state, recorder) = state();
        state.init_for_test(&dir, true, true);
        assert!(!state.set_game_running(false));
        assert!(recorded(&recorder).is_empty());
        assert_eq!(state.snapshot().version, 1);
        assert!(state.set_game_running(true));
        assert_eq!(state.snapshot().version, 2);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn window_event_order_equals_version_order_under_contention() {
        let dir = temp_dir("order");
        let (state, recorder) = state();
        let state = Arc::new(state);
        state.init_for_test(&dir, true, true);
        state.send_api_exists().unwrap();
        recorder.0.lock().unwrap().clear();
        let threads: Vec<_> = (0..8)
            .map(|seed| {
                let state = state.clone();
                std::thread::spawn(move || {
                    for step in 0..200 {
                        state.set_game_running((seed + step) % 2 == 0);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        // One event per new version, each the opposite of the one before: the events left in the order of the changes.
        let values: Vec<String> = recorded(&recorder).iter().map(|event| event.2.clone()).collect();
        assert!(values.len() > 100, "contention produced {} changes", values.len());
        assert!(values.windows(2).all(|pair| pair[0] != pair[1]), "out of order");
        assert_eq!(values.len() as u64 + 1, state.snapshot().version);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn changes_since_returns_every_field_changed_after_the_version() {
        let dir = temp_dir("since");
        let (state, _) = state();
        state.init_for_test(&dir, true, true);
        state.txn(|tx| {
            tx.set("currentGame", "wh2".into());
        });
        state.txn(|tx| {
            tx.set("moddersPrefix", "x_".into());
        });
        state.set_game_running(true);
        let delta = state.changes_since(1);
        assert_eq!(delta.version, 4);
        let keys: Vec<&String> = delta.changes.keys().collect();
        assert_eq!(
            keys,
            ["isWH3Running", "currentGame", "moddersPrefix"],
            "in field order"
        );
        let later = state.changes_since(2);
        assert_eq!(
            later.changes.keys().cloned().collect::<Vec<_>>(),
            ["isWH3Running", "moddersPrefix"]
        );
        assert!(state.changes_since(4).changes.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn claim_poll_is_true_once() {
        let (state, _) = state();
        assert!(state.claim_poll());
        assert!(!state.claim_poll());
    }

    #[test]
    fn renderer_mounted_logs_once() {
        let dir = temp_dir("mounted");
        let (state, _) = state();
        state.init_for_test(&dir, true, true);
        state.renderer_main_mounted();
        state.renderer_main_mounted();
        let text = std::fs::read_to_string(dir.join("logs").join("main.log")).unwrap();
        assert_eq!(text.matches("Main renderer React mounted").count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

}
