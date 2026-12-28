//! The game and config flows of the main window (T1b): reading and saving the config, the folders of each game, the
//! game switch and the settings the renderer syncs. Ports of `readAppConfig`/`readConfig`, `saveConfig`,
//! `requestGameChange`, `setCurrentGame`/`switchToGame`, the folder dialogs' logic, `updateCustomModSources` and the
//! `sync*` handlers. The flow tests pause and observe a switch at the
//! `#[cfg(test)]` points of `test_hooks.rs`.
use std::sync::Arc;

use serde_json::json;
use whmm_core::json::{Json, JsonObject};

use super::config::{self, BuildInputs};
use super::config_store::{self, ReadResult};
use super::epic;
use super::folders;
use super::games;
use super::shortcuts;
use super::state::{viewer_table_options, viewer_table_text_size, AppState, AppStateDelta, Txn};
use crate::events::WindowTarget;

enum Install {
    Steam(String),
    Epic(std::path::PathBuf),
}

/// A test with its own Epic data must not find this machine's Steam games either.
fn searches_steam(_program_data: Option<&std::path::Path>) -> bool {
    #[cfg(test)]
    return _program_data.is_none();
    #[cfg(not(test))]
    true
}

fn text(value: Option<&Json>) -> String {
    value.and_then(Json::as_str).unwrap_or_default().to_owned()
}

fn is_blank(value: Option<&Json>) -> bool {
    !value.is_some_and(Json::is_truthy)
}

/// `gamesToGameFolderPaths[game]` (a copy), empty when the game has none.
fn folder_paths_of(tx: &Txn<'_>, game: &str) -> JsonObject {
    tx.get("gamesToGameFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_obj).cloned().unwrap_or_default()
}

fn put_folder_paths(tx: &mut Txn<'_>, game: &str, paths: JsonObject) {
    let mut all = tx.get("gamesToGameFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
    all.insert(game, Json::Obj(paths));
    tx.set("gamesToGameFolderPaths", Json::Obj(all));
}

fn game_config_of(tx: &Txn<'_>, game: &str) -> Option<Json> {
    tx.get("gameToConfig").and_then(|all| all.get(game)).cloned()
}

fn custom_folder_ids(paths: &JsonObject) -> Vec<String> {
    paths
        .get("customModFolders")
        .and_then(Json::as_arr)
        .map(|folders| folders.iter().filter_map(|folder| folder.get("id").and_then(Json::as_str).map(str::to_owned)).collect())
        .unwrap_or_default()
}

fn string_list(value: Option<&Json>) -> Vec<String> {
    value.and_then(Json::as_arr).map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// Records which store a game's folders are from. The source order gains or loses the Epic mods folder with it.
fn set_store(paths: &mut JsonObject, store: &str, can_reorder_built_in: bool) {
    let was_epic = epic::is_epic(paths);
    paths.insert("store", store.into());
    if epic::is_epic(paths) != was_epic {
        let order = folders::normalize_mod_source_order(&epic::mod_source_ids(paths), &string_list(paths.get("modSourceOrder")), can_reorder_built_in);
        paths.insert("modSourceOrder", strings_json(&order));
    }
}

fn strings_json(values: &[String]) -> Json {
    Json::Arr(values.iter().map(|value| Json::from(value.as_str())).collect())
}

/// `{ ...folderPaths, gamePath: gamePath || "", contentFolder: contentFolder || "" }` for `setAppFolderPaths`.
fn app_folder_paths_payload(paths: &JsonObject) -> Json {
    let mut out = paths.clone();
    out.insert("gamePath", Json::Str(text(paths.get("gamePath"))));
    out.insert("contentFolder", Json::Str(text(paths.get("contentFolder"))));
    Json::Obj(out)
}

/// `getVisualsSessionKey`: the game and its resolved, lower-cased data folder.
fn session_key(game: &str, data_folder: &str) -> Option<String> {
    if data_folder.is_empty() {
        return None;
    }
    Some(format!("{game}\0{}", folders::node_resolve(data_folder).to_lowercase()))
}

impl AppState {
    // ---- Folders ---------------------------------------------------------------------------------------------

    async fn discover_steam_apps_folder(self: &Arc<Self>, game: &str) -> Option<String> {
        // A test with its own Epic data must not find this machine's Steam games either.
        #[cfg(test)]
        if self.epic_program_data_override.get().is_some() {
            return None;
        }
        let name = game.to_owned();
        let found = tokio::task::spawn_blocking(move || folders::discover_steam_apps_folder(&name)).await.ok().flatten()?;
        if let Some(info) = games::game(game) {
            log::info!(
                "Found {}",
                folders::node_join(&[&found, &format!("appmanifest_{}.acf", info.steam_id)])
            );
        }
        let stored = found.clone();
        self.txn(|tx| {
            let mut all = tx.get("gamesToSteamAppsFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
            all.insert(game, Json::Str(stored));
            tx.set("gamesToSteamAppsFolderPaths", Json::Obj(all));
        });
        Some(found)
    }

    /// The `steamapps` folder of `game` (remembered after the first discovery).
    pub(crate) async fn steam_apps_folder(self: &Arc<Self>, game: &str) -> Option<String> {
        let known = self.read(|inner| inner.fields.get("gamesToSteamAppsFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_str).map(str::to_owned));
        match known.filter(|folder| !folder.is_empty()) {
            Some(folder) => Some(folder),
            None => self.discover_steam_apps_folder(game).await,
        }
    }

    /// `getFolderPaths`: the content, game and data folders of `game` from its Steam library.
    pub(crate) async fn get_folder_paths(self: &Arc<Self>, game: &str) {
        log::info!("getFolderPaths for {game}");
        let steam_apps = self.steam_apps_folder(game).await;
        let Some(info) = games::game(game) else { return };
        // Steam wins; Epic is only looked at when no Steam library has the game.
        let Some(steam_apps) = steam_apps else {
            self.get_epic_folder_paths(game).await;
            return;
        };
        self.put_steam_folder_paths(game, info, &steam_apps);
    }

    fn put_steam_folder_paths(&self, game: &str, info: &games::GameInfo, steam_apps: &str) {
        let content = folders::node_join(&[steam_apps, "workshop", "content", info.steam_id]);
        let game_path = folders::node_join(&[steam_apps, "common", info.folder]);
        let data = folders::node_join(&[&game_path, "data"]);
        log::info!("Content folder is at {content}");
        log::info!("Game path is at {game_path}");
        self.txn(|tx| {
            let mut paths = folder_paths_of(tx, game);
            paths.insert("contentFolder", content.into());
            paths.insert("gamePath", game_path.into());
            paths.insert("dataFolder", data.into());
            set_store(&mut paths, epic::STORE_STEAM, tx.get_bool("isFeaturesForModdersEnabled"));
            put_folder_paths(tx, game, paths);
        });
    }

    /// The `ProgramData` folder the Epic installs are read from. Tests never read the machine's own.
    pub(crate) fn epic_program_data(&self) -> Option<std::path::PathBuf> {
        #[cfg(any(test, feature = "test-harness"))]
        return self.epic_program_data_override.get().cloned();
        #[cfg(not(any(test, feature = "test-harness")))]
        epic::program_data_folder()
    }

    /// The game and data folders of an Epic install of `game`; there is no content folder.
    async fn get_epic_folder_paths(self: &Arc<Self>, game: &str) {
        let Some(program_data) = self.epic_program_data() else { return };
        let name = game.to_owned();
        let found = tokio::task::spawn_blocking(move || epic::find_game_install(&program_data, &name)).await.ok().flatten();
        let Some(install) = found else { return };
        self.put_epic_folder_paths(game, &install);
    }

    fn put_epic_folder_paths(&self, game: &str, install: &std::path::Path) {
        let game_path = install.to_string_lossy().into_owned();
        let data = folders::node_join(&[&game_path, "data"]);
        log::info!("Epic Games Store install at {game_path}");
        self.txn(|tx| {
            let mut paths = folder_paths_of(tx, game);
            paths.insert("contentFolder", "".into());
            paths.insert("gamePath", game_path.into());
            paths.insert("dataFolder", data.into());
            set_store(&mut paths, epic::STORE_EPIC, tx.get_bool("isFeaturesForModdersEnabled"));
            put_folder_paths(tx, game, paths);
        });
    }

    /// Whether `game`'s folders are configured and its game folder is on disk.
    async fn has_game_folder(&self, game: &str) -> bool {
        let paths = self.folders_of(game);
        if !epic::folders_are_configured(&paths) {
            return false;
        }
        let game_path = std::path::PathBuf::from(text(paths.get("gamePath")));
        tokio::task::spawn_blocking(move || game_path.is_dir()).await.unwrap_or(false)
    }

    /// Looks for `game` afresh, past the remembered `steamapps` folder, which may be the one that went away. The saved
    /// folders stay when it is nowhere: its drive may only be unplugged.
    async fn find_folder_paths_again(&self, game: &str) -> bool {
        let Some(info) = games::game(game) else { return false };
        let program_data = self.epic_program_data();
        let search_steam = searches_steam(program_data.as_deref());
        let name = game.to_owned();
        let found = tokio::task::spawn_blocking(move || {
            let steam = if search_steam { folders::discover_installed_steam_games() } else { Vec::new() };
            steam
                .into_iter()
                .find(|(found, _)| *found == name)
                .map(|(_, steam_apps)| Install::Steam(steam_apps))
                .or_else(|| epic::find_game_install(&program_data?, &name).map(Install::Epic))
        })
        .await
        .ok()
        .flatten();
        match found {
            Some(Install::Steam(steam_apps)) => {
                self.txn(|tx| {
                    let mut all = tx.get("gamesToSteamAppsFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
                    all.insert(game, Json::Str(steam_apps.clone()));
                    tx.set("gamesToSteamAppsFolderPaths", Json::Obj(all));
                });
                self.put_steam_folder_paths(game, info, &steam_apps);
                true
            }
            Some(Install::Epic(install)) => {
                self.put_epic_folder_paths(game, &install);
                true
            }
            None => false,
        }
    }

    pub(crate) fn folders_of(&self, game: &str) -> JsonObject {
        self.read(|inner| inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_obj).cloned().unwrap_or_default())
    }

    /// The ids of the games installed here, in `GAMES` order: configured with a game folder that exists, or found in a
    /// Steam library or an Epic install. It only looks: nothing is stored or sent.
    pub(crate) async fn installed_games(&self) -> Result<Vec<String>, String> {
        let configured: Vec<(&str, JsonObject)> = games::GAMES.iter().map(|game| (game.id, self.folders_of(game.id))).collect();
        let program_data = self.epic_program_data();
        let search_steam = searches_steam(program_data.as_deref());
        tokio::task::spawn_blocking(move || {
            let steam = if search_steam { folders::discover_installed_steam_games() } else { Vec::new() };
            configured
                .into_iter()
                .filter(|(game, paths)| {
                    (epic::folders_are_configured(paths) && std::path::Path::new(&text(paths.get("gamePath"))).is_dir())
                        || steam.iter().any(|(found, _)| found == game)
                        || program_data.as_deref().is_some_and(|data| epic::find_game_install(data, game).is_some())
                })
                .map(|(game, _)| game.to_owned())
                .collect()
        })
        .await
        .map_err(|error| format!("Could not look for installed games: {error}"))
    }

    // ---- Switching -------------------------------------------------------------------------------------------

    /// Starts a switch request: numbers it, like `++switchRequests`.
    fn begin_switch_request(&self) -> u64 {
        self.txn(|tx| {
            tx.inner.switch_requests += 1;
            tx.inner.switch_requests
        })
    }

    /// `activateGameForScan`: makes `game` the current one with its saved load order rules.
    async fn activate_game(self: &Arc<Self>, game: &str, request: u64, clear_packs: bool) {
        let switched = self.txn(|tx| {
            tx.inner.last_activated = request;
            let switched = tx.set("currentGame", game.into());
            let config = game_config_of(tx, game);
            let rules = |key: &str| config.as_ref().and_then(|config| config.get(key)).cloned().unwrap_or(Json::Arr(vec![]));
            tx.set("loadOrderRules", rules("loadOrderRules"));
            tx.set("disabledModLoadOrderRules", rules("disabledModLoadOrderRules"));
            tx.set("loadOrderRuleDisabledPacks", rules("loadOrderRuleDisabledPacks"));
            switched
        });
        if switched {
            // The open game log and the log list watcher belong to the game that was left.
            self.stop_game_logs_detached();
        }
        if clear_packs {
            self.saves.forget_watched_game();
            self.analysis.forget_all();
        }
        #[cfg(test)]
        self.hooks.run(&self.sink, "gameActivating", json!({ "game": game, "clearPacks": clear_packs })).await;
    }

    async fn scan(self: &Arc<Self>, _game: &str, import_mods: Option<Vec<String>>) {
        self.scan_mods(import_mods).await;
    }

    fn last_activated(&self) -> u64 {
        self.read(|inner| inner.last_activated)
    }

    /// Asks the window for `game`'s folders, with the ones saved for it.
    fn request_folder_paths(&self, game: &str) {
        let payload = json!({ "game": game, "folderPaths": app_folder_paths_payload(&self.folders_of(game)) });
        self.send_to_main("requestGameFolderPaths", &payload);
    }

    fn send_app_folder_paths(&self, game: &str) {
        let payload = app_folder_paths_payload(&self.folders_of(game));
        self.send_to_main("setAppFolderPaths", &payload);
    }

    /// `setCurrentGame`: returns whether this request ended up as the active one.
    async fn set_current_game(self: &Arc<Self>, new_game: &str, request: u64) -> bool {
        let mut did_switch = false;
        let mut superseded = false;
        // Readers and handles of the game being left go first: coming back later should revalidate. The Rust half: the cache
        // generation moves and the cache ensures in flight are cancelled.
        self.feature.close_handles();
        self.compatibility.clear();
        self.global_search.cancel(false);
        self.global_search.cancel(true);
        #[cfg(test)]
        self.hooks.run(&self.sink, "closeHandles", json!({ "game": new_game })).await;
        // A switch to a game whose folder is not there (moved, unplugged or never looked up) looks for it first, and
        // stays on the current game when it is nowhere.
        if new_game != self.current_game() && !self.has_game_folder(new_game).await && !self.find_folder_paths_again(new_game).await {
            if self.last_activated() <= request {
                self.request_folder_paths(new_game);
            }
            return false;
        }
        // The sessions read the game's packs, so they only go when the game or its data folder changed.
        let key = session_key(new_game, &text(self.folders_of(new_game).get("dataFolder")));
        let changed = self.read(|inner| {
            if inner.session_key_known {
                key != inner.last_session_key
            } else {
                new_game != inner.fields.get("currentGame").and_then(Json::as_str).unwrap_or("wh3")
            }
        });
        if key.is_none() || changed {
            // The Rust half: the Visuals, hover preview and Unit Viewer helper sessions (the hook keeps the optimizer's).
            self.feature.reset_sessions();
            #[cfg(test)]
            self.hooks.run(&self.sink, "resetSessions", json!({ "game": new_game })).await;
        }
        // A superseded switch records nothing: the newer one decides against what it finds.
        self.txn(|tx| match &key {
            None => tx.inner.session_key_known = false,
            Some(key) => {
                if tx.inner.switch_requests == request && tx.inner.last_activated <= request {
                    tx.inner.last_session_key = Some(key.clone());
                    tx.inner.session_key_known = true;
                }
            }
        });
        let known = self.folders_of(new_game);
        if !epic::folders_are_configured(&known) {
            self.get_folder_paths(new_game).await;
            if epic::folders_are_configured(&self.folders_of(new_game)) {
                if self.last_activated() > request {
                    superseded = true;
                } else {
                    log::info!("Setting current game 1");
                    self.activate_game(new_game, request, true).await;
                    self.scan(new_game, None).await;
                }
            }
        }
        if superseded || self.last_activated() > request {
            // A later request already activated its game.
        } else if epic::folders_are_configured(&self.folders_of(new_game)) {
            log::info!("Setting current game 2");
            self.activate_game(new_game, request, false).await;
            self.scan(new_game, None).await;
            // The scan waited for the newest scan, which may belong to a later request.
            if self.last_activated() == request {
                log::info!("SENDING setAppFolderPaths");
                self.send_app_folder_paths(new_game);
                did_switch = true;
            }
        } else {
            self.request_folder_paths(new_game);
        }
        did_switch
    }

    fn publish_current_game(&self, game: &str) {
        let payload = self.txn(|tx| {
            let mut object = JsonObject::new();
            object.insert("game", game.into());
            if let Some(Json::Obj(config)) = game_config_of(tx, game) {
                for (key, value) in config.iter() {
                    object.insert(key.clone(), value.clone());
                }
            }
            Json::Obj(object)
        });
        self.send_to_main("setCurrentGame", &payload);
    }

    /// `switchToGame`: switches and, if this request is still the last to activate, tells the window.
    pub(crate) async fn switch_to_game(self: &Arc<Self>, game: &str) {
        let request = self.begin_switch_request();
        let did_switch = self.set_current_game(game, request).await;
        // Until the requested game's folders are configured, main and renderer both remain on the old game.
        if did_switch && self.last_activated() == request {
            self.publish_current_game(game);
        }
    }

    async fn refresh_mods_if_folders_valid(self: &Arc<Self>, requested: Option<&str>) {
        let game = requested.map(str::to_owned).unwrap_or_else(|| self.current_game());
        self.switch_to_game(&game).await;
    }

    // ---- Reading the config ------------------------------------------------------------------------------------

    /// The game of `--game`, the first time only: a reload keeps the game the user has switched to since.
    fn take_launch_game(&self) -> Option<String> {
        if self.txn(|tx| std::mem::replace(&mut tx.inner.launch_game_taken, true)) {
            return None;
        }
        shortcuts::requested_game(&self.facts()?.start_args)
    }

    /// `readConfig`'s state half: applies a read config and returns the flat shape for the renderer, with the
    /// `launch_game` whose folders are nowhere (the saved game stays then).
    async fn apply_read_config(self: &Arc<Self>, config: Json, path_is_user_data: bool, launch_game: Option<&str>) -> (Json, Option<String>) {
        let Json::Obj(mut config) = config else { return (Json::Null, None) };
        // What is on disk now (before the fixes below), so an identical first payload is not written again.
        if !self.read(|inner| inner.has_read_config) {
            self.config_io.set_starting_json(Json::Obj(config.clone()).to_json_string(), path_is_user_data);
            let starting = Json::Obj(config.clone());
            self.txn(|tx| tx.inner.last_accepted_config = Some(starting));
        }
        let features_for_modders = truthy(config.get("isFeaturesForModdersEnabled"));
        let mut folder_paths = config.get("gameFolderPaths").and_then(Json::as_obj).cloned().unwrap_or_default();
        for game in games::GAMES {
            let mut paths = folder_paths.get(game.id).and_then(Json::as_obj).cloned().unwrap_or_default();
            // Older Shogun 2 configs used the game directory as a placeholder for Workshop content.
            if game.id == "shogun2" {
                let game_path = text(paths.get("gamePath"));
                if !game_path.is_empty() && text(paths.get("contentFolder")) == game_path {
                    let content = folders::node_join(&[&game_path, "..", "..", "workshop", "content", game.steam_id]);
                    paths.insert("contentFolder", content.into());
                }
            }
            if is_nullish_or_falsy(paths.get("customModFolders")) {
                paths.insert("customModFolders", Json::Arr(vec![]));
            }
            let order = folders::normalize_mod_source_order(&epic::mod_source_ids(&paths), &string_list(paths.get("modSourceOrder")), features_for_modders);
            paths.insert("modSourceOrder", strings_json(&order));
            folder_paths.insert(game.id, Json::Obj(paths));
        }
        // Replaces the saved game only now: change detection still compares with what is on disk.
        let mut missing_launch_game = None;
        if let Some(game) = launch_game.filter(|game| *game != text(config.get("currentGame"))) {
            // The folder lookup works on the state.
            self.txn(|tx| {
                tx.set_bool("isFeaturesForModdersEnabled", features_for_modders);
                tx.set("gamesToGameFolderPaths", Json::Obj(folder_paths.clone()));
            });
            if self.has_game_folder(game).await || self.find_folder_paths_again(game).await {
                folder_paths.insert(game, Json::Obj(self.folders_of(game)));
                config.insert("currentGame", game.into());
            } else {
                missing_launch_game = Some(game.to_owned());
            }
        }
        let current_game = text(config.get("currentGame"));
        if let Some(Json::Obj(paths)) = folder_paths.get_mut(&current_game) {
            if !is_blank(paths.get("contentFolder")) && !std::path::Path::new(&text(paths.get("contentFolder"))).exists() {
                paths.insert("contentFolder", "".into());
            }
            if !is_blank(paths.get("gamePath")) && !std::path::Path::new(&text(paths.get("gamePath"))).exists() {
                paths.insert("gamePath", "".into());
            }
        }
        config.insert("gameFolderPaths", Json::Obj(folder_paths.clone()));
        let games_config = config.get("games").and_then(Json::as_obj).cloned().unwrap_or_default();
        let cleanup = config.get("cleanUpWorkshopModStagingAfterGameExit").cloned().unwrap_or(Json::Null);
        let app_paths = folder_paths.get(&current_game).cloned().unwrap_or(Json::Null);
        let vanilla = self.vanilla_names();
        let recent = config::sanitize_recent_pack_paths(config.get("recentPackPaths").and_then(Json::as_arr).map(Vec::as_slice).unwrap_or(&[]), &vanilla);
        let renderer = config::renderer_config(&config);
        let game_for_state = current_game.clone();
        self.txn(|tx| {
            tx.set("gamesToGameFolderPaths", Json::Obj(folder_paths));
            tx.set("currentGame", game_for_state.as_str().into());
            tx.set("gameToConfig", Json::Obj(games_config));
            tx.set("recentPackPaths", strings_json(&recent));
            let keep = |tx: &Txn<'_>, key: &str, value: Option<&Json>| match value {
                Some(value) if !matches!(value, Json::Null) => value.clone(),
                _ => tx.get(key).cloned().unwrap_or(Json::Null),
            };
            tx.set_bool("isChangingGameProcessPriority", truthy(config.get("isChangingGameProcessPriority")));
            let app_control = match config.get("isAppControlEnabled") {
                Some(Json::Null) | None => Json::Bool(true),
                Some(value) => value.clone(),
            };
            tx.set("isAppControlEnabled", app_control);
            tx.set_bool("isFeaturesForModdersEnabled", features_for_modders);
            let prefix = match config.get("moddersPrefix") {
                Some(value) if value.is_truthy() => value.clone(),
                _ => Json::Str(String::new()),
            };
            tx.set("moddersPrefix", prefix);
            for key in [
                "isRigidModelV2CompressionEnabled",
                "compressModsOnUpload",
                "isShowingSkillNodeSetNames",
                "isShowingSkillsRankPanel",
                "isShowingSkillDbKeys",
                "hideRepeatedKeyPrefixes",
                "isGroupingSkillSetsByCulture",
                "isShowingHiddenSkills",
                "isShowingHiddenModifiersInsideSkills",
                "isCheckingSkillRequirements",
                "isViewerKeyColumnFirst",
                "isViewerKeyColumnPinned",
                "isViewerShowingNames",
                "viewerTableTextSize",
                "skillTreesDisplayMode",
                "technologyTreesDisplayMode",
            ] {
                let value = keep(tx, key, config.get(key));
                tx.set(key, value);
            }
            // Whatever the file holds, the window and the next save get a size in range.
            let text_size = viewer_table_text_size(tx.get("viewerTableTextSize"));
            tx.set("viewerTableTextSize", text_size.into());
            tx.set_bool("isUsingEnglishLocalizations", truthy(config.get("isUsingEnglishLocalizations")));
            if let Some(Json::Str(language)) = config.get("currentLanguage") {
                if !language.is_empty() {
                    tx.set("currentLanguage", language.as_str().into());
                }
            }
            tx.inner.has_read_config = true;
        });
        let game_path = text(app_paths.get("gamePath"));
        let check = (cleanup.is_truthy(), Some(game_path).filter(|path| !path.is_empty()));
        self.txn(|tx| tx.inner.staging_cleanup_check = Some(check));
        #[cfg(test)]
        self.hooks
            .run(
                &self.sink,
                "configRead",
                json!({ "currentGame": current_game, "cleanUpWorkshopModStagingAfterGameExit": cleanup.is_truthy(), "appFolderPaths": app_paths }),
            )
            .await;
        (renderer, missing_launch_game)
    }

    fn vanilla_names(&self) -> Vec<String> {
        let mut names = config::vanilla_pack_names();
        names.extend(self.read(|inner| inner.all_vanilla_pack_names.clone()));
        names
    }

    /// `readAppConfig`: the first thing the renderer asks after the handshake.
    pub(crate) async fn read_app_config(self: &Arc<Self>) {
        let mut does_config_exist = true;
        let launch_game = self.take_launch_game();
        let mut missing_launch_game = None;
        let state = self.clone();
        let result = tokio::task::spawn_blocking(move || config_store::read_app_config(&state)).await;
        let result = result.unwrap_or_else(|error| ReadResult::Unreadable { path: Default::default(), error: error.to_string() });
        let user_data = self.facts().map(|facts| std::path::PathBuf::from(facts.user_data_dir).join("config.json"));
        match result {
            ReadResult::Ok { config, path } => {
                let (renderer, missing) = self.apply_read_config(config, Some(&path) == user_data.as_ref(), launch_game.as_deref()).await;
                missing_launch_game = missing;
                self.send_to_main("fromAppConfig", &renderer);
            }
            other => {
                match &other {
                    ReadResult::Unreadable { path, error } => self.report_config_problem(&[
                        format!("Could not read the app config {}: {error}", path.display()),
                        "Starting with default settings. Saving the config is turned off for this session so the file is not overwritten. Fix the problem and restart WHMM.".into(),
                    ]),
                    ReadResult::Invalid { path, error, backup_path } => self.report_config_problem(&[
                        format!("The app config {} is not valid: {error}", path.display()),
                        format!("A copy was saved to {}. Starting with default settings.", backup_path.display()),
                    ]),
                    _ => {}
                }
                self.txn(|tx| tx.inner.has_read_config = true);
                self.send_to_main("failedReadingConfig", &Json::Null);
                does_config_exist = false;
            }
        }
        let mut games_to_check: Vec<String> = if does_config_exist { vec![self.current_game()] } else { games::GAMES.iter().map(|game| game.id.to_owned()).collect() };
        // A first run tries the game of `--game` before the others.
        if !does_config_exist {
            games_to_check.sort_by_key(|game| launch_game.as_deref() != Some(game.as_str()));
        }
        for game in games_to_check {
            log::info!("checking game: {game}");
            let paths = self.folders_of(&game);
            if !epic::folders_are_configured(&paths) {
                self.get_folder_paths(&game).await;
            }
            if epic::folders_are_configured(&self.folders_of(&game)) {
                self.txn(|tx| {
                    tx.set("currentGame", game.as_str().into());
                });
                #[cfg(test)]
                self.hooks.run(&self.sink, "gameActivating", json!({ "game": game, "schemaOnly": true })).await;
                break;
            }
        }
        let mut mods_to_import = None;
        if !does_config_exist {
            let current = self.current_game();
            let game_path = text(self.folders_of(&current).get("gamePath"));
            if !game_path.is_empty() {
                let file = std::path::Path::new(&game_path).join("used_mods.txt");
                let is_utf16 = current == "shogun2";
                if let Ok(Ok(bytes)) = tokio::task::spawn_blocking(move || std::fs::read(&file)).await {
                    let content = if is_utf16 {
                        let units: Vec<u16> = bytes.chunks(2).filter(|pair| pair.len() == 2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect();
                        String::from_utf16_lossy(&units)
                    } else {
                        String::from_utf8_lossy(&bytes).into_owned()
                    };
                    mods_to_import = Some(config::parse_used_mods(&content));
                }
            }
        }
        // `getAllMods` is not awaited: the folders and the language go out while the scan runs.
        let scan_game = self.current_game();
        let scanning = self.clone();
        tokio::spawn(async move { scanning.scan(&scan_game, mods_to_import).await });
        let current = self.current_game();
        #[cfg(test)]
        self.hooks.run(&self.sink, "gameActivating", json!({ "game": current, "optimizerOnly": true })).await;
        self.send_app_folder_paths(&current);
        if !does_config_exist {
            self.send_to_main("setCurrentGame", &json!({ "game": current }));
        }
        let language = self.read(|inner| inner.fields.get("currentLanguage").cloned().unwrap_or(Json::Null));
        self.send_to_main("setCurrentLanguage", &language);
        // After `fromAppConfig`, so the page can show the folder setup.
        if let Some(game) = missing_launch_game {
            self.request_folder_paths(&game);
        }
        #[cfg(test)]
        self.hooks.run(&self.sink, "afterConfigRead", json!({ "game": current })).await;
    }

    // ---- Saving the config -------------------------------------------------------------------------------------

    /// `applyConfigSavePayloadToAppData` .
    fn apply_save_payload(&self, payload_game: &str, config: &JsonObject) {
        let vanilla = self.vanilla_names();
        self.txn(|tx| {
            tx.set_bool("isCompatCheckingVanillaPacks", truthy(config.get("isCompatCheckingVanillaPacks")));
            tx.set_bool("isUsingEnglishLocalizations", truthy(config.get("isUsingEnglishLocalizations")));
            tx.set_bool("isChangingGameProcessPriority", truthy(config.get("isChangingGameProcessPriority")));
            let app_control = match config.get("isAppControlEnabled") {
                Some(Json::Null) | None => Json::Bool(true),
                Some(value) => value.clone(),
            };
            tx.set("isAppControlEnabled", app_control);
            for key in [
                "isRigidModelV2CompressionEnabled",
                "compressModsOnUpload",
                "isShowingSkillNodeSetNames",
                "isShowingSkillsRankPanel",
                "isShowingSkillDbKeys",
                "hideRepeatedKeyPrefixes",
                "isGroupingSkillSetsByCulture",
                "isViewerKeyColumnFirst",
                "isViewerKeyColumnPinned",
                "isViewerShowingNames",
                "viewerTableTextSize",
            ] {
                if let Some(value) = config.get(key).filter(|value| !matches!(value, Json::Null)) {
                    tx.set(key, value.clone());
                }
            }
            let mut recent: Vec<Json> = tx.get("recentPackPaths").and_then(Json::as_arr).cloned().unwrap_or_default();
            recent.extend(config.get("recentPackPaths").and_then(Json::as_arr).cloned().unwrap_or_default());
            tx.set("recentPackPaths", strings_json(&config::sanitize_recent_pack_paths(&recent, &vanilla)));
            for key in ["skillTreesDisplayMode", "technologyTreesDisplayMode"] {
                tx.set(key, config.get(key).cloned().unwrap_or(Json::Null));
            }
            // A debounced save from the previous renderer game must leave the active game's rules alone.
            if payload_game == tx.get_str("currentGame") {
                for key in ["loadOrderRules", "disabledModLoadOrderRules", "loadOrderRuleDisabledPacks"] {
                    tx.set(key, config.get(key).filter(|value| !matches!(value, Json::Null)).cloned().unwrap_or(Json::Arr(vec![])));
                }
            }
        });
    }

    /// `writeAppConfig`: merges the payload into the stored config and queues the write.
    fn write_app_config(self: &Arc<Self>, payload_game: &str, config: &JsonObject) {
        let (to_write, current_game) = {
            let guard = self.lock();
            if !guard.has_read_config {
                return;
            }
            let get_obj = |key: &str| guard.fields.get(key).and_then(Json::as_obj).cloned().unwrap_or_default();
            let current_game = text(guard.fields.get("currentGame"));
            let recent = string_list(guard.fields.get("recentPackPaths"));
            let built = config::build_app_config(
                payload_game,
                config,
                &BuildInputs {
                    current_game: &current_game,
                    game_to_config: &get_obj("gameToConfig"),
                    game_folder_paths: &get_obj("gamesToGameFolderPaths"),
                    recent_pack_paths: &recent,
                    all_vanilla_pack_names: &guard.all_vanilla_pack_names,
                },
            );
            (built, current_game)
        };
        let target_game = to_write.get("currentGame").and_then(Json::as_str).unwrap_or(&current_game).to_owned();
        let mods_of = |config: &Json| config.get("games").and_then(|games| games.get(&target_game)).and_then(|game| game.get("currentPreset")).and_then(|preset| preset.get("mods")).and_then(Json::as_arr).map(Vec::len);
        let previous_mods = self.read(|inner| inner.last_accepted_config.as_ref().and_then(mods_of));
        // Don't overwrite a config that had mods with one that has none: the mods likely haven't populated yet.
        if mods_of(&to_write).unwrap_or(0) == 0 && previous_mods.unwrap_or(0) > 0 {
            log::info!("skipping config write: current preset has no mods but previous config did");
            return;
        }
        // Game switches read from this cache instead of re-reading config.json. Update it only after the same safety
        // guards that protect the on-disk config have accepted the renderer payload.
        let accepted = to_write.clone();
        self.txn(|tx| {
            if payload_game == tx.get_str("currentGame") {
                if let Some(slot) = accepted.get("games").and_then(|games| games.get(payload_game)) {
                    let mut games = tx.get("gameToConfig").and_then(Json::as_obj).cloned().unwrap_or_default();
                    games.insert(payload_game, slot.clone());
                    tx.set("gameToConfig", Json::Obj(games));
                }
            }
            tx.inner.last_accepted_config = Some(accepted);
        });
        self.config_io.enqueue(self, to_write.to_json_string());
    }

    fn parse_payload(payload_json: &str) -> Result<(String, JsonObject, Option<(Vec<Json>, Vec<Json>)>), String> {
        let payload = Json::parse(payload_json).map_err(|e| format!("invalid config payload: {e}"))?;
        let game = payload.get("currentGame").and_then(Json::as_str).ok_or("the config payload has no currentGame")?.to_owned();
        let config = payload.get("config").and_then(Json::as_obj).cloned().ok_or("the config payload has no config")?;
        let mods = payload.get("mods").and_then(Json::as_obj).map(|mods| {
            let list = |key: &str| mods.get(key).and_then(Json::as_arr).cloned().unwrap_or_default();
            (list("allMods"), list("currentPresetMods"))
        });
        Ok((game, config, mods))
    }

    /// `applyModLists`: the lists the renderer sends are the ones main works with (`allMods`, and the enabled mods of the
    /// current preset with the always enabled ones).
    fn apply_mod_lists(&self, config: &JsonObject, mods: Option<(Vec<Json>, Vec<Json>)>) {
        let Some((all_mods, preset_mods)) = mods else { return };
        let always = config.get("alwaysEnabledModNames").and_then(Json::as_arr).cloned().unwrap_or_default();
        let can_disable = truthy(config.get("canDisableAlwaysEnabledMods"));
        let enabled = config::enabled_mods(&preset_mods, &always, can_disable);
        self.txn(|tx| {
            tx.set("allMods", Json::Arr(all_mods));
            tx.set("enabledMods", Json::Arr(enabled));
        });
    }

    /// `saveConfig` (and the config half of `requestGameChange`): applies the payload to the state and queues the file
    /// write. Synchronous (no await), so a change is applied before the next message.
    /// Returns every field that changed after `since`.
    pub(crate) fn save_config_sync(self: &Arc<Self>, payload_json: &str, since: u64) -> Result<AppStateDelta, String> {
        let (game, config, mods) = Self::parse_payload(payload_json)?;
        self.apply_mod_lists(&config, mods);
        self.apply_save_payload(&game, &config);
        self.write_app_config(&game, &config);
        Ok(self.changes_since(since))
    }

    pub(crate) async fn request_game_change(self: &Arc<Self>, game: &str, payload_json: &str) -> Result<(), String> {
        // Capture even a not-yet-debounced edit before leaving: the game slot is updated before its queued write.
        let (payload_game, config, mods) = Self::parse_payload(payload_json)?;
        self.apply_mod_lists(&config, mods);
        self.apply_save_payload(&payload_game, &config);
        self.write_app_config(&payload_game, &config);
        self.switch_to_game(game).await;
        Ok(())
    }

    // ---- Games asked for by a second launch ----------------------------------------------------------------------

    /// A second launch with `--game`: the main page switches, so unsaved edits are saved first. Until it is ready the
    /// latest request waits.
    pub(crate) fn request_game_from_launch(&self, args: &[String]) {
        let Some(game) = shortcuts::requested_game(args) else { return };
        self.txn(|tx| {
            if tx.inner.game_requests_ready {
                tx.send_main("requestShortcutGame", &game);
            } else {
                tx.inner.pending_game_request = Some(game);
            }
        });
    }

    /// Whether the main page has its config and listens; false again when it reloads.
    pub(crate) fn set_game_requests_ready(&self, ready: bool) {
        self.txn(|tx| {
            tx.inner.game_requests_ready = ready;
            if let Some(game) = ready.then(|| tx.inner.pending_game_request.take()).flatten() {
                tx.send_main("requestShortcutGame", &game);
            }
        });
    }

    // ---- Settings the renderer syncs ---------------------------------------------------------------------------

    pub(crate) fn request_language_change(&self, language: &str) {
        log::info!("requestLanguageChange: {language}");
        self.txn(|tx| {
            tx.set("currentLanguage", language.into());
            tx.send_window(WindowTarget::All, "setCurrentLanguage", &language);
        });
    }

    pub(crate) fn sync_features_for_modders(&self, enabled: bool) {
        log::info!("syncIsFeaturesForModdersEnabled: {enabled}");
        self.txn(|tx| {
            tx.set_bool("isFeaturesForModdersEnabled", enabled);
            if !enabled {
                tx.set_bool("isCompatCheckingVanillaPacks", false);
            }
            for target in [WindowTarget::Viewer, WindowTarget::Skills, WindowTarget::TechTrees] {
                tx.send_window(target, "setIsFeaturesForModdersEnabled", &enabled);
            }
        });
    }

    pub(crate) fn sync_modders_prefix(&self, prefix: &str) {
        self.txn(|tx| {
            tx.set("moddersPrefix", prefix.into());
            for target in [WindowTarget::Viewer, WindowTarget::Skills, WindowTarget::TechTrees] {
                tx.send_window(target, "setModdersPrefix", &prefix);
            }
        });
    }

    pub(crate) fn sync_tree_display_modes(&self, skills: &str, technology: &str) {
        self.txn(|tx| {
            tx.set("skillTreesDisplayMode", skills.into());
            tx.set("technologyTreesDisplayMode", technology.into());
        });
    }

    /// `setSkillsViewOptions`: the flags go to the skills window and back to the main window.
    pub(crate) fn set_skills_view_options(&self, options: &JsonObject) {
        self.txn(|tx| {
            for key in [
                "isShowingSkillNodeSetNames",
                "isShowingSkillsRankPanel",
                "isShowingSkillDbKeys",
                "hideRepeatedKeyPrefixes",
                "isGroupingSkillSetsByCulture",
                "isShowingHiddenSkills",
                "isShowingHiddenModifiersInsideSkills",
                "isCheckingSkillRequirements",
            ] {
                tx.set_bool(key, truthy(options.get(key)));
            }
            let payload = Json::Obj(options.clone());
            tx.send_main("setSkillsViewOptions", &payload);
            tx.send_window(WindowTarget::Skills, "setSkillsViewOptions", &payload);
        });
    }

    /// `setViewerTableOptions`: the DB viewer table options go to the viewer window and to the main window, which
    /// saves them. An option left out keeps its value.
    pub(crate) fn set_viewer_table_options(&self, options: &JsonObject) {
        self.txn(|tx| {
            for key in ["isViewerKeyColumnFirst", "isViewerKeyColumnPinned", "isViewerShowingNames"] {
                if let Some(value) = options.get(key) {
                    tx.set_bool(key, value.is_truthy());
                }
            }
            if let Some(size) = options.get("viewerTableTextSize") {
                tx.set("viewerTableTextSize", viewer_table_text_size(Some(size)).into());
            }
            let payload = viewer_table_options(tx);
            tx.send_main("setViewerTableOptions", &payload);
            tx.send_window(WindowTarget::Viewer, "setViewerTableOptions", &payload);
        });
    }

    /// `addRecentPackPath` + the viewer's history update. Returns whether the list changed.
    pub(crate) fn add_recent_pack_path(&self, pack_path: &str, known_vanilla_names: &[String]) -> bool {
        let mut vanilla = config::vanilla_pack_names();
        vanilla.extend(known_vanilla_names.iter().cloned());
        self.txn(|tx| {
            let mut list = vec![Json::from(pack_path)];
            list.extend(tx.get("recentPackPaths").and_then(Json::as_arr).cloned().unwrap_or_default());
            let next = strings_json(&config::sanitize_recent_pack_paths(&list, &vanilla));
            let changed = tx.set("recentPackPaths", next.clone());
            if changed {
                tx.send_main("setRecentPackPaths", &next);
                tx.send_window(WindowTarget::Viewer, "setRecentPackPaths", &next);
            }
            changed
        })
    }



    // ---- Folder selection ----------------------------------------------------------------------------------------

    /// The state half of `selectContentFolder`: the dialog's answer.
    pub(crate) async fn set_content_folder(self: &Arc<Self>, requested: Option<&str>, path: &str) {
        let game = requested.map(str::to_owned).unwrap_or_else(|| self.current_game());
        self.txn(|tx| {
            let mut paths = folder_paths_of(tx, &game);
            paths.insert("contentFolder", path.into());
            put_folder_paths(tx, &game, paths);
            if game == tx.get_str("currentGame") {
                tx.send_main("setContentFolder", &path);
            }
        });
        if requested.is_some() {
            self.request_folder_paths(&game);
        }
        self.refresh_mods_if_folders_valid(requested).await;
    }

    /// The state half of `selectWarhammer3Folder`: the dialog's answer.
    pub(crate) async fn set_game_folder(self: &Arc<Self>, requested: Option<&str>, path: &str) {
        let game = requested.map(str::to_owned).unwrap_or_else(|| self.current_game());
        let data = folders::node_join(&[path, "/data/"]);
        let is_epic = cfg!(windows) && {
            let folder = std::path::PathBuf::from(path);
            tokio::task::spawn_blocking(move || epic::is_epic_folder(&folder)).await.unwrap_or(false)
        };
        let calculated = games::game(&game)
            .filter(|_| !is_epic)
            .map(|info| folders::node_join(&[path, "..", "..", "workshop", "content", info.steam_id]));
        self.txn(|tx| {
            let mut paths = folder_paths_of(tx, &game);
            let was_epic = epic::is_epic(&paths);
            paths.insert("gamePath", path.into());
            paths.insert("dataFolder", data.into());
            if is_epic {
                paths.insert("contentFolder", "".into());
            }
            let store = if is_epic { epic::STORE_EPIC } else { epic::STORE_STEAM };
            set_store(&mut paths, store, tx.get_bool("isFeaturesForModdersEnabled"));
            put_folder_paths(tx, &game, paths);
            let is_current = game == tx.get_str("currentGame");
            if is_current {
                tx.send_main("setWarhammer3Folder", &path);
            }
            if let Some(calculated) = &calculated {
                if std::path::Path::new(calculated).exists() {
                    let mut paths = folder_paths_of(tx, &game);
                    paths.insert("contentFolder", calculated.as_str().into());
                    put_folder_paths(tx, &game, paths);
                    if is_current {
                        tx.send_main("setContentFolder", calculated);
                    }
                }
            }
            // The window shows one game's folders, so a change of store reaches it only for that game.
            if was_epic != is_epic && is_current {
                let paths = folder_paths_of(tx, &game);
                tx.send_main("setAppFolderPaths", &app_folder_paths_payload(&paths));
            }
        });
        if requested.is_some() {
            self.request_folder_paths(&game);
        }
        self.refresh_mods_if_folders_valid(requested).await;
    }

    // ---- Custom mod folders --------------------------------------------------------------------------------------

    /// `validateCustomModFolders`: the first problem, or None.
    pub(crate) fn validate_custom_mod_folders(&self, game: &str, custom_folders: &[Json]) -> Option<String> {
        let paths = self.folders_of(game);
        let existing: Vec<String> = custom_folder_ids(&paths);
        let mut seen: Vec<String> = Vec::new();
        let mut sources: Vec<String> = Vec::new();
        for key in ["dataFolder", "contentFolder"] {
            let path = text(paths.get(key));
            if !path.is_empty() {
                sources.push(path);
            }
        }
        sources.extend(epic::mods_folder(&paths));
        for folder in custom_folders {
            let id = text(folder.get("id"));
            let path = text(folder.get("path"));
            if id.is_empty() || path.is_empty() {
                return Some("Custom mod folders must have an ID and path.".into());
            }
            if seen.contains(&id) {
                return Some(format!("Duplicate custom folder ID: {id}"));
            }
            seen.push(id.clone());
            if !existing.contains(&id) {
                match std::fs::metadata(&path) {
                    Ok(meta) if meta.is_file() => return Some(format!("Not a directory: {path}")),
                    Ok(meta) if meta.is_dir() => {}
                    _ => return Some(format!("Folder does not exist: {path}")),
                }
            }
            if let Some(overlapping) = sources.iter().find(|source| source_paths_overlap(source, &path)) {
                return Some(format!("Folder overlaps another mod source: {overlapping}"));
            }
            sources.push(path);
        }
        None
    }

    /// `updateCustomModSources`.
    pub(crate) async fn update_custom_mod_sources(self: &Arc<Self>, data: &Json) -> Json {
        let game = text(data.get("game"));
        let custom_folders = data.get("customModFolders").and_then(Json::as_arr).cloned().unwrap_or_default();
        let source_order = string_list(data.get("modSourceOrder"));
        if games::game(&game).is_none() {
            return Json::Obj([("success".to_owned(), Json::Bool(false)), ("error".to_owned(), "Unknown game.".into())].into_iter().collect());
        }
        if let Some(error) = self.validate_custom_mod_folders(&game, &custom_folders) {
            return Json::Obj([("success".to_owned(), Json::Bool(false)), ("error".to_owned(), error.into())].into_iter().collect());
        }
        let new_list = Json::Arr(custom_folders);
        let (did_change, folder_paths, is_current) = self.txn(|tx| {
            let mut paths = folder_paths_of(tx, &game);
            let did_change = paths.get("customModFolders").cloned().unwrap_or(Json::Arr(vec![])).to_json_string() != new_list.to_json_string();
            paths.insert("customModFolders", new_list.clone());
            let order = folders::normalize_mod_source_order(&epic::mod_source_ids(&paths), &source_order, tx.get_bool("isFeaturesForModdersEnabled"));
            paths.insert("modSourceOrder", strings_json(&order));
            put_folder_paths(tx, &game, paths.clone());
            let is_current = game == tx.get_str("currentGame");
            if is_current {
                tx.send_main("setAppFolderPaths", &Json::Obj(paths.clone()));
            }
            (did_change, paths, is_current)
        });
        if is_current && did_change {
            self.scan(&game, None).await;
        }
        Json::Obj([("success".to_owned(), Json::Bool(true)), ("folderPaths".to_owned(), Json::Obj(folder_paths))].into_iter().collect())
    }

    /// The state half of `copyModsToNewCustomFolder` once the copy succeeded: adds the folder after Data.
    pub(crate) fn add_custom_mod_folder(&self, game: &str, id: &str, path: &str) -> Json {
        let mut folder = JsonObject::new();
        folder.insert("id", id.into());
        folder.insert("path", path.into());
        self.txn(|tx| {
            let mut paths = folder_paths_of(tx, game);
            let mut list = paths.get("customModFolders").and_then(Json::as_arr).cloned().unwrap_or_default();
            list.push(Json::Obj(folder));
            paths.insert("customModFolders", Json::Arr(list));
            let normalized = folders::normalize_mod_source_order(&epic::mod_source_ids(&paths), &string_list(paths.get("modSourceOrder")), tx.get_bool("isFeaturesForModdersEnabled"));
            paths.insert("modSourceOrder", strings_json(&folders::insert_custom_source_after_data(&normalized, id)));
            put_folder_paths(tx, game, paths.clone());
            tx.send_main("setAppFolderPaths", &Json::Obj(paths.clone()));
            Json::Obj(paths)
        })
    }

    /// `getCustomModFolderStatuses`: which of the paths are folders.
    pub(crate) fn custom_mod_folder_statuses(paths: &[String]) -> Json {
        Json::Obj(paths.iter().map(|path| (path.clone(), Json::Bool(std::fs::metadata(path).map(|meta| meta.is_dir()).unwrap_or(false)))).collect())
    }
}

fn truthy(value: Option<&Json>) -> bool {
    value.is_some_and(Json::is_truthy)
}

fn is_nullish_or_falsy(value: Option<&Json>) -> bool {
    !truthy(value)
}

fn comparable(path: &str) -> std::path::PathBuf {
    let normalized = folders::node_resolve(path);
    std::path::PathBuf::from(if cfg!(windows) { normalized.to_lowercase() } else { normalized })
}

/// `sourcePathsOverlap`: one folder is the other or inside it.
pub(crate) fn source_paths_overlap(first: &str, second: &str) -> bool {
    let (first, second) = (comparable(first), comparable(second));
    first.starts_with(&second) || second.starts_with(&first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlap_is_containment_either_way() {
        let base = std::env::temp_dir().join("whmm-overlap");
        let base = base.to_string_lossy().into_owned();
        let inner = folders::node_join(&[&base, "a", "b"]);
        assert!(source_paths_overlap(&base, &inner));
        assert!(source_paths_overlap(&inner, &base));
        assert!(source_paths_overlap(&base, &base));
        assert!(!source_paths_overlap(&folders::node_join(&[&base, "a"]), &folders::node_join(&[&base, "ab"])));
    }

    #[test]
    fn a_trailing_separator_does_not_change_the_session_key() {
        let base = std::env::temp_dir().join("whmm-key").to_string_lossy().into_owned();
        let with_slash = format!("{base}{}", std::path::MAIN_SEPARATOR);
        assert_eq!(session_key("wh3", &base), session_key("wh3", &with_slash));
        assert_eq!(session_key("wh3", &base), session_key("wh3", &format!("{base}{}.", std::path::MAIN_SEPARATOR)));
    }

    #[test]
    fn session_keys_are_per_game_and_data_folder() {
        assert_eq!(session_key("wh3", ""), None);
        let first = session_key("wh3", std::env::temp_dir().to_str().unwrap()).unwrap();
        assert!(first.starts_with("wh3\0"));
        assert_ne!(Some(first), session_key("wh2", std::env::temp_dir().to_str().unwrap()));
    }
}
