//! The mod scan (`runModScan`/`getAllMods` of `ipcMainListeners.ts`): lists the mods of the current game, publishes them
//! (`allMods`, `modsPopulated`, the pack headers and load order rules of the packs), and keeps the lifecycle rules of the
//! TypeScript `createScanRuns`:
//!
//! - every run gets a number; only the newest run, with the game it started with still current, may publish. The check and
//!   the publish happen under the state lock ([`AppState::txn`]), so a game switch cannot slip in between them;
//! - a caller of [`AppState::scan_mods`] returns only once the newest run has finished, including runs that started while it
//!   waited;
//! - a first-run import callback (`importModsFromUsedMods`) belongs to its game: it is queued per game, a run of another
//!   game drops it, and the run that publishes takes it, once.
//!
//! What is still TypeScript's (the vanilla pack reads, the saves watcher, the Workshop update check and the folder
//! watchers) runs in the `scanTail` hook after the publish, and checks `scanRunId` to see whether its run is current.
#[cfg(test)]
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use whmm_core::json::{Json, JsonObject};

use super::epic;
use super::games;
use super::mods::{self, BuiltMods, ScanSource};
use super::state::{AppState, Inner};
use crate::http_lookup::{self, NeverCancel};
use crate::mod_scan::ModScanKind;
use crate::pack_headers::{self, PackHeadersScanArgs};

/// The wait for the subscribed ids, from the start of the scan.
const SUBSCRIBED_IDS_WAIT: Duration = Duration::from_secs(5);

fn to_json<T: Serialize>(value: &T) -> Json {
    serde_json::to_string(value).ok().and_then(|text| Json::parse(&text).ok()).unwrap_or(Json::Null)
}

pub(super) fn text(value: Option<&Json>) -> String {
    value.and_then(Json::as_str).unwrap_or_default().to_owned()
}

pub(super) fn is_workshop(mod_: &JsonObject) -> bool {
    match mod_.get("sourceKind").and_then(Json::as_str) {
        Some(kind) if !kind.is_empty() => kind == "workshop",
        _ => !matches!(mod_.get("isInData"), Some(Json::Bool(true))),
    }
}

/// `parseInt` of a decimal time stamp; 0 where JavaScript gives NaN, which JSON cannot carry.
pub(super) fn js_parse_int(value: &str) -> f64 {
    let number = whmm_core::js::parse_int10(value);
    if number.is_nan() {
        0.0
    } else {
        number
    }
}

/// What a Steam worker told the hook: its first message, or why it ended without one.
pub(crate) struct WorkerAnswer {
    pub message: Option<Json>,
    pub exit: Option<String>,
}

fn worker_answer(raw: Option<String>) -> WorkerAnswer {
    let Some(parsed) = raw.and_then(|raw| Json::parse(&raw).ok()) else {
        return WorkerAnswer { message: None, exit: Some("no answer".to_owned()) };
    };
    match parsed.get("message") {
        Some(message) if !matches!(message, Json::Null) => WorkerAnswer { message: Some(message.clone()), exit: None },
        _ => WorkerAnswer { message: None, exit: Some(text(parsed.get("exit"))) },
    }
}

/// The scan source of a game's folder paths.
pub(super) fn scan_source_from(game: &str, folders: &JsonObject) -> ScanSource {
    let get = |key: &str| text(folders.get(key));
    ScanSource {
        game: game.to_owned(),
        game_path: get("gamePath"),
        data_folder: get("dataFolder"),
        content_folder: get("contentFolder"),
        custom_folders: epic::mod_folders(folders),
        epic: epic::is_epic(folders),
    }
}

impl Inner {
    /// True while no newer run started and the app is still on the run's game. Call under the state lock.
    pub(crate) fn scan_is_current(&self, run: u64, game: &str) -> bool {
        self.scan_generation == run && self.fields.get("currentGame").and_then(Json::as_str) == Some(game)
    }
}

impl AppState {
    /// Runs the configured Steam sidecar, or asks Electron to run its Steam worker.
    fn worker(self: &Arc<Self>, game: &str, args: Vec<String>, timeout: Duration) -> impl std::future::Future<Output = WorkerAnswer> + Send + 'static {
        let state = self.clone();
        let game = game.to_owned();
        async move {
            // Epic games make no Steam calls.
            if state.is_epic_game(&game) {
                return WorkerAnswer { message: None, exit: Some("not a Steam game".to_owned()) };
            }
            let steam_id = games::game(&game).map_or("", |info| info.steam_id).to_owned();
            let mut full = vec![steam_id];
            full.extend(args);
            if let Some(executable) = state.steam_sidecar.get() {
                let mut first = None;
                let command = crate::steam_worker::sidecar_command(executable, &full);
                let result = state.sidecars.run(
                    command,
                    executable,
                    |line| match line {
                        crate::steam_worker::SidecarLine::Message(message) if first.is_none() => first = Some(message),
                        _ => {}
                    },
                    tokio::time::sleep(timeout),
                )
                .await;
                return match result {
                    Ok(exit) => WorkerAnswer {
                        message: first.and_then(|raw| Json::parse(&raw).ok()),
                        exit: exit.code.map(|code| code.to_string()).or(exit.signal),
                    },
                    Err(error) if error.code == "CANCELLED" => WorkerAnswer {
                        message: None,
                        exit: Some("timeout".to_owned()),
                    },
                    Err(error) => WorkerAnswer {
                        message: None,
                        exit: Some(error.message),
                    },
                };
            }
            #[cfg(test)]
            if state.hooks.is_enabled() {
                return worker_answer(state.hooks.run_result(&state.sink, "steamWorker", json!({ "game": game, "args": full }), timeout).await);
            }
            worker_answer(None)
        }
    }

    /// The folders of `game` as a scan sees them; `None` while the content or game folder is unknown.
    pub(crate) fn scan_source(&self, game: &str) -> Option<ScanSource> {
        Some(scan_source_from(game, &self.folders_of(game)))
    }

    /// `getModsWith`'s start: discovers missing folders and fails like it does.
    async fn checked_source(self: &Arc<Self>, game: &str) -> Result<ScanSource, String> {
        let mut source = self.scan_source(game);
        if source.as_ref().is_none_or(|source| !source.is_configured()) {
            self.get_folder_paths(game).await;
            source = self.scan_source(game);
        }
        let source = source.ok_or("Content folder not found")?;
        if source.content_folder.is_empty() && !source.epic {
            return Err("Content folder not found".to_owned());
        }
        if source.game_path.is_empty() {
            return Err("Game folder not found".to_owned());
        }
        if source.data_folder.is_empty() {
            return Err("Data folder not found".to_owned());
        }
        Ok(source)
    }

    fn log_to_main(&self, message: String) {
        log::info!("{message}");
        self.send_to_main("handleLog", &message);
    }

    /// `getWorkshopSubscriptionTimes`: workshop id -> the time the user subscribed, in ms.
    async fn subscription_times(self: &Arc<Self>, game: &str) -> HashMap<String, f64> {
        if self.is_epic_game(game) {
            return HashMap::new();
        }
        let Some(info) = games::game(game) else { return HashMap::new() };
        let app_id = info.steam_id.to_owned();
        let result = tokio::task::spawn_blocking(move || {
            let root = steam_install_path(&app_id)?;
            Some(crate::steam_workshop::read_subscriptions(std::path::Path::new(&root), &app_id))
        })
        .await
        .ok()
        .flatten();
        let Some(result) = result else { return HashMap::new() };
        for diagnostic in &result.diagnostics {
            let code = diagnostic.code.as_deref().map(|code| format!("{code}: ")).unwrap_or_default();
            self.log_to_main(format!("Unable to read Steam Workshop subscriptions at {}: {code}{}", diagnostic.path, diagnostic.message));
        }
        result.subscriptions.into_iter().map(|item| (item.workshop_id, item.subscribed_seconds * 1000.0)).collect()
    }

    /// Makes the packs of legacy (Shogun 2) Workshop items, which are `<handle>_legacy.bin` files.
    async fn make_legacy_packs(self: &Arc<Self>, source: &ScanSource, records: &[crate::mod_scan::ModScanRecord]) {
        if !records.iter().any(|record| record.kind == ModScanKind::WorkshopFallback) {
            return;
        }
        let (source_copy, records_copy) = (source.clone(), records.to_vec());
        let folders = tokio::task::spawn_blocking(move || mods::legacy_folders(&source_copy, &records_copy)).await.unwrap_or_default();
        for folder in folders {
            self.materialize_legacy_pack(&folder.folder, &folder.workshop_id, &folder.bin).await;
        }
    }

    /// Makes the pack of one legacy Workshop folder from its `<handle>_legacy.bin`, named like the original pack.
    pub(crate) async fn materialize_legacy_pack(self: &Arc<Self>, folder: &str, workshop_id: &str, bin: &str) {
        let name = match http_lookup::legacy_pack_name(&NeverCancel, http_lookup::SteamLegacyPackNameArgs { workshop_id: workshop_id.to_owned() }).await {
            Ok(result) => result.pack_name,
            Err(_) => format!("{workshop_id}.pack"),
        };
        let args = crate::steam_workshop::LegacyWorkshopMaterializeArgs {
            content_folder_units: folder.encode_utf16().collect(),
            source_basename: bin.to_owned(),
            destination_basename: name.clone(),
        };
        let outcome = tokio::task::spawn_blocking(move || crate::steam_workshop::materialize_legacy(args)).await;
        match outcome {
            Ok(Ok(result)) => match result.outcome.as_str() {
                "linked" => self.log_to_main(format!("Linked legacy workshop file {bin} as {name}")),
                "copied" => self.log_to_main(format!("Copied legacy workshop file {bin} as {name}")),
                "already_exists" => {}
                _ => {
                    let code = result.error_code.map(|code| format!("{code}: ")).unwrap_or_default();
                    self.log_to_main(format!("ERROR: could not create {name} from {bin}: {code}{}", result.error_message.unwrap_or_else(|| "unknown error".to_owned())));
                }
            },
            _ => self.log_to_main(format!("ERROR: could not create {name} from {bin}")),
        }
    }

    /// Lists the mods of `source` (`getMods`): not published, only registered for the thumbnail protocol.
    pub(crate) async fn build_mods(self: &Arc<Self>, source: &ScanSource) -> Result<BuiltMods, String> {
        let times = self.subscription_times(&source.game).await;
        let for_listing = source.clone();
        let args = mods::scan_args(&for_listing);
        let listed = tokio::task::spawn_blocking(move || crate::mod_scan::scan_mods(&args)).await.map_err(|error| error.to_string())?.map_err(|error| error.message)?;
        self.make_legacy_packs(source, &listed.records).await;
        let source_copy = source.clone();
        let names = listed.vanilla_pack_names;
        let skipped = listed.skipped_names.clone();
        let mut built = tokio::task::spawn_blocking(move || mods::build_all(&source_copy, &times, Some(listed.records)))
            .await
            .map_err(|error| error.to_string())??;
        built.vanilla_pack_names = names;
        built.skipped_names = skipped;
        for line in std::mem::take(&mut built.log) {
            self.log_to_main(line);
        }
        let thumbnails = mods::thumbnail_paths(&built.mods);
        self.txn(|tx| tx.inner.mod_thumbnails.extend(thumbnails));
        Ok(built)
    }

    /// `getAllMods`: runs a scan of the current game and returns once the newest scan has finished.
    pub(crate) async fn scan_mods(self: &Arc<Self>, import_mods: Option<Vec<String>>) {
        let (run, game) = self.txn(|tx| {
            tx.inner.scan_generation += 1;
            let run = tx.inner.scan_generation;
            let game = tx.get_str("currentGame");
            // A callback belongs to its game; it is never run for another one.
            tx.inner.scan_pending.retain(|(pending_game, _)| *pending_game == game);
            if let Some(mods) = import_mods {
                tx.inner.scan_pending.push((game.clone(), mods));
            }
            tx.set("scanRunId", Json::Num(run as f64));
            (run, game)
        });
        self.run_scan(run, &game).await;
        self.txn(|tx| {
            tx.inner.scan_finished.insert(run);
            let keep_from = run.saturating_sub(64);
            tx.inner.scan_finished.retain(|finished| *finished >= keep_from);
        });
        self.scan_done.notify_waiters();
        // Runs that started meanwhile, including ones that start while waiting.
        loop {
            let notified = self.scan_done.notified();
            let (newest, finished) = self.read(|inner| (inner.scan_generation, inner.scan_finished.contains(&inner.scan_generation)));
            if finished || newest == run {
                return;
            }
            notified.await;
        }
    }

    async fn run_scan(self: &Arc<Self>, run: u64, game: &str) {
        let _collect = crate::backend::CollectAfter;
        let started = tokio::time::Instant::now();
        let is_current = |state: &AppState| state.read(|inner| inner.scan_is_current(run, game));
        let has_worker = self.has_steam_worker() && !self.is_epic_game(game);
        let subscribed = has_worker.then(|| tokio::spawn(self.worker(game, vec!["getSubscribedIds".to_owned()], SUBSCRIBED_IDS_WAIT)));
        let mut first_scan: Option<Json> = None;
        let outcome: Result<(), String> = async {
            let source = self.checked_source(game).await?;
            let built = self.build_mods(&source).await?;
            first_scan = Some(Json::Arr(built.mods.iter().cloned().map(Json::Obj).collect()));
            let mut subscribed_ids: Vec<String> = Vec::new();
            if let Some(handle) = subscribed {
                let answer = tokio::time::timeout(SUBSCRIBED_IDS_WAIT.saturating_sub(started.elapsed()) + Duration::from_millis(50), handle).await;
                if let Ok(Ok(answer)) = answer {
                    if let Some(Json::Arr(ids)) = answer.message {
                        subscribed_ids = ids.iter().map(|id| id.to_js_string()).collect();
                        log::info!("getSubscribedIds returned: {subscribed_ids:?}");
                    }
                }
            }
            if !is_current(self) {
                return Ok(());
            }
            log::info!("before subscription filter: {}", built.mods.len());
            let mut mods = built.mods;
            if !subscribed_ids.is_empty() {
                mods.retain(|mod_| !is_workshop(mod_) || subscribed_ids.iter().any(|id| *id == text(mod_.get("workshopId"))));
            }
            log::info!("after subscription filter: {}", mods.len());
            let names = built.vanilla_pack_names.iter().filter(|name| name.ends_with(".pack")).cloned().collect::<Vec<_>>();
            let mod_values: Vec<Json> = mods.iter().cloned().map(Json::Obj).collect();
            let published = self.txn(|tx| {
                if !tx.inner.scan_is_current(run, game) {
                    return false;
                }
                tx.set("subscribedModIds", Json::Arr(subscribed_ids.iter().map(|id| Json::from(id.as_str())).collect()));
                tx.set("allMods", Json::Arr(mod_values.clone()));
                tx.set("allVanillaPackNames", Json::Arr(names.iter().map(|name| Json::from(name.as_str())).collect()));
                tx.inner.all_vanilla_pack_names = names.clone();
                tx.send_main("modsPopulated", &Json::Arr(mod_values.clone()));
                let taken: Vec<_> = tx.inner.scan_pending.iter().filter(|(pending_game, _)| pending_game == game).cloned().collect();
                tx.inner.scan_pending.retain(|(pending_game, _)| pending_game != game);
                for (_, import) in taken {
                    log::info!("config doesn't exist, importing mods from used_mods.txt: {import:?}");
                    tx.send_main("importModsFromUsedMods", &import);
                }
                true
            });
            if !published {
                return Ok(());
            }
            self.dump_all_mods(&mod_values);
            self.report_skipped_names(&built.skipped_names);
            self.publish_pack_headers(run, game, &mods).await;
            self.spawn_update_check(game, &mods);
            Ok(())
        }
        .await;
        if let Err(error) = outcome {
            log::warn!("mod scan failed: {error}");
        }
        if !is_current(self) {
            return;
        }
        let game_owned = game.to_owned();
        let updates = self.clone();
        tokio::spawn(async move {
            updates.fetch_game_updates(&game_owned).await;
            updates.acceptance_read_mods().await;
        });
        // The saves of this game (once per game; the TypeScript tail used to start it).
        let saves = self.clone();
        let saves_game = game.to_owned();
        tokio::spawn(async move { saves.start_saves(&saves_game).await });
        #[cfg(test)]
        self.hooks.run(&self.sink, "scanTail", json!({ "game": game, "runId": run })).await;
        let first_scan = first_scan.and_then(|first| match first {
            Json::Arr(mods) => Some(mods.into_iter().filter_map(|mod_| if let Json::Obj(mod_) = mod_ { Some(mod_) } else { None }).collect::<Vec<_>>()),
            _ => None,
        });
        self.install_watchers(run, game, first_scan).await;
    }

    /// Reads the pack headers of the listed mods and publishes what the renderer needs of them, and the load order rules
    /// the packs carry.
    async fn publish_pack_headers(self: &Arc<Self>, run: u64, game: &str, mods: &[JsonObject]) {
        let Some(user_data) = self.facts().map(|facts| facts.user_data_dir) else { return };
        let args = PackHeadersScanArgs {
            game: game.to_owned(),
            user_data_path: user_data,
            paths: mods.iter().map(|mod_| text(mod_.get("path"))).filter(|path| !path.is_empty()).collect(),
        };
        let result = tokio::task::spawn_blocking(move || pack_headers::scan(args)).await;
        let (headers, rules) = match result {
            Ok(Ok(result)) => (result.headers, result.load_order_rules),
            Ok(Err(error)) => {
                log::error!("Native pack header scan failed: {}", error.message);
                (Vec::new(), Vec::new())
            }
            Err(error) => {
                log::error!("Native pack header scan failed: {error}");
                (Vec::new(), Vec::new())
            }
        };
        let headers: Vec<_> = headers.into_iter().filter(|header| header.is_movie || header.has_startpos || !header.dependency_packs.is_empty()).collect();
        let rules_by_path: HashMap<&str, &Vec<pack_headers::PackHeaderLoadOrderRule>> = rules.iter().map(|item| (item.path.as_str(), &item.rules)).collect();
        let mut by_name = JsonObject::new();
        for mod_ in mods {
            if let Some(rules) = rules_by_path.get(text(mod_.get("path")).as_str()).filter(|rules| !rules.is_empty()) {
                by_name.insert(text(mod_.get("name")), to_json(rules));
            }
        }
        self.txn(|tx| {
            if !tx.inner.scan_is_current(run, game) {
                return;
            }
            tx.send_main("setPackHeaderData", &headers);
            tx.set("modLoadOrderRules", Json::Obj(by_name.clone()));
            tx.send_main("setModLoadOrderRules", &Json::Obj(by_name));
        });
    }

    /// A warning toast naming the folders that hold entries with names that cannot be read (shown lossy).
    fn report_skipped_names(&self, skipped: &[String]) {
        if let Some(messages) = skipped_messages(skipped) {
            self.report_config_problem(&messages);
        }
    }

    /// Test and acceptance seam: writes the published list to the file named by `WHMM_DUMP_ALLMODS`.
    fn dump_all_mods(&self, mods: &[Json]) {
        if let Some(path) = std::env::var_os("WHMM_DUMP_ALLMODS").filter(|path| !path.is_empty()) {
            let _ = std::fs::write(path, Json::Arr(mods.to_vec()).to_json_string());
        }
    }

    // ---- Game updates ------------------------------------------------------------------------------------------

    /// `fetchGameUpdates`: the WH3 patch history (and the time of the newest one), or the time of the game's last update.
    pub(crate) async fn fetch_game_updates(self: &Arc<Self>, game: &str) {
        // Tests (the Rust ones and the TypeScript ones that boot the state through `app_test_boot`) never go online.
        if cfg!(test) || self.read(|inner| inner.offline) {
            return;
        }
        let epic = self.is_epic_game(game);
        if epic || game != "wh3" {
            self.set_last_update_from_manifest(game).await;
        }
        // The patch history is WH3's whichever store it is from; only the "last changed" time differs.
        if game != "wh3" {
            return;
        }
        let mut updates = match http_lookup::wh3_patch_history(&NeverCancel).await {
            Ok(updates) => updates,
            Err(error) => {
                log::info!("game updates: {}", error.message);
                return;
            }
        };
        updates.sort_by(|a, b| js_parse_int(&b.timestamp).total_cmp(&js_parse_int(&a.timestamp)));
        let newest = updates.first().map(|update| js_parse_int(&update.timestamp) * 1000.0);
        let value = to_json(&updates);
        self.txn(|tx| {
            tx.set("gameUpdates", value);
            if let Some(time) = newest.filter(|_| !epic && tx.get_str("currentGame") == game) {
                tx.send_main("setDataModLastChangedLocal", &time);
            }
        });
    }

    pub(crate) async fn set_last_update_from_manifest(self: &Arc<Self>, game: &str) {
        let Some(info) = games::game(game) else { return };
        // Epic has no app manifest: the game's own file list changes with every update.
        if self.is_epic_game(game) {
            let folders = self.folders_of(game);
            let data = text(folders.get("dataFolder"));
            if data.is_empty() {
                return;
            }
            let manifest = std::path::Path::new(&data).join("manifest.txt");
            let modified = tokio::task::spawn_blocking(move || std::fs::metadata(manifest).and_then(|metadata| metadata.modified()).ok())
                .await
                .ok()
                .flatten()
                .and_then(whmm_core::js::node_mtime_ms);
            if let Some(time) = modified {
                self.txn(|tx| {
                    if tx.get_str("currentGame") == game {
                        tx.send_main("setDataModLastChangedLocal", &time);
                    }
                });
            }
            return;
        }
        let mut folder = self.read(|inner| inner.fields.get("gamesToSteamAppsFolderPaths").and_then(|all| all.get(game)).and_then(Json::as_str).map(str::to_owned)).filter(|folder| !folder.is_empty());
        if folder.is_none() {
            folder = self.steam_apps_folder(game).await;
        }
        let Some(folder) = folder else { return };
        let path = std::path::Path::new(&folder).join(format!("appmanifest_{}.acf", info.steam_id));
        let value = tokio::task::spawn_blocking(move || {
            let contents = std::fs::read_to_string(path).ok()?;
            let parsed = Json::parse(&whmm_core::game_paths::parse_last_updated(&contents).ok()?).ok()?;
            match parsed.get("value")? {
                Json::Str(value) => Some(js_parse_int(value)),
                Json::Num(value) => Some(js_parse_int(&whmm_core::js::number_to_string(*value))),
                _ => None,
            }
        })
        .await
        .ok()
        .flatten();
        if let Some(seconds) = value.filter(|seconds| *seconds != 0.0 && !seconds.is_nan()) {
            self.txn(|tx| {
                if tx.get_str("currentGame") == game {
                    tx.send_main("setDataModLastChangedLocal", &(seconds * 1000.0));
                }
            });
        }
    }

    // ---- Edits of the list by the watcher handlers (until the watchers move to Rust) ------------------------------

    /// Adds `mod_` to `allMods`, or refreshes the disk stats of the listed one (the renderer owns the other fields).
    pub(crate) fn upsert_listed_mod(&self, mod_: JsonObject) {
        let key = pack_path_key(&text(mod_.get("path")));
        let thumbnail = text(mod_.get("imgPath"));
        self.txn(|tx| {
            let mut all = tx.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default();
            match all.iter_mut().find(|listed| pack_path_key(&text(listed.get("path"))) == key) {
                Some(Json::Obj(known)) => {
                    for field in ["lastChangedLocal", "size"] {
                        match mod_.get(field) {
                            Some(value) => known.insert(field, value.clone()),
                            None => known.remove(field),
                        };
                    }
                }
                _ => all.push(Json::Obj(mod_)),
            }
            tx.set("allMods", Json::Arr(all));
            if !thumbnail.is_empty() {
                tx.inner.mod_thumbnails.insert(thumbnail);
            }
        });
    }

    /// Takes the pack at `path` out of `allMods`.
    pub(crate) fn remove_listed_mod(&self, path: &str) {
        let key = pack_path_key(path);
        self.txn(|tx| {
            let all = tx.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default();
            let kept: Vec<Json> = all.into_iter().filter(|listed| pack_path_key(&text(listed.get("path"))) != key).collect();
            tx.set("allMods", Json::Arr(kept));
        });
    }

    /// `appData.enabledMods = mods.filter(isEnabled)` of the skills handlers.
    pub(crate) fn set_enabled_mods(&self, mods: Vec<Json>) {
        self.txn(|tx| {
            tx.set("enabledMods", Json::Arr(mods));
        });
    }

    /// `appData.modLoadOrderRules`, replaced by the watcher handler that re-reads a pack's saved rules.
    pub(crate) fn set_mod_load_order_rules(&self, rules: Json) {
        self.txn(|tx| {
            tx.set("modLoadOrderRules", rules);
        });
    }

    /// Whether `path` is an image a mod was built with: the only files the asset protocol serves for a thumbnail.
    pub(crate) fn is_mod_thumbnail(&self, path: &str) -> bool {
        self.read(|inner| inner.mod_thumbnails.contains(path))
    }

    /// Whether Steam can be asked: the sidecar, or (flow tests) a test answering in its place.
    fn has_steam_worker(&self) -> bool {
        #[cfg(test)]
        if self.hooks.is_enabled() {
            return true;
        }
        self.steam_sidecar.get().is_some()
    }

    // ---- Workshop metadata ---------------------------------------------------------------------------------------

    /// `getAllModData`: asks Steam about the Workshop mods, retrying the way `fetchModData` did, and sends `setModData`.
    pub(crate) fn fetch_mod_data(self: &Arc<Self>, ids: Vec<String>) {
        let ids: Vec<String> = ids.into_iter().filter(|id| !id.is_empty() && id.parse::<f64>().is_ok()).collect();
        let game = self.current_game();
        if ids.is_empty() || !self.has_steam_worker() || self.is_epic_game(&game) {
            return;
        }
        let state = self.clone();
        tokio::spawn(async move { state.fetch_mod_data_attempt(game, ids, 0).await });
    }

    async fn fetch_mod_data_attempt(self: &Arc<Self>, game: String, ids: Vec<String>, worker_retry: usize) {
        const RETRY_DELAYS_MS: [u64; 2] = [5_000, 30_000];
        let answer = self.worker(&game, vec!["getModsData".to_owned(), ids.join(",")], Duration::from_secs(120)).await;
        let Some(data) = answer.message else {
            let reason = format!("worker exited ({})", answer.exit.unwrap_or_default());
            let attempt = worker_retry + 1;
            match RETRY_DELAYS_MS.get(worker_retry) {
                None => self.log_to_main(format!("Workshop metadata unavailable for {} mod(s) after {attempt} attempt(s) ({reason}); keeping local metadata.", ids.len())),
                Some(delay) => {
                    self.log_to_main(format!(
                        "Workshop metadata unavailable for {} mod(s) ({reason}); retrying in {}s (attempt {}/{}).",
                        ids.len(),
                        delay / 1000,
                        attempt + 1,
                        RETRY_DELAYS_MS.len() + 1
                    ));
                    tokio::time::sleep(Duration::from_millis(*delay)).await;
                    Box::pin(self.fetch_mod_data_attempt(game, ids, worker_retry + 1)).await;
                }
            }
            return;
        };
        let items = data.get("mods").and_then(Json::as_arr).cloned().unwrap_or_default();
        let dependencies = data.get("dependencies").and_then(Json::as_obj).cloned().unwrap_or_default();
        let mut unsubscribed: Vec<String> = Vec::new();
        for list in dependencies.values().filter_map(Json::as_arr) {
            for id in list.iter().map(Json::to_js_string) {
                let known = items.iter().any(|item| text(item.get("publishedFileId")) == id);
                if !known && !unsubscribed.contains(&id) {
                    unsubscribed.push(id);
                }
            }
        }
        let mut dependency_items: Vec<Json> = Vec::new();
        if !unsubscribed.is_empty() {
            let answer = self.worker(&game, vec!["getItems".to_owned(), unsubscribed.join(",")], Duration::from_secs(120)).await;
            match answer.message {
                Some(Json::Arr(found)) => dependency_items = found,
                _ => self.log_to_main(format!("Workshop dependency child exited before returning data for ids {} ({})", unsubscribed.join(","), answer.exit.unwrap_or_default())),
            }
        }
        // The answer (or a retry's) may come after the game it was asked for was left.
        if self.current_game() != game {
            return;
        }
        for datum in workshop_mod_data(&items, &data, &dependency_items) {
            self.queue_mod_data(datum);
        }
    }

    fn queue_mod_data(self: &Arc<Self>, datum: Json) {
        let generation = {
            let mut queue = self.mod_data.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            queue.0.push(datum);
            queue.1 += 1;
            queue.1
        };
        let state = self.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let batch = {
                let mut queue = state.mod_data.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                if queue.1 != generation {
                    return;
                }
                std::mem::take(&mut queue.0)
            };
            state.send_to_main("setModData", &Json::Arr(batch));
        });
    }
}

/// `emitWorkshopData`: the `ModData` of every item Steam returned.
fn workshop_mod_data(items: &[Json], data: &Json, dependency_items: &[Json]) -> Vec<Json> {
    const WH3MM_WORKSHOP_ID: &str = "2845454582";
    let names: HashMap<String, String> = dependency_items.iter().chain(items).map(|item| (text(item.get("publishedFileId")), text(item.get("title")))).collect();
    let authors = data.get("authors").and_then(Json::as_obj).cloned().unwrap_or_default();
    let dependencies = data.get("dependencies").and_then(Json::as_obj).cloned().unwrap_or_default();
    let diagnostics = data.get("installInfoDiagnostics").and_then(Json::as_arr).cloned().unwrap_or_default();
    let number = |item: &Json, key: &str| item.get(key).and_then(|value| if let Json::Num(number) = value { Some(*number) } else { None }).unwrap_or(0.0);
    items
        .iter()
        .map(|item| {
            let id = text(item.get("publishedFileId"));
            let required: Vec<Json> = dependencies.get(&id).and_then(Json::as_arr).cloned().unwrap_or_default();
            let required_names: Vec<Json> = required
                .iter()
                .map(Json::to_js_string)
                .filter(|dependency| dependency != WH3MM_WORKSHOP_ID)
                .map(|dependency| {
                    let name = names.get(&dependency).cloned().unwrap_or_default();
                    Json::Arr(vec![Json::from(dependency), Json::from(name)])
                })
                .collect();
            let owner = item.get("owner").map(|owner| text(owner.get("steamId64"))).unwrap_or_default();
            let diagnostic = diagnostics.iter().find(|diagnostic| text(diagnostic.get("workshopId")) == id);
            let mut datum = JsonObject::new();
            datum.insert("workshopId", Json::from(id.as_str()));
            datum.insert("humanName", Json::from(text(item.get("title"))));
            datum.insert("author", Json::from(text(authors.get(&owner))));
            datum.insert("reqModIdToName", Json::Arr(required_names));
            datum.insert("reqModIds", Json::Arr(required));
            datum.insert("lastChanged", Json::Num(number(item, "timeUpdated") * 1000.0));
            datum.insert("subscriptionTime", Json::Num(number(item, "timeAddedToUserList") * 1000.0));
            datum.insert("isDeleted", false.into());
            datum.insert("tags", item.get("tags").cloned().unwrap_or(Json::Arr(vec![])));
            if let Some(timestamp) = diagnostic.and_then(|diagnostic| diagnostic.get("installedTimestamp")) {
                datum.insert("workshopInstallTimestamp", timestamp.clone());
            }
            if let Some(state) = diagnostic.and_then(|diagnostic| diagnostic.get("state")) {
                datum.insert("workshopState", state.clone());
            }
            Json::Obj(datum)
        })
        .collect()
}

/// The warning for entries left out of a scan: one line per containing folder.
pub(crate) fn skipped_messages(skipped: &[String]) -> Option<Vec<String>> {
    let mut folders: Vec<(String, usize)> = Vec::new();
    for path in skipped {
        let folder = std::path::Path::new(path).parent().map(|folder| folder.to_string_lossy().into_owned()).unwrap_or_default();
        match folders.iter_mut().find(|(known, _)| *known == folder) {
            Some((_, count)) => *count += 1,
            None => folders.push((folder, 1)),
        }
    }
    if folders.is_empty() {
        return None;
    }
    Some(folders.into_iter().map(|(folder, count)| if count == 1 {
        format!("1 entry in {folder} could not be listed because its name cannot be read, and was skipped.")
    } else {
        format!("{count} entries in {folder} could not be listed because their names cannot be read, and were skipped.")
    }).collect())
}

/// `packPathKey` for disk paths: resolved, lower case.
pub(crate) fn pack_path_key(path: &str) -> String {
    if path.starts_with("memory://") {
        return path.to_lowercase();
    }
    let resolved = std::path::absolute(path).unwrap_or_else(|_| std::path::PathBuf::from(path));
    resolved.to_string_lossy().to_lowercase()
}

/// A physical path key for aliases that reach the same file through a symlink, relative path or case variant.
/// Unlike `pack_path_key`, this follows existing symlinks before comparing watcher events with open viewer tabs.
pub(crate) fn physical_pack_path_key(path: &str) -> String {
    if path.starts_with("memory://") {
        return path.to_lowercase();
    }
    let path_buf = std::path::Path::new(path);
    let resolved = std::fs::canonicalize(path_buf)
        .or_else(|_| std::path::absolute(path_buf))
        .unwrap_or_else(|_| path_buf.to_path_buf());
    let value = resolved.to_string_lossy().into_owned();
    if cfg!(windows) {
        value.replace('/', "\\").to_lowercase()
    } else {
        value
    }
}

/// The Steam install a game's Workshop subscriptions are read from (registry on Windows, the library of the app elsewhere).
fn steam_install_path(app_id: &str) -> Option<String> {
    #[cfg(windows)]
    {
        let _ = app_id;
        let units = crate::game_paths::registry_install_path()?;
        Some(String::from_utf16_lossy(&units))
    }
    #[cfg(not(windows))]
    {
        let platform = if cfg!(target_os = "macos") { "darwin" } else { "linux" };
        let home = std::env::var_os("HOME").map(std::path::PathBuf::from)?;
        super::folders::find_steam_app_location(app_id, None, platform, &home)
            .map(|location| location.steam_install_path)
            .or_else(|| super::folders::find_steam_install_path(platform, &home).map(|path| path.to_string_lossy().into_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::skipped_messages;

    #[cfg(unix)]
    #[tokio::test]
    async fn native_steam_worker_delivers_metadata_without_desktop_hooks() {
        use super::super::state::test_support::{state, temp_dir};
        use std::{os::unix::fs::PermissionsExt, sync::Arc, time::Duration};

        let (state, events) = state();
        let state = Arc::new(state);
        state.txn(|tx| tx.inner.main_ready = true);
        let dir = temp_dir("steam-metadata");
        let executable = dir.join("whmm-steam");
        std::fs::write(
            &executable,
            concat!(
                "#!/bin/sh\n",
                "test \"$1:$2:$3\" = '1142710:getModsData:234' || exit 2\n",
                "printf '%s\\n' '{\"msg\":{\"mods\":[{\"publishedFileId\":\"234\",\"title\":\"Sample mod\"}]}}'\n",
                "printf '%s\\n' '{\"msg\":{}}'\n",
            ),
        )
        .unwrap();
        std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o755)).unwrap();
        state.steam_sidecar.set(executable).unwrap();
        state.fetch_mod_data(vec!["234".into()]);

        let result = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let batch = events.0.lock().unwrap().iter().find_map(|(target, channel, payload)| {
                    (target == "window:main" && channel == "setModData").then(|| payload.clone())
                });
                if let Some(batch) = batch {
                    break batch;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        std::fs::remove_dir_all(dir).unwrap();
        let batch: serde_json::Value = serde_json::from_str(&result.unwrap()).unwrap();
        assert_eq!(batch[0]["workshopId"], "234");
        assert_eq!(batch[0]["humanName"], "Sample mod");
    }

    #[test]
    fn skipped_entries_are_reported_per_containing_folder() {
        assert_eq!(skipped_messages(&[]), None);
        let messages = skipped_messages(&["/g/data/a\u{FFFD}.pack".to_owned(), "/g/data/b\u{FFFD}.pack".to_owned(), "/g/content/1\u{FFFD}".to_owned()]).unwrap();
        assert_eq!(messages.len(), 2);
        assert!(messages[0].starts_with("2 entries in ") && messages[0].contains("data") && messages[0].ends_with("were skipped."));
        assert!(messages[1].starts_with("1 entry in ") && messages[1].contains("content") && messages[1].ends_with("was skipped."));
    }
}

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn a_time_stamp_is_parsed_like_parse_int() {
        assert_eq!(js_parse_int("\u{feff}12"), 12.0);
        assert_eq!(js_parse_int(" -3x"), -3.0);
        assert_eq!(js_parse_int("\u{85}12"), 0.0);
    }
}
