//! Workshop subscription actions (T7), on the Steam sidecar
//! that the Tauri host configures at start-up (`AppApi::configure_steam_sidecar`).
//!
//! Subscribe, unsubscribe, force download and force resubscribe (with its queue, replayed when the pack shows up
//! again), the download wait loop, the outdated-mod repair with its cancel and resubscribe fallback, and the
//! `workshopUpdateCheck` of a finished scan. Request ids, folder names and paths come from main's own mod list, and
//! the folder removal uses the checked delete of `mod_files.rs`.
use std::collections::HashSet;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, oneshot};
use whmm_core::json::{Json, JsonObject};

use super::scan::{is_workshop, text};
use super::{epic, games, state::AppState};
use crate::backend::Backend;
use crate::error::CommandError;
use crate::mod_files::{self, DeleteRootsArgs, ModFilesResult, RemoveWorkshopFolderArgs};
use crate::steam_worker::{self, SidecarLine, SteamWorkerExit};

const DOWNLOAD_WAIT_INTERVAL: Duration = Duration::from_millis(3500);

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn is_numeric_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit())
}

/// One wait per game: its folder and the IDs still waited for.
struct DownloadWait {
    content_folder: String,
    ids: Arc<Mutex<Vec<String>>>,
    stop: Arc<Notify>,
}

#[derive(Default)]
struct RepairState {
    received_final: bool,
    did_fallback: bool,
    started_items: Vec<Value>,
}

/// The running force update of outdated Workshop mods.
pub(crate) struct Repair {
    ids: Vec<String>,
    game: String,
    state: Mutex<RepairState>,
    cancel: Notify,
}

#[derive(Default)]
pub(crate) struct WorkshopHost {
    backend: OnceLock<Backend>,
    waits: Mutex<std::collections::HashMap<String, DownloadWait>>,
    /// `modsToResubscribeTo`: `(workshopId, game)`.
    resubscribe: Mutex<Vec<(String, String)>>,
    repair: Mutex<Option<Arc<Repair>>>,
}

impl WorkshopHost {
    pub(crate) fn remember_backend(&self, backend: &Backend) {
        let _ = self.backend.get_or_init(|| backend.clone());
    }

    pub(super) fn backend(&self) -> Option<&Backend> {
        self.backend.get()
    }
}

fn request_failed_items(ids: &[String], error: Option<&str>) -> Vec<Value> {
    ids.iter()
        .map(|id| {
            let mut item = json!({
                "workshopId": id, "initialState": 0, "finalState": 0, "status": "request-failed", "requestAccepted": false,
            });
            if let Some(error) = error {
                item["error"] = json!(error);
            }
            item
        })
        .collect()
}

/// Whether these sidecar arguments (`<app id> <command> ...`) create or update a Workshop item.
fn publishes(args: &[String]) -> bool {
    matches!(args.get(1).map(String::as_str), Some("upload" | "update"))
}

impl AppState {
    pub(crate) fn steam_available(&self) -> bool {
        self.steam_sidecar.get().is_some()
    }

    /// Whether `game`'s folders are an Epic Games Store install, which makes no Steam calls.
    pub(crate) fn is_epic_game(&self, game: &str) -> bool {
        epic::is_epic(&self.folders_of(game))
    }

    pub(super) fn workshop_log(&self, message: String) {
        log::info!("{message}");
        self.send_to_main("handleLog", &message);
    }

    pub(super) fn workshop_toast(&self, kind: &str, messages: Vec<String>) {
        self.send_to_main("addToast", &json!({ "type": kind, "messages": messages, "startTime": super::log::now_ms() }));
    }

    pub(super) fn report_refused(&self, operation: &str, subject: &str, reason: &str) {
        let message = format!("{operation} refused for {subject}: {reason}");
        self.send_to_main("handleLog", &message);
        self.workshop_toast("warning", vec![message]);
    }

    /// Runs the sidecar for `game` and hands each message to `on_message`; `cancel` resolving kills it. Quitting ends one
    /// that hangs, but never one that publishes to the Workshop: a long upload looks the same as a hang.
    pub(super) async fn steam_stream(
        &self,
        game: &str,
        args: Vec<String>,
        mut on_message: impl FnMut(Value),
        cancel: impl Future<Output = ()>,
    ) -> Result<SteamWorkerExit, CommandError> {
        let Some(executable) = self.steam_sidecar.get() else {
            return Err(CommandError::internal("The Steam worker is not available"));
        };
        if self.is_epic_game(game) {
            return Err(CommandError::internal("Steam actions are not available for an Epic Games Store game"));
        }
        let mut full = vec![games::game(game).map_or("", |info| info.steam_id).to_owned()];
        full.extend(args);
        let command = steam_worker::sidecar_command(executable, &full);
        let on_line = |line| match line {
            SidecarLine::Message(raw) => match serde_json::from_str::<Value>(&raw) {
                Ok(message) => on_message(message),
                Err(error) => log::warn!("Steam worker sent unreadable data: {error}"),
            },
            SidecarLine::Invalid { error, .. } => log::warn!("Steam worker protocol error: {error}"),
        };
        if publishes(&full) {
            steam_worker::run_process(command, executable, on_line, cancel).await
        } else {
            self.sidecars.run(command, executable, on_line, cancel).await
        }
    }

    /// A request nobody waits for.
    pub(crate) fn spawn_steam(self: &Arc<Self>, game: &str, args: Vec<String>) {
        if self.is_epic_game(game) {
            return;
        }
        let state = self.clone();
        let game = game.to_owned();
        tokio::spawn(async move {
            if let Err(error) = state.steam_stream(&game, args, |_| {}, std::future::pending::<()>()).await {
                log::warn!("Steam worker failed: {}", error.message);
            }
        });
    }

    /// The first message of a request, or `None` when the worker ended without one.
    pub(super) fn steam_first_message(self: &Arc<Self>, game: &str, args: Vec<String>) -> oneshot::Receiver<Option<Value>> {
        let (sender, receiver) = oneshot::channel();
        let state = self.clone();
        let game = game.to_owned();
        tokio::spawn(async move {
            let mut sender = Some(sender);
            let result = state
                .steam_stream(
                    &game,
                    args,
                    |message| {
                        if let Some(sender) = sender.take() {
                            let _ = sender.send(Some(message));
                        }
                    },
                    std::future::pending::<()>(),
                )
                .await;
            if let Err(error) = result {
                log::warn!("Steam worker failed: {}", error.message);
            }
            if let Some(sender) = sender.take() {
                let _ = sender.send(None);
            }
        });
        receiver
    }

    fn content_folder_of(&self, game: &str) -> String {
        self.read(|inner| {
            text(inner.fields.get("gamesToGameFolderPaths").and_then(|all| all.get(game)).and_then(|folders| folders.get("contentFolder")))
        })
    }

    /// `findListedWorkshopMod`: the Workshop mod of `game` with this id, from main's own list.
    fn find_listed_workshop_mod(&self, game: &str, workshop_id: &str) -> Option<JsonObject> {
        let content = self.content_folder_of(game);
        if workshop_id.is_empty() || content.is_empty() {
            return None;
        }
        self.read(|inner| {
            inner.fields.get("allMods").and_then(Json::as_arr)?.iter().find_map(|listed| {
                let Json::Obj(listed) = listed else { return None };
                let path = text(listed.get("path"));
                let deleted = matches!(listed.get("isDeleted"), Some(Json::Bool(true)));
                (is_workshop(listed)
                    && !deleted
                    && text(listed.get("workshopId")) == workshop_id
                    && !path.is_empty()
                    && mod_files::mod_is_in_content_folder(&content, &path))
                .then(|| listed.clone())
            })
        })
    }

    fn delete_roots(&self, game: &str) -> DeleteRootsArgs {
        self.delete_roots_of(&self.folders_of(game))
    }

    /// The configured folders of a game as the roots of the checked deletes.
    pub(super) fn delete_roots_of(&self, folders: &JsonObject) -> DeleteRootsArgs {
        let units = |value: String| (!value.is_empty()).then(|| value.encode_utf16().collect::<Vec<u16>>());
        let get = |key: &str| units(text(folders.get(key)));
        let custom: Vec<String> = epic::mod_folders(folders).into_iter().map(|(_, path)| path).collect();
        DeleteRootsArgs {
            game_path_units: get("gamePath"),
            data_folder_units: get("dataFolder"),
            content_folder_units: get("contentFolder"),
            custom_mod_folder_units: custom.into_iter().filter_map(units).collect(),
            protected_folder_units: self.facts().and_then(|facts| units(facts.user_data_dir)).into_iter().collect(),
        }
    }

    /// `deleteWorkshopFolderChecked`: removes `<content>\<numeric id>` of a resolved Workshop mod.
    async fn delete_workshop_folder_checked(self: &Arc<Self>, operation: &str, listed: &JsonObject, game: &str) {
        let name = text(listed.get("name"));
        let path = text(listed.get("path"));
        if self.current_game() != game {
            self.workshop_log(format!("{operation}: the game changed, {name} was left alone"));
            return;
        }
        let folder_name = mod_files::parent_folder_name(&path);
        if !is_numeric_id(&folder_name) {
            self.workshop_log(format!(
                "{operation}: the folder \"{folder_name}\" is not a numeric Workshop id, so only the Steam call was made and the folder was left alone"
            ));
            return;
        }
        let args = RemoveWorkshopFolderArgs { roots: self.delete_roots(game), mod_path_units: path.encode_utf16().collect() };
        match tokio::task::spawn_blocking(move || mod_files::remove_workshop_folder(&args)).await {
            Ok(Ok(ModFilesResult::Refused { reason })) => self.report_refused(operation, &name, &reason),
            Ok(Ok(ModFilesResult::Removed)) => {}
            Ok(Err(error)) => self.workshop_log(format!("{operation}: could not remove the folder of {name}: {error}")),
            Err(error) => log::warn!("{operation}: folder removal panicked: {error}"),
        }
    }

    // ---- download wait -------------------------------------------------------------------------------------------

    /// `waitForModDownloads`: asks Steam again every 3.5 s until each id's content folder has a pack.
    pub(crate) fn wait_for_mod_downloads(self: &Arc<Self>, game: &str, mut ids: Vec<String>) {
        let (Some(backend), Some(executable)) = (self.workshop.backend.get().cloned(), self.steam_sidecar.get().cloned()) else {
            return;
        };
        let content = self.content_folder_of(game);
        let Some(app_id) = games::game(game).map(|info| info.steam_id.to_owned()) else { return };
        if content.is_empty() || ids.is_empty() || self.is_epic_game(game) {
            return;
        }
        let mut waits = locked(&self.workshop.waits);
        if waits.get(game).is_some_and(|wait| wait.content_folder != content) {
            if let Some(old) = waits.remove(game) {
                old.stop.notify_one();
                let mut carried = locked(&old.ids).clone();
                carried.retain(|id| !ids.contains(id));
                carried.extend(ids);
                ids = carried;
            }
        }
        if !waits.contains_key(game) {
            let set = Arc::new(Mutex::new(Vec::new()));
            let stop = Arc::new(Notify::new());
            waits.insert(game.to_owned(), DownloadWait { content_folder: content.clone(), ids: set.clone(), stop: stop.clone() });
            let state = self.clone();
            let sidecars = self.sidecars.clone();
            let key = game.to_owned();
            tokio::spawn(async move {
                let finished_set = set.clone();
                let finished_stop = stop.clone();
                steam_worker::download_wait_loop(
                    set,
                    PathBuf::from(content),
                    app_id,
                    DOWNLOAD_WAIT_INTERVAL,
                    backend,
                    steam_worker::real_runner(executable, sidecars),
                    move |_ready, pending| {
                        if !pending.is_empty() {
                            return;
                        }
                        let mut waits = locked(&state.workshop.waits);
                        let ours = waits
                            .get(&key)
                            .is_some_and(|wait| Arc::ptr_eq(&wait.ids, &finished_set) && locked(&wait.ids).is_empty());
                        if ours {
                            waits.remove(&key);
                            finished_stop.notify_one();
                        }
                    },
                    stop.notified(),
                )
                .await;
            });
        }
        if let Some(wait) = waits.get(game) {
            steam_worker::add_ids(&mut locked(&wait.ids), &ids);
        }
    }

    /// Stops every wait and its running download worker.
    pub(crate) fn stop_download_waits(&self) {
        for (_, wait) in locked(&self.workshop.waits).drain() {
            wait.stop.notify_one();
        }
    }

    // ---- subscribe, download, unsubscribe ------------------------------------------------------------------------

    /// `subscribeToMods`: subscribes, starts the downloads one by one, waits for the packs and tells the renderer.
    pub(crate) async fn subscribe_to_mods(self: &Arc<Self>, ids: Vec<String>) {
        let ids: Vec<String> = ids.into_iter().filter(|id| is_numeric_id(id)).collect();
        if ids.is_empty() {
            return;
        }
        let game = self.current_game();
        if self.is_epic_game(&game) {
            return;
        }
        self.spawn_steam(&game, vec!["sub".to_owned(), ids.join(";")]);
        tokio::time::sleep(Duration::from_millis(1000)).await;
        self.wait_for_mod_downloads(&game, ids.clone());
        for id in &ids {
            self.spawn_steam(&game, vec!["download".to_owned(), id.clone()]);
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        tokio::time::sleep(Duration::from_millis(1000)).await;
        // Nothing of a Steam game is told to an Epic game the user has switched to meanwhile.
        if !self.is_epic_game(&self.current_game()) {
            self.send_to_main("subscribedToMods", &ids);
        }
    }

    /// `forceModDownload` (one id, no wait) and `forceDownloadMods` (waits for the packs).
    pub(crate) fn download_mods(self: &Arc<Self>, ids: Vec<String>, wait: bool) {
        let ids: Vec<String> = ids.into_iter().filter(|id| is_numeric_id(id)).collect();
        if ids.is_empty() {
            return;
        }
        let game = self.current_game();
        if wait {
            self.wait_for_mod_downloads(&game, ids.clone());
        }
        self.spawn_steam(&game, vec!["download".to_owned(), ids.join(";")]);
    }

    /// `unsubscribeToMod`: unsubscribes (twice, Steam downloads the mod again otherwise) and removes its content folder.
    pub(crate) fn unsubscribe_to_mod(self: &Arc<Self>, workshop_id: String, name: String) {
        let game = self.current_game();
        let Some(listed) = self.find_listed_workshop_mod(&game, &workshop_id) else {
            self.report_refused("Unsubscribe", &name, "the mod is not in the current game's Workshop list");
            return;
        };
        let state = self.clone();
        tokio::spawn(async move {
            let answer = state.steam_first_message(&game, vec!["unsubscribe".to_owned(), workshop_id.clone()]).await;
            if !matches!(answer, Ok(Some(_))) {
                state.workshop_log(format!("Unsubscribe: Steam gave no answer for {workshop_id}"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(1000)).await;
            state.spawn_steam(&game, vec!["unsubscribe".to_owned(), workshop_id.clone()]);
            state.delete_workshop_folder_checked("Unsubscribe", &listed, &game).await;
        });
    }

    // ---- force resubscribe ---------------------------------------------------------------------------------------

    fn resubscribe_to_mods(self: Arc<Self>, ids: Vec<String>) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            self.subscribe_to_mods(ids.clone()).await;
            tokio::time::sleep(Duration::from_millis(3000)).await;
            let game = self.current_game();
            let answer = self.steam_first_message(&game, vec!["getSubscribedIds".to_owned()]).await;
            let Ok(Some(Value::Array(subscribed))) = answer else { return };
            let subscribed: HashSet<String> = subscribed
                .iter()
                .map(|id| id.as_str().map_or_else(|| id.to_string(), str::to_owned))
                .collect();
            let failed: Vec<String> = ids.into_iter().filter(|id| !subscribed.contains(id)).collect();
            if !failed.is_empty() {
                self.resubscribe_to_mods(failed).await;
            }
        })
    }

    /// `forceResubscribeMods`: queues the listed Workshop mods and resubscribes them one at a time.
    pub(crate) fn force_resubscribe_mods(self: &Arc<Self>, requested: Vec<String>) {
        let game = self.current_game();
        let mut mods: Vec<JsonObject> = Vec::new();
        for id in requested {
            match self.find_listed_workshop_mod(&game, &id) {
                Some(listed) if !mods.iter().any(|known| text(known.get("workshopId")) == text(listed.get("workshopId"))) => mods.push(listed),
                Some(_) => {}
                None => self.workshop_log(format!("Force resubscribe: {id} is not in the current game's list, skipped")),
            }
        }
        *locked(&self.workshop.resubscribe) =
            mods.iter().map(|listed| (text(listed.get("workshopId")), game.clone())).collect();
        let Some(listed) = mods.first().cloned() else { return };
        let human = text(listed.get("humanName"));
        self.workshop_toast(
            "info",
            vec![
                "loc:resubscribing".to_owned(),
                if human.is_empty() { text(listed.get("name")) } else { human },
                "loc:queue".to_owned(),
                (mods.len() - 1).to_string(),
            ],
        );
        let workshop_id = text(listed.get("workshopId"));
        let state = self.clone();
        tokio::spawn(async move {
            let answer = state.steam_first_message(&game, vec!["unsubscribe".to_owned(), workshop_id.clone()]).await;
            if !matches!(answer, Ok(Some(_))) {
                state.workshop_log(format!("Force resubscribe: Steam gave no answer for {workshop_id}"));
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
            state.delete_workshop_folder_checked("Force resubscribe", &listed, &game).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
            if state.current_game() != game {
                return;
            }
            state.resubscribe_to_mods(vec![workshop_id]).await;
        });
    }

    /// The `packAdded` step: a resubscribed pack is back, so the next one in the queue starts.
    pub(crate) fn workshop_pack_added(self: &Arc<Self>, game: &str, workshop_id: &str) {
        let rest = {
            let mut queue = locked(&self.workshop.resubscribe);
            if !queue.iter().any(|(id, queued)| queued == game && id == workshop_id) {
                return;
            }
            queue.retain(|(id, queued)| !(queued == game && id == workshop_id));
            queue.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>()
        };
        if !rest.is_empty() {
            self.force_resubscribe_mods(rest);
        }
    }

    // ---- outdated mod repair -------------------------------------------------------------------------------------

    fn clear_repair(&self, repair: &Arc<Repair>) {
        let mut active = locked(&self.workshop.repair);
        if active.as_ref().is_some_and(|current| Arc::ptr_eq(current, repair)) {
            *active = None;
        }
    }

    fn repair_fallback(self: &Arc<Self>, repair: &Arc<Repair>, items: Vec<Value>, reason: &str) {
        {
            let mut state = locked(&repair.state);
            if state.did_fallback {
                return;
            }
            state.did_fallback = true;
        }
        self.clear_repair(repair);
        let failed: HashSet<&str> = items.iter().filter_map(|item| item["workshopId"].as_str()).collect();
        let to_resubscribe: Vec<String> = repair.ids.iter().filter(|id| failed.contains(id.as_str())).cloned().collect();
        if to_resubscribe.is_empty() {
            return;
        }
        let items: Vec<Value> = items
            .into_iter()
            .map(|mut item| {
                let error = item["error"].as_str().filter(|error| !error.is_empty()).unwrap_or(reason).to_owned();
                item["status"] = json!("resubscribing");
                item["error"] = json!(error);
                item
            })
            .collect();
        self.send_to_main("workshopUpdateCheck", &json!({ "type": "finished", "checkedCount": repair.ids.len(), "items": items }));
        self.workshop_log(format!("[Workshop repair] force download failed for {} mod(s); resubscribing", to_resubscribe.len()));
        self.force_resubscribe_mods(to_resubscribe);
    }

    fn repair_message(self: &Arc<Self>, repair: &Arc<Repair>, message: Value) {
        if locked(&repair.state).did_fallback {
            return;
        }
        if !self.is_epic_game(&self.current_game()) {
            self.send_to_main("workshopUpdateCheck", &message);
        }
        let items = message["items"].as_array().cloned().unwrap_or_default();
        match message["type"].as_str() {
            Some("started") => {
                self.workshop_log(format!("[Workshop repair] forcing download for {} mod(s)", items.len()));
                locked(&repair.state).started_items = items;
                return;
            }
            Some("progress") => return,
            _ => {}
        }
        locked(&repair.state).received_final = true;
        self.clear_repair(repair);
        let failed: Vec<Value> = items.iter().filter(|item| item["status"] != "updated").cloned().collect();
        if failed.is_empty() {
            self.workshop_log(format!("[Workshop repair] force download updated {} mod(s)", items.len()));
        } else {
            self.repair_fallback(repair, failed, "Force download did not install the Workshop version.");
        }
    }

    fn repair_items(repair: &Repair, error: Option<&str>) -> Vec<Value> {
        let started = locked(&repair.state).started_items.clone();
        if started.is_empty() { request_failed_items(&repair.ids, error) } else { started }
    }

    /// `repairOutdatedWorkshopMods`: forces Steam to download the newer version, resubscribing what it cannot install.
    pub(crate) fn repair_outdated_mods(self: &Arc<Self>, requests: Vec<(String, f64)>) {
        let game = self.current_game();
        let known: HashSet<String> = self.read(|inner| {
            inner
                .fields
                .get("allMods")
                .and_then(Json::as_arr)
                .map(|mods| {
                    mods.iter()
                        .filter_map(|listed| if let Json::Obj(listed) = listed { Some(listed) } else { None })
                        .filter(|listed| is_workshop(listed))
                        .map(|listed| text(listed.get("workshopId")))
                        .collect()
                })
                .unwrap_or_default()
        });
        let valid: Vec<(String, f64)> = requests
            .into_iter()
            .filter(|(id, timestamp)| is_numeric_id(id) && timestamp.is_finite() && *timestamp > 0.0 && known.contains(id))
            .collect();
        if valid.is_empty() {
            return;
        }
        let ids: Vec<String> = valid.iter().map(|(id, _)| id.clone()).collect();
        let expected = valid.iter().map(|(id, timestamp)| format!("{id}:{}", (timestamp / 1000.0).floor() as i64)).collect::<Vec<_>>().join(";");
        let repair = Arc::new(Repair { ids: ids.clone(), game, state: Mutex::default(), cancel: Notify::new() });
        *locked(&self.workshop.repair) = Some(repair.clone());
        let state = self.clone();
        tokio::spawn(async move {
            let args = vec!["checkState".to_owned(), ids.join(";"), expected, "force".to_owned()];
            let result = state
                .steam_stream(&repair.game, args, |message| state.repair_message(&repair, message), repair.cancel.notified())
                .await;
            let (items, reason) = match result {
                Err(error) if error.code == "CANCELLED" => return,
                Err(error) => (Self::repair_items(&repair, Some(&error.message)), error.message),
                Ok(exit) => {
                    {
                        let flags = locked(&repair.state);
                        if flags.received_final || flags.did_fallback {
                            return;
                        }
                    }
                    let reason = format!(
                        "Workshop update worker exited without a result (code={}, signal={}).",
                        exit.code.map_or("null".to_owned(), |code| code.to_string()),
                        exit.signal.unwrap_or_else(|| "null".to_owned())
                    );
                    (Self::repair_items(&repair, None), reason)
                }
            };
            state.repair_fallback(&repair, items, &reason);
        });
    }

    /// The renderer asked to stop the running force update: tells the renderer and returns the mods to resubscribe.
    fn cancel_repair(&self, repair: &Arc<Repair>) -> Vec<String> {
        {
            let mut state = locked(&repair.state);
            if state.received_final || state.did_fallback {
                return repair.ids.clone();
            }
            state.received_final = true;
            state.did_fallback = true;
        }
        self.clear_repair(repair);
        let items: Vec<Value> = {
            let started = locked(&repair.state).started_items.clone();
            if started.is_empty() {
                repair
                    .ids
                    .iter()
                    .map(|id| json!({ "workshopId": id, "initialState": 0, "finalState": 0, "status": "requested", "requestAccepted": true }))
                    .collect()
            } else {
                started
            }
        };
        let items: Vec<Value> = items
            .into_iter()
            .map(|mut item| {
                item["status"] = json!("resubscribing");
                item["error"] = json!("Force update cancelled by the user.");
                item
            })
            .collect();
        self.send_to_main("workshopUpdateCheck", &json!({ "type": "finished", "checkedCount": repair.ids.len(), "items": items }));
        repair.cancel.notify_one();
        self.workshop_log(format!("[Workshop repair] force update cancelled; resubscribing {} mod(s)", repair.ids.len()));
        repair.ids.clone()
    }

    /// `cancelWorkshopRepairAndResubscribeMods`.
    pub(crate) fn cancel_repair_and_resubscribe(self: &Arc<Self>, requested: Vec<String>) {
        let active = locked(&self.workshop.repair).clone();
        let targets = match active {
            Some(repair) if repair.ids.iter().any(|id| requested.contains(id)) => self.cancel_repair(&repair),
            _ => requested,
        };
        self.force_resubscribe_mods(targets);
    }

    // ---- scan update check ---------------------------------------------------------------------------------------

    /// The check after a scan: Steam's state of every listed Workshop mod, forwarded as `workshopUpdateCheck`.
    pub(crate) fn spawn_update_check(self: &Arc<Self>, game: &str, mods: &[JsonObject]) {
        if !self.steam_available() || self.is_epic_game(game) {
            return;
        }
        let ids: Vec<String> = mods
            .iter()
            .filter(|listed| is_workshop(listed))
            .map(|listed| text(listed.get("workshopId")))
            .filter(|id| is_numeric_id(id))
            .collect();
        let state = self.clone();
        let game = game.to_owned();
        tokio::spawn(async move {
            let mut received_result = false;
            let result = state
                .steam_stream(
                    &game,
                    vec!["checkState".to_owned(), ids.join(";")],
                    |message| {
                        let same_game = state.current_game() == game;
                        if same_game {
                            state.send_to_main("workshopUpdateCheck", &message);
                        }
                        if matches!(message["type"].as_str(), Some("started" | "progress")) {
                            return;
                        }
                        received_result = true;
                        if !same_game {
                            return;
                        }
                        for item in message["items"].as_array().into_iter().flatten() {
                            log::info!(
                                "[Workshop update check] id={} status={} initialState={} finalState={} requestAccepted={}{}",
                                item["workshopId"].as_str().unwrap_or_default(),
                                item["status"].as_str().unwrap_or_default(),
                                item["initialState"],
                                item["finalState"],
                                item["requestAccepted"],
                                item["error"].as_str().map(|error| format!(" error={error}")).unwrap_or_default(),
                            );
                        }
                    },
                    std::future::pending::<()>(),
                )
                .await;
            match result {
                Ok(exit) if !received_result => state.workshop_log(format!(
                    "[Workshop update check] child exited without a final result (code={:?}, signal={:?})",
                    exit.code, exit.signal
                )),
                Err(error) => state.workshop_log(format!("[Workshop update check] child process error: {}", error.message)),
                Ok(_) => {}
            }
        });
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::app::state::test_support::{Recorder, state, temp_dir};
    use std::os::unix::fs::PermissionsExt;

    const WORKER: &str = r#"#!/bin/sh
echo "$@" >> "$(dirname "$0")/calls.log"
case "$2" in
  getSubscribedIds) printf '%s\n' '{"msg":["234"]}' ;;
  checkState)
    case "$3" in
      777*) printf '%s\n' '{"msg":{"type":"started","items":[{"workshopId":"777","initialState":0,"finalState":0,"status":"requested","requestAccepted":true}]}}'; sleep 30 ;;
      *)
        printf '%s\n' '{"msg":{"type":"started","items":[{"workshopId":"234","initialState":0,"finalState":0,"status":"requested","requestAccepted":true}]}}'
        if [ "$5" = "force" ]; then status=timed-out; else status=updated; fi
        printf '{"msg":{"type":"finished","checkedCount":1,"items":[{"workshopId":"234","initialState":0,"finalState":0,"status":"%s","requestAccepted":true}]}}\n' "$status" ;;
    esac ;;
  upload) printf '%s\n' '{"msg":{"type":"success","workshopId":"555","needsToAcceptAgreement":true}}' ;;
  update)
    if [ "$3" = 888 ]; then sleep 1; fi
    ls "$4" > "$(dirname "$0")/uploaded.log"
    printf '%s\n' '{"msg":{"type":"progress","progress":1,"total":4}}'
    printf '%s\n' '{"msg":{"type":"success","needsToAcceptAgreement":false}}' ;;
  *) printf '%s\n' '{"msg":{}}' ;;
esac
"#;

    struct Fixture {
        state: Arc<AppState>,
        events: Arc<Recorder>,
        dir: PathBuf,
    }

    impl Fixture {
        fn new(tag: &str) -> Self {
            let (state, events) = state();
            let state = Arc::new(state);
            let dir = temp_dir(tag);
            let executable = dir.join("whmm-steam");
            std::fs::write(&executable, WORKER).unwrap();
            std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
            state.steam_sidecar.set(executable).unwrap();
            // A content folder that does not exist, written as this system writes paths.
            let content = if cfg!(windows) { PathBuf::from(r"C:\Content") } else { dir.join("Content") };
            let listed = |id: &str| {
                let path = Json::from(content.join(id).join(format!("{id}.pack")).to_string_lossy().as_ref()).to_json_string();
                format!(r#"{{"workshopId":"{id}","name":"{id}.pack","humanName":"Mod {id}","path":{path},"sourceKind":"workshop"}}"#)
            };
            let folders = Json::from(content.to_string_lossy().as_ref()).to_json_string();
            state.txn(|tx| {
                tx.inner.main_ready = true;
                tx.set("gamesToGameFolderPaths", Json::parse(&format!(r#"{{"wh3":{{"contentFolder":{folders}}}}}"#)).unwrap());
                let mods = format!("[{},{}]", listed("234"), listed("777"));
                tx.set("allMods", Json::parse(&mods).unwrap());
            });
            Self { state, events, dir }
        }

        fn calls(&self) -> Vec<String> {
            std::fs::read_to_string(self.dir.join("calls.log"))
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        fn sent(&self, channel: &str) -> Vec<Value> {
            self.events
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|(target, name, _)| target == "window:main" && name == channel)
                .map(|(_, _, payload)| serde_json::from_str(payload).unwrap())
                .collect()
        }

        async fn until(&self, what: &str, check: impl Fn(&Self) -> bool) {
            // Only catches what never happens: staging an upload and listing a pack wait for `fsync`, which takes many
            // seconds while the whole suite writes to a slow disk.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
            while !check(self) {
                assert!(tokio::time::Instant::now() < deadline, "timed out waiting for {what}");
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[tokio::test]
    async fn subscribe_asks_steam_for_each_numeric_id_and_reports() {
        let f = Fixture::new("workshop-sub");
        f.state.subscribe_to_mods(vec!["234".into(), "x;1".into(), "345".into()]).await;
        f.until("the worker calls", |f| f.calls().len() == 3).await;
        let mut calls = f.calls();
        calls.sort();
        assert_eq!(calls, ["1142710 download 234", "1142710 download 345", "1142710 sub 234;345"]);
        assert_eq!(f.sent("subscribedToMods"), [json!(["234", "345"])]);
    }

    #[tokio::test]
    async fn unsubscribe_refuses_unknown_mods_and_calls_steam_twice_for_listed_ones() {
        let f = Fixture::new("workshop-unsub");
        f.state.unsubscribe_to_mod("999".into(), "Missing".into());
        let toasts = f.sent("addToast");
        assert_eq!(
            toasts[0]["messages"][0],
            "Unsubscribe refused for Missing: the mod is not in the current game's Workshop list"
        );
        assert!(f.calls().is_empty());
        f.state.unsubscribe_to_mod("234".into(), "234.pack".into());
        f.until("both unsubscribe calls", |f| f.calls().len() == 2).await;
        assert_eq!(f.calls(), ["1142710 unsubscribe 234", "1142710 unsubscribe 234"]);
    }

    #[tokio::test]
    async fn failed_repair_reports_and_resubscribes_only_known_mods() {
        let f = Fixture::new("workshop-repair");
        f.state.repair_outdated_mods(vec![("234".into(), 5000.0), ("999".into(), 5000.0), ("234".into(), f64::NAN)]);
        f.until("the resubscribe call", |f| f.calls().iter().any(|call| call == "1142710 unsubscribe 234")).await;
        let checks = f.sent("workshopUpdateCheck");
        let types: Vec<&str> = checks.iter().map(|check| check["type"].as_str().unwrap()).collect();
        assert_eq!(types, ["started", "finished", "finished"]);
        assert_eq!(checks[2]["items"][0]["status"], "resubscribing");
        assert_eq!(checks[2]["items"][0]["error"], "Force download did not install the Workshop version.");
        assert_eq!(f.calls()[0], "1142710 checkState 234 234:5 force");
        assert_eq!(f.sent("addToast")[0]["messages"][0], "loc:resubscribing");
    }

    #[tokio::test]
    async fn cancelling_a_repair_stops_the_worker_and_resubscribes() {
        let f = Fixture::new("workshop-cancel");
        f.state.repair_outdated_mods(vec![("777".into(), 5000.0)]);
        f.until("the started message", |f| !f.sent("workshopUpdateCheck").is_empty()).await;
        f.state.cancel_repair_and_resubscribe(vec!["777".into()]);
        f.until("the resubscribe call", |f| f.calls().iter().any(|call| call == "1142710 unsubscribe 777")).await;
        let checks = f.sent("workshopUpdateCheck");
        assert_eq!(checks[1]["type"], "finished");
        assert_eq!(checks[1]["items"][0]["status"], "resubscribing");
        assert_eq!(checks[1]["items"][0]["error"], "Force update cancelled by the user.");
        assert!(locked(&f.state.workshop.repair).is_none());
    }

    #[tokio::test]
    async fn the_scan_check_forwards_messages_of_the_current_game_only() {
        let f = Fixture::new("workshop-check");
        let listed = f.state.read(|inner| match inner.fields.get("allMods") {
            Some(Json::Arr(mods)) => mods.iter().filter_map(|m| if let Json::Obj(m) = m { Some(m.clone()) } else { None }).collect::<Vec<_>>(),
            _ => Vec::new(),
        });
        f.state.spawn_update_check("wh2", &listed[..1]);
        f.state.spawn_update_check("wh3", &listed[..1]);
        f.until("the forwarded messages", |f| f.sent("workshopUpdateCheck").len() == 2).await;
        assert_eq!(f.sent("workshopUpdateCheck")[1]["items"][0]["status"], "updated");
    }

    fn publish(path: &std::path::Path, image: &std::path::Path, workshop_id: Option<&str>) -> crate::app::WorkshopPublish {
        crate::app::WorkshopPublish {
            path: path.to_string_lossy().into_owned(),
            name: "my.pack".into(),
            img_path: image.to_string_lossy().into_owned(),
            tags: vec!["mod".into(), "units".into()],
            workshop_id: workshop_id.map(str::to_owned),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn quitting_ends_a_hung_check_but_not_a_workshop_update() {
        let f = Fixture::new("workshop-quit");
        let run = |command: &str, id: &str| {
            let args = vec![command.to_owned(), id.to_owned(), f.dir.to_string_lossy().into_owned()];
            f.state.steam_stream("wh3", args, |_| {}, std::future::pending::<()>())
        };
        let quit = async {
            tokio::time::sleep(Duration::from_millis(200)).await;
            f.state.sidecars.end(Duration::from_millis(100)).await;
        };
        let (check, update, ()) = tokio::join!(run("checkState", "777"), run("update", "888"), quit);
        assert_eq!(check.unwrap_err().code, "CANCELLED");
        assert_eq!(update.unwrap().code, Some(0));
        std::fs::remove_dir_all(&f.dir).unwrap();
    }

    #[tokio::test]
    async fn upload_creates_the_item_then_uploads_a_linked_folder_of_the_listed_pack() {
        let f = Fixture::new("workshop-upload");
        let data = f.dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let (pack, image) = (data.join("my.pack"), data.join("my.png"));
        std::fs::write(&pack, b"pack").unwrap();
        std::fs::write(&image, b"png").unwrap();
        f.state.txn(|tx| {
            tx.set("compressModsOnUpload", Json::Bool(false));
            tx.set("gamesToGameFolderPaths", Json::parse(&json!({"wh3":{"dataFolder": data}}).to_string()).unwrap());
            let listed = json!([{"name":"my.pack","path": pack, "imgPath": image, "isInData": true}]);
            tx.set("allMods", Json::parse(&listed.to_string()).unwrap());
        });

        f.state.publish_mod(publish(&data.join("other.pack"), &image, Some("1")));
        f.until("the refusal", |f| !f.sent("addToast").is_empty()).await;
        assert!(f.calls().is_empty());

        f.state.publish_mod(publish(&pack, &image, None));
        let folder = data.join("whmm_uploads_555");
        f.until("the upload and its cleanup", |f| {
            f.calls().len() == 2 && !folder.exists()
                && f.sent("addToast").iter().any(|toast| toast["messages"][0] == "loc:modUpdated")
        })
        .await;
        assert_eq!(f.calls()[0], "1142710 upload");
        assert_eq!(f.calls()[1], format!("1142710 update 555 {} {} mod;units my.pack", folder.display(), image.display()));
        assert_eq!(std::fs::read_to_string(f.dir.join("uploaded.log")).unwrap(), "my.pack\nmy.png\n");
        let toasts = f.sent("addToast");
        let first: Vec<&str> = toasts.iter().skip(1).map(|toast| toast["messages"][0].as_str().unwrap()).collect();
        assert_eq!(first, ["loc:modCreated", "loc:needsToAcceptSteamWorkshopAgreement", "loc:uploadingMod", "loc:modUpdated"]);
        assert!(pack.exists() && image.exists());
    }

    /// A listed data mod that had no image when it was scanned.
    fn listed_without_image(tag: &str) -> (Fixture, std::path::PathBuf, std::path::PathBuf) {
        let f = Fixture::new(tag);
        let data = f.dir.join("data");
        std::fs::create_dir_all(&data).unwrap();
        let pack = data.join("my.pack");
        std::fs::write(&pack, b"pack").unwrap();
        f.state.txn(|tx| {
            tx.set("compressModsOnUpload", Json::Bool(false));
            tx.set("gamesToGameFolderPaths", Json::parse(&json!({"wh3":{"dataFolder": data}}).to_string()).unwrap());
            let listed = json!([{"name":"my.pack","path": pack, "imgPath": "", "isInData": true}]);
            tx.set("allMods", Json::parse(&listed.to_string()).unwrap());
        });
        (f, data, pack)
    }

    #[tokio::test]
    async fn an_image_created_after_the_scan_is_used_by_upload_and_update() {
        for (tag, workshop_id, id) in [("workshop-new-image", None, "555"), ("workshop-update-image", Some("321"), "321")] {
            let (f, data, pack) = listed_without_image(tag);
            let image = data.join("my.png");
            std::fs::write(&image, b"png").unwrap();

            f.state.publish_mod(publish(&pack, std::path::Path::new(""), workshop_id));
            let folder = data.join(format!("whmm_uploads_{id}"));
            f.until("the upload and its cleanup", |f| {
                !folder.exists() && f.sent("addToast").iter().any(|toast| toast["messages"][0] == "loc:modUpdated")
            })
            .await;
            let title = if workshop_id.is_none() { " my.pack" } else { "" };
            let update = format!("1142710 update {id} {} {} mod;units{title}", folder.display(), image.display());
            assert_eq!(f.calls().last(), Some(&update));
        }
    }

    #[tokio::test]
    async fn a_mod_without_an_image_creates_no_workshop_item() {
        let (f, _, pack) = listed_without_image("workshop-no-image");
        f.state.publish_mod(publish(&pack, std::path::Path::new(""), None));
        f.until("the warning", |f| !f.sent("addToast").is_empty()).await;
        assert_eq!(f.sent("addToast")[0]["messages"][0], "loc:missingModThumbnail");
        assert!(f.calls().is_empty());
    }

    #[tokio::test]
    async fn a_resubscribed_pack_starts_the_next_queue_entry() {
        let f = Fixture::new("workshop-queue");
        *locked(&f.state.workshop.resubscribe) = vec![("234".into(), "wh3".into()), ("777".into(), "wh3".into())];
        f.state.workshop_pack_added("wh2", "234");
        assert_eq!(locked(&f.state.workshop.resubscribe).len(), 2);
        f.state.workshop_pack_added("wh3", "234");
        f.until("the next unsubscribe", |f| f.calls().iter().any(|call| call == "1142710 unsubscribe 777")).await;
        assert_eq!(*locked(&f.state.workshop.resubscribe), [("777".to_owned(), "wh3".to_owned())]);
    }
}

#[cfg(test)]
#[path = "workshop_delete_tests.rs"]
pub(super) mod delete_tests;
