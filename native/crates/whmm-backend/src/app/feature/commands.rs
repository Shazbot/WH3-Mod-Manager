//! Backend commands of the feature layer, for the TypeScript that still needs the vanilla caches and the confirmed index
//! (the adapters in `src/vanillaPackIndex/main.ts`, `src/vanillaCacheNative.ts`, `src/backend/featureInputs.ts`).
use serde::{Deserialize, Serialize, Serializer};
use specta_typescript::Unknown;
use whmm_core::json::Json;
use whmm_features::{ancillaries::pending::AncillariesPendingRows, buildings::pending::BuildingsPendingRows};

use super::capture::{FeatureCapture, IndexRequest, ModArg};
use super::visuals::ExtractArgs;
use super::confirm::IndexResolution;
use super::inputs::PreparedFeature;
use crate::app::folders::node_join;
use crate::app::asset_url::serve_url;
use crate::app::commands::AppNoArgs;
use crate::app::feature::assets::AssetReply;
use crate::app::games;
use crate::app::state::AppState;
use crate::backend::CommandContext;
use super::SkillsWindowEvent;
use crate::app::generated_tables::{SaveKind, SaveResult};
use crate::{collect_buffer_commands, collect_commands};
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

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAssetServeArgs {
    /// The request URL as Electron's `protocol.handle` sees it (`whmm://<host>/<path>?<query>`).
    pub url: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAssetServeResult {
    /// 200 (bytes in attachment 0, or `filePath`), 404 or 500 (empty body; Rust logged it).
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub cache_control: Option<String>,
    /// Set instead of an attachment for a file the shell streams (the map images, up to ~100 MB).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub file_path: Option<String>,
}

/// The asset protocol of the Electron shell: resolves one `whmm://` URL. A buffer command (the body is attachment 0).
pub async fn app_asset_serve(
    ctx: CommandContext,
    args: AppAssetServeArgs,
    _buffers: Vec<Vec<u8>>,
) -> Result<(AppAssetServeResult, Vec<Vec<u8>>), CommandError> {
    let status = |status| AppAssetServeResult { status, mime: None, cache_control: None, file_path: None };
    Ok(match serve_url(&ctx.backend().app(), &args.url).await {
        AssetReply::Bytes { body, mime, cache_control } => (
            AppAssetServeResult { status: 200, mime: Some(mime), cache_control: Some(cache_control.to_owned()), file_path: None },
            vec![body.into_vec()],
        ),
        AssetReply::File { path, mime, cache_control } => (
            AppAssetServeResult {
                status: 200,
                mime: Some(mime.to_owned()),
                cache_control: Some(cache_control.to_owned()),
                file_path: Some(path.to_string_lossy().into_owned()),
            },
            Vec::new(),
        ),
        AssetReply::NotFound => (status(404), Vec::new()),
        AssetReply::Failed(_) => (status(500), Vec::new()),
    })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppIconEntry {
    /// The icon's path inside the pack (any spelling).
    pub path: String,
    pub mime_type: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppIconsRegisterArgs {
    /// One attachment per entry, in this order.
    pub icons: Vec<AppIconEntry>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppIconGeneration {
    /// The generation the URLs built afterwards carry.
    pub generation: u32,
}

/// `registerIconAssets`: registers icon bytes (last write wins) for the `whmm://icon` host. A buffer command: attachment
/// `i` is the bytes of `icons[i]`.
pub async fn app_icons_register(
    ctx: CommandContext,
    args: AppIconsRegisterArgs,
    buffers: Vec<Vec<u8>>,
) -> Result<(AppIconGeneration, Vec<Vec<u8>>), CommandError> {
    if buffers.len() != args.icons.len() {
        return Err(CommandError::invalid_args(format!("{} icons but {} attachments", args.icons.len(), buffers.len())));
    }
    let icons = args.icons.into_iter().zip(buffers).map(|(icon, bytes)| (icon.path, bytes, icon.mime_type)).collect();
    Ok((AppIconGeneration { generation: ctx.backend().app().register_icons(icons) }, Vec::new()))
}

/// `clearIconAssets`: drops every registered icon (a game switch).
#[specta::specta]
pub async fn app_icons_clear(ctx: CommandContext, _args: AppNoArgs) -> Result<AppIconGeneration, CommandError> {
    Ok(AppIconGeneration { generation: ctx.backend().app().clear_icons() })
}

// ---------------------------------------------------------------------------------------------------------------
// The Unit Viewer and Visuals members (T3c). Every command answers the final JSON text of its member; the Electron adapters
// forward it (or parse the small answers), the Tauri shell has its own commands over the same `AppApi` methods.

/// The final JSON text of a member, sent as the command's result itself (not as a JSON string holding it): the Electron
/// adapters forward the wire text of the large answers without parsing or unescaping them, and parse the small ones.
#[derive(Debug, Clone, specta::Type)]
pub struct JsonText(#[specta(type = Unknown)] pub String);

impl Serialize for JsonText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let raw = serde_json::value::RawValue::from_string(self.0.clone()).map_err(serde::ser::Error::custom)?;
        raw.serialize(serializer)
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppModsArgs {
    /// In `sortByNameAndLoadOrder` order (the caller sorts).
    pub mods: Vec<ModArg>,
}

/// The pending rows travel as the engines' ordered `JsObject`s: the table order decides the order of the row issues.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsCatalogArgs {
    pub mods: Vec<ModArg>,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAncillariesCatalogArgs {
    pub mods: Vec<ModArg>,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsRegionArgs {
    pub mods: Vec<ModArg>,
    #[specta(type = Unknown)]
    pub query: serde_json::Value,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBuildingsCaiArgs {
    pub mods: Vec<ModArg>,
    pub chain_key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<BuildingsPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppAncillariesDetailArgs {
    pub mods: Vec<ModArg>,
    pub key: String,
    #[serde(default)]
    #[specta(optional)]
    pub pending_rows: Option<AncillariesPendingRows>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppEsfMapArgs {
    pub mods: Vec<ModArg>,
    #[serde(default)]
    #[specta(optional)]
    pub campaign: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppUnitViewerDetailsArgs {
    pub session_id: String,
    pub unit_key: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSessionPathArgs {
    pub session_id: String,
    /// A missing or null path is the empty one (`assetPath || ""`).
    #[serde(default)]
    #[specta(optional)]
    pub asset_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppBinClipsArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub table_name: Option<String>,
    /// Any JSON value as the renderer sent it (an absent one is `ground`; `null` and other values are the backend's to refuse).
    #[serde(default, deserialize_with = "crate::visuals_session::present")]
    #[specta(optional, type = Unknown)]
    pub profile: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppPrewarmArgs {
    pub session_id: String,
    pub asset_paths: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppReadVmdArgs {
    pub session_id: String,
    pub file_name: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSearchVisualsArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub query: Option<String>,
    /// Any JSON value: the backend reads it like the handler's JavaScript did (numeric strings work, null is the default).
    #[serde(default)]
    #[specta(optional, type = Unknown)]
    pub offset: Option<serde_json::Value>,
    #[serde(default)]
    #[specta(optional, type = Unknown)]
    pub limit: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppOpenInAssetEditorArgs {
    pub session_id: String,
    pub pack_internal_path: String,
    pub mode: String,
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSubtypeArgs {
    pub subtype: String,
    pub subtype_index: u32,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSkillsForSubtypeArgs {
    pub subtype: String,
    pub subtype_index: u32,
    #[serde(default)]
    #[specta(optional)]
    pub request_id: Option<String>,
    /// The sorted enabled mods a model is built for when there is none; absent: the app state's.
    #[serde(default)]
    #[specta(optional)]
    pub enabled_mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSkillsCreateTreeArgs {
    pub subtype: String,
    #[serde(default)]
    #[specta(optional)]
    pub enabled_mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct AppSkillsWindowArgs {
    pub event: SkillsWindowEvent,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSaveSkillsArgs {
    /// `JSON.stringify` of the renderer's payload.
    pub data_json: String,
    /// `Date.now()`.
    pub now_ms: f64,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppSaveTechnologyArgs {
    /// `JSON.stringify` of the renderer's payload.
    pub data_json: String,
    /// `Date.now()`.
    pub now_ms: f64,
    /// The sorted enabled mods; absent: the app state's.
    #[serde(default)]
    #[specta(optional)]
    pub mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Default, Deserialize, specta::Type)]
pub struct AppTechArgs {
    #[serde(default)]
    #[specta(optional)]
    pub mods: Option<Vec<ModArg>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppTechTreeArgs {
    pub set_key: String,
    #[serde(default)]
    #[specta(optional)]
    pub mods: Option<Vec<ModArg>>,
}

fn json_or_null(text: Option<String>) -> JsonText {
    JsonText(text.unwrap_or_else(|| "null".to_owned()))
}

#[specta::specta]
pub async fn app_skills_request_data(ctx: CommandContext, args: AppModsArgs) -> Result<(), CommandError> {
    ctx.backend().app().skills_request_data(args.mods).await
}

#[specta::specta]
pub async fn app_skills_show_cached(ctx: CommandContext, args: AppModsArgs) -> Result<bool, CommandError> {
    ctx.backend().app().skills_show_cached(args.mods).await
}

#[specta::specta]
pub async fn app_skills_for_subtype(ctx: CommandContext, args: AppSkillsForSubtypeArgs) -> Result<(), CommandError> {
    ctx.backend()
        .app()
        .skills_for_subtype(&args.subtype, args.subtype_index, args.request_id.as_deref(), args.enabled_mods)
        .await
}

#[specta::specta]
pub async fn app_skills_prefetch(ctx: CommandContext, args: AppSubtypeArgs) -> Result<JsonText, CommandError> {
    Ok(json_or_null(ctx.backend().app().skills_prefetch(&args.subtype, args.subtype_index).await))
}

#[specta::specta]
pub async fn app_skills_set_selection(ctx: CommandContext, args: AppSubtypeArgs) -> Result<(), CommandError> {
    ctx.backend().app().skills_set_selection(&args.subtype, args.subtype_index);
    Ok(())
}

#[specta::specta]
pub async fn app_skills_create_tree(ctx: CommandContext, args: AppSkillsCreateTreeArgs) -> Result<(), CommandError> {
    ctx.backend().app().skills_create_tree(&args.subtype, args.enabled_mods).await
}

#[specta::specta]
pub async fn app_skills_editor_data(ctx: CommandContext, _args: AppNoArgs) -> Result<JsonText, CommandError> {
    Ok(json_or_null(ctx.backend().app().skills_editor_data_text().await?))
}

#[specta::specta]
pub async fn app_skills_window(ctx: CommandContext, args: AppSkillsWindowArgs) -> Result<(), CommandError> {
    ctx.backend().app().skills_window(args.event);
    Ok(())
}

#[specta::specta]
pub async fn app_save_skills_pack(ctx: CommandContext, args: AppSaveSkillsArgs) -> Result<SaveResult, CommandError> {
    Ok(ctx.backend().app().save_skills(SaveKind::Pack, args.data_json, args.now_ms).await)
}

#[specta::specta]
pub async fn app_save_skills_changes(ctx: CommandContext, args: AppSaveSkillsArgs) -> Result<SaveResult, CommandError> {
    Ok(ctx.backend().app().save_skills(SaveKind::Changes, args.data_json, args.now_ms).await)
}

#[specta::specta]
pub async fn app_tech_node_sets(ctx: CommandContext, args: AppTechArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().tech_node_sets_text(args.mods).await?))
}

#[specta::specta]
pub async fn app_tech_tree(ctx: CommandContext, args: AppTechTreeArgs) -> Result<JsonText, CommandError> {
    Ok(json_or_null(ctx.backend().app().tech_tree_text(&args.set_key, args.mods).await?))
}

#[specta::specta]
pub async fn app_tech_model_key(ctx: CommandContext, args: AppTechArgs) -> Result<Option<String>, CommandError> {
    ctx.backend().app().tech_model_key(args.mods).await
}

#[specta::specta]
pub async fn app_tech_catalog(ctx: CommandContext, args: AppTechArgs) -> Result<JsonText, CommandError> {
    Ok(json_or_null(ctx.backend().app().tech_catalog_text(args.mods).await?))
}

#[specta::specta]
pub async fn app_save_technology_pack(
    ctx: CommandContext,
    args: AppSaveTechnologyArgs,
) -> Result<SaveResult, CommandError> {
    Ok(ctx.backend().app().save_technology(SaveKind::Pack, args.data_json, args.now_ms, args.mods).await)
}

#[specta::specta]
pub async fn app_save_technology_changes(
    ctx: CommandContext,
    args: AppSaveTechnologyArgs,
) -> Result<SaveResult, CommandError> {
    Ok(ctx.backend().app().save_technology(SaveKind::Changes, args.data_json, args.now_ms, args.mods).await)
}

/// `getVisualsUnitsData`.
#[specta::specta]
pub async fn app_get_visuals_units_data(ctx: CommandContext, args: AppModsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().visuals_units_data_text(args.mods).await))
}

/// `getVisualsUnitParts`.
#[specta::specta]
pub async fn app_get_visuals_unit_parts(ctx: CommandContext, args: AppModsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_parts_text(args.mods).await))
}

/// `getUnitViewerCatalog`.
#[specta::specta]
pub async fn app_get_unit_viewer_catalog(ctx: CommandContext, args: AppModsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_catalog_text(args.mods).await))
}

/// `getUnitViewerDetails`.
#[specta::specta]
pub async fn app_get_unit_viewer_details(ctx: CommandContext, args: AppUnitViewerDetailsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_details_text(&args.session_id, &args.unit_key).await))
}

/// `getUnitViewerAnimationBinClips`.
#[specta::specta]
pub async fn app_get_unit_viewer_animation_bin_clips(ctx: CommandContext, args: AppBinClipsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_bin_clips_text(&args.session_id, args.table_name.as_deref().unwrap_or(""), args.profile).await))
}

/// `getUnitViewerSkeletonAnim`.
#[specta::specta]
pub async fn app_get_unit_viewer_skeleton_anim(ctx: CommandContext, args: AppSessionPathArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_skeleton_anim_text(&args.session_id, args.asset_path.as_deref().unwrap_or("")).await))
}

/// `getUnitViewerVariantMeshCatalog`.
#[specta::specta]
pub async fn app_get_unit_viewer_variant_mesh_catalog(ctx: CommandContext, args: AppSessionPathArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_vmd_catalog_text(&args.session_id, args.asset_path.as_deref().unwrap_or("")).await))
}

/// `getVisualsVariantMeshCatalog`.
#[specta::specta]
pub async fn app_get_visuals_variant_mesh_catalog(ctx: CommandContext, args: AppSessionPathArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().visuals_vmd_catalog_text(&args.session_id, args.asset_path.as_deref().unwrap_or("")).await))
}

/// `prewarmUnitViewerAssets`.
#[specta::specta]
pub async fn app_prewarm_unit_viewer_assets(ctx: CommandContext, args: AppPrewarmArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().unit_viewer_prewarm_text(&args.session_id, args.asset_paths).await))
}

/// `readVariantMeshDefinition`.
#[specta::specta]
pub async fn app_read_variant_mesh_definition(ctx: CommandContext, args: AppReadVmdArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().visuals_read_vmd_text(&args.session_id, &args.file_name).await))
}

/// `searchVisualsFiles`.
#[specta::specta]
pub async fn app_search_visuals_files(ctx: CommandContext, args: AppSearchVisualsArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().visuals_search_text(&args.session_id, args.query.as_deref().unwrap_or(""), args.offset, args.limit).await))
}

/// `openInAssetEditor`.
#[specta::specta]
pub async fn app_open_in_asset_editor(ctx: CommandContext, args: AppOpenInAssetEditorArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().open_in_asset_editor_text(&args.session_id, &args.pack_internal_path, &args.mode, args.preferred_pack_path.as_deref()).await))
}

/// `extractVisualsFilesToDirectory`.
#[specta::specta]
pub async fn app_extract_visuals_files_to_directory(ctx: CommandContext, args: ExtractArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().visuals_extract_text(args).await))
}

#[specta::specta]
pub async fn app_get_buildings_catalog(ctx: CommandContext, args: AppBuildingsCatalogArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().buildings_catalog_text(args.mods, args.pending_rows).await))
}

#[specta::specta]
pub async fn app_get_ancillaries_catalog(ctx: CommandContext, args: AppAncillariesCatalogArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().ancillaries_catalog_text(args.mods, args.pending_rows).await))
}

#[specta::specta]
pub async fn app_get_ancillaries_detail(ctx: CommandContext, args: AppAncillariesDetailArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().ancillaries_detail_text(args.mods,&args.key,args.pending_rows).await))
}

#[specta::specta]
pub async fn app_get_buildings_region_view(ctx: CommandContext, args: AppBuildingsRegionArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().buildings_region_view_text(args.mods,args.query,args.pending_rows).await))
}
#[specta::specta]
pub async fn app_get_buildings_cai_rows(ctx: CommandContext, args: AppBuildingsCaiArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().buildings_cai_rows_text(args.mods,&args.chain_key,args.pending_rows).await))
}

/// The campaign map's file services (the shell shows the dialogs).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppMapPathArgs {
    pub path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppMapSaveNameArgs {
    pub name: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppMapWriteArgs {
    pub path: String,
    pub json: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCampaignPrepareArgs {
    pub source_path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppCampaignWriteArgs {
    pub source_path: String,
    pub output_path: String,
    pub edits_json: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CampaignPrepareResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub default_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

/// Quit: cancels the running campaign save requests.
#[specta::specta]
pub async fn app_esf_cancel_all(ctx: CommandContext, _args: AppNoArgs) -> Result<(), CommandError> {
    ctx.backend().app().cancel_esf_requests();
    Ok(())
}

#[specta::specta]
pub async fn app_get_esf_map(ctx: CommandContext, args: AppEsfMapArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().esf_map_text(args.mods, args.campaign).await))
}

#[specta::specta]
pub async fn app_map_dialog_game_path(ctx: CommandContext, _args: AppNoArgs) -> Result<Option<String>, CommandError> {
    Ok(ctx.backend().app().map_dialog_game_path())
}

#[specta::specta]
pub async fn app_write_region_ownership(ctx: CommandContext, args: AppMapWriteArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().write_region_ownership_text(&args.path, args.json).await))
}

#[specta::specta]
pub async fn app_read_region_ownership_file(ctx: CommandContext, args: AppMapPathArgs) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().read_region_ownership_file_text(&args.path).await))
}

#[specta::specta]
pub async fn app_read_region_ownership_save(
    ctx: CommandContext,
    args: AppMapSaveNameArgs,
) -> Result<JsonText, CommandError> {
    Ok(JsonText(ctx.backend().app().read_region_ownership_save_text(&args.name).await))
}

#[specta::specta]
pub async fn app_prepare_campaign_save_export(
    ctx: CommandContext,
    args: AppCampaignPrepareArgs,
) -> Result<CampaignPrepareResult, CommandError> {
    Ok(match ctx.backend().app().prepare_campaign_save_export(&args.source_path).await {
        Ok(path) => CampaignPrepareResult { success: true, default_path: Some(path), error: None },
        Err(error) => CampaignPrepareResult { success: false, default_path: None, error: Some(error) },
    })
}

#[specta::specta]
pub async fn app_write_campaign_save(ctx: CommandContext, args: AppCampaignWriteArgs) -> Result<JsonText, CommandError> {
    let (source, output) = (&args.source_path, &args.output_path);
    Ok(JsonText(ctx.backend().app().write_campaign_save_text(source, output, args.edits_json.clone()).await))
}

pub(crate) fn commands() -> Vec<Command> {
    let mut commands = collect_commands![
        app_vanilla_index_resolve,
        app_feature_prepare,
        app_vanilla_db_cache_ensure,
        app_vanilla_loc_cache_ensure,
        app_icons_clear,
        app_get_visuals_units_data,
        app_get_visuals_unit_parts,
        app_get_unit_viewer_catalog,
        app_get_unit_viewer_details,
        app_get_unit_viewer_animation_bin_clips,
        app_get_unit_viewer_skeleton_anim,
        app_get_unit_viewer_variant_mesh_catalog,
        app_get_visuals_variant_mesh_catalog,
        app_prewarm_unit_viewer_assets,
        app_read_variant_mesh_definition,
        app_search_visuals_files,
        app_open_in_asset_editor,
        app_extract_visuals_files_to_directory,
        app_get_buildings_catalog,
        app_get_buildings_region_view,
        app_get_buildings_cai_rows,
        app_get_ancillaries_catalog,
        app_get_ancillaries_detail,
        app_skills_request_data,
        app_skills_show_cached,
        app_skills_for_subtype,
        app_skills_prefetch,
        app_skills_set_selection,
        app_skills_create_tree,
        app_skills_editor_data,
        app_skills_window,
        app_save_skills_pack,
        app_save_skills_changes,
        app_tech_node_sets,
        app_tech_tree,
        app_tech_model_key,
        app_tech_catalog,
        app_save_technology_pack,
        app_save_technology_changes,
        app_get_esf_map,
        app_map_dialog_game_path,
        app_write_region_ownership,
        app_read_region_ownership_file,
        app_read_region_ownership_save,
        app_prepare_campaign_save_export,
        app_write_campaign_save,
        app_esf_cancel_all
    ];
    commands.extend(collect_buffer_commands![app_asset_serve, app_icons_register]);
    commands
}
