//! Shell-facing pack compression adapter. Policy and PFH5 work stay in `pack_compression`; this module supplies
//! the tracked vanilla guardrail and the app's backup/copy destinations.
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::backend::{Backend, CommandContext};
use crate::error::CommandError;
use crate::registry::Command;
use whmm_core::json::Json;

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressionAnalysisArgs {
    pub pack_paths: Vec<String>,
    pub request_id: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CompressPackArgs {
    pub pack_path: String,
    #[serde(default)]
    pub include_rigid_model_v2: bool,
    #[serde(default)]
    pub copy_to_data_folder: bool,
}

#[derive(Debug, Clone)]
struct CompressionHostSnapshot {
    game: String,
    features_for_modders: bool,
    game_folder: Option<String>,
    data_folder: Option<String>,
    enabled_packs: Vec<String>,
    vanilla_pack_names: Vec<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct AnalysisStartResponse {
    accepted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    busy: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<serde_json::Value>,
}

impl AnalysisStartResponse {
    fn rejected(reason: &'static str, busy: bool) -> Self {
        Self {
            accepted: false,
            busy: busy.then_some(true),
            reason: Some(reason),
            result: None,
        }
    }
    fn accepted(result: serde_json::Value) -> Self {
        Self {
            accepted: true,
            busy: None,
            reason: None,
            result: Some(result),
        }
    }
}

fn vanilla_csv_path() -> Result<String, CommandError> {
    const RELATIVE: &str = "scripts/out/vanilla-pack-compression-by-extension.csv";
    let exe = std::env::current_exe().map_err(|error| CommandError::internal(error.to_string()))?;
    for ancestor in exe.ancestors() {
        for candidate in [
            ancestor.join(RELATIVE),
            ancestor.join("resources").join(RELATIVE),
        ] {
            if candidate.is_file() {
                return Ok(candidate.to_string_lossy().into_owned());
            }
        }
    }
    // Development launchers often run with the repository as cwd even when the binary is elsewhere.
    let candidate = std::env::current_dir().unwrap_or_default().join(RELATIVE);
    if candidate.is_file() {
        return Ok(candidate.to_string_lossy().into_owned());
    }
    Err(CommandError::invalid_args(format!(
        "Vanilla compression guardrail CSV was not found: {}",
        Path::new(RELATIVE).display()
    )))
}

fn host_snapshot(backend: &crate::backend::Backend) -> CompressionHostSnapshot {
    backend.app().state().read(|inner| {
        let folder_paths = inner
            .fields
            .get("gamesToGameFolderPaths")
            .and_then(|all| all.get("wh3"));
        let game_folder = folder_paths
            .and_then(|paths| paths.get("gamePath"))
            .and_then(Json::as_str)
            .map(str::to_owned);
        let data_folder = folder_paths
            .and_then(|paths| paths.get("dataFolder"))
            .and_then(Json::as_str)
            .map(str::to_owned);
        let enabled_packs = inner
            .fields
            .get("enabledMods")
            .and_then(Json::as_arr)
            .into_iter()
            .flatten()
            .filter(|mod_| {
                mod_.get("isDeleted")
                    .is_none_or(|deleted| !deleted.is_truthy())
            })
            .filter_map(|mod_| mod_.get("path").and_then(Json::as_str).map(str::to_owned))
            .collect();
        CompressionHostSnapshot {
            game: inner
                .fields
                .get("currentGame")
                .and_then(Json::as_str)
                .unwrap_or("wh3")
                .to_owned(),
            features_for_modders: inner
                .fields
                .get("isFeaturesForModdersEnabled")
                .is_some_and(Json::is_truthy),
            game_folder,
            data_folder,
            enabled_packs,
            vanilla_pack_names: inner.all_vanilla_pack_names.clone(),
        }
    })
}

fn normalized(path: &str) -> String {
    let path = Path::new(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path));
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_vanilla(snapshot: &CompressionHostSnapshot, pack_path: &str) -> bool {
    let wanted = normalized(pack_path);
    snapshot.data_folder.as_ref().is_some_and(|folder| {
        snapshot
            .vanilla_pack_names
            .iter()
            .any(|name| normalized(&PathBuf::from(folder).join(name).to_string_lossy()) == wanted)
    })
}

/// `compressPackWithAnalysis` as `updateMod` runs it: in place with a backup, and a pack with nothing eligible passes.
pub(super) async fn compress_for_upload(backend: &Backend, pack_path: &str, include_rigid_model_v2: bool, game_folder: &str) -> Result<(), String> {
    let key = pack_path.replace('/', "\\").to_lowercase();
    if !compression_lock().lock().is_ok_and(|mut active| active.insert(key.clone())) {
        return Err("This pack is already being compressed.".to_owned());
    }
    let result = async {
        let args = serde_json::json!({
            "packPath": pack_path,
            "includeRigidModelV2": include_rigid_model_v2,
            "allowNoEligible": true,
            "backup": { "dir": PathBuf::from(game_folder).join("whmm_backups").to_string_lossy() },
            "outputPath": null,
            "csvPath": vanilla_csv_path().map_err(|error| error.message)?,
        })
        .to_string();
        let answer = backend.call("pack_compression_compress", &args, None).await.map_err(|error| error.message)?;
        let outcome: serde_json::Value = serde_json::from_str(&answer).map_err(|error| error.to_string())?;
        if outcome["success"] != true {
            return Err(outcome["error"].as_str().unwrap_or("Unknown compression error.").to_owned());
        }
        if let Some(path) = outcome["packPath"].as_str() {
            backend.app().forget_pack(path).await;
        }
        Ok(())
    }
    .await;
    if let Ok(mut active) = compression_lock().lock() {
        active.remove(&key);
    }
    result
}

fn compression_lock() -> &'static Mutex<std::collections::HashSet<String>> {
    static LOCK: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

fn analysis_lock() -> &'static Mutex<std::collections::HashSet<String>> {
    static LOCK: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

impl super::AppApi<'_> {
    pub async fn compression_analysis_json(&self, args_json: &str) -> Result<String, CommandError> {
        let args: CompressionAnalysisArgs = serde_json::from_str(args_json)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        self.compression_analysis(&args).await
    }

    pub async fn compress_pack_json(&self, args_json: &str) -> Result<String, CommandError> {
        let args: CompressPackArgs = serde_json::from_str(args_json)
            .map_err(|error| CommandError::invalid_args(error.to_string()))?;
        self.compress_pack(&args).await
    }
    pub async fn compression_analysis(
        &self,
        args: &CompressionAnalysisArgs,
    ) -> Result<String, CommandError> {
        let snapshot = host_snapshot(self.backend);
        if snapshot.game != "wh3" {
            return serde_json::to_string(&AnalysisStartResponse::rejected(
                "unsupportedGame",
                false,
            ))
            .map_err(|error| CommandError::internal(error.to_string()));
        }
        if snapshot.enabled_packs.is_empty() || args.pack_paths.is_empty() {
            return serde_json::to_string(&AnalysisStartResponse::rejected("noEnabledMods", false))
                .map_err(|error| CommandError::internal(error.to_string()));
        }
        let enabled: std::collections::HashSet<String> = snapshot
            .enabled_packs
            .iter()
            .map(|path| normalized(path))
            .collect();
        let mut seen = std::collections::HashSet::new();
        let pack_paths: Vec<String> = args
            .pack_paths
            .iter()
            .filter(|path| {
                let key = normalized(path);
                enabled.contains(&key) && !is_vanilla(&snapshot, path) && seen.insert(key)
            })
            .cloned()
            .collect();
        if pack_paths.is_empty() {
            return serde_json::to_string(&AnalysisStartResponse::rejected("noEnabledMods", false))
                .map_err(|error| CommandError::internal(error.to_string()));
        }
        let csv_path = vanilla_csv_path()?;
        {
            let mut active = analysis_lock()
                .lock()
                .map_err(|_| CommandError::internal("compression analysis lock poisoned"))?;
            if !active.insert(args.request_id.clone()) {
                return serde_json::to_string(&AnalysisStartResponse::rejected(
                    "alreadyRunning",
                    true,
                ))
                .map_err(|error| CommandError::internal(error.to_string()));
            }
        }
        let json = serde_json::json!({"packs": pack_paths, "csvPath": csv_path}).to_string();
        let result = self
            .backend
            .call("pack_compression_analyze", &json, Some(&args.request_id))
            .await;
        if let Ok(mut active) = analysis_lock().lock() {
            active.remove(&args.request_id);
        }
        let result = result?;
        let result: serde_json::Value = serde_json::from_str(&result)
            .map_err(|error| CommandError::internal(error.to_string()))?;
        serde_json::to_string(&AnalysisStartResponse::accepted(result))
            .map_err(|error| CommandError::internal(error.to_string()))
    }

    pub async fn compress_pack(&self, args: &CompressPackArgs) -> Result<String, CommandError> {
        let snapshot = host_snapshot(self.backend);
        if snapshot.game != "wh3" {
            return Err(CommandError::invalid_args(
                "Pack compression is available for Warhammer 3 only.",
            ));
        }
        if !snapshot.features_for_modders {
            return Err(CommandError::invalid_args(
                "Enable Features For Modders before compressing packs.",
            ));
        }
        if !snapshot
            .enabled_packs
            .iter()
            .any(|path| normalized(path) == normalized(&args.pack_path))
        {
            return Err(CommandError::invalid_args(
                "Only currently enabled mod packs can be compressed.",
            ));
        }
        if is_vanilla(&snapshot, &args.pack_path) {
            return Err(CommandError::invalid_args(
                "Vanilla packs cannot be compressed.",
            ));
        }
        let key = args.pack_path.replace('/', "\\").to_lowercase();
        {
            let mut active = compression_lock()
                .lock()
                .map_err(|_| CommandError::internal("compression lock poisoned"))?;
            if !active.insert(key.clone()) {
                return Err(CommandError::invalid_args(
                    "This pack is already being compressed.",
                ));
            }
        }
        let result = async {
            let game_folder = snapshot.game_folder.clone().ok_or_else(|| CommandError::invalid_args("Set the Warhammer 3 game folder before compressing packs."))?;
            let data_folder = snapshot.data_folder.clone();
            let output_path = if args.copy_to_data_folder {
                let data = data_folder.ok_or_else(|| CommandError::invalid_args("Set the Warhammer 3 data folder before copying compressed packs."))?;
                let base = Path::new(&args.pack_path).file_name().ok_or_else(|| CommandError::invalid_args("No pack was selected."))?;
                let source = Path::new(&args.pack_path);
                let source_inside = source.canonicalize().unwrap_or_else(|_| source.to_path_buf())
                    .starts_with(Path::new(&data).canonicalize().unwrap_or_else(|_| PathBuf::from(&data)));
                let target = PathBuf::from(&data).join(base);
                if source_inside || target.exists() {
                    return Err(CommandError::invalid_args("This pack already exists in the data folder; Ctrl-click did nothing."));
                }
                Some(target.to_string_lossy().into_owned())
            } else { None };
            let backup = if output_path.is_none() {
                Some(serde_json::json!({"dir": PathBuf::from(game_folder).join("whmm_backups").to_string_lossy()}))
            } else { None };
            let json = serde_json::json!({
                "packPath": args.pack_path,
                "includeRigidModelV2": args.include_rigid_model_v2,
                "allowNoEligible": false,
                "backup": backup,
                "outputPath": output_path,
                "csvPath": vanilla_csv_path()?,
            }).to_string();
            let result = self.backend.call("pack_compression_compress", &json, None).await?;
            let outcome: serde_json::Value = serde_json::from_str(&result).map_err(|error| CommandError::internal(error.to_string()))?;
            if outcome.get("success").and_then(serde_json::Value::as_bool) == Some(true) {
                if let Some(path) = outcome.get("packPath").and_then(serde_json::Value::as_str) {
                    self.forget_pack(path).await;
                }
            }
            Ok(result)
        }.await;
        if let Ok(mut active) = compression_lock().lock() {
            active.remove(&key);
        }
        result
    }
}

#[specta::specta]
pub async fn app_compression_analysis(
    ctx: CommandContext,
    args: CompressionAnalysisArgs,
) -> Result<String, CommandError> {
    ctx.backend().app().compression_analysis(&args).await
}

#[specta::specta]
pub async fn app_compress_pack(
    ctx: CommandContext,
    args: CompressPackArgs,
) -> Result<String, CommandError> {
    ctx.backend().app().compress_pack(&args).await
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CancelCompressionArgs {
    pub request_id: String,
}

#[specta::specta]
pub async fn app_cancel_compression_analysis(
    ctx: CommandContext,
    args: CancelCompressionArgs,
) -> Result<(), CommandError> {
    ctx.backend().cancel(&args.request_id);
    Ok(())
}

pub(crate) fn commands() -> Vec<Command> {
    crate::collect_commands![
        app_compression_analysis,
        app_compress_pack,
        app_cancel_compression_analysis
    ]
}
