//! Customizable mods (`getCustomizableMods` and the customizable half of `invalidateCachedPackData` of the TypeScript main
//! process). The table matching and its disk cache are `crate::customizable_mods`; this owns the map the renderer shows
//! (`customizableMods`: pack path to the customizable tables it holds) and sends `setCustomizableMods`.
//!
//! The renderer used to send the object-hash of its own map with every request and main compared it with its own. Rust
//! remembers the map it last sent instead and sends again only when the map differs from it; a renderer that says hello
//! again (reload) has lost the map, so the memory is cleared then.
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use whmm_core::js::cmp_utf16;
use whmm_core::json::{Json, JsonObject};

use super::state::AppState;
use crate::customizable_mods::{self as store, CustomizableModsCacheCurrent, CustomizableModsCacheCurrentArgs, CustomizableModsPack, CustomizableModsScanArgs};

#[derive(Default)]
pub(crate) struct CustomizableInner {
    /// The map, in the order the entries were added (the payload's key order).
    mods: JsonObject,
    /// The paths of the last request (`lastGetCustomizableMods`).
    last: Vec<String>,
    /// The map the renderer holds as far as main knows; `None` is the renderer's initial empty map.
    sent: Option<JsonObject>,
    /// An invalidated path cannot be restored by a scan that started before the watcher noticed the change.
    path_versions: std::collections::HashMap<String, u64>,
    next_version: u64,
}

#[derive(Default)]
pub(crate) struct CustomizableOwner {
    inner: Mutex<CustomizableInner>,
    /// Numbers the requests: an older one that finishes late must not replace a newer answer.
    request: AtomicU64,
}

/// Same entries, whatever their order (the renderer compared hashes of the map, which ignore the order).
fn same_entries(a: &JsonObject, b: &JsonObject) -> bool {
    a.len() == b.len() && a.iter().all(|(key, value)| b.get(key) == Some(value))
}

impl CustomizableOwner {
    fn lock(&self) -> MutexGuard<'_, CustomizableInner> {
        self.inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// The renderer started over: it holds an empty map.
    pub(crate) fn forget_sent(&self) {
        self.lock().sent = None;
    }

    #[cfg(test)]
    pub(crate) fn current(&self) -> JsonObject {
        self.lock().mods.clone()
    }

    #[cfg(test)]
    pub(crate) fn last_request_paths(&self) -> Vec<String> {
        self.lock().last.clone()
    }

    #[cfg(test)]
    pub(crate) fn test_snapshot(&self, path: &str) -> u64 {
        *self.lock().path_versions.get(path).unwrap_or(&0)
    }

    #[cfg(test)]
    pub(crate) fn test_is_current(&self, path: &str, version: u64) -> bool {
        self.lock().path_versions.get(path).copied().unwrap_or(0) == version
    }
}

fn tables_json(tables: Vec<String>) -> Json {
    Json::Arr(tables.into_iter().map(Json::from).collect())
}

impl AppState {
    fn changed_customizable_payload(inner: &mut CustomizableInner) -> Option<JsonObject> {
        let held = inner.sent.clone().unwrap_or_default();
        if same_entries(&held, &inner.mods) {
            return None;
        }
        inner.sent = Some(inner.mods.clone());
        Some(inner.mods.clone())
    }

    /// Sends the map unless the renderer already has these entries. Called with the owner locked, so two sends cannot
    /// reach the renderer in the other order.
    fn send_customizable_locked(&self, inner: &mut CustomizableInner) {
        let held = inner.sent.clone().unwrap_or_default();
        if same_entries(&held, &inner.mods) {
            return;
        }
        self.send_read_event("setCustomizableMods", &Json::Obj(inner.mods.clone()));
        inner.sent = Some(inner.mods.clone());
    }

    /// Sends the map unless the renderer already has it (`readMods` when every pack is current in the cache),
    /// while the captured game activation is still current.
    pub(crate) fn publish_customizable_for(&self, game: &str, switch_generation: u64) {
        let mut inner = self.customizable.lock();
        self.txn(|tx| {
            if tx.get_str("currentGame") != game || tx.inner.last_activated != switch_generation {
                return;
            }
            if let Some(payload) = Self::changed_customizable_payload(&mut inner) {
                self.dump_read_event("setCustomizableMods", &payload);
                tx.send_main("setCustomizableMods", &Json::Obj(payload));
            }
        });
    }

    /// `getCustomizableMods`: the customizable tables of `paths`. The map replaces the entries of `paths` (a pack that no
    /// longer holds a table loses its entry) and goes to the renderer when it changed.
    pub(crate) async fn get_customizable_mods(self: &Arc<Self>, paths: Vec<String>, tables: Vec<String>) {
        let _collect = crate::backend::CollectAfter;
        if paths.is_empty() {
            return;
        }
        let Some(user_data) = self.facts().map(|facts| facts.user_data_dir) else { return };
        let request = self.customizable.request.fetch_add(1, Ordering::SeqCst) + 1;
        let (game, switch_generation) = self.read(|inner| {
            (inner.fields.get("currentGame").and_then(Json::as_str).unwrap_or("wh3").to_owned(), inner.last_activated)
        });
        let mut sorted = paths;
        sorted.sort_by(|first, second| cmp_utf16(first, second));
        let versions: std::collections::HashMap<String, u64> = {
            let inner = self.customizable.lock();
            sorted.iter().map(|path| (path.clone(), *inner.path_versions.get(path).unwrap_or(&0))).collect()
        };
        let args = CustomizableModsScanArgs {
            game: game.clone(),
            user_data_path: user_data,
            tables,
            packs: sorted.iter().map(|path| CustomizableModsPack { path: path.clone() }).collect(),
        };
        let matches = match tokio::task::spawn_blocking(move || store::scan(args)).await {
            Ok(Ok(matches)) => matches,
            Ok(Err(error)) => {
                log::error!("Native customizable mods scan failed: {}", error.message);
                return;
            }
            Err(error) => {
                log::error!("Native customizable mods scan failed: {error}");
                return;
            }
        };
        let mut inner = self.customizable.lock();
        self.txn(|tx| {
            if self.customizable.request.load(Ordering::SeqCst) != request
                || tx.get_str("currentGame") != game
                || tx.inner.last_activated != switch_generation
            {
                return;
            }
            for path in &sorted {
                if inner.path_versions.get(path).copied().unwrap_or(0) == versions[path] {
                    inner.mods.remove(path);
                }
            }
            for found in matches {
                if versions.get(&found.path).is_some_and(|version| inner.path_versions.get(&found.path).copied().unwrap_or(0) == *version) {
                    inner.mods.insert(found.path, tables_json(found.tables));
                }
            }
            inner.last = sorted;
            if let Some(payload) = Self::changed_customizable_payload(&mut inner) {
                self.dump_read_event("setCustomizableMods", &payload);
                tx.send_main("setCustomizableMods", &Json::Obj(payload));
            }
        });
    }

    /// Which of `paths` the customizable cache holds a current record of (by stamp, whatever the tables).
    pub(crate) async fn customizable_cache_current(&self, paths: Vec<String>) -> Option<Vec<CustomizableModsCacheCurrent>> {
        let user_data = self.facts().map(|facts| facts.user_data_dir)?;
        let args = CustomizableModsCacheCurrentArgs { user_data_path: user_data, paths };
        match tokio::task::spawn_blocking(move || store::cache_current(args)).await {
            Ok(Ok(current)) => Some(current),
            Ok(Err(error)) => {
                log::error!("Could not check native customizable mods cache freshness: {}", error.message);
                None
            }
            Err(error) => {
                log::error!("Could not check native customizable mods cache freshness: {error}");
                None
            }
        }
    }

    /// A pack changed or went (`invalidateCachedPackData`): its customizable entry, its record in the cache and the fact
    /// that it was analysed all go.
    pub(crate) async fn forget_pack(self: &Arc<Self>, path: &str) {
        self.analysis.forget(path);
        {
            let mut inner = self.customizable.lock();
            inner.next_version = inner.next_version.wrapping_add(1);
            let version = inner.next_version;
            inner.path_versions.insert(path.to_owned(), version);
            inner.last.retain(|last| last != path);
            if inner.mods.remove(path).is_some() {
                self.send_customizable_locked(&mut inner);
            }
        }
        let Some(user_data) = self.facts().map(|facts| facts.user_data_dir) else { return };
        let args = CustomizableModsCacheCurrentArgs { user_data_path: user_data, paths: vec![path.to_owned()] };
        match tokio::task::spawn_blocking(move || store::invalidate(args)).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => log::warn!("Could not invalidate the customizable mods cache of {path}: {}", error.message),
            Err(error) => log::warn!("Could not invalidate the customizable mods cache of {path}: {error}"),
        }
    }

    /// `invalidateCachedPackData`: [`Self::forget_pack`] for a pack that was written over, changed or deleted, which also
    /// drops the current game's cached flow outputs. A launch's own writes do not come here. A failed clear only logs.
    pub(crate) async fn forget_written_pack(self: &Arc<Self>, path: &str) {
        self.forget_pack(path).await;
        let Some(user_data) = self.facts().map(|facts| facts.user_data_dir) else { return };
        let game = self.read(|inner| inner.current_game_name().to_owned());
        // The clear waits for a running launch. Not on the rayon pool: the launch runs there, and a launch thread that
        // picked this job up while waiting on its own work would block on itself.
        let clear = move || whmm_flows::launch::invalidate_launch_cache(Path::new(&user_data), &game);
        match tokio::task::spawn_blocking(clear).await {
            Ok(Ok(_)) => {}
            Ok(Err(error)) => log::warn!("Could not clear the flow launch cache after {path}: {error}"),
            Err(error) => log::warn!("Could not clear the flow launch cache after {path}: {error}"),
        }
    }
}
