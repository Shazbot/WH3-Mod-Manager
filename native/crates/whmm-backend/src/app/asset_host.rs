//! The WH3AssetHost orchestration (T9a): it reads the app state for the pack snapshot and the folders,
//! resolves the host executable, warms the vanilla pack files cache, forwards the manager's notices to the main window
//! and tells the mod list about a painted pack. The manager itself (`asset_host_manager`) stays state free.
//!
//! The shells keep only what needs a window: the painter's save and open dialogs, console output of the timing line,
//! and the quit hooks. Every order-sensitive call carries an ordinal from [`AppApi::asset_host_ordinal`], taken
//! synchronously when the call arrives (see `asset_host_manager/gate.rs`).
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{json, Value};
use specta_typescript::Unknown;
use whmm_core::json::{Json, JsonObject};

use super::feature::compute_vanilla_pack_paths;
use super::folders::node_join;
use super::load_order_rules::sort_mods_with_edges;
use super::state::{AppState, PlatformFacts};
use super::{games, AppApi};
use crate::asset_host_manager::{
    dedupe_pack_paths, normalize_asset_path, sanitize_variant_selections, AssetHostAnimationCatalogArgs,
    AssetHostBatchResult, AssetHostCatalogResult, AssetHostExportAnimationsArgs, AssetHostExportBatchArgs,
    AssetHostExportModelArgs, AssetHostExportResult, AssetHostManager, AssetHostManagerResult, AssetHostOrdinalArgs,
    AssetHostPackPathsError, AssetHostPainterExportArgs, AssetHostSnapshot, AssetPath, JsValue, PainterResult,
    StartInputs,
};
use crate::backend::{Backend, CommandContext};
use crate::error::CommandError;
use crate::asset_host_manager::{
    asset_host_decision_respond, asset_host_manager_app_exit, asset_host_manager_stop, asset_host_painter_open,
    asset_host_painter_save_path_respond, asset_host_preview_release, asset_host_preview_timing_report,
    AssetHostPainterOpenArgs, AssetHostPainterSavePathRespondArgs,
};
use crate::registry::{args_from_json, json_text};
use crate::visuals_session::unit_painter_faction_mask_bindings;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::vanilla_pack_files_store::{vanilla_pack_files_cache_ensure, VanillaPackFilesCacheEnsureArgs};
#[cfg(any(test, feature = "test-harness"))]
use crate::{collect_buffer_commands, collect_commands};

const HOST_EXECUTABLE_NAME: &str = "WH3AssetHost.exe";
const MODEL_PREVIEW_DIR: &str = "model-previews";
const VANILLA_PACK_FILES_CACHE: &str = "vanilla-pack-files-cache.bin";
const NO_VANILLA_PACKS: &str = "Cannot initialize WH3AssetHost without the current game's vanilla pack list.";
const NO_PACK_PATHS: &str = "No pack paths are available for WH3AssetHost.";

/// What one operation reads from the app state, all in one lock.
struct Captured {
    game: String,
    data_folder: String,
    vanilla_pack_names: Vec<String>,
    user_data_dir: String,
    schema_dir: String,
}

impl AppState {
    /// The game, its data folder, the manifest's pack names and the app folders, plus the enabled mods in load order.
    /// One state read, so a game switch cannot mix two games.
    fn asset_host_capture(&self, mods: Vec<Json>) -> Result<(Captured, Vec<Json>), CommandError> {
        let (captured, rules) = self.read(|inner| {
            let facts = inner.facts.as_ref().ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
            let game = inner.fields.get("currentGame").and_then(Json::as_str).unwrap_or("wh3").to_owned();
            let data_folder = inner
                .fields
                .get("gamesToGameFolderPaths")
                .and_then(|all| all.get(&game))
                .and_then(|paths| paths.get("dataFolder"))
                .and_then(Json::as_str)
                .unwrap_or_default()
                .to_owned();
            // `appData.allVanillaPackNames` is a set.
            let mut seen = HashSet::new();
            let vanilla_pack_names =
                inner.all_vanilla_pack_names.iter().filter(|name| seen.insert((*name).clone())).cloned().collect();
            let captured = Captured {
                game,
                data_folder,
                vanilla_pack_names,
                user_data_dir: facts.user_data_dir.clone(),
                schema_dir: facts.schema_dir.clone(),
            };
            Ok::<_, CommandError>((captured, super::load_order_rules::rule_inputs(inner)))
        })?;
        let edges = super::load_order_rules::resolve_load_order_rules(&rules);
        Ok((captured, sort_mods_with_edges(mods, &edges)))
    }
}

/// `sanitizeEnabledMods`: the renderer's mod list, keeping the name, path and load order of the usable entries.
fn sanitize_enabled_mods(value: &JsValue) -> Vec<Json> {
    let JsValue::Array(entries) = value else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let (name, path) = (entry.prop("name")?.as_str()?, entry.prop("path")?.as_str()?);
            let mut mod_ = JsonObject::new();
            mod_.insert("name", name.into());
            mod_.insert("path", path.into());
            match entry.prop("loadOrder") {
                None | Some(JsValue::Null) => {}
                Some(JsValue::Number(order)) if order.fract() == 0.0 && *order >= 0.0 => {
                    mod_.insert("loadOrder", Json::Num(*order));
                }
                Some(_) => return None,
            }
            Some(Json::Obj(mod_))
        })
        .collect()
}

/// The host snapshot of a call: vanilla packs in manifest order below the enabled mods in load order. A failure to build
/// the list travels in the snapshot and is raised after the host has started.
fn build_snapshot(captured: &Captured, sorted_mods: &[Json]) -> AssetHostSnapshot {
    let vanilla = if captured.data_folder.is_empty() {
        Vec::new()
    } else {
        compute_vanilla_pack_paths(&captured.data_folder, &captured.vanilla_pack_names)
    };
    let failed = |code: &str, message: &str| Some(AssetHostPackPathsError { code: code.into(), message: message.into() });
    let (mut pack_paths, mut pack_paths_error) = (None, None);
    if vanilla.is_empty() {
        pack_paths_error = failed("MissingVanillaPacks", NO_VANILLA_PACKS);
    } else {
        let mut all = vanilla;
        all.extend(sorted_mods.iter().filter_map(|mod_| mod_.get("path").and_then(Json::as_str).map(str::to_owned)));
        let all = dedupe_pack_paths(&all);
        if all.is_empty() {
            pack_paths_error = failed("MissingPackPaths", NO_PACK_PATHS);
        } else {
            pack_paths = Some(all);
        }
    }
    AssetHostSnapshot {
        game: captured.game.clone(),
        pack_paths,
        pack_paths_error,
        vanilla_pack_files_cache_path: (!captured.user_data_dir.is_empty())
            .then(|| node_join(&[&captured.user_data_dir, VANILLA_PACK_FILES_CACHE])),
        output_root: node_join(&[&captured.user_data_dir, MODEL_PREVIEW_DIR]),
    }
}

/// `resolveWh3AssetHostExecutablePath`. A packaged build uses only its bundled host; development takes
/// `WH3_ASSET_HOST_PATH`, the staged resources, then the repository this binary was built from and the asset editor
/// copies beside it.
fn resolve_executable(facts: &PlatformFacts, configured: Option<String>, repository: &Path) -> Result<PathBuf, String> {
    let resources = if facts.resources_dir.is_empty() {
        node_join(&[&facts.exe_dir, "resources"])
    } else {
        facts.resources_dir.clone()
    };
    let bundled = node_join(&[&resources, "WH3AssetHost", HOST_EXECUTABLE_NAME]);
    if facts.is_packaged {
        if Path::new(&bundled).exists() {
            return Ok(PathBuf::from(bundled));
        }
        return Err(format!("Bundled WH3AssetHost.exe was not found at '{bundled}'."));
    }
    let app_root = repository.to_string_lossy().into_owned();
    let mut candidates = Vec::new();
    if let Some(configured) = configured.map(|path| path.trim().to_owned()).filter(|path| !path.is_empty()) {
        candidates.push(configured);
    }
    candidates.push(bundled);
    candidates.push(node_join(&[&app_root, "tools", "WH3AssetHost", HOST_EXECUTABLE_NAME]));
    let builds = node_join(&[&app_root, "..", "assedFork", "Tools", "WH3AssetHost", "bin"]);
    for tail in [&["Debug"][..], &["Release"], &["Release", "net10.0-windows", "win-x64"], &["Release", "net10.0-windows", "win-x64", "publish"]] {
        let mut parts = vec![builds.as_str()];
        parts.extend_from_slice(tail);
        if tail.len() == 1 {
            parts.push("net10.0-windows");
        }
        parts.push(HOST_EXECUTABLE_NAME);
        candidates.push(node_join(&parts));
    }
    if let Some(found) = candidates.iter().find(|path| Path::new(path).exists()) {
        return Ok(PathBuf::from(found));
    }
    Err(format!(
        "WH3AssetHost.exe was not found. Provide tools/WH3AssetHost/WH3AssetHost.exe or set WH3_ASSET_HOST_PATH. Checked: {}",
        candidates.join(" | ")
    ))
}

/// `ensureWh3AssetHostVanillaCache`: every missing or stale vanilla index, written once before the host reads the file.
pub(crate) async fn warm_vanilla_cache(backend: &Backend) -> Result<(), String> {
    let app = backend.app();
    let (game, data_folder, pack_names, user_data_path) = {
        let (captured, _) = app.state().asset_host_capture(Vec::new()).map_err(|error| error.message)?;
        (captured.game, captured.data_folder, captured.vanilla_pack_names, captured.user_data_dir)
    };
    // Without a data folder there are no vanilla packs to index.
    if data_folder.is_empty() {
        return Ok(());
    }
    let generation = app.cache_generation();
    let args = VanillaPackFilesCacheEnsureArgs {
        game: game.clone(),
        data_folder,
        pack_names,
        pack_paths: None,
        user_data_path,
        generation,
    };
    let result = vanilla_pack_files_cache_ensure(backend.standalone_context(), args).await.map_err(|error| error.message)?;
    let current = app.cache_generation() == generation && app.state().current_game() == game;
    if current && matches!(result.status.as_str(), "hit" | "written") {
        return Ok(());
    }
    Err(result.detail.unwrap_or_else(|| format!("Native vanilla pack files cache ensure {}.", result.status)))
}

/// The manager's notices for the main window (`wh3AssetHost*`). A decision request that no renderer can receive is
/// cancelled at once.
pub(crate) fn route_event(app: &AppState, manager: Option<AssetHostManager>, name: &str, payload_json: &str) {
    let payload = || serde_json::from_str::<Value>(payload_json).unwrap_or_default();
    match name {
        "asset_host_reset" => app.send_to_main("wh3AssetHostReset", &Value::Null),
        "asset_host_decision_cancelled" => {
            app.send_to_main("wh3AssetHostDecisionCancelled", &json!({ "requestId": payload()["requestId"] }))
        }
        "asset_host_decision_request" => {
            let payload = payload();
            if app.read(|inner| inner.main_ready) {
                app.send_to_main("wh3AssetHostDecisionRequest", &payload["decision"]);
                return;
            }
            let (Some(manager), Ok(runtime)) = (manager, tokio::runtime::Handle::try_current()) else {
                return;
            };
            let request_id = payload["requestId"].as_str().map(str::to_owned);
            // Spawned: the manager emits while it may hold its own locks.
            runtime.spawn(async move { manager.respond_decision(request_id, Some("cancelExport".into())) });
        }
        _ => {}
    }
}

impl AppApi<'_> {
    /// The next call-order number of the asset host manager. Shells take it synchronously, in arrival order.
    pub fn asset_host_ordinal(&self) -> u32 {
        self.backend.shared.asset_host_manager.next_ordinal()
    }

    // The `_text` calls take the renderer's args as JSON text (ordinal included) and answer with its JSON text.

    pub async fn asset_host_start_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_manager_start, args_json).await
    }

    pub async fn asset_host_stop_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_manager_stop, args_json).await
    }

    pub async fn asset_host_export_model_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_export_model, args_json).await
    }

    pub async fn asset_host_export_animations_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_export_animations, args_json).await
    }

    pub async fn asset_host_export_batch_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_export_batch, args_json).await
    }

    pub async fn asset_host_animation_catalog_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_animation_catalog, args_json).await
    }

    pub async fn asset_host_preview_release_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_preview_release, args_json).await
    }

    pub async fn asset_host_preview_timing_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_preview_timing_report, args_json).await
    }

    pub async fn asset_host_decision_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(asset_host_decision_respond, args_json).await
    }

    pub async fn unit_painter_faction_mask_bindings_text(&self, args_json: &str) -> Result<String, CommandError> {
        self.json_args_text(unit_painter_faction_mask_bindings, args_json).await
    }

    /// The painter export with the tile buffers its args refer to.
    pub async fn asset_host_painter_export_text(&self, args_json: &str, buffers: Vec<Vec<u8>>) -> Result<String, CommandError> {
        let args = args_from_json(args_json)?;
        let (result, _) = self.backend.run(None, |ctx| asset_host_painter_export(ctx, args, buffers)).await?;
        json_text(&result)
    }

    /// Opens a painter project: the result text and the tile buffers it refers to.
    pub async fn asset_host_painter_open_frame(&self, pack_path: String) -> Result<(String, Vec<Vec<u8>>), CommandError> {
        let args = AssetHostPainterOpenArgs { pack_path };
        let (result, buffers) = self.backend.run(None, |ctx| asset_host_painter_open(ctx, args, Vec::new())).await?;
        Ok((json_text(&result)?, buffers))
    }

    /// The answer to `asset_host_painter_save_path_request`: the picked file, or none.
    pub async fn asset_host_painter_save_path(&self, request_id: String, file_path: Option<String>) -> Result<(), CommandError> {
        let args = AssetHostPainterSavePathRespondArgs { request_id, file_path, error: None };
        self.backend.run(None, |ctx| asset_host_painter_save_path_respond(ctx, args)).await?;
        Ok(())
    }

    /// Stops the host because the app ends.
    pub async fn asset_host_app_exit(&self, ordinal: u32) -> Result<(), CommandError> {
        self.backend.run(None, |ctx| asset_host_manager_app_exit(ctx, AssetHostOrdinalArgs { ordinal })).await?;
        Ok(())
    }

    async fn json_args_text<A, R, F>(&self, command: impl FnOnce(CommandContext, A) -> F, args_json: &str) -> Result<String, CommandError>
    where
        A: serde::de::DeserializeOwned,
        R: serde::Serialize,
        F: std::future::Future<Output = Result<R, CommandError>> + Send + 'static,
    {
        let args = args_from_json(args_json)?;
        json_text(&self.backend.run(None, |ctx| command(ctx, args)).await?)
    }

    fn manager(&self) -> AssetHostManager {
        self.backend.shared.asset_host_manager.clone()
    }

    /// The state read of a call that takes a queue slot. A failed read ends the call, so it uses up its ordinal.
    async fn capture(&self, ordinal: u32, mods: &JsValue) -> Result<(Captured, Vec<Json>), CommandError> {
        let captured = self.state().asset_host_capture(sanitize_enabled_mods(mods));
        if captured.is_err() {
            self.manager().skip_ordinal(ordinal).await;
        }
        captured
    }

    async fn snapshot(&self, ordinal: u32, mods: &JsValue) -> Result<AssetHostSnapshot, CommandError> {
        let (captured, sorted) = self.capture(ordinal, mods).await?;
        Ok(build_snapshot(&captured, &sorted))
    }

    /// The checks a Visuals operation makes before it takes a queue slot: `Ok(Err(text))` is the failure the renderer
    /// gets. A call that stops here still uses up its ordinal.
    async fn check_asset_path(&self, ordinal: u32, asset_path: &JsValue) -> Result<Result<JsValue, String>, CommandError> {
        let manager = self.manager();
        match normalize_asset_path(manager.windows(), &self.state().current_game(), asset_path) {
            AssetPath::Ok(path) => Ok(Ok(JsValue::String(path))),
            AssetPath::Failure(error) => {
                manager.skip_ordinal(ordinal).await;
                Ok(Err(error))
            }
            AssetPath::Throws(message) => {
                manager.skip_ordinal(ordinal).await;
                Err(CommandError::new("TypeError", message))
            }
        }
    }

    /// What every feature that needs a Windows program says on the other systems, in the app's language.
    pub(crate) fn windows_only_text(&self) -> String {
        let language = self.state().read(|inner| {
            inner.fields.get("currentLanguage").and_then(Json::as_str).unwrap_or("en").to_owned()
        });
        super::launch_i18n::translate(&language, "windowsOnlyFeature", None, &[])
    }

    pub(crate) fn protontricks_required_text(&self) -> String {
        let language = self.state().read(|inner| {
            inner.fields.get("currentLanguage").and_then(Json::as_str).unwrap_or("en").to_owned()
        });
        super::launch_i18n::translate(&language, "protontricksRequired", None, &[])
    }

    pub async fn asset_host_start(&self, ordinal: u32) -> Result<AssetHostManagerResult, CommandError> {
        let mut executable = self
            .state()
            .facts()
            .ok_or_else(|| "The app state is not initialised".to_string())
            .and_then(|facts| {
                let configured = std::env::var("WH3_ASSET_HOST_PATH").ok();
                // Without a host (the Windows package's program) the other systems get the one "Windows only" text.
                let repository = super::launch_resources::development_root(facts.is_packaged).unwrap_or_default();
                resolve_executable(&facts, configured, &repository)
                    .map_err(|error| if cfg!(windows) { error } else { self.windows_only_text() })
            });
        // Elsewhere the bundled Windows host runs under Proton. Looking for Protontricks can start Flatpak.
        if let Some(path) = executable.as_ref().ok().filter(|path| crate::asset_host_proton::needs_proton(path)) {
            let found = tokio::task::spawn_blocking(crate::asset_host_proton::find).await.ok().flatten();
            if found.is_none() {
                log::warn!("Protontricks was not found, so '{}' cannot be run.", path.display());
                executable = Err(self.protontricks_required_text());
            }
        }
        let app_data = self.state().facts().map(|facts| PathBuf::from(facts.user_data_dir)).filter(|path| !path.as_os_str().is_empty());
        Ok(self
            .manager()
            .start(ordinal, StartInputs { executable, parent_pid: std::process::id(), app_data })
            .await)
    }

    pub(crate) async fn asset_host_export_model(&self, args: AssetHostModelRequest) -> Result<AssetHostExportResult, CommandError> {
        let asset_path = match self.check_asset_path(args.ordinal, &args.asset_path).await? {
            Ok(path) => path,
            Err(error) => return Ok(AssetHostExportResult::failed(error)),
        };
        let snapshot = self.snapshot(args.ordinal, &args.mods).await?;
        self.manager()
            .export_model(AssetHostExportModelArgs {
                ordinal: args.ordinal,
                asset_path,
                animation_paths: args.animation_paths,
                variant_selections: args.variant_selections,
                dds_textures: args.dds_textures,
                snapshot,
            })
            .await
    }

    pub(crate) async fn asset_host_export_animations(
        &self,
        args: AssetHostAnimationsRequest,
    ) -> Result<AssetHostExportResult, CommandError> {
        let asset_path = match self.check_asset_path(args.ordinal, &args.asset_path).await? {
            Ok(path) => path,
            Err(error) => return Ok(AssetHostExportResult::failed(error)),
        };
        let snapshot = self.snapshot(args.ordinal, &args.mods).await?;
        self.manager()
            .export_animations(AssetHostExportAnimationsArgs {
                ordinal: args.ordinal,
                asset_path,
                animation_selections: args.animation_selections,
                variant_selections: args.variant_selections,
                snapshot,
            })
            .await
    }

    pub(crate) async fn asset_host_export_batch(&self, args: AssetHostBatchRequest) -> Result<AssetHostBatchResult, CommandError> {
        let asset_path = match self.check_asset_path(args.ordinal, &args.asset_path).await? {
            Ok(path) => path,
            Err(error) => return Ok(AssetHostBatchResult::failed(error)),
        };
        let snapshot = self.snapshot(args.ordinal, &args.mods).await?;
        self.manager()
            .export_batch(AssetHostExportBatchArgs {
                ordinal: args.ordinal,
                asset_path,
                animation_paths: args.animation_paths,
                items: args.items,
                dds_textures: args.dds_textures,
                snapshot,
            })
            .await
    }

    pub(crate) async fn asset_host_animation_catalog(
        &self,
        args: AssetHostCatalogRequest,
    ) -> Result<AssetHostCatalogResult, CommandError> {
        let asset_path = match self.check_asset_path(args.ordinal, &args.asset_path).await? {
            Ok(path) => path,
            Err(error) => return Ok(AssetHostCatalogResult(json!({ "success": false, "error": error }))),
        };
        let snapshot = self.snapshot(args.ordinal, &args.mods).await?;
        self.manager()
            .animation_catalog(AssetHostAnimationCatalogArgs { ordinal: args.ordinal, asset_path, snapshot })
            .await
    }

    /// The painter export: the folders, schema and vanilla names come from the same state read as the pack list. A
    /// painted pack written into the data folder (or `data/modding`) is then added to the mod list.
    pub(crate) async fn asset_host_painter_export(
        &self,
        args: AssetHostPainterRequest,
        buffers: Vec<Vec<u8>>,
    ) -> Result<PainterResult, CommandError> {
        let (captured, sorted) = self.capture(args.ordinal, &args.mods).await?;
        let snapshot = build_snapshot(&captured, &sorted);
        let selections = sanitize_variant_selections(&args.variant_selections);
        let mut order: Vec<String> = selections.iter().map(|selection| selection.slot_path.clone()).collect();
        order.sort_by(|a, b| whmm_core::collation::compare(a, b));
        let variant_selections = JsValue::from_json(Value::Array(
            selections.iter().map(|selection| selection.to_json()).collect(),
        ));
        let mut seen = HashSet::new();
        let vanilla_pack_names = games::vanilla_packs(&captured.game)
            .iter()
            .map(|name| (*name).to_owned())
            .chain(captured.vanilla_pack_names.iter().cloned())
            .map(|name| name.to_lowercase())
            .filter(|name| seen.insert(name.clone()))
            .collect();
        let data_folder = (!captured.data_folder.is_empty()).then(|| captured.data_folder.clone());
        let exported = self
            .manager()
            .export_painter(
                AssetHostPainterExportArgs {
                    ordinal: args.ordinal,
                    asset_path: args.asset_path,
                    variant_selections,
                    variant_selection_order: Some(order),
                    textures: args.textures,
                    project_state: args.project_state,
                    target_pack_path: args.target_pack_path,
                    snapshot,
                    schema_path: games::schema_file_name("wh3").map(|file| node_join(&[&captured.schema_dir, file])),
                    vanilla_pack_names,
                    data_folder: data_folder.clone(),
                },
                buffers,
            )
            .await;
        let result = match exported {
            Ok(result) => result,
            Err(error) if error.code == "DialogError" => return Err(error),
            Err(error) => return Ok(PainterResult::error(error.message)),
        };
        if let (true, Some(pack_path), Some(_), Some(data_folder)) =
            (result.success, &result.pack_path, &result.variant_mesh_path, data_folder)
        {
            self.add_painted_mod(pack_path.clone(), &data_folder);
        }
        Ok(result)
    }

    /// Adds a painted pack the manager owns (in `data` or `data/modding`) to the list at once, enabled. Deferred so the
    /// export answers first.
    pub(crate) fn add_painted_mod(&self, pack_path: String, data_folder: &str) {
        if !is_managed_pack(&pack_path, data_folder) {
            return;
        }
        let state: Arc<AppState> = self.state().clone();
        tokio::spawn(async move {
            match state.build_mod_object(&pack_path).await {
                Some(mut mod_) => {
                    mod_.insert("isEnabled", true.into());
                    state.send_to_main("addMod", &Json::Obj(mod_));
                }
                None => state.send_to_main(
                    "handleLog",
                    &format!(
                        "Painted mod was created but could not be added to the manager immediately: Could not build a mod for {pack_path}"
                    ),
                ),
            }
        });
    }
}

fn is_managed_pack(pack_path: &str, data_folder: &str) -> bool {
    let resolved = |path: &str| crate::file_identity::node_resolve(path).to_lowercase();
    let Some(directory) = Path::new(&resolved(pack_path)).parent().map(|path| path.to_string_lossy().into_owned()) else {
        return false;
    };
    directory == resolved(data_folder) || directory == resolved(&node_join(&[data_folder, "modding"]))
}

macro_rules! request {
    ($(#[$doc:meta])* $name:ident { $($field:ident),+ }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Deserialize, specta::Type)]
        #[serde(rename_all = "camelCase")]
        pub struct $name {
            /// Call-order number, from [`AppApi::asset_host_ordinal`].
            pub ordinal: u32,
            /// The renderer's values, encoded as described in `asset_host_manager/js.rs` (`unknown` in the bindings).
            $(
                #[serde(default)]
                #[specta(type = Unknown, optional)]
                pub(crate) $field: JsValue,
            )+
        }
    };
}

request!(AssetHostModelRequest { asset_path, mods, animation_paths, variant_selections, dds_textures });
request!(AssetHostAnimationsRequest { asset_path, mods, animation_selections, variant_selections });
request!(AssetHostBatchRequest { asset_path, mods, animation_paths, items, dds_textures });
request!(AssetHostCatalogRequest { asset_path, mods });
request!(AssetHostPainterRequest { asset_path, mods, variant_selections, textures, project_state, target_pack_path });

/// `startWh3AssetHost`: activates the lifecycle and starts (or joins, or reuses) the host. Main-only.
pub async fn asset_host_manager_start(
    ctx: CommandContext,
    args: AssetHostOrdinalArgs,
) -> Result<AssetHostManagerResult, CommandError> {
    ctx.backend().app().asset_host_start(args.ordinal).await
}

/// `exportVisualsModel`. Main-only, ordinal-gated, queued (FIFO).
pub async fn asset_host_export_model(
    ctx: CommandContext,
    args: AssetHostModelRequest,
) -> Result<AssetHostExportResult, CommandError> {
    ctx.backend().app().asset_host_export_model(args).await
}

/// `exportVisualsModelAnimations`. Main-only, ordinal-gated, queued.
pub async fn asset_host_export_animations(
    ctx: CommandContext,
    args: AssetHostAnimationsRequest,
) -> Result<AssetHostExportResult, CommandError> {
    ctx.backend().app().asset_host_export_animations(args).await
}

/// `exportVisualsModelBatch`. Main-only, ordinal-gated, queued.
pub async fn asset_host_export_batch(
    ctx: CommandContext,
    args: AssetHostBatchRequest,
) -> Result<AssetHostBatchResult, CommandError> {
    ctx.backend().app().asset_host_export_batch(args).await
}

/// `getVisualsModelAnimationCatalog`. Main-only, ordinal-gated, queued.
pub async fn asset_host_animation_catalog(
    ctx: CommandContext,
    args: AssetHostCatalogRequest,
) -> Result<AssetHostCatalogResult, CommandError> {
    ctx.backend().app().asset_host_animation_catalog(args).await
}

/// `exportUnitPainterTextures`: main-only, ordinal-gated and FIFO-queued. RGBA arrays are `$buffer` attachments.
pub async fn asset_host_painter_export(
    ctx: CommandContext,
    args: AssetHostPainterRequest,
    buffers: Vec<Vec<u8>>,
) -> Result<(PainterResult, Vec<Vec<u8>>), CommandError> {
    Ok((ctx.backend().app().asset_host_painter_export(args, buffers).await?, Vec::new()))
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    let mut commands = collect_commands![
        asset_host_manager_start,
        asset_host_export_model,
        asset_host_export_animations,
        asset_host_export_batch,
        asset_host_animation_catalog
    ];
    commands.extend(collect_buffer_commands![asset_host_painter_export]);
    commands
}

#[cfg(test)]
#[path = "asset_host_tests.rs"]
mod tests;
