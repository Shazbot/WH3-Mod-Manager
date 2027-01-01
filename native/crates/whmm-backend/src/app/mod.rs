//! The app shell state (T1): platform facts, the versioned `AppState`, the app log file, the game-running poll and the
//! config/game flows of the main window. Shells call [`AppApi`] (`Backend::app()`).
pub(crate) mod asset_host;
pub mod asset_url;
mod compatibility;
mod compression;
pub use whmm_platform::config;
mod config_store;
mod customizable;
mod db_tools;
mod diagnostics;
pub(crate) mod epic;
pub mod feature;
pub(crate) mod folders;
mod game_runtime;
pub mod game;
mod game_logs;
pub(crate) mod game_manifests;
pub use whmm_platform::games;
pub(crate) mod generated_tables;
mod global_search;
#[cfg(test)]
mod test_hooks;
pub mod lang;
mod launch;
#[cfg(all(test, unix))]
pub(crate) use launch::launcher_available;
mod launch_i18n;
mod leftovers;
pub(crate) mod launch_resources;
mod load_order_rules;
pub mod log;
mod mod_actions;
mod manual_flow;
mod map;
pub(crate) mod mods;
pub mod platform;
mod poll;
mod readmods;
mod saves;
mod scan;
mod shell_actions;
mod shortcuts;
pub(crate) mod skills_save;
pub mod state;
pub(crate) mod tech_save;
mod text_files;
pub(crate) mod update;
mod watchers;
mod workshop;
mod workshop_upload;

#[cfg(test)]
mod config_golden_tests;
#[cfg(test)]
mod game_tests;
#[cfg(test)]
mod readmods_tests;
#[cfg(test)]
mod shell_actions_tests;
#[cfg(test)]
mod saves_tests;
#[cfg(test)]
mod watchers_tests;

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use whmm_core::json::Json;
#[cfg(test)]
use whmm_core::json::JsonObject;

use crate::backend::{Backend, CommandContext};
use crate::db_clone::{db_clone_execute, db_clone_indirect_refs, db_clone_tree};
use crate::error::CommandError;
use crate::log_bridge::LogSink;
use crate::pack_import_plan::{pack_import_plan, PackImportPlanArgs};
use crate::packs::{
    pack_bulk_rename, pack_close, pack_create_empty, pack_discard, pack_invalidate, pack_read_file, pack_rows_for_save,
    pack_save, pack_stage, pack_staged_view, pack_staging, pack_view, PackBulkRenameArgs, PackCreateEmptyArgs,
    PackPathArgs, PackReadFileArgs, PackRowsForSaveArgs, PackSaveArgs, PackSelector, PackStageArgs, PackStageOperation,
    PackStagedViewArgs, PackViewArgs,
};
use crate::registry::{args_from_json, json_text};
use crate::rpfm_tsv::{rpfm_tsv_convert, RpfmTsvConvertArgs};
use crate::vanilla_cache::registry_key;
use crate::vanilla_pack_cache::{
    vanilla_pack_index_find, vanilla_pack_index_search, vanilla_pack_index_tree_children_all, PathFilter,
    VanillaPackIndexFindArgs, VanillaPackIndexSearchArgs, VanillaPackIndexTreeAllArgs,
};
use crate::http_lookup::{steam_collection_lookup, SteamCollectionLookupArgs};
use crate::schema_cache::{default_table_versions, schema_db_versions, DefaultTableVersionsArgs, SchemaDbVersionsArgs};
pub use diagnostics::FilesComparison;
#[cfg(windows)]
pub use folders::steam_path_from_registry;
pub use folders::{
    SteamAppLocation, find_steam_app_location, find_steam_install_path, steam_install_candidates,
};
pub use game_logs::{
    GameLogDone, GameLogListResult, GameLogOpenResult, GameLogSearchArgs, GameLogSearchMatch,
    GameLogSearchResult,
};
pub use launch_resources::staged_onnx_runtime;
pub use readmods::ReadModArg;
pub use update::{AppUpdateData, UpdateTexts};
pub use workshop_upload::WorkshopPublish;
pub use state::{AppStateDelta, PlatformFacts};

pub(crate) use state::AppState;
use state::viewer_table_options;

/// Process-wide viewer state shared by the shell adapters.
#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub struct ViewerSessionSnapshot {
    pub ready: bool,
    pub open_pack_paths: Vec<String>,
    pub active_pack_path: Option<String>,
}

impl ViewerSessionSnapshot {
    /// The tabs in the order a new page is told of them: the active one last, as the page activates the last it hears of.
    pub fn replay_order(&self) -> Vec<String> {
        let mut paths = self.open_pack_paths.clone();
        paths.sort_by_key(|path| Some(path) == self.active_pack_path.as_ref());
        paths
    }
}

/// What is kept for one viewer window.
#[derive(Debug, Default)]
pub(crate) struct ViewerSession {
    pub(crate) snapshot: ViewerSessionSnapshot,
    /// The pack an own window was opened for; `None` for the shared window.
    opened_for: Option<String>,
}

/// The sessions of the viewer windows, by window label.
#[derive(Debug, Default)]
pub(crate) struct ViewerSessions(pub(crate) BTreeMap<String, ViewerSession>);

impl ViewerSessions {
    /// The tabs of all viewer windows, each pack once (as the pack registry identifies it).
    pub(crate) fn open_paths(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.0
            .values()
            .flat_map(|session| &session.snapshot.open_pack_paths)
            .filter(|path| seen.insert(registry_key(path)))
            .cloned()
            .collect()
    }

    fn holds(&self, session: &ViewerSession, key: &str) -> bool {
        session.snapshot.open_pack_paths.iter().any(|open| registry_key(open) == key)
    }
}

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
    /// Quitting: a Steam sidecar that is still running after `grace` is killed, unless it publishes to the Workshop.
    pub async fn end_sidecars(&self, grace: std::time::Duration) {
        let sidecars = state(self.backend).sidecars.clone();
        sidecars.end(grace).await;
    }

    /// Configure the trusted Steam worker during shell startup.
    pub fn configure_steam_sidecar(&self, executable: std::path::PathBuf) {
        let _ = state(self.backend).steam_sidecar.set(executable);
    }

    fn state(&self) -> &Arc<AppState> {
        state(self.backend)
    }

    fn db_clone_capture_from_json(
        &self,
        capture_json: Option<&str>,
    ) -> Result<crate::app::feature::FeatureCapture, CommandError> {
        if let Some(text) = capture_json {
            return serde_json::from_str(text).map_err(|error| invalid(error.to_string()));
        }
        self.state()
            .capture_feature(&crate::app::feature::FeatureCaptureArgs {
                feature: crate::app::feature::Feature::UnitViewer,
                mods: Vec::new(),
            })
            .map_err(CommandError::internal)?
            .ok_or_else(|| invalid("Set a data folder for the current game before using DB Clone."))
    }

    /// Runs a DB Clone reference-tree query through the command registry.
    pub async fn db_clone_tree(&self, args_json: &str) -> Result<String, CommandError> {
        self.db_clone_tree_with_capture(args_json, None).await
    }

    pub async fn db_clone_tree_with_capture(
        &self,
        args_json: &str,
        capture_json: Option<&str>,
    ) -> Result<String, CommandError> {
        let mut args: crate::db_clone::DbCloneTreeArgs =
            serde_json::from_str(args_json).map_err(|error| invalid(error.to_string()))?;
        // Without a data folder the answer is `null` before anything is captured.
        if capture_json.is_none() && self.data_folder().is_none_or(|folder| folder.is_empty()) {
            return Ok("null".to_owned());
        }
        let capture = self.db_clone_capture_from_json(capture_json)?;
        let request = capture.request.clone();
        args.game = capture.game.clone();
        args.data_folder = Some(capture.data_folder.clone());
        args.db_pack_name = crate::app::games::db_pack_name(&capture.game)
            .unwrap_or("db.pack")
            .to_owned();
        args.vanilla_pack_index = self.resolve_vanilla_index(&request, true).await.arg;
        args.schema_path = capture.schema_path;
        json_text(&self.backend.run(None, |ctx| db_clone_tree(ctx, args)).await?)
    }

    /// Runs a DB Clone indirect-reference query through the shared engine.
    pub async fn db_clone_indirect_refs(&self, args_json: &str) -> Result<String, CommandError> {
        self.db_clone_indirect_refs_with_capture(args_json, None)
            .await
    }

    pub async fn db_clone_indirect_refs_with_capture(
        &self,
        args_json: &str,
        capture_json: Option<&str>,
    ) -> Result<String, CommandError> {
        let mut args: crate::db_clone::DbCloneIndirectRefsArgs =
            serde_json::from_str(args_json).map_err(|error| invalid(error.to_string()))?;
        if capture_json.is_none() && self.data_folder().is_none_or(|folder| folder.is_empty()) {
            return Ok("[]".to_owned());
        }
        let capture = self.db_clone_capture_from_json(capture_json)?;
        let request = capture.request.clone();
        args.game = capture.game.clone();
        args.data_folder = Some(capture.data_folder.clone());
        args.db_pack_name = crate::app::games::db_pack_name(&capture.game)
            .unwrap_or("db.pack")
            .to_owned();
        args.vanilla_pack_index = self.resolve_vanilla_index(&request, true).await.arg;
        args.schema_path = capture.schema_path;
        json_text(&self.backend.run(None, |ctx| db_clone_indirect_refs(ctx, args)).await?)
    }

    /// Runs a DB Clone execution with dispatcher-scoped cancellation and progress events.
    pub async fn db_clone_execute(
        &self,
        args_json: &str,
        request_id: Option<&str>,
    ) -> Result<String, CommandError> {
        self.db_clone_execute_with_capture(args_json, request_id, None, None)
            .await
    }

    pub async fn db_clone_execute_with_capture(
        &self,
        args_json: &str,
        request_id: Option<&str>,
        capture_json: Option<&str>,
        ctx: Option<&crate::backend::CommandContext>,
    ) -> Result<String, CommandError> {
        let mut args: crate::db_clone::DbCloneExecuteArgs =
            serde_json::from_str(args_json).map_err(|error| invalid(error.to_string()))?;
        let capture = self.db_clone_capture_from_json(capture_json)?;
        let request = capture.request.clone();
        args.game = capture.game.clone();
        args.data_folder = Some(capture.data_folder.clone());
        args.db_pack_name = crate::app::games::db_pack_name(&capture.game)
            .unwrap_or("db.pack")
            .to_owned();
        let (index, loc_cache) = tokio::join!(
            self.resolve_vanilla_index(&request, true),
            self.db_clone_english_loc_cache_path(&capture),
        );
        args.vanilla_pack_index = index.arg;
        args.vanilla_loc_cache_path = loc_cache;
        args.schema_path = capture.schema_path;
        let destination = args.destination;
        let execute = |ctx| db_clone_execute(ctx, args);
        let result = match ctx {
            Some(ctx) => self.backend.run_in(ctx, execute).await?,
            None => self.backend.run(request_id, execute).await?,
        };
        if destination == crate::db_clone::DbCloneDestination::Pack && result.status == crate::db_clone::DbCloneStatus::Done {
            if let Some(path) = result.output_pack_path.as_deref() {
                self.note_programmatic_pack_write(path);
                self.forget_pack(path).await;
            }
        }
        json_text(&result)
    }

    fn viewer_sessions(&self) -> std::sync::MutexGuard<'_, ViewerSessions> {
        self.state().viewer.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Marks a viewer renderer ready and returns the tabs to replay after its listeners have registered.
    pub fn viewer_ready(&self, window: &str) -> ViewerSessionSnapshot {
        let mut viewers = self.viewer_sessions();
        let session = viewers.0.entry(window.to_owned()).or_default();
        session.snapshot.ready = true;
        session.snapshot.clone()
    }

    /// The pack a viewer request names: a bare name such as `db.pack` is a pack of the current game's data folder.
    pub fn viewer_pack_path(&self, path: &str) -> String {
        match self.data_folder() {
            Some(folder) if !path.starts_with("memory://") && !path.contains(['/', '\\']) => {
                std::path::Path::new(&folder).join(path).to_string_lossy().into_owned()
            }
            _ => path.to_owned(),
        }
    }

    /// Puts a pack opened in the viewer at the head of the recent packs, which keep no vanilla pack.
    pub fn viewer_record_recent_pack(&self, path: &str) {
        let vanilla = self.state().read(|inner| inner.all_vanilla_pack_names.clone());
        self.state().add_recent_pack_path(path, &vanilla);
    }

    pub fn viewer_has_pack(&self, window: &str, path: &str) -> bool {
        let viewers = self.viewer_sessions();
        viewers.0.get(window).is_some_and(|session| session.snapshot.open_pack_paths.iter().any(|open| open == path))
    }

    /// Tracks an opened/activated pack and returns the resulting session for shell title updates.
    pub fn viewer_open_pack(&self, window: &str, path: &str) -> ViewerSessionSnapshot {
        let mut viewers = self.viewer_sessions();
        let session = &mut viewers.0.entry(window.to_owned()).or_default().snapshot;
        if !session.open_pack_paths.iter().any(|open| open == path) {
            session.open_pack_paths.push(path.to_owned());
        }
        session.active_pack_path = Some(path.to_owned());
        session.clone()
    }

    /// Records the pack a window of its own was opened for.
    pub fn viewer_set_opened_for(&self, window: &str, path: &str) {
        let mut viewers = self.viewer_sessions();
        viewers.0.entry(window.to_owned()).or_default().opened_for = Some(path.to_owned());
    }

    /// The window of its own that was opened for `path`. A window that only has the pack as a further tab is not one.
    pub fn viewer_window_for(&self, path: &str) -> Option<String> {
        let key = registry_key(path);
        let viewers = self.viewer_sessions();
        viewers
            .0
            .iter()
            .find(|(_, session)| session.opened_for.as_deref().is_some_and(|opened| registry_key(opened) == key))
            .map(|(window, _)| window.clone())
    }

    /// Removes a confirmed-closed tab and selects the last remaining tab when needed. The pack and its staged edits are
    /// released unless another viewer window has it open.
    pub async fn viewer_close_pack(&self, window: &str, path: &str) -> Result<ViewerSessionSnapshot, CommandError> {
        // One lock for the removal and the check: of two windows closing a pack at once, exactly the last releases it.
        let (snapshot, held_elsewhere) = {
            let mut viewers = self.viewer_sessions();
            let snapshot = match viewers.0.get_mut(window) {
                Some(ViewerSession { snapshot, .. }) => {
                    snapshot.open_pack_paths.retain(|open| open != path);
                    if snapshot.active_pack_path.as_deref() == Some(path) {
                        snapshot.active_pack_path = snapshot.open_pack_paths.last().cloned();
                    }
                    snapshot.clone()
                }
                // The window closed first; its tabs went with it.
                None => ViewerSessionSnapshot::default(),
            };
            let key = registry_key(path);
            let held = viewers.0.iter().any(|(other, session)| other != window && viewers.holds(session, &key));
            (snapshot, held)
        };
        if !held_elsewhere {
            self.viewer_release_pack(path.to_owned()).await?;
        }
        Ok(snapshot)
    }

    /// A closed viewer window loses its session; a page reload must use `viewer_ready` instead.
    pub fn viewer_window_closed(&self, window: &str) {
        self.state().global_search.close(window);
        self.viewer_sessions().0.remove(window);
    }

    /// Records the platform facts and returns the snapshot JSON (`{ version, changes }`). Once per process, first thing.
    pub fn state_init(&self, facts: PlatformFacts) -> Result<String, CommandError> {
        let snapshot = self.state().init(facts)?;
        Ok(delta_text(&snapshot))
    }

    /// `sendApiExists`: start-up facts to the main window and the game poll (needs a tokio runtime).
    pub fn send_api_exists(&self) -> Result<(), CommandError> {
        self.state().send_api_exists()?;
        poll::start(self.backend)
    }

    pub fn renderer_main_mounted(&self) {
        self.state().renderer_main_mounted();
    }

    pub fn log_write_now(&self, level: &str, text: &str) {
        if let Some(log) = self.state().log() {
            log.write_now(level, text);
        }
    }

    pub fn log_path(&self) -> Option<std::path::PathBuf> {
        self.state().log().map(|log| log.path().to_path_buf())
    }

    /// A `log` bridge sink that writes the app log file (the Tauri shell installs it).
    pub fn log_sink(&self) -> Arc<dyn LogSink> {
        Arc::new(FileLogSink {
            backend: self.backend.clone(),
        })
    }

    // ---- State access ----------------------------------------------------------------------------------------

    /// The fields that changed after version `since` (`{ version, changes }`): what a caller needs to catch up.
    pub fn changes_since(&self, since: u64) -> String {
        delta_text(&self.state().changes_since(since))
    }

    /// `saveConfig` on the calling thread. Applies the payload, queues the file write and returns the delta since `since`.
    pub fn save_config_sync(&self, payload_json: &str, since: u64) -> Result<String, CommandError> {
        self.state()
            .save_config_sync(payload_json, since)
            .map(|delta| delta_text(&delta))
            .map_err(invalid)
    }

    pub async fn read_config(&self) {
        self.state().read_app_config().await;
        self.check_staging_cleanup_after_config_read().await;
    }

    pub async fn request_game_change(
        &self,
        game: &str,
        payload_json: &str,
    ) -> Result<(), CommandError> {
        self.state()
            .request_game_change(game, payload_json)
            .await
            .map_err(invalid)
    }

    pub async fn installed_games(&self) -> Result<Vec<String>, CommandError> {
        self.state().installed_games().await.map_err(invalid)
    }

    /// `createGameShortcut`: returns the path of the shortcut.
    pub async fn create_game_shortcut(&self, game: &str, location: &str) -> Result<String, CommandError> {
        let user_data = self.state().facts().ok_or_else(|| invalid("The app state was not initialised"))?.user_data_dir;
        let (game, location) = (game.to_owned(), location.to_owned());
        tokio::task::spawn_blocking(move || shortcuts::create(std::path::Path::new(&user_data), &game, &location))
            .await
            .map_err(|error| invalid(format!("Could not create the shortcut: {error}")))?
            .map_err(invalid)
    }

    /// The arguments of a second launch (without the program name).
    pub fn request_game_from_launch(&self, args: &[String]) {
        self.state().request_game_from_launch(args);
    }

    pub fn set_game_requests_ready(&self, ready: bool) {
        self.state().set_game_requests_ready(ready);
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

    pub fn set_viewer_table_options(&self, options_json: &str) -> Result<(), CommandError> {
        match Json::parse(options_json) {
            Ok(Json::Obj(options)) => {
                self.state().set_viewer_table_options(&options);
                Ok(())
            }
            _ => Err(invalid("the viewer table options must be an object")),
        }
    }

    /// The saved DB viewer table options, for a viewer page that has just registered its listeners.
    pub fn viewer_table_options(&self) -> serde_json::Value {
        self.state().txn(|tx| viewer_table_options(tx))
    }

    pub fn add_recent_pack_path(&self, pack_path: &str, known_vanilla_names: &[String]) -> bool {
        self.state()
            .add_recent_pack_path(pack_path, known_vanilla_names)
    }

    /// `getAllMods`: scans the current game and returns once the newest scan has finished.
    pub async fn scan_mods(&self) {
        self.state().scan_mods(None).await;
    }

    /// `getMods`: the mods of the current game as JSON, unfiltered and not published.
    pub async fn list_mods(&self) -> Result<String, CommandError> {
        let state = self.state();
        let game = state.current_game();
        let source = state
            .scan_source(&game)
            .filter(|source| source.is_configured());
        let source = match source {
            Some(source) => source,
            None => {
                state.get_folder_paths(&game).await;
                state
                    .scan_source(&game)
                    .ok_or_else(|| CommandError::internal("Content folder not found"))?
            }
        };
        let built = state
            .build_mods(&source)
            .await
            .map_err(CommandError::internal)?;
        Ok(Json::Arr(built.mods.into_iter().map(Json::Obj).collect()).to_json_string())
    }

    /// `getMod` of the watcher handlers: the mod of one pack path, JSON, or `None` when it cannot be built.
    pub async fn build_mod(&self, path: &str) -> Option<String> {
        self.state()
            .build_mod_object(path)
            .await
            .map(|built| Json::Obj(built).to_json_string())
    }

    /// `onNewPackFound` for a pack the app itself made (a new link in the data folder): lists it and tells the renderer.
    pub async fn pack_found(&self, path: &str) {
        let state = self.state();
        let scope = state.capture_scope();
        state.pack_found(path, false, &scope).await;
    }

    // ---- The file actions on mods (T9e, `mod_actions.rs`) -------------------------------------------------------

    pub async fn copy_to_data(&self, paths: Option<Vec<String>>) {
        self.state().copy_to_data(paths).await;
    }

    pub async fn copy_to_data_as_symbolic_link(&self, paths: Option<Vec<String>>) {
        self.state().copy_to_data_as_symbolic_link(paths).await;
    }

    pub async fn copy_mod_to_data(&self, path: String) {
        self.state().copy_mod_to_data(path).await;
    }

    pub async fn clean_data(&self) {
        self.state().clean_data().await;
    }

    pub async fn clean_symbolic_links_in_data(&self) {
        self.state().clean_symbolic_links_in_data().await;
    }

    pub async fn delete_pack(&self, path: String) {
        self.state().delete_pack(path).await;
    }

    pub async fn back_up_pack(&self, path: String, name: String, fake_update: bool) {
        self.state().back_up_pack(path, name, fake_update).await;
    }

    pub async fn copy_mods_to_new_custom_folder(&self, destination: String, mod_paths: Vec<String>, overwrite: bool) -> String {
        self.state().copy_mods_to_new_custom_folder(destination, mod_paths, overwrite).await.to_json_string()
    }

    pub async fn sync_workshop_mods_to_custom_folder(&self, source_id: String, enabled: Vec<String>) -> String {
        self.state().sync_workshop_mods_to_custom_folder(source_id, enabled).await.to_json_string()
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
        state
            .saves_folder(&game)
            .await
            .to_string_lossy()
            .into_owned()
    }

    /// `readMods`: analyses the packs and answers the paths the caller still has to read into `packsData`.
    pub async fn read_mods(
        &self,
        mods: Vec<ReadModArg>,
        skip_collision_check: bool,
        can_use_customizable_cache: bool,
    ) -> Vec<String> {
        self.state()
            .read_mods(mods, skip_collision_check, can_use_customizable_cache)
            .await
    }

    /// `getCustomizableMods`: answers `setCustomizableMods` when the customizable tables of `paths` changed it.
    pub async fn get_customizable_mods(&self, paths: Vec<String>, tables: Vec<String>) {
        self.state().get_customizable_mods(paths, tables).await;
    }

    /// A pack changed or went: its customizable entry, its cache record and its analysis go.
    pub async fn forget_pack(&self, path: &str) {
        self.state().forget_pack(path).await;
    }

    /// The viewer saved a pack to `path`. `replaced` says that the save went over a pack that was there, which also drops
    /// the current game's cached flow outputs.
    pub async fn viewer_saved_pack(&self, path: &str, replaced: bool) {
        if replaced {
            self.state().forget_written_pack(path).await;
        } else {
            self.state().forget_pack(path).await;
        }
    }

    /// Marks a successful app-owned pack write so the matching watcher event refreshes caches without marking its own
    /// open viewer tab stale. A subsequent external change has a different identity and still propagates.
    pub fn note_programmatic_pack_write(&self, path: &str) {
        self.state().note_programmatic_pack_write(path);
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

    /// `gameLogScriptMods`: which installed mods contain the scripts a log's errors name.
    pub async fn game_log_script_mods(&self, scripts: Vec<String>) -> std::collections::HashMap<String, Vec<String>> {
        self.state().game_log_script_mods(scripts).await
    }

    /// Stops the open game log and the log list watcher and waits for them (main window closed, quit).
    pub async fn stop_game_logs(&self) {
        self.state().stop_game_logs().await;
    }

    /// Stops the mod folder watchers, the saves watcher and the Workshop download waits (quit).
    pub async fn close_watchers(&self) {
        self.state().close_watchers().await;
        self.state().stop_download_waits();
    }

    pub fn set_enabled_mods(&self, mods_json: &str) -> Result<(), CommandError> {
        match Json::parse(mods_json) {
            Ok(Json::Arr(mods)) => {
                self.state().set_enabled_mods(mods);
                Ok(())
            }
            _ => Err(CommandError::invalid_args(
                "The enabled mods must be a JSON array",
            )),
        }
    }

    pub fn set_mod_load_order_rules(&self, rules_json: &str) -> Result<(), CommandError> {
        match Json::parse(rules_json) {
            Ok(rules @ Json::Obj(_)) => {
                self.state().set_mod_load_order_rules(rules);
                Ok(())
            }
            _ => Err(CommandError::invalid_args(
                "The rules must be a JSON object",
            )),
        }
    }

    /// The title and, when asked, the item ids of a Steam Community collection.
    pub async fn steam_collection_lookup_text(&self, collection_id: String, include_items: bool) -> Result<String, CommandError> {
        let args = SteamCollectionLookupArgs { collection_id, include_items };
        self.command_text(steam_collection_lookup, args).await
    }

    pub fn fetch_mod_data(&self, ids: Vec<String>) {
        self.state().fetch_mod_data(ids);
    }

    // ---- Workshop actions on the Steam sidecar (Tauri, T7) -------------------------------------------------------

    /// The state once the Workshop actions may run: needs the sidecar the shell configured and a tokio runtime.
    fn workshop_state(&self) -> Option<Arc<AppState>> {
        let state = self.state().clone();
        if !state.steam_available() {
            state.send_to_main("handleLog", &"The Steam worker is not available, so the Workshop request was ignored");
            return None;
        }
        state.workshop.remember_backend(self.backend);
        Some(state)
    }

    /// `subscribeToMods`.
    pub fn workshop_subscribe(&self, ids: Vec<String>) {
        if let Some(state) = self.workshop_state() {
            tokio::spawn(async move { state.subscribe_to_mods(ids).await });
        }
    }

    /// `unsubscribeToMod`; `name` only names the mod in a refusal.
    pub fn workshop_unsubscribe(&self, workshop_id: String, name: String) {
        if let Some(state) = self.workshop_state() {
            state.unsubscribe_to_mod(workshop_id, name);
        }
    }

    /// `forceModDownload` (`wait` false) and `forceDownloadMods` (`wait` true).
    pub fn workshop_download(&self, ids: Vec<String>, wait: bool) {
        if let Some(state) = self.workshop_state() {
            state.download_mods(ids, wait);
        }
    }

    /// `forceResubscribeMods`.
    pub fn workshop_force_resubscribe(&self, ids: Vec<String>) {
        if let Some(state) = self.workshop_state() {
            state.force_resubscribe_mods(ids);
        }
    }

    /// `repairOutdatedWorkshopMods`: `(workshop id, remote timestamp in ms)`.
    pub fn workshop_repair(&self, requests: Vec<(String, f64)>) {
        if let Some(state) = self.workshop_state() {
            state.repair_outdated_mods(requests);
        }
    }

    /// `uploadMod` (no Workshop id) and `updateMod`.
    pub fn workshop_publish(&self, request: WorkshopPublish) {
        if let Some(state) = self.workshop_state() {
            state.publish_mod(request);
        }
    }

    /// `cancelWorkshopRepairAndResubscribeMods`.
    pub fn workshop_cancel_repair(&self, ids: Vec<String>) {
        if let Some(state) = self.workshop_state() {
            state.cancel_repair_and_resubscribe(ids);
        }
    }

    /// The image of a mod thumbnail and what to serve it as, only for a path a mod was built with.
    pub fn mod_thumbnail_mime(&self, path: &str) -> Option<&'static str> {
        if path.is_empty() || !self.state().is_mod_thumbnail(path) {
            return None;
        }
        thumbnail_mime(path)
    }

    pub async fn set_content_folder(&self, game: Option<&str>, path: &str) {
        self.state().set_content_folder(game, path).await;
    }

    pub async fn set_game_folder(&self, game: Option<&str>, path: &str) {
        self.state().set_game_folder(game, path).await;
    }

    pub async fn update_custom_mod_sources(&self, data_json: &str) -> Result<String, CommandError> {
        let data = Json::parse(data_json)
            .map_err(|e| invalid(format!("invalid custom mod sources: {e}")))?;
        Ok(self
            .state()
            .update_custom_mod_sources(&data)
            .await
            .to_json_string())
    }

    pub fn add_custom_mod_folder(&self, game: &str, id: &str, path: &str) -> String {
        self.state()
            .add_custom_mod_folder(game, id, path)
            .to_json_string()
    }

    pub fn custom_mod_folder_statuses(&self, paths: &[String]) -> String {
        AppState::custom_mod_folder_statuses(paths).to_json_string()
    }

    /// The current game's data folder (`getDataFolder`).
    pub fn data_folder(&self) -> Option<String> {
        let game = self.state().current_game();
        self.state().read(|inner| {
            inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get(&game))
                .and_then(|paths| paths.get("dataFolder"))
                .and_then(Json::as_str)
                .map(str::to_owned)
        })
    }

    /// True only when `path` resolves to the current game's vanilla DB pack, matching the cache routing check.
    pub fn is_current_vanilla_db_pack(&self, path: &str) -> bool {
        let game = self.state().current_game();
        let Some(data_folder) = self.data_folder() else {
            return false;
        };
        let Some(pack_name) = games::db_pack_name(&game) else {
            return false;
        };
        let expected = std::path::Path::new(&data_folder).join(pack_name);
        let normalize = |path: &std::path::Path| {
            std::fs::canonicalize(path)
                .unwrap_or_else(|_| {
                    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
                })
                .to_string_lossy()
                .to_lowercase()
        };
        normalize(&expected) == normalize(std::path::Path::new(path))
    }

    /// Full path of the current game's vanilla DB pack, when its data folder is configured.
    pub fn current_vanilla_db_pack_path(&self) -> Option<String> {
        let game = self.state().current_game();
        let folder = self.data_folder()?;
        Some(
            std::path::Path::new(&folder)
                .join(games::db_pack_name(&game)?)
                .to_string_lossy()
                .into_owned(),
        )
    }

    /// Resolve a viewer file in vanilla `db.pack` to its indexed winning vanilla pack. Any missing or stale WVPI
    /// capture falls back to the selected DB pack.
    pub async fn viewer_vanilla_source_path(&self, pack_path: &str, file_name: &str) -> String {
        if !self.is_current_vanilla_db_pack(pack_path) {
            return pack_path.to_owned();
        }
        let Ok(request) = self.capture_vanilla_index_request_json() else {
            return pack_path.to_owned();
        };
        let capture: serde_json::Value = serde_json::from_str(&request).unwrap_or_default();
        let (Some(game), Some(data_folder)) = (
            capture.get("game").and_then(serde_json::Value::as_str),
            capture
                .get("dataFolder")
                .and_then(serde_json::Value::as_str),
        ) else {
            return pack_path.to_owned();
        };
        let Ok(resolution) = self.resolve_vanilla_index_request_text(&request).await else {
            return pack_path.to_owned();
        };
        let resolution: serde_json::Value = serde_json::from_str(&resolution).unwrap_or_default();
        let Some(index_path) = resolution
            .get("arg")
            .and_then(|arg| arg.get("path"))
            .and_then(serde_json::Value::as_str)
        else {
            return pack_path.to_owned();
        };
        let args = VanillaPackIndexFindArgs { path: index_path.to_owned(), files: vec![file_name.to_owned()] };
        let Ok(result) = self.backend.run(None, |ctx| vanilla_pack_index_find(ctx, args)).await else {
            return pack_path.to_owned();
        };
        let Some(pack_name) = result.packs.into_iter().next().flatten() else {
            return pack_path.to_owned();
        };
        let current = self
            .capture_vanilla_index_request_json()
            .unwrap_or_default();
        let current: serde_json::Value = serde_json::from_str(&current).unwrap_or_default();
        let unchanged = current.get("game").and_then(serde_json::Value::as_str) == Some(game)
            && current
                .get("dataFolder")
                .and_then(serde_json::Value::as_str)
                == Some(data_folder)
            && current.get("generation") == capture.get("generation")
            && self.is_current_vanilla_db_pack(pack_path);
        if unchanged {
            std::path::Path::new(data_folder)
                .join(pack_name)
                .to_string_lossy()
                .into_owned()
        } else {
            pack_path.to_owned()
        }
    }

    pub async fn viewer_pack_files(&self, path: String) -> Result<Vec<String>, CommandError> {
        let game = crate::packs::game_of(&self.state().current_game())?;
        crate::packs::files_list(self.backend, path, game).await
    }

    /// Immediate timestamp-backed bulk filename rename. The pack implementation leaves any staged overlay intact.
    pub async fn viewer_bulk_rename_text(
        &self,
        path: String,
        search_pattern: String,
        replace_target: String,
        use_regex: bool,
        is_dev: bool,
        path_filter: Option<String>,
    ) -> Result<String, CommandError> {
        let args = PackBulkRenameArgs { path, search_pattern, replace_target, use_regex, is_dev, path_filter };
        json_text(&self.backend.run(None, |ctx| pack_bulk_rename(ctx, args)).await?)
    }

    /// Forgets what was read of a disk pack; its staged edits stay until [`AppApi::viewer_discard_pack`].
    pub async fn viewer_invalidate_pack(&self, path: String) -> Result<(), CommandError> {
        self.backend.run(None, |ctx| pack_invalidate(ctx, PackPathArgs { path: path.clone() })).await?;
        self.state().forget_written_pack(&path).await;
        Ok(())
    }

    /// Drops the staged edits of a pack.
    pub async fn viewer_discard_pack(&self, path: String) -> Result<(), CommandError> {
        self.backend.run(None, |ctx| pack_discard(ctx, PackPathArgs { path })).await?;
        Ok(())
    }

    /// Releases a closed pack and its staged edits.
    async fn viewer_release_pack(&self, path: String) -> Result<(), CommandError> {
        self.backend.run(None, |ctx| pack_close(ctx, PackPathArgs { path })).await?;
        Ok(())
    }

    /// The names, sizes and revisions of a pack's staged edits.
    pub async fn viewer_staging_text(&self, path: String) -> Result<String, CommandError> {
        self.command_text(pack_staging, PackPathArgs { path }).await
    }

    /// The rows of the named staged DB and LOC files.
    pub async fn viewer_staged_view_text(&self, path: String, schema_path: String, names: Vec<String>) -> Result<String, CommandError> {
        self.command_text(pack_staged_view, PackStagedViewArgs { path, schema_path, names }).await
    }

    /// The editable rows of the named tables, for serialization.
    pub async fn viewer_rows_for_save_text(
        &self,
        path: String,
        game: String,
        schema_path: String,
        tables: Vec<String>,
        include_locs: bool,
    ) -> Result<String, CommandError> {
        self.command_text(pack_rows_for_save, PackRowsForSaveArgs { path, game, schema_path, tables, include_locs }).await
    }

    /// Stages the renderer's operations in the pack's overlay.
    pub async fn viewer_stage_text(
        &self,
        path: String,
        game: String,
        schema_path: String,
        operations: serde_json::Value,
        rebase_source: bool,
    ) -> Result<String, CommandError> {
        // The operations are the renderer's: read (and refused) as the command reads its args.
        let args = serde_json::json!({"path": path, "game": game, "schemaPath": schema_path, "operations": operations, "rebaseSource": rebase_source}).to_string();
        self.command_text(pack_stage, args_from_json(&args)?).await
    }

    /// Writes the pack with its staged edits, over itself or to `destination`.
    pub async fn viewer_save_pack_text(
        &self,
        path: String,
        game: String,
        destination: Option<String>,
        overwrite: bool,
    ) -> Result<String, CommandError> {
        self.command_text(pack_save, PackSaveArgs { path, game, destination, overwrite }).await
    }

    pub async fn viewer_create_empty_pack_text(&self, path: String, game: String) -> Result<String, CommandError> {
        self.command_text(pack_create_empty, PackCreateEmptyArgs { path, game }).await
    }

    /// Every child below `prefix` of the vanilla pack index, without what the viewer shows as tables.
    pub async fn viewer_vanilla_tree_text(&self, index_path: String, prefix: String) -> Result<String, CommandError> {
        let filter = PathFilter {
            exclude_viewer_tables: Some(true),
            exclude_branches: Some(vec!["db".to_owned(), "unusedtables".to_owned()]),
            exclude_file_prefixes: None,
        };
        let args = VanillaPackIndexTreeAllArgs { path: index_path, prefix, filter: Some(filter) };
        self.command_text(vanilla_pack_index_tree_children_all, args).await
    }

    pub async fn viewer_vanilla_search_text(&self, index_path: String, query: String) -> Result<String, CommandError> {
        let filter = PathFilter { exclude_viewer_tables: Some(true), ..Default::default() };
        let args = VanillaPackIndexSearchArgs { path: index_path, query, max_results: Some(1000.0), filter: Some(filter) };
        self.command_text(vanilla_pack_index_search, args).await
    }

    /// The default DB table versions of a game's vanilla DB pack.
    pub async fn default_table_versions_text(
        &self,
        game: String,
        db_pack_path: String,
        schema_path: String,
        user_data_path: String,
    ) -> Result<String, CommandError> {
        let args = DefaultTableVersionsArgs { game, db_pack_path: Some(db_pack_path), schema_path, user_data_path };
        self.command_text(default_table_versions, args).await
    }

    /// The ordered schema versions of a game and the references between its tables.
    pub async fn schema_db_versions_text(&self, game: String, schema_path: String) -> Result<String, CommandError> {
        self.command_text(schema_db_versions, SchemaDbVersionsArgs { game, schema_path }).await
    }

    /// Runs a command function for a shell and answers with the text its renderer gets.
    async fn command_text<A, R, F>(&self, command: impl FnOnce(CommandContext, A) -> F, args: A) -> Result<String, CommandError>
    where
        R: serde::Serialize,
        F: std::future::Future<Output = Result<R, CommandError>> + Send + 'static,
    {
        json_text(&self.backend.run(None, |ctx| command(ctx, args)).await?)
    }

    /// Full viewer payload (`getPackData` / `getPackDataWithLocs`) as raw JSON text. Keeping the response text intact
    /// avoids a second serialization of large pack tables in the shell adapter.
    pub async fn viewer_pack_view_text(
        &self,
        path: String,
        selector_json: Option<String>,
        get_locs: bool,
        schema_path: String,
    ) -> Result<String, CommandError> {
        let game = self.state().current_game();
        crate::packs::game_of(&game)?;
        let path = self.viewer_pack_path(&path);
        let selector = selector_json
            .map(|json| {
                serde_json::from_str::<serde_json::Value>(&json)
                    .map_err(|error| invalid(format!("invalid viewer selector: {error}")))
            })
            .transpose()?;
        let mut args = serde_json::json!({"path": path, "game": game, "schemaPath": schema_path, "getLocs": get_locs});
        if let Some(selector) = selector {
            args["selector"] = selector;
        }
        // The selector is the renderer's: read (and refused) as the command reads its args.
        let args: PackViewArgs = args_from_json(&args.to_string())?;
        json_text(&self.backend.run(None, |ctx| pack_view(ctx, args)).await?)
    }

    /// Read a viewer file in its renderer shape, decoding DDS previews to PNG with the shared feature decoder.
    pub async fn viewer_read_file_text(
        &self,
        path: String,
        file_name: String,
        want_bytes: bool,
        preview_image: bool,
    ) -> Result<String, CommandError> {
        let game = self.state().current_game();
        let args = PackReadFileArgs { path, file_name: file_name.clone(), game, want_text: !want_bytes, want_bytes };
        let result = json_text(&self.backend.run(None, |ctx| pack_read_file(ctx, args)).await?)?;
        if !preview_image {
            return Ok(result);
        }
        let mut file: serde_json::Value =
            serde_json::from_str(&result).map_err(|error| invalid(error.to_string()))?;
        if file.get("found").and_then(serde_json::Value::as_bool) != Some(true) {
            return Ok(result);
        }
        let encoded = file
            .get("bytesBase64")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| invalid("Image data is unavailable"))?;
        let mut bytes =
            whmm_core::db::base64_decode(encoded).map_err(|error| invalid(error.to_string()))?;
        let is_dds = file_name.to_ascii_lowercase().ends_with(".dds");
        let mime = if is_dds {
            bytes = whmm_features::esf_map::dds::encode_dds_as_png(&bytes, None, None)
                .map_err(invalid)?
                .png;
            Some("image/png")
        } else {
            None
        };
        let mut base64 = String::new();
        whmm_core::db::base64_encode(&bytes, &mut base64);
        file.as_object_mut()
            .ok_or_else(|| invalid("Invalid packed file read result"))?
            .remove("bytesBase64");
        file["base64"] = base64.into();
        if let Some(mime) = mime {
            file["mimeType"] = mime.into();
        }
        Ok(file.to_string())
    }

    /// Current game id used by viewer shell adapters to locate the matching schema file.
    pub fn current_game_name(&self) -> String {
        self.state().current_game()
    }

    /// The current game's installation folder, if configured.
    pub fn current_game_folder_path(&self) -> Option<String> {
        self.state().read(|inner| {
            let game = inner.fields.get("currentGame").and_then(Json::as_str)?;
            inner.fields.get("gamesToGameFolderPaths")?.get(game)?.get("gamePath")?.as_str().map(str::to_owned)
        })
    }

    /// Export selected packed-file bytes safely beneath the requested directory, returning the renderer's result JSON.
    pub async fn viewer_export_files_text(
        &self,
        path: String,
        output_directory: String,
        file_paths_json: &str,
        schema_path: &str,
    ) -> Result<String, CommandError> {
        let selection: serde_json::Value =
            serde_json::from_str(file_paths_json).map_err(|error| invalid(error.to_string()))?;
        let all_files = selection.as_str() == Some("all");
        let mut names = if all_files {
            self.viewer_pack_files(path.clone()).await?
        } else if let Some(paths) = selection.as_array() {
            paths
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_owned)
                .collect()
        } else {
            return Ok(serde_json::json!({"success": false, "writtenCount": 0, "skipped": [], "error": "Invalid export file list"}).to_string());
        };
        let staging_args = PackPathArgs { path: path.clone() };
        let staging = self.backend.run(None, |ctx| pack_staging(ctx, staging_args)).await?;
        let key = |name: &str| whmm_core::pack_write::normalize_pack_file_path_key(name);
        let deleted: std::collections::HashSet<String> = staging.deleted.iter().map(|name| key(name)).collect();
        names.retain(|name| !deleted.contains(&key(name)));
        if all_files {
            for name in staging.upserts.iter().map(|file| file.name.as_str()) {
                if !names.iter().any(|existing| key(existing) == key(name)) {
                    names.push(name.to_owned());
                }
            }
        }
        if output_directory.is_empty() {
            return Ok(serde_json::json!({"success": false, "writtenCount": 0, "skipped": [], "error": "No output directory selected"}).to_string());
        }
        let mut skipped = Vec::new();
        let mut write_errors: Vec<String> = Vec::new();
        let mut written_count = 0usize;
        let game = self.state().current_game();
        let root = std::path::PathBuf::from(output_directory);
        let mut table_names = Vec::new();
        for name in names {
            let lower = name.to_ascii_lowercase();
            if lower.ends_with(".loc")
                || lower.starts_with("db\\")
                || lower.starts_with("unusedtables\\")
            {
                table_names.push(name);
                continue;
            }
            let slashed = name.replace('\\', "/");
            let relative = std::path::Path::new(slashed.trim_start_matches('/'));
            if relative.is_absolute()
                || relative
                    .components()
                    .any(|part| !matches!(part, std::path::Component::Normal(_)))
            {
                skipped.push(serde_json::json!({"name": name, "reason": "Invalid output path"}));
                continue;
            }
            let args = PackReadFileArgs {
                path: path.clone(),
                game: game.clone(),
                file_name: name.clone(),
                want_bytes: true,
                want_text: false,
            };
            let value = match self.backend.run(None, |ctx| pack_read_file(ctx, args)).await {
                Ok(value) => value,
                Err(_) => {
                    skipped.push(serde_json::json!({"name": name, "reason": "Could not read payload"}));
                    continue;
                }
            };
            if !value.found {
                skipped.push(serde_json::json!({"name": name, "reason": "File was not found in the pack"}));
                continue;
            }
            let Some(encoded) = value.bytes_base64.as_deref() else {
                skipped.push(serde_json::json!({"name": name, "reason": "Packed-file bytes are unavailable"}));
                continue;
            };
            let bytes = match whmm_core::db::base64_decode(encoded) {
                Ok(bytes) => bytes,
                Err(error) => {
                    skipped.push(serde_json::json!({"name": name, "reason": error.to_string()}));
                    continue;
                }
            };
            let output = root.join(relative);
            let result = async {
                if let Some(parent) = output.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&output, bytes)
            }
            .await;
            match result {
                Ok(()) => written_count += 1,
                Err(error) => write_errors.push(format!("{name}: {error}")),
            }
        }
        for chunk in table_names.chunks(50) {
            let args = PackViewArgs {
                path: path.clone(),
                game: game.clone(),
                schema_path: schema_path.to_owned(),
                selector: Some(PackSelector::Files { file_names: chunk.to_vec() }),
                get_locs: false,
                tsv_export: true,
                vanilla_db_cache_path: None,
            };
            let view = self.backend.run(None, |ctx| pack_view(ctx, args)).await;
            let view = match view.and_then(|view| json_text(&view)) {
                Ok(view) => view,
                Err(error) => {
                    for name in chunk {
                        skipped.push(serde_json::json!({"name": name, "reason": error.message}));
                    }
                    continue;
                }
            };
            let view: serde_json::Value = match serde_json::from_str(&view) {
                Ok(view) => view,
                Err(error) => {
                    for name in chunk {
                        skipped
                            .push(serde_json::json!({"name": name, "reason": error.to_string()}));
                    }
                    continue;
                }
            };
            for name in chunk {
                let file = view
                    .get("packedFiles")
                    .and_then(serde_json::Value::as_object)
                    .and_then(|files| {
                        files.values().find(|file| {
                            file.get("name")
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|candidate| {
                                    whmm_core::pack_write::normalize_pack_file_path_key(candidate)
                                        == whmm_core::pack_write::normalize_pack_file_path_key(name)
                                })
                        })
                    });
                // A table none of whose rows could be read is not a table of its schema.
                let file = file.filter(|file| {
                    let unparsed = file.get("parseError").is_some_and(|error| !error.is_null())
                        && file.get("schemaFields").and_then(serde_json::Value::as_array).is_none_or(Vec::is_empty);
                    !unparsed
                });
                let content = match file.and_then(|file| build_legacy_rpfm_tsv(name, file).ok()) {
                    Some(content) => content,
                    None => {
                        skipped.push(serde_json::json!({"name": name, "reason": "No matching parsed table schema"}));
                        continue;
                    }
                };
                let normalized = name.replace('\\', "/");
                let normalized = normalized.strip_prefix("./").unwrap_or(&normalized);
                let base = if normalized.to_ascii_lowercase().ends_with(".tsv") {
                    &normalized[..normalized.len() - 4]
                } else {
                    normalized
                };
                let relative = format!("{base}.tsv");
                let relative_path = std::path::Path::new(&relative);
                if relative_path.is_absolute()
                    || relative_path
                        .components()
                        .any(|part| !matches!(part, std::path::Component::Normal(_)))
                {
                    skipped
                        .push(serde_json::json!({"name": name, "reason": "Invalid output path"}));
                    continue;
                }
                let output = root.join(relative_path);
                let result = (|| {
                    if let Some(parent) = output.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    std::fs::write(&output, content)
                })();
                match result {
                    Ok(()) => written_count += 1,
                    Err(error) => write_errors.push(format!("{name}: {error}")),
                }
            }
        }
        let mut result = serde_json::json!({"success": write_errors.is_empty(), "writtenCount": written_count, "skipped": skipped});
        if !write_errors.is_empty() {
            result["error"] = write_errors.join("\n").into();
        }
        Ok(result.to_string())
    }

    /// Plan disk imports with Rust's shared path and conflict validation.
    pub async fn viewer_import_plan_text(
        &self,
        sources_json: &str,
        target_folder: &str,
        existing_json: &str,
    ) -> Result<String, CommandError> {
        let sources: serde_json::Value =
            serde_json::from_str(sources_json).map_err(|error| invalid(error.to_string()))?;
        let existing: serde_json::Value =
            serde_json::from_str(existing_json).map_err(|error| invalid(error.to_string()))?;
        let args = serde_json::json!({"sources": sources, "targetFolder": target_folder, "existingPackFilePaths": existing}).to_string();
        let args: PackImportPlanArgs = args_from_json(&args)?;
        json_text(&self.backend.run(None, |ctx| pack_import_plan(ctx, args)).await?)
    }

    /// `planPackImportFromDisk`: the names already taken are those of the pack, without the staged deletions, and the
    /// ones the viewer holds unsaved.
    pub async fn viewer_import_plan_for_pack(
        &self,
        path: String,
        sources_json: &str,
        target_folder: &str,
        unsaved_paths_json: &str,
    ) -> Result<String, CommandError> {
        let mut files = self.viewer_pack_files(path.clone()).await?;
        let staging_args = PackPathArgs { path: path.clone() };
        let staging = self.backend.run(None, |ctx| pack_staging(ctx, staging_args)).await?;
        let deleted: std::collections::HashSet<String> = staging
            .deleted
            .iter()
            .map(|name| whmm_core::pack_write::normalize_pack_file_path_key(name))
            .collect();
        files.retain(|name| !deleted.contains(&whmm_core::pack_write::normalize_pack_file_path_key(name)));
        let unsaved: Vec<String> = serde_json::from_str(unsaved_paths_json).map_err(|error| invalid(error.to_string()))?;
        let existing = serde_json::json!({"pack": files, "unsaved": unsaved}).to_string();
        self.viewer_import_plan_text(sources_json, target_folder, &existing).await
    }

    /// Catalog the current Rust mod snapshot for the viewer's open-pack picker.
    pub fn viewer_pack_catalog_text(&self) -> String {
        let snapshot = self.changes_since(0);
        let state: serde_json::Value = serde_json::from_str(&snapshot).unwrap_or_default();
        let changes = state.get("changes").cloned().unwrap_or_default();
        let game = changes
            .get("currentGame")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("wh3");
        let folders = changes
            .get("gamesToGameFolderPaths")
            .and_then(|games| games.get(game))
            .cloned()
            .unwrap_or_default();
        let custom_ids: Vec<String> = folders
            .get("customModFolders")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|folder| folder.get("id").and_then(serde_json::Value::as_str))
            .map(str::to_owned)
            .collect();
        // An Epic game's implicit mods folder is a source too.
        let custom_ids: Vec<String> = folders
            .get("store")
            .and_then(serde_json::Value::as_str)
            .filter(|store| *store == epic::STORE_EPIC)
            .map(|_| epic::MODS_SOURCE_ID.to_owned())
            .into_iter()
            .chain(custom_ids)
            .collect();
        let mut source_order: Vec<String> = folders
            .get("modSourceOrder")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .filter(|id| {
                *id == "data" || *id == "workshop" || custom_ids.iter().any(|custom| custom == id)
            })
            .map(str::to_owned)
            .fold(Vec::new(), |mut order, id| {
                if !order.contains(&id) {
                    order.push(id);
                }
                order
            });
        if !source_order.iter().any(|id| id == "data") {
            source_order.insert(0, "data".into());
        }
        if !source_order.iter().any(|id| id == "workshop") {
            source_order.push("workshop".into());
        }
        let mut insert_at = source_order.iter().position(|id| id == "data").unwrap_or(0) + 1;
        for id in &custom_ids {
            if !source_order.contains(id) {
                source_order.insert(insert_at, id.clone());
                insert_at += 1;
            }
        }
        if changes
            .get("isFeaturesForModdersEnabled")
            .and_then(serde_json::Value::as_bool)
            != Some(true)
        {
            let data = source_order.iter().position(|id| id == "data").unwrap_or(0);
            let workshop = source_order
                .iter()
                .position(|id| id == "workshop")
                .unwrap_or(0);
            if workshop < data {
                source_order.swap(workshop, data);
            }
        }
        let all_mods = changes
            .get("allMods")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let enabled: std::collections::HashSet<String> = changes
            .get("enabledMods")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|m| m.get("path").and_then(serde_json::Value::as_str))
            .map(|path| path.replace('/', "\\").to_lowercase())
            .collect();
        let mut seen = std::collections::HashSet::new();
        let mut packs: Vec<serde_json::Value> = all_mods.into_iter().filter_map(|mod_| {
            let path = mod_.get("path")?.as_str()?;
            if mod_.get("isDeleted").and_then(serde_json::Value::as_bool) == Some(true) { return None; }
            let key = path.replace('/', "\\").to_lowercase();
            if !seen.insert(key.clone()) { return None; }
            let source_id = mod_.get("sourceId").and_then(serde_json::Value::as_str).unwrap_or(if mod_.get("isInData").and_then(serde_json::Value::as_bool) == Some(true) { "data" } else { "workshop" });
            let priority = source_order.iter().position(|id| id == source_id).unwrap_or(source_order.len()) * 2
                + usize::from(!(source_id == "data" && mod_.get("isInModding").and_then(serde_json::Value::as_bool) == Some(true)));
            Some(serde_json::json!({
                "path": path,
                "name": mod_.get("name").and_then(serde_json::Value::as_str).unwrap_or(path),
                "humanName": mod_.get("humanName"),
                "isEnabled": enabled.contains(&key),
                "isInData": mod_.get("isInData").and_then(serde_json::Value::as_bool).unwrap_or(false),
                "priority": priority
            }))
        }).collect();
        packs.sort_by(|a, b| {
            let name = |pack: &serde_json::Value| pack["name"].as_str().unwrap_or_default().to_owned();
            let label = |pack: &serde_json::Value| {
                pack["humanName"].as_str().map(str::trim).filter(|s| !s.is_empty()).map_or_else(|| name(pack), str::to_owned)
            };
            whmm_core::collation::compare(&label(a), &label(b))
                .then_with(|| whmm_core::collation::compare(&name(a), &name(b)))
        });
        serde_json::json!({"success": true, "packs": packs}).to_string()
    }

    /// Read, convert and stage disk imports one by one, preserving per-file errors.
    pub async fn viewer_apply_import_files_text(
        &self,
        path: String,
        items_json: &str,
        schema_path: &str,
    ) -> Result<String, CommandError> {
        let items: Vec<serde_json::Value> =
            serde_json::from_str(items_json).map_err(|error| invalid(error.to_string()))?;
        let mut errors = Vec::new();
        let mut imported_files = Vec::new();
        let mut imported_count = 0usize;
        for item in items {
            let disk_path = item
                .get("diskPath")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let pack_file_path = item
                .get("packFilePath")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let contents = match std::fs::read(disk_path) {
                Ok(bytes) => bytes,
                Err(error) => {
                    errors.push(
                        serde_json::json!({"diskPath": disk_path, "message": error.to_string()}),
                    );
                    continue;
                }
            };
            let mut final_name = pack_file_path.to_owned();
            let bytes = if item.get("isRpfmTsv").and_then(serde_json::Value::as_bool) == Some(true)
            {
                let conversion_args = RpfmTsvConvertArgs {
                    contents: String::from_utf8_lossy(&contents).into_owned(),
                    fallback_packed_file_name: pack_file_path.to_owned(),
                    source_path: disk_path.to_owned(),
                    schema_path: schema_path.to_owned(),
                };
                let conversion = match self.backend.run(None, |ctx| rpfm_tsv_convert(ctx, conversion_args)).await {
                    Ok(result) => result,
                    Err(error) => {
                        errors.push(
                            serde_json::json!({"diskPath": disk_path, "message": error.message}),
                        );
                        continue;
                    }
                };
                match conversion.converted {
                    Some(converted) => {
                        final_name = converted.name;
                        converted.table_bytes
                    }
                    None => {
                        errors.push(serde_json::json!({"diskPath": disk_path, "message": "The TSV did not contain an RPFM table metadata line"}));
                        continue;
                    }
                }
            } else {
                contents
            };
            let mut encoded = String::new();
            whmm_core::db::base64_encode(&bytes, &mut encoded);
            let stage = PackStageArgs {
                path: path.clone(),
                game: self.state().current_game(),
                schema_path: None,
                rebase_source: false,
                operations: vec![PackStageOperation::UpsertBytes { name: final_name.clone(), bytes_base64: encoded }],
            };
            if let Err(error) = self.backend.run(None, |ctx| pack_stage(ctx, stage)).await {
                errors.push(serde_json::json!({"diskPath": disk_path, "message": error.message}));
            } else {
                imported_count += 1;
                imported_files.push(serde_json::json!({"diskPath": disk_path, "packFilePath": final_name, "file_size": bytes.len()}));
            }
        }
        Ok(serde_json::json!({"success": errors.is_empty(), "importedCount": imported_count, "errors": errors, "importedFiles": imported_files}).to_string())
    }

    #[cfg(test)]
    /// The test seam of `app_test_boot`.
    pub(crate) fn test_boot(
        &self,
        user_data_dir: &str,
        fields: &JsonObject,
    ) -> Result<String, CommandError> {
        self.state()
            .test_boot(user_data_dir, fields)
            .map(|delta| delta_text(&delta))
    }

    // ---- App control (the host of the CLI/MCP pipe, `app_control/`) ----------------------------------------------------

    /// The user data folder the shell reported at start-up.
    pub fn user_data_dir(&self) -> Option<String> {
        self.state().facts().map(|facts| facts.user_data_dir)
    }

    // ---- Workshop optimizer and visual check runtime (T6b2) ----------------------------------------------------------

    pub async fn workshop_optimizer_background_context(
        &self,
        args: crate::workshop_optimizer::background::scheduler::ContextArgs,
    ) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_context(
            self.backend.standalone_context(), args,
        ).await
    }

    pub async fn workshop_optimizer_background_update(
        &self,
        args: crate::workshop_optimizer::background::scheduler::UpdateArgs,
    ) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_update(
            self.backend.standalone_context(), args,
        ).await
    }

    pub async fn workshop_optimizer_background_cancel(&self) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_cancel(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_optimizer_background_stop(&self) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_stop(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_optimizer_background_disable(&self) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_disable(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_optimizer_background_mark_stale(&self) -> Result<(), CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_mark_stale(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_optimizer_background_status(
        &self,
    ) -> Result<crate::workshop_optimizer::background::scheduler::StatusResult, CommandError> {
        crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_status(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_visual_check_start(
        &self,
        args: crate::workshop_optimizer::visual_check::WorkshopVisualCheckRunArgs,
    ) -> Result<crate::workshop_optimizer::visual_check::WorkshopVisualCheckStartResult, CommandError> {
        crate::workshop_optimizer::visual_check::workshop_visual_check_start(
            self.backend.standalone_context(), args,
        ).await
    }

    pub async fn workshop_visual_check_start_for_mod(
        &self,
        mod_name: String,
        mod_path: String,
        dependency_paths: Vec<String>,
    ) -> Result<crate::workshop_optimizer::visual_check::WorkshopVisualCheckStartResult, CommandError> {
        let args = crate::workshop_optimizer::visual_check::WorkshopVisualCheckRunArgs {
            host_exe_units: Vec::new(),
            data_folder_units: Vec::new(),
            schema_path_units: None,
            user_data_units: Vec::new(),
            vanilla_file_index_path_units: None,
            reports_dir_units: Vec::new(),
            temp_dir_units: Vec::new(),
            host_cache_dir_units: Vec::new(),
            game: String::new(),
            vanilla_pack_names: Vec::new(),
            wvfc_generation: 0,
            mod_name,
            mod_path_units: mod_path.encode_utf16().collect(),
            dependency_pack_paths_units: existing_pack_units(&dependency_paths),
            parent_pid: None,
        };
        self.workshop_visual_check_start(args).await
    }

    pub async fn workshop_visual_check_cancel(&self) -> Result<(), CommandError> {
        crate::workshop_optimizer::visual_check::workshop_visual_check_cancel(
            self.backend.standalone_context(), (),
        ).await
    }

    pub async fn workshop_visual_check_state(
        &self,
    ) -> Result<crate::workshop_optimizer::visual_check::WorkshopVisualCheckStateResult, CommandError> {
        crate::workshop_optimizer::visual_check::workshop_visual_check_state(
            self.backend.standalone_context(), (),
        ).await
    }

    /// Serves the control pipe or socket until `shutdown` resolves (Tauri).
    /// `packaged` is the shell's `app.isPackaged`. Resolves with whether the endpoint was bound.
    pub async fn app_control_serve(
        &self,
        packaged: bool,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<bool, CommandError> {
        self.serve_control(None, packaged, shutdown).await
    }

    /// [`AppApi::app_control_serve`] on another endpoint than the user's, so that a test does not meet a running app.
    #[cfg(any(test, feature = "test-harness"))]
    pub async fn app_control_serve_at(
        &self,
        endpoint: String,
        packaged: bool,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<bool, CommandError> {
        self.serve_control(Some(endpoint), packaged, shutdown).await
    }

    async fn serve_control(
        &self,
        endpoint: Option<String>,
        packaged: bool,
        shutdown: impl std::future::Future<Output = ()>,
    ) -> Result<bool, CommandError> {
        let ctx = self.backend.standalone_context();
        let token = ctx.clone();
        let stop = async move {
            shutdown.await;
            token.cancel();
        };
        crate::app_control::serve(ctx, endpoint, packaged, stop).await
    }

    /// The main window's renderer reported ready; `source` is the page (1, the one main webview).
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
        self.backend
            .shared
            .app_control
            .set_launch_unsupported(Some(message.to_owned()));
    }

    /// Performs Rust-owned work after a stopped game, including safe Workshop staging cleanup.
    pub(crate) async fn run_after_game_exit_hook(&self) -> Result<(), String> {
        self.cleanup_workshop_staging_after_game_exit().await.map_err(|error| error.message)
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
        self.backend
            .app()
            .log_write_now(level, &format!("[{target}] {message}"));
    }
}

/// The mime types of the images a mod thumbnail may be.
pub(crate) fn thumbnail_mime(path: &str) -> Option<&'static str> {
    let extension = std::path::Path::new(path)
        .extension()?
        .to_string_lossy()
        .to_lowercase();
    match extension.as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        _ => None,
    }
}

fn legacy_tsv_value(value: Option<&serde_json::Value>) -> String {
    match value {
        None | Some(serde_json::Value::Null) => String::new(),
        Some(serde_json::Value::String(text)) => text.clone(),
        Some(serde_json::Value::Number(number)) => {
            let text = number.to_string();
            text.strip_suffix(".0").unwrap_or(&text).to_owned()
        }
        Some(serde_json::Value::Bool(value)) => value.to_string(),
        Some(other) => other.to_string(),
    }
}

/// The legacy/default `buildRpfmTsvContent` layout used by Export to Directory.
fn build_legacy_rpfm_tsv(packed_path: &str, file: &serde_json::Value) -> Result<String, String> {
    let schema = file.get("tableSchema").ok_or("No table schema")?;
    let columns = schema
        .get("fields")
        .and_then(serde_json::Value::as_array)
        .ok_or("No schema fields")?;
    if columns.is_empty() {
        return Err("No schema fields".into());
    }
    let cells = file
        .get("schemaFields")
        .and_then(serde_json::Value::as_array)
        .ok_or("No parsed rows")?;
    if cells.len() % columns.len() != 0 {
        return Err("Parsed cells do not match table schema".into());
    }
    let is_loc = packed_path.to_ascii_lowercase().ends_with(".loc");
    let table_name = if is_loc {
        "Loc"
    } else {
        crate::packs::parse_db_table_path(packed_path)
            .map(|(_, table, _)| table)
            .ok_or("Not a DB table path")?
    };
    let version = if is_loc {
        schema.get("version")
    } else {
        file.get("version").or_else(|| schema.get("version"))
    };
    let version = legacy_tsv_value(version);
    let names: Vec<&str> = columns
        .iter()
        .map(|column| {
            column
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
        })
        .collect();
    let normalized_path = packed_path.replace('\\', "/");
    let metadata_path = normalized_path
        .strip_prefix("./")
        .unwrap_or(&normalized_path);
    let metadata_path = if metadata_path.to_ascii_lowercase().ends_with(".tsv") {
        &metadata_path[..metadata_path.len() - 4]
    } else {
        metadata_path
    };
    let mut lines = vec![
        names.join("\t"),
        format!("#{table_name};{version};{metadata_path}"),
    ];
    for row in cells.chunks(columns.len()) {
        let mut values = Vec::with_capacity(columns.len());
        for (column, cell) in columns.iter().zip(row) {
            let ty = column
                .get("field_type")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default();
            let fields = cell
                .get("fields")
                .and_then(serde_json::Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or_default();
            let field_value = |index: usize| fields.get(index).and_then(|field| field.get("val"));
            let mut value = if matches!(ty, "I16" | "I32" | "I64" | "ColourRGB") {
                let raw = field_value(0)
                    .and_then(serde_json::Value::as_f64)
                    .unwrap_or(0.0);
                format!("{raw:.0}")
            } else if matches!(ty, "F32" | "F64") {
                match field_value(0) {
                    Some(serde_json::Value::String(raw))
                        if matches!(raw.as_str(), "NaN" | "Infinity" | "-Infinity") =>
                    {
                        raw.clone()
                    }
                    value => format!(
                        "{:.3}",
                        value.and_then(serde_json::Value::as_f64).unwrap_or(0.0)
                    ),
                }
            } else if matches!(ty, "OptionalStringU8" | "StringU8") {
                let present = match field_value(0) {
                    None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => {
                        false
                    }
                    Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
                    Some(serde_json::Value::String(s)) => !s.is_empty(),
                    _ => true,
                };
                if present {
                    legacy_tsv_value(field_value(2).or_else(|| field_value(1)).or(field_value(0)))
                } else {
                    String::new()
                }
            } else {
                legacy_tsv_value(field_value(1).or_else(|| field_value(0)))
            };
            if ty == "Boolean" {
                value = (value != "" && value != "0").to_string();
            }
            value = value
                .replace('\t', " ")
                .replace("\r\n", " ")
                .replace('\r', " ")
                .replace('\n', " ");
            values.push(value);
        }
        lines.push(values.join("\t"));
    }
    Ok(lines.join("\n"))
}

/// The dependency packs a visual check reads: only those still on disk.
fn existing_pack_units(paths: &[String]) -> Vec<Vec<u16>> {
    paths
        .iter()
        .filter(|path| std::path::Path::new(path).exists())
        .map(|path| path.encode_utf16().collect())
        .collect()
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<crate::registry::Command> {
    text_files::commands()
}

#[cfg(test)]
mod visual_check_argument_tests {
    #[test]
    fn a_dependency_pack_that_is_gone_is_left_out() {
        let dir = super::state::test_support::temp_dir("visual-deps");
        let there = dir.join("there.pack");
        std::fs::write(&there, b"x").unwrap();
        let there = there.to_string_lossy().into_owned();
        let gone = dir.join("gone.pack").to_string_lossy().into_owned();
        let kept = super::existing_pack_units(&[gone, there.clone()]);
        assert_eq!(kept, [there.encode_utf16().collect::<Vec<u16>>()]);
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[cfg(test)]
mod viewer_export_tests {
    use super::build_legacy_rpfm_tsv;

    #[test]
    fn exports_parsed_db_rows_in_the_legacy_rpfm_tsv_shape() {
        let file = serde_json::json!({
            "version": 2,
            "tableSchema": {"version": 1, "fields": [
                {"name": "key", "field_type": "StringU8"},
                {"name": "enabled", "field_type": "Boolean"},
                {"name": "amount", "field_type": "F32"}
            ]},
            "schemaFields": [
                {"fields": [{"val": 4}, {"val": "name"}]},
                {"fields": [{"val": 1}]},
                {"fields": [{"val": 1.23456}]}
            ]
        });
        assert_eq!(
            build_legacy_rpfm_tsv("db\\things_tables\\data__", &file).unwrap(),
            "key\tenabled\tamount\n#things_tables;2;db/things_tables/data__\nname\ttrue\t1.235"
        );
    }
}
