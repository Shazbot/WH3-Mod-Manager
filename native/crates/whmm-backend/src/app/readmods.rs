//! `readMods` (renderer to main): which packs the renderer's enabled mods need read, and the three things the main window
//! learns from a pack's index: `setPacksDataRead`, `setOverwrittenDataPackedFiles` (live db tables and Lua scripts of the
//! vanilla packs a mod holds too) and `setOutdatedPackFiles` (files a WH3 patch since the mod's last change broke).
//! What the TypeScript main process computed in `appendPacksData` from full `Pack` objects is computed here from the pack
//! index. The TypeScript `readMods` handler only fills `appData.packsData` for its unported readers (until T4/T5).
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use regress::{Flags, Regex};
use serde::{Deserialize, Serialize};
use whmm_compat::paths::{pack_name_from_path, parse_live_db_table_path};
use whmm_core::json::{Json, JsonObject};
use whmm_core::pack::{PackGame, PackReader, DEFAULT_MAX_INDEX_BYTES};
use whmm_core::pack_write::compare_packed_file_names;

use super::games;
use super::scan::{js_parse_int, text};
use super::state::AppState;

/// What `readMods` needs of a renderer `Mod`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReadModArg {
    pub path: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub last_changed: Option<f64>,
    #[serde(default)]
    pub last_changed_local: Option<f64>,
}

#[derive(Default)]
struct AnalysisInner {
    /// The packs analysed (`appData.packsData` held them), by path.
    read: HashSet<String>,
    /// Analysis validity is per pack: invalidating one path must not suppress a different pack
    /// that happened to be analysed in the same blocking task.
    path_versions: HashMap<String, u64>,
    clear_version: u64,
    next_version: u64,
    overwritten: JsonObject,
    outdated: JsonObject,
}

struct VanillaNames {
    game_id: String,
    /// Path, size and time of every vanilla pack the names come from.
    stamps: Vec<(String, u64, Option<f64>)>,
    names: Arc<HashSet<String>>,
}

#[derive(Default)]
pub(crate) struct PackAnalysis {
    inner: Mutex<AnalysisInner>,
    vanilla: Mutex<Option<VanillaNames>>,
}

impl PackAnalysis {
    fn lock(&self) -> MutexGuard<'_, AnalysisInner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn is_current(inner: &AnalysisInner, path: &str, clear_version: u64, path_version: u64) -> bool {
        inner.clear_version == clear_version && inner.path_versions.get(path).copied().unwrap_or(0) == path_version
    }

    /// The pack's content changed or the pack went: the next `readMods` analyses it again.
    pub(crate) fn forget(&self, path: &str) {
        let mut inner = self.lock();
        inner.next_version = inner.next_version.wrapping_add(1);
        let version = inner.next_version;
        inner.path_versions.insert(path.to_owned(), version);
        inner.read.remove(path);
    }

    /// The packs of a game that was left (`appData.packsData = []`). The maps stay, as they did.
    pub(crate) fn forget_all(&self) {
        let mut inner = self.lock();
        inner.next_version = inner.next_version.wrapping_add(1);
        inner.clear_version = inner.next_version;
        inner.read.clear();
    }

    #[cfg(test)]
    pub(crate) fn maps(&self) -> (JsonObject, JsonObject) {
        let inner = self.lock();
        (inner.overwritten.clone(), inner.outdated.clone())
    }

    #[cfg(test)]
    pub(crate) fn test_snapshot(&self, path: &str) -> (u64, u64) {
        let inner = self.lock();
        (inner.clear_version, *inner.path_versions.get(path).unwrap_or(&0))
    }

    #[cfg(test)]
    pub(crate) fn test_is_current(&self, path: &str, clear_version: u64, path_version: u64) -> bool {
        Self::is_current(&self.lock(), path, clear_version, path_version)
    }
}

/// A file the vanilla packs can overwrite: a live db table or a Lua script.
fn is_candidate(name: &str) -> bool {
    parse_live_db_table_path(name).is_some() || name.ends_with(".lua")
}

/// The names of the pack's index (a pack that cannot be read has none and is skipped).
fn index_names(path: &str, game: PackGame) -> Option<Vec<String>> {
    match PackReader::open(path, game, DEFAULT_MAX_INDEX_BYTES) {
        Ok(reader) => Some(reader.index().entries.iter().map(|entry| entry.name.clone()).collect()),
        Err(error) => {
            log::error!("readMods: skipping unreadable pack {path}: {error}");
            None
        }
    }
}

fn stamp_of(path: &Path) -> Option<(String, u64, Option<f64>)> {
    let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
    let time = meta.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|elapsed| elapsed.as_secs_f64() * 1000.0);
    Some((path.to_string_lossy().into_owned(), meta.len(), time))
}

/// The candidate files of the game's vanilla packs that sit in `data_folder`.
fn read_vanilla_names(stamps: &[(String, u64, Option<f64>)], game: PackGame) -> HashSet<String> {
    let mut names = HashSet::new();
    for (path, _, _) in stamps {
        if let Some(pack_names) = index_names(path, game) {
            names.extend(pack_names.into_iter().filter(|name| is_candidate(name)));
        }
    }
    names
}

impl PackAnalysis {
    fn vanilla_names(&self, game_id: &str, game: PackGame, data_folder: &str) -> Arc<HashSet<String>> {
        let stamps: Vec<_> = if data_folder.is_empty() {
            Vec::new()
        } else {
            games::vanilla_packs(game_id).iter().filter_map(|name| stamp_of(&Path::new(data_folder).join(name))).collect()
        };
        let mut cached = self.vanilla.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(known) = cached.as_ref().filter(|known| known.game_id == game_id && known.stamps == stamps) {
            return known.names.clone();
        }
        let names = Arc::new(read_vanilla_names(&stamps, game));
        *cached = Some(VanillaNames { game_id: game_id.to_owned(), stamps, names: names.clone() });
        names
    }
}

/// The candidates of `names` the vanilla packs hold, in the order of `names`.
fn overwritten_files(names: &[String], vanilla: &HashSet<String>) -> Vec<String> {
    let mut matched: Vec<String> = names.iter().filter(|name| is_candidate(name) && vanilla.contains(name.as_str())).cloned().collect();
    // `readPack` sorts `packedFiles` before `appendPacksData`; preserve that observable order.
    matched.sort_by(|first, second| compare_packed_file_names(first, second));
    matched
}

/// `${version}: ${reason}` of every patch rule since the mod's last change that matches a file of the pack.
fn outdated_reasons(game: &str, mod_: &ReadModArg, names: &[String], updates: &[Json]) -> Vec<String> {
    let truthy = |value: Option<f64>| value.filter(|value| *value != 0.0 && !value.is_nan());
    let last_changed = truthy(mod_.last_changed).or(truthy(mod_.last_changed_local));
    let Some(last_changed) = last_changed.filter(|_| game == "wh3") else { return Vec::new() };
    let units: Vec<Vec<u16>> = names.iter().map(|name| name.encode_utf16().collect()).collect();
    let mut compiled: HashMap<String, Option<Regex>> = HashMap::new();
    let mut reasons: Vec<String> = Vec::new();
    for update in updates {
        // Match the TypeScript `difference > 0` check. In particular, malformed timestamps
        // produce NaN and are rejected (NaN <= 0 is false).
        let difference = js_parse_int(&text(update.get("timestamp"))) * 1000.0 - last_changed;
        if difference.is_nan() || difference <= 0.0 {
            continue;
        }
        let Some(files) = update.get("files").and_then(Json::as_arr) else { continue };
        let version = match update.get("version") {
            Some(Json::Str(version)) => version.clone(),
            _ => "undefined".to_owned(),
        };
        for rule in files {
            let pattern = text(rule.get("regex"));
            let regex = compiled.entry(pattern.clone()).or_insert_with(|| {
                Regex::from_unicode(pattern.encode_utf16().map(u32::from), Flags::default())
                    .map_err(|error| log::warn!("patch rule regex {pattern:?} is not valid: {error}"))
                    .ok()
            });
            let Some(regex) = regex else { continue };
            if units.iter().any(|name| regex.find_from_ucs2(name, 0).next().is_some()) {
                let reason = format!("{version}: {}", text(rule.get("reason")));
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
        }
    }
    reasons
}

struct Analysed {
    path: String,
    display_name: String,
    name: String,
    overwritten: Vec<String>,
    outdated: Vec<String>,
}

#[derive(Clone)]
struct ReadModsScope {
    game: String,
    activation: u64,
    data_folder: String,
}

fn strings_json(values: &[String]) -> Json {
    Json::Arr(values.iter().map(|value| Json::from(value.as_str())).collect())
}

impl AppState {
    fn readmods_scope(&self) -> ReadModsScope {
        self.read(|inner| {
            let game = inner.fields.get("currentGame").and_then(Json::as_str).unwrap_or("wh3").to_owned();
            let data_folder = inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|games| games.get(&game))
                .and_then(|paths| paths.get("dataFolder"))
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned();
            ReadModsScope { game, activation: inner.last_activated, data_folder }
        })
    }

    pub(super) fn dump_read_event<T: serde::Serialize>(&self, channel: &str, payload: &T) {
        if let Some(path) = std::env::var_os("WHMM_DUMP_READMODS").filter(|path| !path.is_empty()) {
            use std::io::Write;
            if let (Ok(json), Ok(mut file)) = (serde_json::to_string(payload), std::fs::OpenOptions::new().create(true).append(true).open(path)) {
                let _ = writeln!(file, "{channel}\t{json}");
            }
        }
    }

    /// One event for the main window, also appended to `WHMM_DUMP_READMODS` (`<channel>\t<json>` per line) when that names
    /// a file: the acceptance seam that compares the two shells.
    pub(crate) fn send_read_event<T: serde::Serialize>(&self, channel: &str, payload: &T) {
        self.dump_read_event(channel, payload);
        self.send_to_main(channel, payload);
    }

    /// `readMods`: returns the packs the TypeScript side still has to read into `appData.packsData`.
    pub(crate) async fn read_mods(self: &Arc<Self>, mods: Vec<ReadModArg>, skip_collision_check: bool, can_use_customizable_cache: bool) -> Vec<String> {
        let scope = self.readmods_scope();
        let mut to_read = mods;
        if can_use_customizable_cache {
            if let Some(current) = self.customizable_cache_current(to_read.iter().map(|mod_| mod_.path.clone()).collect()).await {
                let current: HashSet<String> = current.into_iter().filter(|item| item.current).map(|item| item.path).collect();
                to_read.retain(|mod_| !current.contains(&mod_.path));
                if to_read.is_empty() {
                    log::info!("Skipping readMods, all are current in the customizable mods cache!");
                    self.publish_customizable_for(&scope.game, scope.activation);
                    return Vec::new();
                }
            }
        }
        let paths: Vec<String> = to_read.iter().map(|mod_| mod_.path.clone()).collect();
        // Parsing the tables of a pack read it again: it is analysed anew.
        if !skip_collision_check {
            for path in &paths {
                self.analysis.forget(path);
            }
        }
        self.analyse_mods(to_read, !skip_collision_check, scope).await;
        paths
    }

    /// Analyses the packs not analysed yet and sends what is new.
    async fn analyse_mods(self: &Arc<Self>, mods: Vec<ReadModArg>, emit_progress: bool, scope: ReadModsScope) {
        let Some(pack_game) = PackGame::from_id(&scope.game) else { return };
        let (pending, validity): (Vec<ReadModArg>, HashMap<String, (u64, u64)>) = {
            let inner = self.analysis.lock();
            let mut seen = HashSet::new();
            let pending: Vec<_> = mods.into_iter().filter(|mod_| !inner.read.contains(&mod_.path) && seen.insert(mod_.path.clone())).collect();
            let validity = pending.iter().map(|mod_| (mod_.path.clone(), (inner.clear_version, *inner.path_versions.get(&mod_.path).unwrap_or(&0)))).collect();
            (pending, validity)
        };
        if pending.is_empty() {
            return;
        }
        let updates: Vec<Json> = self.read(|inner| inner.fields.get("gameUpdates").and_then(Json::as_arr).cloned().unwrap_or_default());
        let state = self.clone();
        let work_game = scope.game.clone();
        let work_data_folder = scope.data_folder.clone();
        let analysed = tokio::task::spawn_blocking(move || {
            let mut vanilla: Option<Arc<HashSet<String>>> = None;
            let mut analysed = Vec::new();
            for mod_ in pending {
                let display_name = if mod_.name.is_empty() { pack_name_from_path(&mod_.path) } else { mod_.name.clone() };
                let Some(names) = index_names(&mod_.path, pack_game) else {
                    continue;
                };
                let overwritten = if names.iter().any(|name| is_candidate(name)) {
                    let vanilla = vanilla.get_or_insert_with(|| state.analysis.vanilla_names(&work_game, pack_game, &work_data_folder));
                    overwritten_files(&names, vanilla)
                } else {
                    Vec::new()
                };
                let outdated = outdated_reasons(&work_game, &mod_, &names, &updates);
                analysed.push(Analysed {
                    name: pack_name_from_path(&mod_.path),
                    display_name,
                    path: mod_.path,
                    overwritten,
                    outdated,
                });
            }
            analysed
        })
        .await;
        let Ok(analysed) = analysed else { return };
        let mut inner = self.analysis.lock();
        // The game/folder check, per-pack validity check, state mutation and event emission share
        // one AppState transaction. A switch cannot slip between a check and its publication.
        self.txn(|tx| {
            let current_data_folder = tx
                .get("gamesToGameFolderPaths")
                .and_then(|games| games.get(&scope.game))
                .and_then(|paths| paths.get("dataFolder"))
                .and_then(Json::as_str)
                .unwrap_or_default();
            if tx.get_str("currentGame") != scope.game
                || tx.inner.last_activated != scope.activation
                || current_data_folder != scope.data_folder
            {
                return;
            }
            let (mut read_now, mut overwritten_changed, mut outdated_changed) = (Vec::new(), false, false);
            let mut published = Vec::new();
            for item in analysed {
                let Some((clear_version, path_version)) = validity.get(&item.path) else { continue };
                if !PackAnalysis::is_current(&inner, &item.path, *clear_version, *path_version) || !inner.read.insert(item.path.clone()) {
                    continue;
                }
                read_now.push(item.path);
                published.push(item.display_name.clone());
                if !item.overwritten.is_empty() {
                    inner.overwritten.insert(item.name.clone(), strings_json(&item.overwritten));
                    overwritten_changed = true;
                }
                if !item.outdated.is_empty() {
                    inner.outdated.insert(item.name, strings_json(&item.outdated));
                    outdated_changed = true;
                }
            }
            if emit_progress {
                for name in published {
                    self.dump_read_event("setCurrentlyReadingMod", &name);
                    tx.send_main("setCurrentlyReadingMod", &name);
                    self.dump_read_event("setLastModThatWasRead", &name);
                    tx.send_main("setLastModThatWasRead", &name);
                }
            }
            if !read_now.is_empty() {
                self.dump_read_event("setPacksDataRead", &read_now);
                tx.send_main("setPacksDataRead", &read_now);
            }
            if overwritten_changed {
                let map = Json::Obj(inner.overwritten.clone());
                self.dump_read_event("setOverwrittenDataPackedFiles", &map);
                tx.send_main("setOverwrittenDataPackedFiles", &map);
            }
            if outdated_changed {
                let map = Json::Obj(inner.outdated.clone());
                self.dump_read_event("setOutdatedPackFiles", &map);
                tx.send_main("setOutdatedPackFiles", &map);
            }
        });
    }

    /// Acceptance seam: `WHMM_READMODS_ENABLED=<pack name>,<pack name>` reads those listed mods once the game updates are
    /// known, without the cache, as the renderer's `readMods` would for them.
    pub(crate) async fn acceptance_read_mods(self: &Arc<Self>) {
        let Some(names) = std::env::var("WHMM_READMODS_ENABLED").ok().filter(|names| !names.is_empty()) else { return };
        let names: Vec<&str> = names.split(',').collect();
        let listed = self.read(|inner| inner.fields.get("allMods").and_then(Json::as_arr).cloned().unwrap_or_default());
        let mods: Vec<ReadModArg> = listed
            .iter()
            .filter(|mod_| names.contains(&text(mod_.get("name")).as_str()))
            .map(|mod_| {
                let number = |key: &str| match mod_.get(key) {
                    Some(Json::Num(value)) => Some(*value),
                    _ => None,
                };
                let path = text(mod_.get("path"));
                ReadModArg { name: text(mod_.get("name")), path, last_changed: number("lastChanged"), last_changed_local: number("lastChangedLocal") }
            })
            .collect();
        self.read_mods(mods, true, false).await;
    }
}
