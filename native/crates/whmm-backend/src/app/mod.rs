//! The app shell state (T1): platform facts, the versioned `AppState`, the app log file, the game-running poll and the
//! config/game flows of the main window. Shells call [`AppApi`] (`Backend::app()`); Electron also reaches it through the
//! `app_*` backend commands and the synchronous napi functions of `whmm-node`.
pub mod asset_url;
pub mod commands;
pub mod config;
mod config_store;
mod customizable;
mod diagnostics;
pub mod feature;
mod folders;
pub mod game;
mod game_logs;
pub mod games;
mod hooks;
pub mod lang;
pub mod log;
pub mod platform;
mod poll;
mod readmods;
pub(crate) mod game_manifests;
pub(crate) mod mods;
mod saves;
mod scan;
pub mod state;
mod watchers;

#[cfg(test)]
mod config_golden_tests;
#[cfg(test)]
mod game_tests;
#[cfg(test)]
mod readmods_tests;
#[cfg(test)]
mod saves_tests;
#[cfg(test)]
mod watchers_tests;

use std::sync::Arc;

use whmm_core::json::{Json, JsonObject};

use crate::backend::Backend;
use crate::error::CommandError;
use crate::log_bridge::LogSink;
pub use diagnostics::FilesComparison;
pub use game_logs::{GameLogDone, GameLogListResult, GameLogOpenResult, GameLogSearchArgs, GameLogSearchMatch, GameLogSearchResult};
pub use folders::{find_steam_app_location, find_steam_install_path, steam_install_candidates, SteamAppLocation};
pub use readmods::ReadModArg;
pub use state::{mirrored_field_names, AppStateDelta, PlatformFacts};

pub(crate) use state::AppState;

/// The shells' door into the app state.
pub struct AppApi<'a> {
    backend: &'a Backend,
}

impl Backend {
    pub fn app(&self) -> AppApi<'_> {
        AppApi { backend: self }
    }
}

fn state(backend: &Backend) -> &Arc<AppState> {
    &backend.shared.app
}

fn delta_text(delta: &AppStateDelta) -> String {
    delta.to_json_string()
}

fn invalid(message: impl Into<String>) -> CommandError {
    CommandError::invalid_args(message)
}

impl AppApi<'_> {
    fn state(&self) -> &Arc<AppState> {
        state(self.backend)
    }

    /// Records the platform facts and returns the snapshot JSON (`{ version, changes }`). Once per process, first thing.
    pub fn state_init(&self, facts: PlatformFacts) -> Result<String, CommandError> {
        let snapshot = self.state().init(facts)?;
        Ok(delta_text(&snapshot))
    }

    /// [`Self::state_init`] from the facts JSON (the napi entry).
    pub fn state_init_json(&self, facts_json: &str) -> Result<String, CommandError> {
        let facts: PlatformFacts = serde_json::from_str(facts_json).map_err(|e| invalid(format!("invalid platform facts: {e}")))?;
        self.state_init(facts)
    }

    /// `sendApiExists`: start-up facts to the main window and the game poll (needs a tokio runtime).
    pub fn send_api_exists(&self) -> Result<(), CommandError> {
        self.state().send_api_exists()?;
        poll::start(self.backend)
    }

    pub fn renderer_main_mounted(&self) {
        self.state().renderer_main_mounted();
    }

    /// Writes one log record (`level` is an electron-log level, `at_ms` the epoch milliseconds of the call).
    pub fn log_write(&self, level: &str, at_ms: i64, text: &str) {
        if let Some(log) = self.state().log() {
            log.write(level, at_ms, text);
        }
    }

    pub fn log_write_now(&self, level: &str, text: &str) {
        if let Some(log) = self.state().log() {
            log.write_now(level, text);
        }
    }

    pub fn log_path(&self) -> Option<std::path::PathBuf> {
        self.state().log().map(|log| log.path().to_path_buf())
    }

    /// A `log` bridge sink that writes the app log file (the Tauri shell installs it; Electron routes through `console`).
    pub fn log_sink(&self) -> Arc<dyn LogSink> {
        Arc::new(FileLogSink { backend: self.backend.clone() })
    }

    // ---- State access ----------------------------------------------------------------------------------------

    /// The fields that changed after version `since` (`{ version, changes }`): what a caller needs to catch up.
    pub fn changes_since(&self, since: u64) -> String {
        delta_text(&self.state().changes_since(since))
    }

    /// `saveConfig` on the calling thread. Applies the payload, queues the file write and returns the delta since `since`.
    pub fn save_config_sync(&self, payload_json: &str, since: u64) -> Result<String, CommandError> {
        self.state().save_config_sync(payload_json, since).map(|delta| delta_text(&delta)).map_err(invalid)
    }

    pub async fn read_config(&self) {
        self.state().read_app_config().await;
    }

    pub async fn request_game_change(&self, game: &str, payload_json: &str) -> Result<(), CommandError> {
        self.state().request_game_change(game, payload_json).await.map_err(invalid)
    }

    pub fn request_language_change(&self, language: &str) {
        self.state().request_language_change(language);
    }

    pub fn sync_features_for_modders(&self, enabled: bool) {
        self.state().sync_features_for_modders(enabled);
    }

    pub fn sync_modders_prefix(&self, prefix: &str) {
        self.state().sync_modders_prefix(prefix);
    }

    pub fn sync_tree_display_modes(&self, skills: &str, technology: &str) {
        self.state().sync_tree_display_modes(skills, technology);
    }

    pub fn set_skills_view_options(&self, options_json: &str) -> Result<(), CommandError> {
        match Json::parse(options_json) {
            Ok(Json::Obj(options)) => {
                self.state().set_skills_view_options(&options);
                Ok(())
            }
            _ => Err(invalid("the skills view options must be an object")),
        }
    }

    pub fn add_recent_pack_path(&self, pack_path: &str, known_vanilla_names: &[String]) -> bool {
        self.state().add_recent_pack_path(pack_path, known_vanilla_names)
    }

    /// `getAllMods`: scans the current game and returns once the newest scan has finished.
    pub async fn scan_mods(&self) {
        self.state().scan_mods(None).await;
    }

    /// `getMods`: the mods of the current game as JSON, unfiltered and not published.
    pub async fn list_mods(&self) -> Result<String, CommandError> {
        let state = self.state();
        let game = state.current_game();
        let source = state.scan_source(&game).filter(|source| !source.content_folder.is_empty());
        let source = match source {
            Some(source) => source,
            None => {
                state.get_folder_paths(&game).await;
                state.scan_source(&game).ok_or_else(|| CommandError::internal("Content folder not found"))?
            }
        };
        let built = state.build_mods(&source).await.map_err(CommandError::internal)?;
        Ok(Json::Arr(built.mods.into_iter().map(Json::Obj).collect()).to_json_string())
    }

    /// `getMod` of the watcher handlers: the mod of one pack path, JSON, or `None` when it cannot be built.
    pub async fn build_mod(&self, path: &str) -> Option<String> {
        self.state().build_mod_object(path).await.map(|built| Json::Obj(built).to_json_string())
    }

    /// `onNewPackFound` for a pack the app itself made (a new link in the data folder): lists it and tells the renderer.
    pub async fn pack_found(&self, path: &str) {
        let state = self.state();
        let scope = state.capture_scope();
        state.pack_found(path, false, &scope).await;
    }

    /// `onPackDeleted` for a pack the app itself removed (a link in the data folder).
    pub async fn pack_deleted(&self, path: &str) {
        let state = self.state();
        let scope = state.capture_scope();
        state.pack_deleted(path, false, &scope).await;
    }

    /// `requestSaves`: tells the main window the saves of the current game.
    pub async fn request_saves(&self) {
        self.state().request_saves().await;
    }

    /// `getPacksInSave`: tells the main window the packs a save lists (`packsInSave`).
    pub async fn send_packs_in_save(&self, save_name: &str) {
        self.state().send_packs_in_save(save_name).await;
    }

    /// `getListOfPacksInSave`: the pack names a save of the current game lists.
    pub async fn packs_in_save(&self, save_name: &str) -> Vec<String> {
        self.state().packs_in_save(save_name).await
    }

    /// `getSavesFolderPath`: the current game's saves folder.
    pub async fn saves_folder(&self) -> String {
        let state = self.state();
        let game = state.current_game();
        state.saves_folder(&game).await.to_string_lossy().into_owned()
    }

    /// `readMods`: analyses the packs and answers the paths the TypeScript side still has to read into `packsData`.
    pub async fn read_mods(&self, mods: Vec<ReadModArg>, skip_collision_check: bool, can_use_customizable_cache: bool) -> Vec<String> {
        self.state().read_mods(mods, skip_collision_check, can_use_customizable_cache).await
    }

    /// `getCustomizableMods`: answers `setCustomizableMods` when the customizable tables of `paths` changed it.
    pub async fn get_customizable_mods(&self, paths: Vec<String>, tables: Vec<String>) {
        self.state().get_customizable_mods(paths, tables).await;
    }

    /// A pack changed or went: its customizable entry, its cache record and its analysis go.
    pub async fn forget_pack(&self, path: &str) {
        self.state().forget_pack(path).await;
    }

    /// `gameLogList`: the logs of the current game's folder and the error counts already known.
    pub async fn game_log_list(&self) -> GameLogListResult {
        self.state().game_log_list().await
    }

    /// `gameLogOpen`: the log's lines now; `gameLogAppend` follows. The newest open wins.
    pub async fn game_log_open(&self, path: Option<String>) -> GameLogOpenResult {
        self.state().game_log_open(path).await
    }

    pub fn game_log_close(&self) -> GameLogDone {
        self.state().game_log_close()
    }

    pub fn game_log_stop_watching(&self) -> GameLogDone {
        self.state().game_log_stop_watching()
    }

    pub async fn game_log_search(&self, args: GameLogSearchArgs) -> GameLogSearchResult {
        self.state().game_log_search(args).await
    }

    /// Stops the open game log and the log list watcher and waits for them (main window closed, quit).
    pub async fn stop_game_logs(&self) {
        self.state().stop_game_logs().await;
    }

    /// Stops the mod folder watchers and the saves watcher (quit).
    pub async fn close_watchers(&self) {
        self.state().close_watchers().await;
    }

    pub fn set_enabled_mods(&self, mods_json: &str) -> Result<(), CommandError> {
        match Json::parse(mods_json) {
            Ok(Json::Arr(mods)) => {
                self.state().set_enabled_mods(mods);
                Ok(())
            }
            _ => Err(CommandError::invalid_args("The enabled mods must be a JSON array")),
        }
    }

    pub fn set_mod_load_order_rules(&self, rules_json: &str) -> Result<(), CommandError> {
        match Json::parse(rules_json) {
            Ok(rules @ Json::Obj(_)) => {
                self.state().set_mod_load_order_rules(rules);
                Ok(())
            }
            _ => Err(CommandError::invalid_args("The rules must be a JSON object")),
        }
    }

    pub fn fetch_mod_data(&self, ids: Vec<String>) {
        self.state().fetch_mod_data(ids);
    }

    /// The image of a mod thumbnail and what to serve it as, only for a path a mod was built with.
    pub fn mod_thumbnail_mime(&self, path: &str) -> Option<&'static str> {
        if path.is_empty() || !self.state().is_mod_thumbnail(path) {
            return None;
        }
        thumbnail_mime(path)
    }

    /// The bytes of a mod thumbnail with their mime type (`serveModThumbnail`).
    pub fn read_mod_thumbnail(&self, path: &str) -> Option<(Vec<u8>, &'static str)> {
        let mime = self.mod_thumbnail_mime(path)?;
        std::fs::read(path).ok().map(|bytes| (bytes, mime))
    }

    pub async fn set_content_folder(&self, game: Option<&str>, path: &str) {
        self.state().set_content_folder(game, path).await;
    }

    pub async fn set_game_folder(&self, game: Option<&str>, path: &str) {
        self.state().set_game_folder(game, path).await;
    }

    pub async fn update_custom_mod_sources(&self, data_json: &str) -> Result<String, CommandError> {
        let data = Json::parse(data_json).map_err(|e| invalid(format!("invalid custom mod sources: {e}")))?;
        Ok(self.state().update_custom_mod_sources(&data).await.to_json_string())
    }

    pub fn validate_custom_mod_folders(&self, game: &str, folders_json: &str) -> Result<Option<String>, CommandError> {
        match Json::parse(folders_json) {
            Ok(Json::Arr(folders)) => Ok(self.state().validate_custom_mod_folders(game, &folders)),
            _ => Err(invalid("the custom mod folders must be a list")),
        }
    }

    pub fn add_custom_mod_folder(&self, game: &str, id: &str, path: &str) -> String {
        self.state().add_custom_mod_folder(game, id, path).to_json_string()
    }

    pub fn custom_mod_folder_statuses(&self, paths: &[String]) -> String {
        AppState::custom_mod_folder_statuses(paths).to_json_string()
    }

    /// The current game's data folder (`getDataFolder`).
    pub fn data_folder(&self) -> Option<String> {
        let game = self.state().current_game();
        self.state().read(|inner| {
            inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(&game)).and_then(|paths| paths.get("dataFolder")).and_then(Json::as_str).map(str::to_owned)
        })
    }

    /// `getSteamAppsFolder`: the `steamapps` folder of a game (remembered).
    pub async fn steam_apps_folder(&self, game: &str) -> Option<String> {
        self.state().steam_apps_folder(game).await
    }

    /// `getFolderPaths`: discovers `game`'s folders from Steam and returns them (`{}` when not found).
    pub async fn discover_game_folders(&self, game: &str) -> String {
        self.state().get_folder_paths(game).await;
        let paths: JsonObject = self.state().read(|inner| {
            inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_obj).cloned().unwrap_or_default()
        });
        Json::Obj(paths).to_json_string()
    }

    /// The test seam of `app_test_boot`.
    pub(crate) fn test_boot(&self, user_data_dir: &str, fields: &JsonObject) -> Result<String, CommandError> {
        self.state().test_boot(user_data_dir, fields).map(|delta| delta_text(&delta))
    }

    /// TypeScript answers a hook request.
    pub fn hook_done(&self, id: u64, result: Option<String>) {
        self.state().hooks.done_with(id, result);
    }

    // ---- App control (the host of the CLI/MCP pipe, `app_control/`) ----------------------------------------------------

    /// The user data folder the shell reported at start-up.
    pub fn user_data_dir(&self) -> Option<String> {
        self.state().facts().map(|facts| facts.user_data_dir)
    }

    /// Serves the control pipe or socket until `shutdown` resolves (Tauri; Electron runs the `app_control_serve` command).
    /// `packaged` is the shell's `app.isPackaged`. Resolves with whether the endpoint was bound.
    pub async fn app_control_serve(&self, packaged: bool, shutdown: impl std::future::Future<Output = ()>) -> Result<bool, CommandError> {
        let ctx = self.backend.standalone_context();
        let token = ctx.clone();
        let stop = async move {
            shutdown.await;
            token.cancel();
        };
        crate::app_control::serve(ctx, None, packaged, stop).await
    }

    /// The main window's renderer reported ready; `source` is the page (Electron `webContents` id, 1 in Tauri).
    pub fn app_control_ready(&self, source: u64) {
        self.backend.shared.app_control.set_ready(source);
    }

    /// Page `source` reloaded, crashed or went: it is not ready until it reports again.
    pub fn app_control_not_ready(&self, source: u64) -> bool {
        self.backend.shared.app_control.clear_ready(Some(source))
    }

    /// An `appControlResponse` of the renderer, as JSON text.
    pub fn app_control_forward_reply(&self, response_json: &str) -> bool {
        self.backend.shared.app_control.forward_reply(response_json)
    }

    /// A shell that cannot start the game (Tauri before the launch is ported): `launch` and `relaunch` fail at once with `message`.
    pub fn set_game_launch_unsupported(&self, message: &str) {
        self.backend.shared.app_control.set_launch_unsupported(Some(message.to_owned()));
    }

    /// The `afterGameExit` hook: the work after a stopped game (Electron: Workshop staging cleanup). Immediate without hooks.
    /// TypeScript answers `{ "error": message }` when it failed.
    pub(crate) async fn run_after_game_exit_hook(&self) -> Result<(), String> {
        let state = self.state();
        let answer = state.hooks.run_result(&state.sink, "afterGameExit", serde_json::json!({}), hooks::HOOK_TIMEOUT).await;
        match answer.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok()) {
            Some(serde_json::Value::Object(object)) => match object.get("error").and_then(|error| error.as_str()) {
                Some(message) => Err(message.to_owned()),
                None => Ok(()),
            },
            _ => Ok(()),
        }
    }

    /// `flushAppConfigWrites` (blocking): waits for the pending config write.
    pub fn flush_config_writes(&self) {
        self.state().config_io.flush(self.state());
    }
}

struct FileLogSink {
    backend: Backend,
}

impl LogSink for FileLogSink {
    fn log(&self, level: &str, target: &str, message: &str) {
        self.backend.app().log_write_now(level, &format!("[{target}] {message}"));
    }
}

/// The mime types of the images a mod thumbnail may be.
pub(crate) fn thumbnail_mime(path: &str) -> Option<&'static str> {
    let extension = std::path::Path::new(path).extension()?.to_string_lossy().to_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        _ => None,
    }
}
