//! The Unit Viewer members of the app (T3c): `getUnitViewerCatalog`, `getUnitViewerDetails`, `getVisualsUnitParts`,
//! `prewarmUnitViewerAssets` and the four helpers over its sessions. They own the key and handle of the
//! model and the viewer sessions.
//!
//! **The handle.** `{ key, signature, icon_generation, degraded }` of the model in the backend, one per process
//! ([`super::handles`]). The key is the SHA-256 of the game, language, data folder and mods (path, load order, change time) of
//! a capture; it is never stored or put into a URL. A build asks the cache-only path first (no index work), then the full
//! one. A call whose model the backend lost (`UNIT_VIEWER_MODEL_MISSING` or `_STALE`) drops the handle, rebuilds it once and
//! repeats.
//!
//! **Sessions.** A catalog opens the Rust helper session (cap 2, oldest evicted) under a new id and keeps the mods it was built
//! for there, so details can rebuild a lost model; a session that is not there has expired.
use serde_json::{json, Value};
use whmm_core::sha256::sha256_hex;

use super::capture::{Feature, FeatureCapture, ModArg};
use super::env::{error_of, failure_text, forward_json, monotonic_ms, with_fields, AppEnv, RealEnv};
use super::handles::{DegradedState, EnsureEnv, FeatureHandle, Stored};
use super::inputs::{Fut, PreparedInputs};
use crate::app::folders::node_join;
use crate::app::state::AppState;
use crate::error::CommandError;
use crate::registry::json_text;
use crate::unit_viewer::{
    self as model, UnitViewerBuildArgs, UnitViewerBuildResult, UnitViewerCatalogArgs, UnitViewerDetailsArgs, UnitViewerModArg,
    UnitViewerLookChangesArgs, UnitViewerLookSidesArgs, UnitViewerModVariantsArgs, UnitViewerSignatureArgs,
};
use crate::visuals_session::{
    self as session, UnitViewerAssetsResolveArgs, UnitViewerAssetsResolveResult, UnitViewerBinClipsArgs,
    UnitViewerHelperSessionOpenArgs, UnitViewerSkeletonAnimArgs, UnitViewerVmdCatalogArgs,
};

pub(crate) const EXPIRED: &str = "Unit Viewer session expired";
const MODEL_MISSING: &str = "UNIT_VIEWER_MODEL_MISSING";
const MODEL_STALE: &str = "UNIT_VIEWER_MODEL_STALE";
const VARIANTS_MISSING: &str = "UNIT_VIEWER_VARIANTS_MISSING";

/// The model of the backend, as the app knows it.
#[derive(Debug, Clone)]
pub(crate) struct UnitViewerHandle {
    pub key: String,
    pub signature: String,
    /// The icon registry generation the stat icon URLs of this build carry (the backend registered the icons).
    pub icon_generation: u32,
    pub degraded: DegradedState,
}

impl FeatureHandle for UnitViewerHandle {
    fn key(&self) -> &str {
        &self.key
    }
    fn degraded_state(&self) -> &DegradedState {
        &self.degraded
    }
    fn degraded_state_mut(&mut self) -> &mut DegradedState {
        &mut self.degraded
    }
}

/// `getUnitViewerHandleKey`: the SHA-256 of a canonical text of the capture's game, language, data folder and mods. The same
/// inputs give the same key; the game, language, folder, a mod path, a load order or a change time giving another.
pub(crate) fn handle_key(capture: &FeatureCapture) -> String {
    let mods: Vec<Value> = capture
        .sorted_mods
        .iter()
        .map(|m| json!({ "lastChangedLocal": m.last_changed_local, "loadOrder": m.load_order, "path": m.path }))
        .collect();
    let canonical = json!({
        "dataFolder": capture.data_folder,
        "enabledMods": mods,
        "game": capture.game,
        "language": capture.current_language.clone().unwrap_or_default(),
    });
    sha256_hex(canonical.to_string().as_bytes())
}

/// The message of a failed call (`error.message`): the `CommandError` text itself.
fn message_of(error: &CommandError, fallback: &str) -> String {
    if error.message.is_empty() {
        fallback.to_owned()
    } else {
        error.message.clone()
    }
}

fn is_model_gone(error: &CommandError) -> bool {
    error.code == MODEL_MISSING || error.code == MODEL_STALE
}

/// A unit's details: the unit as the JSON the renderer parses and the pack paths of its icons.
pub(crate) struct UnitDetails {
    pub unit: String,
    pub icon_paths: Vec<String>,
}

/// A unit's per mod variants: the object the renderer parses (without the icons) and the pack paths of its icons.
pub(crate) struct ModVariants {
    pub json: String,
    pub icon_paths: Vec<String>,
}

/// The looks of one unit per side of "Visualize by mod": the answer's `vanilla`, `final` and `mods`.
pub(crate) struct LookSides {
    pub vanilla: Value,
    pub last: Value,
    /// The pack path and the look (absent: no such unit with this mod alone).
    pub mods: Vec<(String, Option<Value>)>,
}

/// The backend commands the Unit Viewer members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait UnitViewerCommands: AppEnv {
    fn unit_viewer_build(&self, args: UnitViewerBuildArgs) -> Fut<'_, Result<UnitViewerBuildResult, CommandError>>;
    fn unit_viewer_parts(&self, args: UnitViewerSignatureArgs) -> Fut<'_, Result<String, CommandError>>;
    fn unit_viewer_catalog(&self, args: UnitViewerCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
    fn unit_viewer_details(&self, args: UnitViewerDetailsArgs) -> Fut<'_, Result<Option<UnitDetails>, CommandError>>;
    fn unit_viewer_mod_variants(&self, args: UnitViewerModVariantsArgs) -> Fut<'_, Result<Option<ModVariants>, CommandError>>;
    fn unit_viewer_look_changes(&self, args: UnitViewerLookChangesArgs) -> Fut<'_, Result<String, CommandError>>;
    fn unit_viewer_look_sides(&self, args: UnitViewerLookSidesArgs) -> Fut<'_, Result<Option<LookSides>, CommandError>>;
    fn unit_viewer_assets_resolve(
        &self,
        args: UnitViewerAssetsResolveArgs,
    ) -> Fut<'_, Result<UnitViewerAssetsResolveResult, CommandError>>;
    fn unit_viewer_vmd_catalog(&self, args: UnitViewerVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
    fn unit_viewer_bin_clips(&self, args: UnitViewerBinClipsArgs) -> Fut<'_, Result<String, CommandError>>;
    fn unit_viewer_skeleton_anim(&self, args: UnitViewerSkeletonAnimArgs) -> Fut<'_, Result<String, CommandError>>;
}

impl UnitViewerCommands for RealEnv {
    fn unit_viewer_build(&self, args: UnitViewerBuildArgs) -> Fut<'_, Result<UnitViewerBuildResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| model::unit_viewer_build(ctx, args)))
    }

    fn unit_viewer_parts(&self, args: UnitViewerSignatureArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::unit_viewer_parts(ctx, args).await?) }))
    }

    fn unit_viewer_catalog(&self, args: UnitViewerCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::unit_viewer_catalog(ctx, args).await?) }))
    }

    fn unit_viewer_details(&self, args: UnitViewerDetailsArgs) -> Fut<'_, Result<Option<UnitDetails>, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move {
            let Some(details) = model::unit_viewer_details(ctx, args).await? else { return Ok(None) };
            Ok(Some(UnitDetails { unit: json_text(&details.unit)?, icon_paths: details.icon_paths }))
        }))
    }

    fn unit_viewer_mod_variants(&self, args: UnitViewerModVariantsArgs) -> Fut<'_, Result<Option<ModVariants>, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move {
            let Some(variants) = model::unit_viewer_mod_variants(ctx, args).await? else { return Ok(None) };
            Ok(Some(ModVariants { json: json_text(&variants)?, icon_paths: variants.icon_paths }))
        }))
    }

    fn unit_viewer_look_changes(&self, args: UnitViewerLookChangesArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::unit_viewer_look_changes(ctx, args).await?) }))
    }

    fn unit_viewer_look_sides(&self, args: UnitViewerLookSidesArgs) -> Fut<'_, Result<Option<LookSides>, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move {
            let Some(sides) = model::unit_viewer_look_sides(ctx, args).await? else { return Ok(None) };
            let json = |value: &_| serde_json::to_value(value).map_err(|e| CommandError::internal(e.to_string()));
            Ok(Some(LookSides {
                vanilla: json(&sides.vanilla)?,
                last: json(&sides.last)?,
                mods: sides
                    .mods
                    .into_iter()
                    .map(|side| Ok((side.path, side.look.as_ref().map(json).transpose()?)))
                    .collect::<Result<_, CommandError>>()?,
            }))
        }))
    }

    fn unit_viewer_assets_resolve(
        &self,
        args: UnitViewerAssetsResolveArgs,
    ) -> Fut<'_, Result<UnitViewerAssetsResolveResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| session::unit_viewer_assets_resolve(ctx, args)))
    }

    fn unit_viewer_vmd_catalog(&self, args: UnitViewerVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&session::unit_viewer_vmd_catalog(ctx, args).await?) }))
    }

    fn unit_viewer_bin_clips(&self, args: UnitViewerBinClipsArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&session::unit_viewer_bin_clips(ctx, args).await?) }))
    }

    fn unit_viewer_skeleton_anim(&self, args: UnitViewerSkeletonAnimArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&session::unit_viewer_skeleton_anim(ctx, args).await?) }))
    }
}

/// `buildUnitViewerBuildArgs`: the prepared inputs plus the mods in the reverse of the sorted order (the first sorted mod wins)
/// and the finished model cache beside the core cache.
fn build_args(inputs: PreparedInputs, sorted_mods: &[ModArg], cache_only: bool) -> UnitViewerBuildArgs {
    let PreparedInputs {
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        cache_path,
        app_version,
    } = inputs;
    UnitViewerBuildArgs {
        model_cache_path: node_join(&[&cache_path, "..", &format!("model-cache-{game}.bin")]),
        game,
        language,
        schema_path,
        db_pack_path,
        vanilla_table_pack_paths,
        vanilla_db_cache_path,
        vanilla_loc_cache_path,
        vanilla_pack_index,
        vanilla_pack_paths,
        mods: sorted_mods
            .iter()
            .rev()
            .map(|m| UnitViewerModArg { path: m.path.clone(), load_order: m.load_order, last_changed_local: m.last_changed_local })
            .collect(),
        cache_only: cache_only.then_some(true),
        cache_path,
        app_version,
    }
}

impl AppState {
    /// The current game and the Warhammer 3 data folder (`appData.gamesToGameFolderPaths.wh3.dataFolder`).
    fn unit_viewer_availability(&self) -> (String, Option<String>) {
        self.read(|inner| (super::capture::game_of(inner), super::capture::folder_of(inner, "wh3")))
    }

    /// The facts `getUnitViewerAssetPackPaths` and the helper session read: the current game, its data folder, the vanilla pack
    /// names and the Warhammer 3 data folder.
    fn unit_viewer_helper_inputs(&self) -> (String, String, Vec<String>, String) {
        self.read(|inner| {
            let game = super::capture::game_of(inner);
            let data_folder = super::capture::folder_of(inner, &game).unwrap_or_default();
            let wh3_folder = super::capture::folder_of(inner, "wh3").unwrap_or_default();
            (game, data_folder, inner.all_vanilla_pack_names.clone(), wh3_folder)
        })
    }

    pub(crate) fn asset_url_base(&self) -> String {
        self.facts().map(|facts| facts.asset_url_base.trim_end_matches('/').to_owned()).unwrap_or_default()
    }
}

/// `getUnitViewerAssetPackPaths`: the vanilla packs in the game's order without the audio, movies, terrain and tile ones,
/// then the mods in the reverse of the sorted order (last wins).
pub(crate) fn asset_pack_paths(wh3_folder: &str, pack_names: &[String], sorted_mods: &[ModArg]) -> Vec<String> {
    pack_names
        .iter()
        .filter(|name| !(name.starts_with("audio_") || name.starts_with("movies") || name.starts_with("terrain") || name.starts_with("tile")))
        .map(|name| node_join(&[wh3_folder, name]))
        .chain(sorted_mods.iter().rev().map(|m| m.path.clone()))
        .collect()
}

pub(crate) struct UnitViewer<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn UnitViewerCommands,
}

impl UnitViewer<'_> {
    /// The handle for the mods: the key and the capture are made in this tick, before anything is awaited or queued.
    async fn ensure_handle(&self, mods: &[ModArg]) -> Result<Stored<UnitViewerHandle>, CommandError> {
        let (game, wh3_folder) = self.state.unit_viewer_availability();
        if game != "wh3" {
            return Err(CommandError::internal("Unit Viewer is available only for Warhammer 3"));
        }
        if wh3_folder.is_none() {
            return Err(CommandError::internal("Warhammer 3 data folder is not configured"));
        }
        let capture = self.capture(mods)?;
        let key = handle_key(&capture);
        let state = self.state;
        let captured = capture.clone();
        let confirmed_now = move || state.confirmed_index_number_now();
        // The captured request decides once queued: its stamp counts only while its game and folder are still current.
        let confirmed_captured = move || {
            let current = state.read(|inner| (super::capture::game_of(inner), super::capture::folder_of(inner, &captured.game)));
            if current.0 == captured.game && current.1.as_deref() == Some(captured.data_folder.as_str()) {
                state.confirmed_index_number(&captured.request)
            } else {
                None
            }
        };
        let env = EnsureEnv { now: &monotonic_ms, confirmed_now: &confirmed_now, confirmed_captured: &confirmed_captured };
        self.state.feature.unit_viewer.ensure(&key, &env, capture, |capture| self.build_handle(key.clone(), capture)).await
    }

    fn capture(&self, mods: &[ModArg]) -> Result<FeatureCapture, CommandError> {
        let args = super::capture::FeatureCaptureArgs { feature: Feature::UnitViewer, mods: mods.to_vec() };
        self.state
            .capture_feature(&args)
            .map_err(CommandError::internal)?
            .ok_or_else(|| CommandError::internal("Warhammer 3 data folder is not configured"))
    }

    /// The build of a handle: the finished model on disk first (no index work), then the full build from the capture.
    async fn build_handle(&self, key: String, capture: FeatureCapture) -> Result<UnitViewerHandle, CommandError> {
        let quick = self.state.prepare_feature(self.env.ops(), &capture, true).await?;
        let mut answer = self.run_build(quick.inputs, &capture, true).await?;
        let mut confirmation = None;
        if !answer.ready {
            let full = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
            confirmation = full.confirmation;
            answer = self.run_build(full.inputs, &capture, false).await?;
        }
        Ok(UnitViewerHandle {
            key,
            signature: answer.signature,
            icon_generation: answer.icon_generation,
            degraded: DegradedState::of(answer.degraded, confirmation, monotonic_ms()),
        })
    }

    async fn run_build(&self, inputs: PreparedInputs, capture: &FeatureCapture, cache_only: bool) -> Result<UnitViewerBuildResult, CommandError> {
        self.env.unit_viewer_build(build_args(inputs, &capture.sorted_mods, cache_only)).await
    }

    /// Runs a call against the model for `mods`; a model the backend lost is rebuilt once and the call repeated.
    async fn run_call<T, F>(&self, mods: &[ModArg], call: impl Fn(UnitViewerHandle) -> F) -> Result<T, CommandError>
    where
        F: std::future::Future<Output = Result<T, CommandError>>,
    {
        let stored = self.ensure_handle(mods).await?;
        match call(stored.handle.clone()).await {
            Err(error) if is_model_gone(&error) => {
                self.state.feature.unit_viewer.drop_if(stored.serial);
                let again = self.ensure_handle(mods).await?;
                call(again.handle).await
            }
            other => other,
        }
    }

    /// `getVisualsUnitParts`.
    pub(crate) async fn parts(&self, mods: Vec<ModArg>) -> String {
        let result = self
            .run_call(&mods, |handle| self.env.unit_viewer_parts(UnitViewerSignatureArgs { signature: handle.signature }))
            .await;
        match result {
            Ok(text) => with_fields(r#"{"success":true"#, &text),
            Err(error) => failure_text(&message_of(&error, "Failed to load units")),
        }
    }

    /// `getUnitViewerCatalog`.
    pub(crate) async fn catalog(&self, mods: Vec<ModArg>) -> String {
        match self.catalog_inner(&mods).await {
            Ok(text) => text,
            Err(error) => {
                log::error!("Failed to build Unit Viewer catalog: {error}");
                failure_text(&message_of(&error, "Failed to load units"))
            }
        }
    }

    async fn catalog_inner(&self, mods: &[ModArg]) -> Result<String, CommandError> {
        let text = self
            .run_call(mods, |handle| {
                self.env.unit_viewer_catalog(UnitViewerCatalogArgs { signature: handle.signature, icon_generation: handle.icon_generation })
            })
            .await?;
        let session_id = whmm_native_patches::helper::host::random_uuid();
        // The Rust helper session behind the four preview helpers (vmd catalog, bin clips, skeleton, masks), under the
        // game and folders of this moment. The index is resolved from a fresh request, after the build.
        let (game, data_folder, pack_names, wh3_folder) = self.state.unit_viewer_helper_inputs();
        let request = self.state.capture_index_request().map_err(CommandError::internal)?;
        let resolution = self.state.resolve_index(self.env.ops(), &request, true).await;
        self.env.open_uv_session(
            UnitViewerHelperSessionOpenArgs {
                session_id: session_id.clone(),
                game,
                asset_pack_paths: asset_pack_paths(&wh3_folder, &pack_names, mods),
                vanilla_pack_names: pack_names,
                data_folder,
                vanilla_pack_index: resolution.arg,
            },
            mods.to_vec(),
        )?;
        let head = format!(r#"{{"success":true,"sessionId":{}"#, serde_json::to_string(&session_id).unwrap_or_default());
        Ok(with_fields(&head, &text))
    }

    /// `getUnitViewerDetails`.
    pub(crate) async fn details(&self, session_id: &str, unit_key: &str) -> String {
        match self.details_inner(session_id, unit_key).await {
            Ok(text) => text,
            Err(error) => failure_text(&message_of(&error, "Failed to load unit")),
        }
    }

    async fn details_inner(&self, session_id: &str, unit_key: &str) -> Result<String, CommandError> {
        let Some(mods) = self.env.uv_session_mods(session_id) else { return Ok(failure_text(EXPIRED)) };
        let details = self
            .run_call(&mods, |handle| {
                self.env.unit_viewer_details(UnitViewerDetailsArgs { signature: handle.signature, unit_key: unit_key.to_owned() })
            })
            .await?;
        let Some(details) = details else { return Ok(failure_text(&format!("Unit {unit_key} was not found"))) };
        // Warmed in one pass over the packs rather than one request per icon, then handed over as URLs the protocol serves
        // straight from that session cache.
        let (resolved, expired) = self.resolve_assets(session_id, &details.icon_paths, false).await?;
        if expired {
            return Ok(failure_text(EXPIRED));
        }
        let icons = self.icon_urls(session_id, &resolved);
        Ok(format!(r#"{{"success":true,"unit":{},"icons":{icons}}}"#, details.unit))
    }

    /// The `icons` object: the asset URL of each path.
    fn icon_urls(&self, session_id: &str, paths: &[String]) -> String {
        let base = self.state.asset_url_base();
        let mut icons = String::from("{");
        for (index, path) in paths.iter().enumerate() {
            if index > 0 {
                icons.push(',');
            }
            icons.push_str(&serde_json::to_string(path).unwrap_or_default());
            icons.push(':');
            icons.push_str(&serde_json::to_string(&whmm_features::asset_url::unit_asset_url_with(&base, session_id, path)).unwrap_or_default());
        }
        icons.push('}');
        icons
    }

    /// `getUnitViewerModVariants`.
    pub(crate) async fn mod_variants(&self, session_id: &str, unit_key: &str) -> String {
        match self.mod_variants_inner(session_id, unit_key).await {
            Ok(text) => text,
            Err(error) => failure_text(&message_of(&error, "Failed to load unit")),
        }
    }

    async fn mod_variants_inner(&self, session_id: &str, unit_key: &str) -> Result<String, CommandError> {
        let Some(mods) = self.env.uv_session_mods(session_id) else { return Ok(failure_text(EXPIRED)) };
        let mods_ref = &mods;
        let variants = self
            .run_call(&mods, |handle| async move {
                let mut args = UnitViewerModVariantsArgs {
                    signature: handle.signature,
                    unit_key: unit_key.to_owned(),
                    build: None,
                };
                match self.env.unit_viewer_mod_variants(args.clone()).await {
                    // The tables are not loaded yet: the full inputs of a build, which a hit on the model cache skipped.
                    Err(error) if error.code == VARIANTS_MISSING => {
                        let capture = self.capture(mods_ref)?;
                        let full = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
                        args.build = Some(build_args(full.inputs, &capture.sorted_mods, false));
                        self.env.unit_viewer_mod_variants(args).await
                    }
                    other => other,
                }
            })
            .await?;
        let Some(variants) = variants else { return Ok(failure_text(&format!("Unit {unit_key} was not found"))) };
        let (resolved, expired) = self.resolve_assets(session_id, &variants.icon_paths, false).await?;
        if expired {
            return Ok(failure_text(EXPIRED));
        }
        let icons = self.icon_urls(session_id, &resolved);
        let text = with_fields(r#"{"success":true"#, &variants.json);
        Ok(format!(r#"{},"icons":{icons}}}"#, &text[..text.len() - 1]))
    }

    /// `getUnitViewerLookChanges`: per existing unit the mods that change its look.
    pub(crate) async fn look_changes(&self, session_id: &str) -> String {
        match self.look_changes_inner(session_id).await {
            Ok(text) => text,
            Err(error) => {
                log::warn!("Unit Viewer look scan failed: {error}");
                failure_text(&message_of(&error, "Failed to find changed units"))
            }
        }
    }

    async fn look_changes_inner(&self, session_id: &str) -> Result<String, CommandError> {
        let Some(mods) = self.env.uv_session_mods(session_id) else { return Ok(failure_text(EXPIRED)) };
        let (_, _, _, wh3_folder) = self.state.unit_viewer_helper_inputs();
        let (mods_ref, wh3) = (&mods, wh3_folder.as_str());
        let changes = self
            .run_call(&mods, |handle| async move {
                let capture = self.capture(mods_ref)?;
                let mut args = UnitViewerLookChangesArgs {
                    signature: handle.signature,
                    game: capture.game.clone(),
                    game_data: wh3.to_owned(),
                    user_data: capture.request.user_data_path.clone(),
                    mod_paths: capture.sorted_mods.iter().rev().map(|m| m.path.clone()).collect(),
                    build: None,
                };
                match self.env.unit_viewer_look_changes(args.clone()).await {
                    Err(error) if error.code == VARIANTS_MISSING => {
                        args.build = Some(self.full_build_args(mods_ref).await?);
                        self.env.unit_viewer_look_changes(args).await
                    }
                    other => other,
                }
            })
            .await?;
        Ok(format!(r#"{{"success":true,"units":{changes}}}"#))
    }

    /// The build arguments with which the tables of the mods can be loaded.
    async fn full_build_args(&self, mods: &[ModArg]) -> Result<UnitViewerBuildArgs, CommandError> {
        let capture = self.capture(mods)?;
        let full = self.state.prepare_feature(self.env.ops(), &capture, false).await?;
        Ok(build_args(full.inputs, &capture.sorted_mods, false))
    }

    /// `getUnitViewerLookSides`: the unit from vanilla, from all mods and from each of `mod_paths` alone, each with a
    /// side session over its own packs.
    pub(crate) async fn look_sides(&self, session_id: &str, unit_key: &str, mod_paths: Vec<String>) -> String {
        match self.look_sides_inner(session_id, unit_key, mod_paths).await {
            Ok(text) => text,
            Err(error) => failure_text(&message_of(&error, "Failed to load unit")),
        }
    }

    async fn look_sides_inner(
        &self,
        session_id: &str,
        unit_key: &str,
        mod_paths: Vec<String>,
    ) -> Result<String, CommandError> {
        let Some(mods) = self.env.uv_session_mods(session_id) else { return Ok(failure_text(EXPIRED)) };
        let (mods_ref, paths) = (&mods, &mod_paths);
        let sides = self
            .run_call(&mods, |handle| async move {
                let mut args = UnitViewerLookSidesArgs {
                    signature: handle.signature,
                    unit_key: unit_key.to_owned(),
                    mod_paths: paths.clone(),
                    build: None,
                };
                match self.env.unit_viewer_look_sides(args.clone()).await {
                    Err(error) if error.code == VARIANTS_MISSING => {
                        args.build = Some(self.full_build_args(mods_ref).await?);
                        self.env.unit_viewer_look_sides(args).await
                    }
                    other => other,
                }
            })
            .await?;
        let Some(sides) = sides else { return Ok(failure_text(&format!("Unit {unit_key} was not found"))) };

        let (_, _, pack_names, wh3_folder) = self.state.unit_viewer_helper_inputs();
        let sorted = self.capture(&mods)?.sorted_mods;
        // one session per pack set, whatever unit is shown
        let side = |name: &str, side_mods: Vec<ModArg>, look: Option<Value>| {
            let child = format!("{session_id}-look-{}", &sha256_hex(name.as_bytes())[..16]);
            let packs = asset_pack_paths(&wh3_folder, &pack_names, &side_mods);
            if !self.env.open_uv_child_session(session_id, &child, packs, side_mods) {
                return None;
            }
            let mut answer = look.unwrap_or_else(|| json!({}));
            answer["sessionId"] = Value::String(child);
            Some(answer)
        };
        let Some(vanilla) = side("vanilla", Vec::new(), Some(sides.vanilla)) else { return Ok(failure_text(EXPIRED)) };
        let Some(last) = side("final", sorted.clone(), Some(sides.last)) else { return Ok(failure_text(EXPIRED)) };
        let mut alone = Vec::with_capacity(sides.mods.len());
        for (path, look) in sides.mods {
            let missing = look.is_none();
            let own: Vec<ModArg> = sorted.iter().filter(|m| m.path == path).cloned().collect();
            let Some(mut answer) = side(&path, own, look) else { return Ok(failure_text(EXPIRED)) };
            answer["path"] = Value::String(path);
            if missing {
                answer["missing"] = Value::Bool(true);
            }
            alone.push(answer);
        }
        Ok(json!({ "success": true, "vanilla": vanilla, "final": last, "mods": alone }).to_string())
    }

    /// `resolveUnitViewerAssetsNative`: the spellings that resolve, and whether the session has expired.
    async fn resolve_assets(&self, session_id: &str, paths: &[String], warm: bool) -> Result<(Vec<String>, bool), CommandError> {
        let args = UnitViewerAssetsResolveArgs { session_id: session_id.to_owned(), paths: paths.to_vec(), warm };
        let answer = self.env.unit_viewer_assets_resolve(args).await?;
        Ok((answer.resolved, answer.expired))
    }

    /// `prewarmUnitViewerAssets`.
    pub(crate) async fn prewarm(&self, session_id: &str, paths: Vec<String>) -> String {
        let result: Result<String, CommandError> = async {
            if self.env.uv_session_mods(session_id).is_none() {
                return Ok(failure_text(EXPIRED));
            }
            let mut unique: Vec<String> = Vec::with_capacity(paths.len());
            for path in paths {
                if !unique.contains(&path) {
                    unique.push(path);
                }
            }
            let (resolved, expired) = self.resolve_assets(session_id, &unique, true).await?;
            if expired {
                return Ok(failure_text(EXPIRED));
            }
            Ok(format!(r#"{{"success":true,"resolved":{}}}"#, serde_json::to_string(&resolved).unwrap_or_default()))
        }
        .await;
        result.unwrap_or_else(|error| failure_text(&message_of(&error, "Failed to load assets")))
    }

    /// `getUnitViewerVariantMeshCatalog`.
    pub(crate) async fn vmd_catalog(&self, session_id: &str, asset_path: &str) -> String {
        const FALLBACK: &str = "Failed to resolve unit appearances";
        let args = UnitViewerVmdCatalogArgs { session_id: session_id.to_owned(), asset_path: Some(asset_path.to_owned()) };
        match self.env.unit_viewer_vmd_catalog(args).await {
            Ok(text) => forward_json(text, FALLBACK),
            Err(error) => failure_text(&message_of(&error, FALLBACK)),
        }
    }

    /// `getUnitViewerAnimationBinClips`: the backend's answer, with the handler's fallback text for an empty error.
    pub(crate) async fn bin_clips(&self, session_id: &str, table_name: &str, profile: Value) -> String {
        const FALLBACK: &str = "Failed to read animation table";
        let args = UnitViewerBinClipsArgs { session_id: session_id.to_owned(), table_name: Some(table_name.to_owned()), profile: Some(profile) };
        match self.env.unit_viewer_bin_clips(args).await {
            Ok(text) => settle(text, FALLBACK),
            Err(error) => failure_text(&message_of(&error, FALLBACK)),
        }
    }

    /// `getUnitViewerSkeletonAnim`.
    pub(crate) async fn skeleton_anim(&self, session_id: &str, asset_path: &str) -> String {
        const FALLBACK: &str = "Failed to read animation skeleton";
        let args = UnitViewerSkeletonAnimArgs { session_id: session_id.to_owned(), asset_path: Some(asset_path.to_owned()) };
        match self.env.unit_viewer_skeleton_anim(args).await {
            Ok(text) => settle(text, FALLBACK),
            Err(error) => failure_text(&message_of(&error, FALLBACK)),
        }
    }
}

/// A backend result `{success: true, ...}` as it is (its members are in the order the handler built them); a failure as
/// `{success:false, error}` with the fallback for an empty error.
fn settle(text: String, fallback: &str) -> String {
    if text.starts_with(r#"{"success":true"#) {
        return text;
    }
    let parsed: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    failure_text(&error_of(&parsed, fallback))
}
