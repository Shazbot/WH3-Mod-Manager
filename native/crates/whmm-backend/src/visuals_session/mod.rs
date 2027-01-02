//! The Visuals session on Rust (S17-1b, with extract, the DDS hover and the Unit Viewer helpers of S17-1c): the state of an open Visuals tab (its pack lists, pack indexes, merged file
//! list and catalog memos), the persistent file-list cache, the resolver, search, read and the variant mesh catalog.
//! `commands.rs` holds the backend commands; the pure rules live in `whmm_features::visuals::files`. Nothing in the
//! app calls these yet (S17-2 wires them).
//!
//! **Sessions.** The caller computes everything that depends on the app or on collation and passes it to
//! `visuals_session_open`: the session id (an object-hash of game, language and mods), the vanilla pack paths (low to
//! high priority, `variants*.pack` in collator order, then `data.pack`), the mods in `sortByNameAndLoadOrder` order,
//! the cache path and the app version. Rust snapshots them, including the game every pack is opened with. At most
//! [`MAX_SESSIONS`] are kept (least recently used evicted, a lookup counts as use), opening an id again replaces the
//! session and its memos, and `visuals_reset` drops all of them (a game switch).
//!
//! **Priority (D-PRIORITY).** The first sorted mod wins, then the vanilla packs from `data.pack` down; a preferred
//! pack goes first. **Unreadable packs (D-UNREADABLE)** are skipped by the file list and by resolve and recorded as
//! session diagnostics (and logged once); they never turn a result into an error.
//!
//! **The file list** is built lazily by the first search and shared by concurrent first calls (one build, one
//! gate). Packs without a current cache entry are indexed in parallel, the entries are written back once, and the
//! merge keeps the winning pack's spelling (see `whmm_features::visuals::files`).
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use rayon::prelude::*;
use whmm_core::pack::PackGame;
use whmm_core::pack_write::compare_packed_file_names;
use whmm_features::cache::{now_ms, PackIdentity};
use whmm_features::visuals::files::{contribution_order, merge_file_contributions, visuals_file_names, VisualsFile};
use whmm_features::visuals::variant_mesh::VariantMeshCatalog;

use crate::{Backend, CommandError};

pub(crate) mod commands;
mod dds_preview;
pub(crate) mod extract;
mod file_cache;
mod resolve;
mod uv_anim_tables;
mod uv_assets;
mod uv_helpers;
#[cfg(test)]
mod uv_assets_tests;

pub(crate) use dds_preview::DdsPreviews;
pub(crate) use uv_assets::{
    mime_type, unit_viewer_asset_inner, unit_viewer_assets_resolve, UnitViewerAssetsResolveArgs, UnitViewerAssetsResolveResult,
};
use file_cache::FilesCache;
pub(crate) use uv_helpers::{
    unit_painter_faction_mask_bindings,
    open_helper_session, unit_viewer_bin_clips, unit_viewer_skeleton_anim, unit_viewer_vmd_catalog,
    UnitViewerBinClipsArgs, UnitViewerHelperSessionOpenArgs, UnitViewerSkeletonAnimArgs, UnitViewerVmdCatalogArgs, UvHelperSessions,
};

#[cfg(any(test, feature = "test-harness"))]
/// Every command of the Visuals session (S17-1b), extract, hover and the Unit Viewer helpers (S17-1c).
pub(crate) fn commands() -> Vec<crate::Command> {
    let mut all = commands::commands();
    all.extend(extract::commands());
    all.extend(dds_preview::commands());
    all.extend(uv_helpers::commands());
    all.extend(uv_assets::commands());
    all.extend(uv_assets::buffer_commands());
    all
}

/// Open sessions kept at once (like the Unit Viewer).
pub(crate) const MAX_SESSIONS: usize = 2;
/// Diagnostics kept per session.
const MAX_DIAGNOSTICS: usize = 200;

/// A poisoned lock still holds consistent data here (every critical section is a plain map or list update).
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) struct VisualsSession {
    pub(crate) id: String,
    pub(crate) game: PackGame,
    /// Low to high priority: `variants*.pack` in collator order, then `data.pack`; only files that exist.
    pub(crate) vanilla: Vec<String>,
    /// In `sortByNameAndLoadOrder` order: the first one wins.
    pub(crate) mods: Vec<String>,
    cache_path: String,
    app_version: String,
    indexes: Mutex<HashMap<String, Arc<resolve::PackIndex>>>,
    /// Concurrent first calls await the one build; they do not occupy a pool thread while waiting.
    file_list: tokio::sync::OnceCell<Arc<Vec<VisualsFile>>>,
    catalogs: Mutex<HashMap<String, Arc<VariantMeshCatalog>>>,
    diagnostics: Mutex<Vec<String>>,
    /// File list builds (tests: concurrent first calls share one).
    #[cfg(test)]
    pub(crate) builds: std::sync::atomic::AtomicUsize,
}

impl VisualsSession {
    pub(crate) fn new(
        id: String,
        game: PackGame,
        vanilla: Vec<String>,
        mods: Vec<String>,
        cache_path: String,
        app_version: String,
    ) -> VisualsSession {
        VisualsSession {
            id,
            game,
            vanilla,
            mods,
            cache_path,
            app_version,
            indexes: Mutex::default(),
            file_list: tokio::sync::OnceCell::new(),
            catalogs: Mutex::default(),
            diagnostics: Mutex::default(),
            #[cfg(test)]
            builds: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// Notes that a pack was skipped. Kept once per message (up to [`MAX_DIAGNOSTICS`]) for the adapter to log.
    pub(crate) fn record(&self, pack_path: &str, message: &str) {
        let text = format!("Visuals skipped {pack_path}: {message}");
        let mut diagnostics = lock(&self.diagnostics);
        if diagnostics.len() < MAX_DIAGNOSTICS && !diagnostics.contains(&text) {
            log::warn!("{text}");
            diagnostics.push(text);
        }
    }

    pub(crate) fn diagnostics(&self) -> Vec<String> {
        lock(&self.diagnostics).clone()
    }

    /// The memoised catalog for a key (`normalize(assetPath).toLowerCase()`).
    pub(crate) fn catalog(&self, key: &str) -> Option<Arc<VariantMeshCatalog>> {
        lock(&self.catalogs).get(key).cloned()
    }

    pub(crate) fn remember_catalog(&self, key: String, catalog: Arc<VariantMeshCatalog>) {
        lock(&self.catalogs).insert(key, catalog);
    }

    /// The merged file list, built on first use. Concurrent first calls share one build (on the CPU pool; the others
    /// await it asynchronously, so no pool thread ever blocks on another's work).
    pub(crate) async fn files(self: &Arc<Self>, backend: &Backend) -> Result<Arc<Vec<VisualsFile>>, CommandError> {
        self.file_list
            .get_or_try_init(|| async {
                let session = self.clone();
                backend.spawn_heavy(move || Arc::new(session.build_file_list())).await
            })
            .await
            .cloned()
    }

    /// Sets the file list from the cache when every pack has a current entry; `false` (and nothing built) otherwise.
    /// A pack that cannot be stat-ed counts as not current.
    pub(crate) async fn prefill(self: &Arc<Self>, backend: &Backend) -> Result<bool, CommandError> {
        if self.file_list.initialized() {
            return Ok(true);
        }
        let session = self.clone();
        let list = backend.spawn_heavy(move || session.prefill_list()).await?;
        Ok(match list {
            Some(list) => {
                let _ = self.file_list.set(Arc::new(list));
                true
            }
            None => false,
        })
    }

    fn prefill_list(&self) -> Option<Vec<VisualsFile>> {
        let order = contribution_order(&self.vanilla, &self.mods);
        let mut cache = FilesCache::load(&self.cache_path, self.game.id(), &self.app_version);
        let mut identities = Vec::with_capacity(order.len());
        for (path, is_mod) in &order {
            let id = PackIdentity::of(path)?;
            let current = if *is_mod { cache.mod_entry(&id).is_some() } else { cache.vanilla(&id).is_some() };
            if !current {
                return None;
            }
            identities.push(id);
        }
        let list = {
            let contributions: Vec<&[String]> = order
                .iter()
                .zip(&identities)
                .map(|((_, is_mod), id)| {
                    let names = if *is_mod { cache.mod_entry(id) } else { cache.vanilla(id) };
                    names.unwrap_or_default()
                })
                .collect();
            merge_file_contributions(contributions)
        };
        let now = now_ms();
        for ((_, is_mod), id) in order.iter().zip(&identities) {
            if *is_mod {
                cache.touch_mod(id, now);
            }
        }
        if let Err(e) = cache.save() {
            log::warn!("visuals: cannot write {}: {e}", self.cache_path);
        }
        Some(list)
    }

    fn build_file_list(&self) -> Vec<VisualsFile> {
        #[cfg(test)]
        self.builds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let order = contribution_order(&self.vanilla, &self.mods);
        let mut cache = FilesCache::load(&self.cache_path, self.game.id(), &self.app_version);
        // A pack that cannot be stat-ed is skipped (D-UNREADABLE).
        let mut slots: Vec<(&str, bool, PackIdentity)> = Vec::with_capacity(order.len());
        for (path, is_mod) in order {
            match PackIdentity::of(path) {
                Some(id) => slots.push((path, is_mod, id)),
                // `pack_index` stats the file too and records the reason.
                None => drop(self.pack_index(path)),
            }
        }
        let cached: Vec<bool> = slots
            .iter()
            .map(|(_, is_mod, id)| if *is_mod { cache.mod_entry(id).is_some() } else { cache.vanilla(id).is_some() })
            .collect();
        // Packs without a current entry are indexed in parallel.
        let fresh: Vec<Option<Vec<String>>> = slots
            .par_iter()
            .zip(cached.par_iter())
            .map(|((path, _, _), hit)| {
                if *hit {
                    return None;
                }
                let index = self.pack_index(path)?;
                let mut names = visuals_file_names(index.names());
                names.sort_by(|a, b| compare_packed_file_names(a, b));
                Some(names)
            })
            .collect();
        let list = {
            let contributions: Vec<&[String]> = slots
                .iter()
                .zip(&cached)
                .zip(&fresh)
                .filter_map(|(((_, is_mod, id), hit), fresh)| {
                    if *hit {
                        return if *is_mod { cache.mod_entry(id) } else { cache.vanilla(id) };
                    }
                    fresh.as_deref()
                })
                .collect();
            merge_file_contributions(contributions)
        };
        let now = now_ms();
        for ((_, is_mod, id), (hit, names)) in slots.iter().zip(cached.iter().zip(fresh)) {
            match (hit, names, is_mod) {
                (true, _, true) => cache.touch_mod(id, now),
                (false, Some(names), true) => {
                    cache.store_mod(id, names, now);
                }
                (false, Some(names), false) => cache.store_vanilla(id, names, now),
                _ => {}
            }
        }
        if let Err(e) = cache.save() {
            log::warn!("visuals: cannot write {}: {e}", self.cache_path);
        }
        list
    }
}

/// The open sessions, most recently used first.
#[derive(Default)]
pub(crate) struct VisualsSessions {
    sessions: Mutex<Vec<Arc<VisualsSession>>>,
}

impl VisualsSessions {
    /// Adds a session (replacing one with the same id) as the most recent; the least recently used beyond
    /// [`MAX_SESSIONS`] are dropped.
    pub(crate) fn insert(&self, session: VisualsSession) -> Arc<VisualsSession> {
        let session = Arc::new(session);
        let mut sessions = lock(&self.sessions);
        sessions.retain(|existing| existing.id != session.id);
        sessions.insert(0, session.clone());
        sessions.truncate(MAX_SESSIONS);
        session
    }

    /// A lookup counts as use.
    pub(crate) fn get(&self, id: &str) -> Option<Arc<VisualsSession>> {
        let mut sessions = lock(&self.sessions);
        let position = sessions.iter().position(|session| session.id == id)?;
        let session = sessions.remove(position);
        sessions.insert(0, session.clone());
        Some(session)
    }

    /// Drops every session and with them every pack index (`visuals_reset`).
    pub(crate) fn clear(&self) {
        lock(&self.sessions).clear();
    }

    #[cfg(test)]
    pub(crate) fn ids(&self) -> Vec<String> {
        lock(&self.sessions).iter().map(|session| session.id.clone()).collect()
    }
}

#[cfg(test)]
mod tests;
