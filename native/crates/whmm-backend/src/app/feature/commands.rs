//! Backend commands of the feature layer, for the TypeScript that still needs the vanilla caches and the confirmed index
//! (the adapters in `src/vanillaPackIndex/main.ts`, `src/vanillaCacheNative.ts`, `src/backend/featureInputs.ts`).
use serde::{Deserialize, Serialize};
use whmm_core::json::Json;

use super::capture::{FeatureCapture, IndexRequest};
use super::confirm::IndexResolution;
use super::inputs::PreparedFeature;
use crate::app::folders::node_join;
use crate::app::games;
use crate::app::state::AppState;
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;
use crate::vanilla_cache::VanillaDbCacheEnsureResult;
use crate::vanilla_loc_store::{LocFileOrder, VanillaLocCacheEnsureResult};

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppVanillaIndexResolveArgs {
    pub request: IndexRequest,
    /// `false` for the viewer's lookup: a failed save is not retried. Default: retry.
    #[serde(default)]
    #[specta(optional)]
    pub retry_failed_save: Option<bool>,
}

/// `resolveMainVanillaPackIndex`: ensures and opens the vanilla pack index for a captured request and records the
/// confirmation. Never fails: without a confirmed path the captured identity comes back alone.
#[specta::specta]
pub async fn app_vanilla_index_resolve(ctx: CommandContext, args: AppVanillaIndexResolveArgs) -> Result<IndexResolution, CommandError> {
    Ok(ctx.backend().app().resolve_vanilla_index(&args.request, args.retry_failed_save.unwrap_or(true)).await)
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppFeaturePrepareArgs {
    pub capture: FeatureCapture,
    pub cache_only: bool,
}

/// `prepareFeatureInputs`: the cache paths, the one index resolve and the table packs of a capture.
#[specta::specta]
pub async fn app_feature_prepare(ctx: CommandContext, args: AppFeaturePrepareArgs) -> Result<PreparedFeature, CommandError> {
    ctx.backend().app().prepare_feature(&args.capture, args.cache_only).await
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppVanillaDbCacheArgs {
    pub game: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppVanillaDbCacheEnsure {
    /// The confirmed cache file (`opened` or `built`) while the game did not change; `null` otherwise.
    pub path: Option<String>,
    pub result: VanillaDbCacheEnsureResult,
}

impl AppState {
    /// The data folder, schema file and user data folder `ensureNativeVanillaDbCache(game)` took from the app.
    fn db_cache_inputs(&self, game: &str) -> Result<(String, String, String), CommandError> {
        self.read(|inner| {
            let data_folder = inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get(game))
                .and_then(|paths| paths.get("dataFolder"))
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned();
            let facts = inner.facts.as_ref().ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
            let schema_file = games::schema_file_name(game).ok_or_else(|| CommandError::invalid_args(format!("Unsupported game {game}")))?;
            if facts.schema_dir.is_empty() && !data_folder.is_empty() {
                return Err(CommandError::internal("The schema folder is unknown (the shell did not report one; set WHMM_SCHEMA_DIR)"));
            }
            Ok((data_folder, node_join(&[&facts.schema_dir, schema_file]), facts.user_data_dir.clone()))
        })
    }
}

/// `ensureNativeVanillaDbCache(game)`: the vanilla DB cache of a game (the current one), confirmed and published by Rust.
/// No path means the caller reads the packs. A game switch while it runs cancels it.
#[specta::specta]
pub async fn app_vanilla_db_cache_ensure(ctx: CommandContext, args: AppVanillaDbCacheArgs) -> Result<AppVanillaDbCacheEnsure, CommandError> {
    let api = ctx.backend().app();
    let state = api.state();
    let (data_folder, schema_path, user_data_path) = state.db_cache_inputs(&args.game)?;
    let ops = super::inputs::RealOps { backend: ctx.backend().clone(), token: Some(ctx.cancel_token()) };
    let (path, result) = state.ensure_db_cache(&ops, &args.game, &data_folder, &schema_path, &user_data_path).await?;
    Ok(AppVanillaDbCacheEnsure { path, result })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppVanillaLocCacheArgs {
    pub game: String,
    /// The pack set in load order (the localisation packs, English first).
    pub pack_paths: Vec<String>,
    #[serde(default)]
    #[specta(optional)]
    pub order: Option<LocFileOrder>,
}

/// `ensureNativeVanillaLocCache`: the localisation cache of an explicit pack set. `path` is the confirmed file while the
/// cache generation did not move. Throws like the TypeScript did when a pack cannot be read or validated. Cancelled by
/// its request id and by a game switch.
#[specta::specta]
pub async fn app_vanilla_loc_cache_ensure(ctx: CommandContext, args: AppVanillaLocCacheArgs) -> Result<VanillaLocCacheEnsureResult, CommandError> {
    let api = ctx.backend().app();
    let state = api.state();
    let user_data_path = state
        .read(|inner| inner.facts.as_ref().map(|facts| facts.user_data_dir.clone()))
        .ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
    let ops = super::inputs::RealOps { backend: ctx.backend().clone(), token: Some(ctx.cancel_token()) };
    state.ensure_loc_cache(&ops, &args.game, args.pack_paths, args.order.unwrap_or(LocFileOrder::Gui), &user_data_path).await
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![app_vanilla_index_resolve, app_feature_prepare, app_vanilla_db_cache_ensure, app_vanilla_loc_cache_ensure]
}
