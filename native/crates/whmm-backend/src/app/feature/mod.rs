//! The feature layer of the app (T3a): what the Skills, Technology, Unit Viewer, Ancillaries and Buildings builds, the
//! map, global search, DB Clone, flows and the pack viewer take from the app state and from the vanilla caches.
//!
//! - [`capture`]: one synchronous read of the state (`captureFeatureInputs`, `captureVanillaPackIndexRequest`).
//! - [`inputs`]: `prepareFeatureInputs`: the cache paths, ONE index resolve and the table packs, from a capture.
//! - [`confirm`]: index confirmations, stamps and the cache generation that replaced `vanillaCacheGeneration`.
//! - [`tables`]: the table lists and the prefixes the vanilla packs are chosen by.
//!
//! [`commands`] exposes them to the webview and to the rest of the backend.
pub(crate) mod ancillaries;
pub mod assets;
pub(crate) mod buildings;
mod args;
pub(crate) mod capture;
pub(crate) mod confirm;
pub(crate) mod env;
pub(crate) mod handles;
pub(crate) mod icon_reads;
pub(crate) mod icons;
pub(crate) mod inputs;
pub(crate) mod shared;
pub(crate) mod skills;
pub(crate) mod tables;
pub(crate) mod tech;
pub(crate) mod unit_viewer;
pub(crate) mod visuals;

#[cfg(test)]
pub(crate) fn buildings_handle_for_test(signature: &str) -> buildings::BuildingsHandle {
    buildings::BuildingsHandle {
        key: "test".into(),
        signature: signature.into(),
        icon_generation: 1,
        degraded: handles::DegradedState::of(false, None, 0.0),
        diplomacy_icons: Vec::new(),
    }
}

#[cfg(test)]
mod asset_tests;
#[cfg(test)]
mod feature_tests;
#[cfg(test)]
mod test_args;
#[cfg(test)]
mod golden_tests;
#[cfg(test)]
mod uv_tests;
#[cfg(test)]
mod skills_tests;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, Weak};

pub use super::generated_tables::{SaveKind, SaveResult};
use super::AppApi;
use crate::backend::CancelToken;
use crate::error::CommandError;
use crate::WindowTarget;
use capture::RequestGeneration;
pub use capture::{Feature, FeatureCapture, FeatureCaptureArgs, IndexRequest, ModArg};
pub use args::{
    AppAncillariesCatalogArgs, AppAncillariesDetailArgs, AppBuildingsCaiArgs,
    AppBuildingsCatalogArgs, AppBuildingsLandmarksArgs, AppBuildingsRegionArgs,
    AppSkillsCreateTreeArgs, AppSkillsForSubtypeArgs, AppSubtypeArgs, AppTechArgs, AppTechTreeArgs,
};
use confirm::Confirmed;
pub(crate) use confirm::compute_vanilla_pack_paths;
pub use confirm::IndexResolution;
use inputs::RealOps;
pub use inputs::{PreparedFeature, PreparedInputs};
pub use visuals::ExtractArgs;
use whmm_features::{
    ancillaries::pending::AncillariesPendingRows, buildings::pending::BuildingsPendingRows,
};

/// Size and modification time of a file, as `fs.statSync` reports them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Stamp {
    pub size: u64,
    pub mtime_ms: f64,
}

/// The state of the feature layer, owned by `AppState`.
#[derive(Default)]
pub(crate) struct FeatureHost {
    /// Replaces `vanillaCacheGeneration`: one counter for the DB, loc and pack-files caches, moved by every game switch.
    generation: AtomicU64,
    requests: Mutex<RequestGeneration>,
    /// The index file each game's last resolve confirmed.
    confirmed: Mutex<HashMap<String, Confirmed>>,
    /// The cache ensures that a game switch cancels.
    inflight: Mutex<HashMap<u64, CancelToken>>,
    next_inflight: AtomicU64,
    /// The icons the `whmm://icon` host serves, and their generation (T3b).
    pub(crate) icons: icons::IconRegistry,
    /// The handle of the Unit Viewer model (T3c); a game switch drops it.
    pub(crate) unit_viewer: handles::HandleHost<unit_viewer::UnitViewerHandle>,
    /// Buildings model handle (T3d).
    pub(crate) buildings: handles::HandleHost<buildings::BuildingsHandle>,
    /// Ancillaries model handle (T3d).
    pub(crate) ancillaries: handles::HandleHost<ancillaries::AncillariesHandle>,
    /// The Skills model handle and what stands beside it (T8b); a game switch drops the handle.
    pub(crate) skills: handles::HandleHost<skills::SkillsHandle>,
    pub(crate) skills_state: skills::SkillsState,
    /// The Technology model handle (T8b).
    pub(crate) tech: handles::HandleHost<tech::TechHandle>,
    /// The Visuals sessions whose skipped packs were already logged (the first search builds the file list).
    diagnosed: Mutex<HashSet<String>>,
    /// The sessions of the backend a game switch resets (set once by `Backend`).
    sessions: OnceLock<Weak<crate::backend::Shared>>,
}

/// What the shell says about the skills window (`app_skills_window`).
#[derive(Debug, Clone, Copy, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SkillsWindowEvent {
    Ready,
    Closed,
    Launched,
}

/// Removes a registered in-flight ensure when the work ends, however it ends.
pub(crate) struct InflightGuard<'a> {
    host: &'a FeatureHost,
    id: u64,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.host
            .inflight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.id);
    }
}

impl FeatureHost {
    pub(crate) fn requests(&self) -> MutexGuard<'_, RequestGeneration> {
        self.requests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn cache_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// `vanillaCacheGeneration.invalidate()`: work that started before is stale.
    pub(crate) fn invalidate_cache_generation(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }

    /// The Rust half of `closeHandles`: a game switch moves the generation and cancels the ensures in flight (Rust sees a
    /// generation only on a newer call or a cancel).
    pub(crate) fn close_handles(&self) {
        self.invalidate_cache_generation();
        // Every registered icon belongs to the game being left, and the features that registered them register again when
        // they rebuild for the new one; a handle holding a generation the clear dropped would hand out dead icon URLs.
        self.icons.clear();
        self.unit_viewer.clear();
        if let Some(shared) = self.sessions.get().and_then(Weak::upgrade) {
            shared.unit_viewer.drop_variants();
        }
        self.buildings.clear();
        self.ancillaries.clear();
        self.skills.clear();
        self.tech.clear();
        let tokens: Vec<CancelToken> = self
            .inflight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .cloned()
            .collect();
        for token in tokens {
            token.cancel();
        }
    }

    /// `resetSessions` (only when the game or its data folder changed): the Visuals, hover preview and Unit Viewer helper
    /// sessions read the game's packs.
    pub(crate) fn reset_sessions(&self) {
        self.diagnosed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        if let Some(shared) = self.sessions.get().and_then(Weak::upgrade) {
            shared.visuals_sessions.clear();
            shared.visuals_dds.clear();
            shared.uv_helper_sessions.clear();
        }
    }

    pub(crate) fn attach_sessions(&self, shared: Weak<crate::backend::Shared>) {
        let _ = self.sessions.set(shared);
    }

    /// Whether this is the first time the session's diagnostics are asked for (and records it).
    pub(crate) fn mark_diagnosed(&self, session_id: &str) -> bool {
        self.diagnosed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(session_id.to_owned())
    }

    pub(crate) fn forget_diagnosed(&self, session_id: &str) {
        self.diagnosed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(session_id);
    }

    pub(crate) fn register_inflight(&self, token: CancelToken) -> InflightGuard<'_> {
        let id = self.next_inflight.fetch_add(1, Ordering::SeqCst);
        self.inflight
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, token);
        InflightGuard { host: self, id }
    }

    pub(crate) fn record_confirmed(&self, game: &str, record: Confirmed) {
        self.confirmed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(game.to_owned(), record);
    }

    pub(crate) fn confirmed_of(&self, game: &str) -> Option<Confirmed> {
        self.confirmed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(game)
            .cloned()
    }

    pub(crate) fn forget_confirmed(&self, game: &str) {
        self.confirmed
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(game);
    }
}

fn invalid(message: impl Into<String>) -> CommandError {
    CommandError::invalid_args(message)
}

impl AppApi<'_> {
    fn real_ops(&self, token: Option<CancelToken>) -> RealOps {
        RealOps {
            backend: self.backend.clone(),
            token,
        }
    }

    /// `getConfirmedMainVanillaPackIndexNumber` (synchronous): the request JSON, or none to
    /// capture the current one first.
    pub fn confirmed_index_number(
        &self,
        request_json: Option<&str>,
    ) -> Result<Option<u64>, CommandError> {
        match request_json {
            Some(text) => {
                let request: IndexRequest = serde_json::from_str(text)
                    .map_err(|e| invalid(format!("invalid index request: {e}")))?;
                Ok(self.state().confirmed_index_number(&request))
            }
            None => Ok(self.state().confirmed_index_number_now()),
        }
    }

    /// `vanillaCacheGeneration.capture()` (synchronous).
    pub fn cache_generation(&self) -> u64 {
        self.state().feature.cache_generation()
    }

    /// `vanillaCacheGeneration.invalidate()` (synchronous).
    pub fn invalidate_cache_generation(&self) {
        self.state().feature.invalidate_cache_generation();
    }

    /// `resolveMainVanillaPackIndex`.
    pub async fn resolve_vanilla_index(
        &self,
        request: &IndexRequest,
        retry_failed_save: bool,
    ) -> IndexResolution {
        self.state()
            .resolve_index(&self.real_ops(None), request, retry_failed_save)
            .await
    }

    /// Captures the vanilla pack index request in one tick.
    pub fn capture_vanilla_index_request_json(&self) -> Result<String, CommandError> {
        self.state()
            .capture_index_request()
            .and_then(|request| serde_json::to_string(&request).map_err(|error| error.to_string()))
            .map_err(CommandError::internal)
    }

    /// Resolves a previously captured request without retrying a failed cache save, as the viewer does.
    pub async fn resolve_vanilla_index_request_text(
        &self,
        request_json: &str,
    ) -> Result<String, CommandError> {
        let request: IndexRequest = serde_json::from_str(request_json)
            .map_err(|error| invalid(format!("invalid index request: {error}")))?;
        let result = self
            .state()
            .resolve_index(&self.real_ops(None), &request, false)
            .await;
        serde_json::to_string(&result).map_err(|error| CommandError::internal(error.to_string()))
    }

    /// `prepareFeatureInputs`.
    pub async fn prepare_feature(
        &self,
        capture: &FeatureCapture,
        cache_only: bool,
    ) -> Result<PreparedFeature, CommandError> {
        self.state()
            .prepare_feature(&self.real_ops(None), capture, cache_only)
            .await
    }

    // ---- The Unit Viewer and Visuals members (T3c): each answers the final JSON text -------------------------------

    fn uv_env(&self) -> env::RealEnv {
        env::RealEnv::new(self.backend)
    }

    /// `getVisualsUnitParts`.
    pub async fn unit_viewer_parts_text(&self, mods: Vec<ModArg>) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .parts(mods)
        .await
    }

    /// `getUnitViewerCatalog`.
    pub async fn unit_viewer_catalog_text(&self, mods: Vec<ModArg>) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .catalog(mods)
        .await
    }

    /// `getUnitViewerDetails`.
    pub async fn unit_viewer_details_text(&self, session_id: &str, unit_key: &str) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .details(session_id, unit_key)
        .await
    }

    /// `prewarmUnitViewerAssets`.
    pub async fn unit_viewer_prewarm_text(&self, session_id: &str, paths: Vec<String>) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .prewarm(session_id, paths)
        .await
    }

    /// `getUnitViewerModVariants`.
    pub async fn unit_viewer_mod_variants_text(&self, session_id: &str, unit_key: &str) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .mod_variants(session_id, unit_key)
        .await
    }

    /// `getUnitViewerLookChanges`.
    pub async fn unit_viewer_look_changes_text(&self, session_id: &str) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .look_changes(session_id)
        .await
    }

    /// `getUnitViewerLookSides`.
    pub async fn unit_viewer_look_sides_text(&self, session_id: &str, unit_key: &str, mod_paths: Vec<String>) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .look_sides(session_id, unit_key, mod_paths)
        .await
    }

    /// `getUnitViewerVariantMeshCatalog`.
    pub async fn unit_viewer_vmd_catalog_text(&self, session_id: &str, asset_path: &str) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .vmd_catalog(session_id, asset_path)
        .await
    }

    /// `getUnitViewerAnimationBinClips` (`profile` defaults to `ground`).
    pub async fn unit_viewer_bin_clips_text(
        &self,
        session_id: &str,
        table_name: &str,
        profile: Option<serde_json::Value>,
    ) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .bin_clips(
            session_id,
            table_name,
            profile.unwrap_or_else(|| serde_json::json!("ground")),
        )
        .await
    }

    /// `getUnitViewerSkeletonAnim`.
    pub async fn unit_viewer_skeleton_anim_text(
        &self,
        session_id: &str,
        asset_path: &str,
    ) -> String {
        let env = self.uv_env();
        unit_viewer::UnitViewer {
            state: self.state(),
            env: &env,
        }
        .skeleton_anim(session_id, asset_path)
        .await
    }

    /// `getVisualsUnitsData`.
    pub async fn visuals_units_data_text(&self, mods: Vec<ModArg>) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .units_data(mods)
        .await
    }

    /// `searchVisualsFiles` (`offset` defaults to 0, `limit` to 1000).
    pub async fn visuals_search_text(
        &self,
        session_id: &str,
        query: &str,
        offset: Option<serde_json::Value>,
        limit: Option<serde_json::Value>,
    ) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .search(session_id, query, offset, limit)
        .await
    }

    /// `readVariantMeshDefinition`.
    pub async fn visuals_read_vmd_text(&self, session_id: &str, file_name: &str) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .read_vmd(session_id, file_name)
        .await
    }

    /// `getVisualsVariantMeshCatalog`.
    pub async fn visuals_vmd_catalog_text(&self, session_id: &str, asset_path: &str) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .vmd_catalog(session_id, asset_path)
        .await
    }

    /// `extractVisualsFilesToDirectory`.
    pub async fn visuals_extract_text(&self, args: visuals::ExtractArgs) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .extract(args)
        .await
    }

    // ---- Buildings and Ancillaries handles (T3d) --------------------------------------------------------------

    pub async fn buildings_catalog_text(
        &self,
        mods: Vec<ModArg>,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let env = self.uv_env();
        buildings::Buildings {
            state: self.state(),
            env: &env,
        }
        .catalog(mods, pending)
        .await
    }

    pub async fn buildings_region_view_text(
        &self,
        mods: Vec<ModArg>,
        query: serde_json::Value,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let env = self.uv_env();
        buildings::Buildings {
            state: self.state(),
            env: &env,
        }
        .region_view(mods, query, pending)
        .await
    }

    pub async fn buildings_landmarks_text(
        &self,
        mods: Vec<ModArg>,
        query: whmm_features::buildings::derive::BuildingsLandmarksQuery,
    ) -> String {
        let env = self.uv_env();
        buildings::Buildings {
            state: self.state(),
            env: &env,
        }
        .landmarks(mods, query)
        .await
    }

    pub async fn buildings_cai_rows_text(
        &self,
        mods: Vec<ModArg>,
        chain_key: &str,
        pending: Option<BuildingsPendingRows>,
    ) -> String {
        let env = self.uv_env();
        buildings::Buildings {
            state: self.state(),
            env: &env,
        }
        .cai_rows(mods, chain_key, pending)
        .await
    }

    pub async fn esf_map_text(&self, mods: Vec<ModArg>, campaign: Option<String>) -> String {
        let env = self.uv_env();
        buildings::Buildings {
            state: self.state(),
            env: &env,
        }
        .esf_map(mods, campaign)
        .await
    }

    pub async fn ancillaries_catalog_text(
        &self,
        mods: Vec<ModArg>,
        pending: Option<AncillariesPendingRows>,
    ) -> String {
        let env = self.uv_env();
        ancillaries::Ancillaries {
            state: self.state(),
            env: &env,
        }
        .catalog(mods, pending)
        .await
    }

    pub async fn ancillaries_detail_text(
        &self,
        mods: Vec<ModArg>,
        key: &str,
        pending: Option<AncillariesPendingRows>,
    ) -> String {
        let env = self.uv_env();
        ancillaries::Ancillaries {
            state: self.state(),
            env: &env,
        }
        .detail(mods, key, pending)
        .await
    }

    // ---- Skills and Technology (T8b) --------------------------------------------------------------------------

    fn skills<'b>(&'b self, env: &'b env::RealEnv) -> skills::Skills<'b> {
        skills::Skills { state: self.state(), env }
    }

    /// The mods a member uses when the shell sends none: the app state's, sorted.
    fn mods_or_enabled(&self, mods: Option<Vec<ModArg>>) -> Vec<ModArg> {
        mods.unwrap_or_else(|| skills::enabled_mods(self.state()))
    }

    /// `requestSkillsData` (the mods arrive sorted).
    pub async fn skills_request_data(&self, mods: Vec<ModArg>) -> Result<(), CommandError> {
        let env = self.uv_env();
        self.skills(&env).request_data(&mods).await
    }

    /// `requestOpenSkillsWindow` with a usable model; `false`: the caller requests the data.
    pub async fn skills_show_cached(&self, mods: Vec<ModArg>) -> Result<bool, CommandError> {
        let env = self.uv_env();
        self.skills(&env).show_cached(&mods).await
    }

    /// `getSkillsForSubtype`.
    pub async fn skills_for_subtype(
        &self,
        subtype: &str,
        subtype_index: u32,
        request_id: Option<&str>,
        enabled_mods: Option<Vec<ModArg>>,
    ) -> Result<(), CommandError> {
        let env = self.uv_env();
        let mods = self.mods_or_enabled(enabled_mods);
        self.skills(&env).select(subtype, subtype_index, request_id, &mods).await
    }

    /// `prefetchSkillsForSubtype`: the tree's JSON text, `None` when it was replaced, dropped or failed.
    pub async fn skills_prefetch(&self, subtype: &str, subtype_index: u32) -> Option<String> {
        let env = self.uv_env();
        self.skills(&env).prefetch(subtype, subtype_index).await
    }

    /// `setSkillsSelection`.
    pub fn skills_set_selection(&self, subtype: &str, subtype_index: u32) {
        self.skills(&self.uv_env()).set_selection(subtype, subtype_index);
    }

    /// `createNewSkillTree`.
    pub async fn skills_create_tree(
        &self,
        subtype: &str,
        enabled_mods: Option<Vec<ModArg>>,
    ) -> Result<(), CommandError> {
        let env = self.uv_env();
        let mods = self.mods_or_enabled(enabled_mods);
        self.skills(&env).create_tree(subtype, &mods).await
    }

    /// `getSkillsEditorData`, as JSON text.
    pub async fn skills_editor_data_text(&self) -> Result<Option<String>, CommandError> {
        let env = self.uv_env();
        self.skills(&env).editor_data().await
    }

    /// The skills or technology window listens (sent by the shell): its start-up
    /// events, then, for the skills window, the queued tree.
    pub fn tree_window_ready(&self, target: WindowTarget) {
        self.state().send_tree_window_startup(target);
        if target == WindowTarget::Skills {
            self.skills_window(SkillsWindowEvent::Ready);
        }
    }

    /// The skills window is ready or was closed; or a launch left nothing to show.
    pub fn skills_window(&self, event: SkillsWindowEvent) {
        let env = self.uv_env();
        let skills = self.skills(&env);
        match event {
            SkillsWindowEvent::Ready => skills.window_ready(),
            SkillsWindowEvent::Closed => skills.window_closed(),
            SkillsWindowEvent::Launched => skills.discard_queued(),
        }
    }

    /// `saveSkillsPack` / `saveSkillsChanges`: against the model of the handle, from nothing without one.
    pub async fn save_skills(&self, kind: SaveKind, data_json: String, now_ms: f64) -> SaveResult {
        let env = self.uv_env();
        let ctx = self.backend.standalone_context();
        self.skills(&env)
            .save(|signature| crate::app::skills_save::run(ctx, kind, signature, data_json, now_ms))
            .await
    }

    pub async fn tech_node_sets_text(&self, mods: Option<Vec<ModArg>>) -> Result<String, CommandError> {
        let env = self.uv_env();
        tech::Tech { state: self.state(), env: &env }.node_sets(&self.mods_or_enabled(mods)).await
    }

    pub async fn tech_tree_text(
        &self,
        set_key: &str,
        mods: Option<Vec<ModArg>>,
    ) -> Result<Option<String>, CommandError> {
        if !self.has_data_folder() {
            return Ok(None);
        }
        let env = self.uv_env();
        tech::Tech { state: self.state(), env: &env }.tree(&self.mods_or_enabled(mods), set_key).await
    }

    fn has_data_folder(&self) -> bool {
        self.state().read(|inner| capture::folder_of(inner, &capture::game_of(inner)).is_some())
    }

    /// `getTechnologyModelKey`.
    pub async fn tech_model_key(&self, mods: Option<Vec<ModArg>>) -> Result<Option<String>, CommandError> {
        let env = self.uv_env();
        tech::Tech { state: self.state(), env: &env }.model_key(&self.mods_or_enabled(mods)).await
    }

    pub async fn tech_catalog_text(&self, mods: Option<Vec<ModArg>>) -> Result<Option<String>, CommandError> {
        if !self.has_data_folder() {
            return Ok(None);
        }
        let env = self.uv_env();
        tech::Tech { state: self.state(), env: &env }.catalog(&self.mods_or_enabled(mods)).await
    }

    /// `saveTechnologyPack` / `saveTechnologyChanges`; a successful save drops the handle.
    pub async fn save_technology(
        &self,
        kind: SaveKind,
        data_json: String,
        now_ms: f64,
        mods: Option<Vec<ModArg>>,
    ) -> SaveResult {
        // before anything is built for a game without a data folder
        if !self.has_data_folder() {
            return SaveResult::failed("Data folder not found");
        }
        let env = self.uv_env();
        let tech = tech::Tech { state: self.state(), env: &env };
        let mods = self.mods_or_enabled(mods);
        let saved = tech
            .save(&mods, |signature| {
                let ctx = self.backend.standalone_context();
                crate::app::tech_save::run(ctx, kind, signature, data_json.clone(), now_ms)
            })
            .await;
        match saved {
            Ok(Some(result)) => {
                if result.success {
                    tech.invalidate();
                }
                result
            }
            Ok(None) => SaveResult::failed("Technology data could not be loaded"),
            Err(error) => {
                log::error!("Failed to save the technology pack: {}", error.message);
                SaveResult::failed(error.message)
            }
        }
    }

    /// `openInAssetEditor`.
    pub async fn open_in_asset_editor_text(
        &self,
        session_id: &str,
        pack_internal_path: &str,
        mode: &str,
        preferred_pack_path: Option<&str>,
    ) -> String {
        let env = self.uv_env();
        visuals::Visuals {
            state: self.state(),
            env: &env,
        }
        .open_in_asset_editor(session_id, pack_internal_path, mode, preferred_pack_path)
        .await
    }
}
