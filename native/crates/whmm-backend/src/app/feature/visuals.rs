//! The Visuals members of the app (T3c): `getVisualsUnitsData`, `searchVisualsFiles`, `readVariantMeshDefinition`,
//! `getVisualsVariantMeshCatalog`, `extractVisualsFilesToDirectory` and `openInAssetEditor` over the Rust Visuals session
//! (`visuals_session`). They replaced the handlers of `ipcMainListeners.ts` and `backend/{visualsSession,visualsUnits,
//! assetEditor}.ts`.
//!
//! **Session id.** `"visuals_" + SHA-256(canonical text of game, language and the mod paths sorted in UTF-16 order)`. It
//! only keys the in-memory session (the renderer reopens the same mod set and expects the session to survive) and the
//! `visuals-dds` URLs; no file is named after it. It is NOT the object-hash the TypeScript used.
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use whmm_core::js::cmp_utf16;
use whmm_core::sha256::sha256_hex;

use super::capture::ModArg;
use super::env::{failure_text, forward_json, AppEnv, RealEnv};
use crate::app::folders::node_join;
use crate::app::games;
use crate::app::state::AppState;
use crate::asset_editor_ipc::{self, AssetEditorOpenArgs};
use crate::error::CommandError;
use crate::registry::json_text;
use crate::visuals::{self as model, VisualsModArg, VisualsUnitsArgs};
use crate::visuals_session::commands::{
    self as session, VisualsReadVmdArgs, VisualsReadVmdResult, VisualsResolvedFile, VisualsSearchArgs,
    VisualsSessionDiagnosticsArgs, VisualsSessionOpenArgs, VisualsVmdCatalogArgs,
};
use crate::visuals_session::extract::{self, VisualsExtractArgs, VisualsExtractResult};
use super::inputs::Fut;
use crate::vanilla_loc_store::{localisation_pack_names, LocFileOrder};
use whmm_core::json::Json;

/// `userData/<VISUALS_CACHE_DIR>`.
const VISUALS_CACHE_DIR: &str = "visuals";

/// `buildVisualsSessionId`.
pub(crate) fn visuals_session_id(game: &str, language: &str, mod_paths: &[String]) -> String {
    let mut paths: Vec<&String> = mod_paths.iter().collect();
    paths.sort_by(|a, b| cmp_utf16(a, b));
    let canonical = json!({ "enabledModPaths": paths, "game": game, "language": language });
    format!("visuals_{}", sha256_hex(canonical.to_string().as_bytes()))
}

/// `getVisualsModLabel`: the trimmed human name, else the file name without `.pack`.
pub(crate) fn mod_label(m: &ModArg) -> String {
    if let Some(human) = m.human_name.as_deref().map(str::trim).filter(|name| !name.is_empty()) {
        return human.to_owned();
    }
    let base = m.path.rsplit(['\\', '/']).next().unwrap_or(&m.path);
    if base.len() >= 5 && base.is_char_boundary(base.len() - 5) && base[base.len() - 5..].eq_ignore_ascii_case(".pack") {
        base[..base.len() - 5].to_owned()
    } else {
        base.to_owned()
    }
}

/// `buildVisualsPackLists`: the `variants*` packs that exist in collator order, then `data.pack` if it exists; the mods in
/// the order given.
pub(crate) fn pack_lists(data_folder: &str, pack_names: &[String], mods: &[ModArg], exists: impl Fn(&str) -> bool) -> (Vec<String>, Vec<String>) {
    let mut variants: Vec<(String, String)> = pack_names
        .iter()
        .filter(|name| name.to_lowercase().starts_with("variants"))
        .map(|name| (name.clone(), node_join(&[data_folder, name])))
        .filter(|(_, path)| exists(path))
        .collect();
    variants.sort_by(|a, b| whmm_core::collation::compare(&a.0, &b.0));
    let mut vanilla: Vec<String> = variants.into_iter().map(|(_, path)| path).collect();
    let data_pack = node_join(&[data_folder, "data.pack"]);
    if exists(&data_pack) {
        vanilla.push(data_pack);
    }
    (vanilla, mods.iter().map(|m| m.path.clone()).collect())
}

/// What `getVisualsUnitsData` reads from the app, in one read.
struct UnitsInputs {
    game: String,
    data_folder: Option<String>,
    language: String,
    current_language: Option<String>,
    english: bool,
    pack_names: Vec<String>,
    schema_path: Option<String>,
    user_data_path: String,
    app_version: String,
}

impl AppState {
    fn visuals_inputs(&self) -> Result<UnitsInputs, CommandError> {
        self.read(|inner| {
            let game = super::capture::game_of(inner);
            let facts = inner.facts.as_ref().ok_or_else(|| CommandError::internal("The app state is not initialised"))?;
            let current_language = inner.fields.get("currentLanguage").and_then(Json::as_str).map(str::to_owned);
            Ok(UnitsInputs {
                data_folder: super::capture::folder_of(inner, &game),
                language: current_language.clone().unwrap_or_else(|| "en".to_owned()),
                current_language,
                english: inner.fields.get("isUsingEnglishLocalizations").is_some_and(Json::is_truthy),
                pack_names: inner.all_vanilla_pack_names.clone(),
                schema_path: games::schema_file_name(&game).filter(|_| !facts.schema_dir.is_empty()).map(|file| node_join(&[&facts.schema_dir, file])),
                user_data_path: facts.user_data_dir.clone(),
                app_version: facts.app_version.clone(),
                game,
            })
        })
    }
}

fn message_of(error: &CommandError, fallback: &str) -> String {
    if error.message.is_empty() {
        fallback.to_owned()
    } else {
        error.message.clone()
    }
}

/// The backend commands the Visuals members use. A `String` answer is the JSON the renderer parses, serialised here once.
pub(crate) trait VisualsCommands: AppEnv {
    fn visuals_units(&self, args: VisualsUnitsArgs) -> Fut<'_, Result<String, CommandError>>;
    fn visuals_session_open(&self, args: VisualsSessionOpenArgs) -> Fut<'_, Result<(), CommandError>>;
    /// The packs the session skipped.
    fn visuals_session_diagnostics(&self, args: VisualsSessionDiagnosticsArgs) -> Fut<'_, Result<Vec<String>, CommandError>>;
    fn visuals_search(&self, args: VisualsSearchArgs) -> Fut<'_, Result<String, CommandError>>;
    fn visuals_read_vmd(&self, args: VisualsReadVmdArgs) -> Fut<'_, Result<VisualsReadVmdResult, CommandError>>;
    fn visuals_vmd_catalog(&self, args: VisualsVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>>;
    fn visuals_extract(&self, args: VisualsExtractArgs) -> Fut<'_, Result<VisualsExtractResult, CommandError>>;
    fn asset_editor_open(&self, args: AssetEditorOpenArgs) -> Fut<'_, Result<String, CommandError>>;
}

impl VisualsCommands for RealEnv {
    fn visuals_units(&self, args: VisualsUnitsArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&model::visuals_units(ctx, args).await?) }))
    }

    fn visuals_session_open(&self, args: VisualsSessionOpenArgs) -> Fut<'_, Result<(), CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { session::visuals_session_open(ctx, args).await.map(drop) }))
    }

    fn visuals_session_diagnostics(&self, args: VisualsSessionDiagnosticsArgs) -> Fut<'_, Result<Vec<String>, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { Ok(session::visuals_session_diagnostics(ctx, args).await?.diagnostics) }))
    }

    fn visuals_search(&self, args: VisualsSearchArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&session::visuals_search(ctx, args).await?) }))
    }

    fn visuals_read_vmd(&self, args: VisualsReadVmdArgs) -> Fut<'_, Result<VisualsReadVmdResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| session::visuals_read_vmd(ctx, args)))
    }

    fn visuals_vmd_catalog(&self, args: VisualsVmdCatalogArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&session::visuals_vmd_catalog(ctx, args).await?) }))
    }

    fn visuals_extract(&self, args: VisualsExtractArgs) -> Fut<'_, Result<VisualsExtractResult, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| extract::visuals_extract(ctx, args)))
    }

    fn asset_editor_open(&self, args: AssetEditorOpenArgs) -> Fut<'_, Result<String, CommandError>> {
        Box::pin(self.backend.run(None, |ctx| async move { json_text(&asset_editor_ipc::asset_editor_open(ctx, args).await?) }))
    }
}

pub(crate) struct Visuals<'a> {
    pub state: &'a AppState,
    pub env: &'a dyn VisualsCommands,
}

impl Visuals<'_> {
    /// `getVisualsUnitsData`.
    pub(crate) async fn units_data(&self, mods: Vec<ModArg>) -> String {
        match self.units_data_inner(&mods).await {
            Ok(text) => text,
            Err(error) => {
                log::error!("Error building visuals units data: {error}");
                failure_text(&message_of(&error, "Failed to build visuals units data"))
            }
        }
    }

    async fn units_data_inner(&self, mods: &[ModArg]) -> Result<String, CommandError> {
        let inputs = self.state.visuals_inputs()?;
        let Some(data_folder) = inputs.data_folder.clone() else {
            return Ok(failure_text("Data folder is not configured for the current game"));
        };
        let schema_path = inputs
            .schema_path
            .clone()
            .ok_or_else(|| CommandError::internal("The schema folder is unknown (the shell did not report one; set WHMM_SCHEMA_DIR)"))?;
        let game = inputs.game.clone();
        let mod_paths: Vec<String> = mods.iter().map(|m| m.path.clone()).collect();
        let db_pack_path = node_join(&[&data_folder, games::db_pack_name(&game).unwrap_or("db.pack")]);
        let local_pack_paths: Vec<String> = localisation_pack_names(&inputs.pack_names, inputs.current_language.as_deref(), inputs.english)
            .iter()
            .map(|name| node_join(&[&data_folder, name]))
            .collect();
        let (vanilla_pack_paths, mod_pack_paths) =
            pack_lists(&data_folder, &inputs.pack_names, mods, |path| std::path::Path::new(path).exists());

        // The unit list (tables and locs) is built by `visuals_units` from the vanilla caches below, which are made current
        // here and passed by path; it keeps its own per-pack contribution cache.
        let (vanilla_db_cache_path, _) =
            self.state.ensure_db_cache(self.env.ops(), &game, &data_folder, &schema_path, &inputs.user_data_path).await?;
        let vanilla_loc_cache_path = match self
            .state
            .ensure_loc_cache(self.env.ops(), &game, local_pack_paths, LocFileOrder::Gui, &inputs.user_data_path)
            .await
        {
            Ok(result) => result.path,
            Err(error) => {
                if error.code != "CANCELLED" {
                    log::info!("vanilla loc cache: exact source unavailable {}", error.message);
                }
                None
            }
        };
        let Some(vanilla_loc_cache_path) = vanilla_loc_cache_path else {
            return Ok(failure_text("The vanilla localisation cache could not be built for the visuals tab"));
        };
        let args = VisualsUnitsArgs {
            game: game.clone(),
            schema_path,
            db_pack_path,
            vanilla_db_cache_path,
            vanilla_loc_cache_path,
            mods: mods.iter().map(|m| VisualsModArg { path: m.path.clone(), label: mod_label(m) }).collect(),
            cache_path: node_join(&[&inputs.user_data_path, VISUALS_CACHE_DIR, &format!("units-cache-{game}.bin")]),
            app_version: inputs.app_version.clone(),
        };
        let units = self.env.visuals_units(args).await?;

        // The searchable file lists live in the backend session (its own file-list cache); it is opened here.
        let session_id = visuals_session_id(&game, &inputs.language, &mod_paths);
        self.state.feature.forget_diagnosed(&session_id);
        self.env
            .visuals_session_open(VisualsSessionOpenArgs {
                session_id: session_id.clone(),
                game: game.clone(),
                vanilla_pack_paths,
                mod_pack_paths,
                cache_path: node_join(&[&inputs.user_data_path, VISUALS_CACHE_DIR, &format!("files-cache-{game}.bin")]),
                app_version: inputs.app_version.clone(),
                prefill: Some(true),
            })
            .await?;
        // The unit list goes out as the backend's text, not parsed here.
        let trimmed = units.trim();
        if !trimmed.starts_with('{') || !trimmed.ends_with('}') || trimmed.len() < 3 {
            return Err(CommandError::internal("visuals_units returned an unexpected result"));
        }
        Ok(format!(r#"{{"success":true,"sessionId":{},{}"#, serde_json::to_string(&session_id).unwrap_or_default(), &trimmed[1..]))
    }

    /// The packs a session skipped, logged once per session (the first search builds the file list).
    async fn log_session_diagnostics(&self, session_id: &str) {
        if !self.state.feature.mark_diagnosed(session_id) {
            return;
        }
        let args = VisualsSessionDiagnosticsArgs { session_id: session_id.to_owned() };
        let Ok(lines) = self.env.visuals_session_diagnostics(args).await else { return };
        for line in lines {
            log::warn!("[Visuals session] {line}");
        }
    }

    /// `searchVisualsFiles`.
    pub(crate) async fn search(&self, session_id: &str, query: &str, offset: Option<Value>, limit: Option<Value>) -> String {
        const FALLBACK: &str = "Failed to search visuals files";
        // The renderer's values go to the backend as they came (it reads them like the handler's JavaScript did: numeric strings
        // work, `NaN` arrives as null); only an absent one takes the handler's default.
        let args = VisualsSearchArgs {
            session_id: session_id.to_owned(),
            query: Some(query.to_owned()),
            offset: Some(offset.unwrap_or(json!(0))).filter(|value| !value.is_null()),
            limit: Some(limit.unwrap_or(json!(1000))).filter(|value| !value.is_null()),
        };
        match self.env.visuals_search(args).await {
            Ok(text) => {
                let forwarded = forward_json(text, FALLBACK);
                if forwarded.starts_with(r#"{"success":true"#) {
                    self.log_session_diagnostics(session_id).await;
                }
                forwarded
            }
            Err(error) => {
                log::error!("Error searching visuals files: {error}");
                failure_text(&message_of(&error, FALLBACK))
            }
        }
    }

    /// `readVariantMeshDefinition`.
    pub(crate) async fn read_vmd(&self, session_id: &str, file_name: &str) -> String {
        const FALLBACK: &str = "Failed to read variantmeshdefinition";
        #[derive(Serialize)]
        struct Success<'a> {
            success: bool,
            text: &'a str,
            resolved: &'a VisualsResolvedFile,
        }
        let args = VisualsReadVmdArgs { session_id: session_id.to_owned(), file_name: file_name.to_owned() };
        let result = self.env.visuals_read_vmd(args).await;
        match result {
            Ok(VisualsReadVmdResult { success: true, text: Some(text), resolved: Some(resolved), .. }) => {
                serde_json::to_string(&Success { success: true, text: &text, resolved: &resolved }).unwrap_or_default()
            }
            Ok(answer) => failure_text(answer.error.as_deref().filter(|error| !error.is_empty()).unwrap_or(FALLBACK)),
            Err(error) => {
                log::error!("Error reading variantmeshdefinition: {error}");
                failure_text(&message_of(&error, FALLBACK))
            }
        }
    }

    /// `getVisualsVariantMeshCatalog`.
    pub(crate) async fn vmd_catalog(&self, session_id: &str, asset_path: &str) -> String {
        const FALLBACK: &str = "Failed to resolve Visuals appearances";
        let args = VisualsVmdCatalogArgs { session_id: session_id.to_owned(), asset_path: asset_path.to_owned() };
        match self.env.visuals_vmd_catalog(args).await {
            Ok(text) => forward_json(text, FALLBACK),
            Err(error) => failure_text(&message_of(&error, FALLBACK)),
        }
    }

    /// `extractVisualsFilesToDirectory`.
    pub(crate) async fn extract(&self, args: ExtractArgs) -> String {
        const FALLBACK: &str = "Failed to extract Visuals files";
        let result = self
            .env
            .visuals_extract(VisualsExtractArgs {
                session_id: args.session_id,
                output_directory: args.output_directory,
                file_paths: args.file_paths.filter(|value| !value.is_null()),
                preserve_folders: Some(args.preserve_folders.unwrap_or(true)),
                preferred_pack_path: args.preferred_pack_path,
                exclude_common_textures: Some(args.exclude_common_textures.unwrap_or(false)),
                recursive: Some(args.recursive.unwrap_or(false)),
            })
            .await;
        match result {
            Ok(answer) => {
                let mut out = format!(r#"{{"success":{},"writtenCount":{},"skipped":{}"#, answer.success, answer.written_count, serde_json::to_string(&answer.skipped).unwrap_or_default());
                if let Some(error) = answer.error.filter(|error| !error.is_empty()) {
                    out.push_str(&format!(r#","error":{}"#, serde_json::to_string(&error).unwrap_or_default()));
                }
                out.push('}');
                out
            }
            Err(error) => {
                log::error!("Error extracting Visuals files: {error}");
                format!(r#"{{"success":false,"writtenCount":0,"skipped":[],"error":{}}}"#, serde_json::to_string(&message_of(&error, FALLBACK)).unwrap_or_default())
            }
        }
    }

    /// `openInAssetEditor`: the backend's result unchanged.
    pub(crate) async fn open_in_asset_editor(&self, session_id: &str, pack_internal_path: &str, mode: &str, preferred_pack_path: Option<&str>) -> String {
        let args = AssetEditorOpenArgs {
            session_id: session_id.to_owned(),
            pack_internal_path: pack_internal_path.to_owned(),
            mode: mode.to_owned(),
            preferred_pack_path: preferred_pack_path.map(str::to_owned),
        };
        match self.env.asset_editor_open(args).await {
            Ok(text) => text,
            Err(error) => failure_text(&message_of(&error, "Failed to open the asset editor")),
        }
    }
}

/// The arguments of `extractVisualsFilesToDirectory` as the renderer sent them (the defaults are the handler's; the backend
/// refuses a missing directory and a file list that is not a list of strings with its own texts).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExtractArgs {
    pub session_id: String,
    #[serde(default)]
    #[specta(optional)]
    pub output_directory: Option<String>,
    #[serde(default)]
    #[specta(optional, type = specta_typescript::Unknown)]
    pub file_paths: Option<Value>,
    #[serde(default)]
    #[specta(optional)]
    pub preserve_folders: Option<bool>,
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
    #[serde(default)]
    #[specta(optional)]
    pub exclude_common_textures: Option<bool>,
    #[serde(default)]
    #[specta(optional)]
    pub recursive: Option<bool>,
}
