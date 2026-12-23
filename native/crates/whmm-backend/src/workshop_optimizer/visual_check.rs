//! Visual asset check orchestration and runtime state (T6b2). Electron keeps only renderer IPC and report dialogs.
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use serde::{Deserialize, Serialize};
use whmm_core::json::{Json, JsonObject};

use crate::asset_host_run::HostEvent;
use crate::backend::{CancelToken, CommandContext};
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::registry::Command;

use super::host_lines::{
    HostProgressTracker, HostRunCollector, HostRunOutcome, parse_host_version_line,
};
use super::optimizer::{HostRunner, ProcessHostRunner, path_from_units};

const REQUIRED_HOST_CHECK_VERSION: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WorkshopVisualCheckProgress {
    pub request_id: String,
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub fraction: f64,
}
impl BackendEvent for WorkshopVisualCheckProgress {
    const NAME: &'static str = "workshop_visual_check_progress";
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckRunArgs {
    pub host_exe_units: Vec<u16>,
    pub data_folder_units: Vec<u16>,
    pub schema_path_units: Option<Vec<u16>>,
    pub user_data_units: Vec<u16>,
    #[serde(default)]
    pub vanilla_file_index_path_units: Option<Vec<u16>>,
    pub reports_dir_units: Vec<u16>,
    pub temp_dir_units: Vec<u16>,
    pub host_cache_dir_units: Vec<u16>,
    pub game: String,
    pub vanilla_pack_names: Vec<String>,
    #[specta(type = f64)]
    pub wvfc_generation: u64,
    pub mod_name: String,
    pub mod_path_units: Vec<u16>,
    pub dependency_pack_paths_units: Vec<Vec<u16>>,
    pub parent_pid: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckFinding {
    severity: String,
    code: String,
    category: String,
    message: String,
    path: String,
    related_paths: Vec<String>,
    related_count: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    used_by_game: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckSummary {
    errors: f64,
    warnings: f64,
    infos: f64,
    by_code: std::collections::BTreeMap<String, f64>,
    by_category: std::collections::BTreeMap<String, f64>,
    findings_used: f64,
    findings_unused: f64,
    findings_unknown: f64,
    usage_known: bool,
    vmds_used: f64,
    vmds_unused: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct VisualCheckReport {
    mod_name: String,
    mod_path: String,
    generated_at: f64,
    elapsed_seconds: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    host_version: Option<String>,
    summary: VisualCheckSummary,
    findings: Vec<VisualCheckFinding>,
    pub report_path: String,
    vmd_count: f64,
    ws_model_count: f64,
    rigid_count: f64,
    material_count: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum WorkshopVisualCheckResult {
    Done { report: Box<VisualCheckReport> },
    Failed { code: String, message: String },
    Canceled,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum WorkshopVisualCheckState {
    Idle,
    Running {
        #[serde(rename = "modName")]
        mod_name: String,
        #[serde(rename = "modPath")]
        mod_path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        stage: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        fraction: f64,
    },
    Done { report: Box<VisualCheckReport> },
    Failed {
        #[serde(rename = "modName")]
        mod_name: String,
        #[serde(rename = "modPath")]
        mod_path: String,
        code: String,
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckStartResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckStateResult {
    pub state: WorkshopVisualCheckState,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckFailureArgs {
    pub mod_name: String,
    pub mod_path: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopVisualCheckStateEvent {
    state: WorkshopVisualCheckState,
}
impl BackendEvent for WorkshopVisualCheckStateEvent {
    const NAME: &'static str = "visual_asset_check_state";
}

#[derive(Default)]
struct VisualCheckRuntime {
    state: WorkshopVisualCheckState,
    token: Option<CancelToken>,
    last_progress_event: Option<std::time::Instant>,
}
impl Default for WorkshopVisualCheckState {
    fn default() -> Self { Self::Idle }
}

static RUNTIME: OnceLock<Mutex<VisualCheckRuntime>> = OnceLock::new();
fn runtime() -> &'static Mutex<VisualCheckRuntime> {
    RUNTIME.get_or_init(|| Mutex::new(VisualCheckRuntime::default()))
}

fn publish_state(ctx: &CommandContext, state: WorkshopVisualCheckState) {
    if let Ok(mut runtime) = runtime().lock() {
        runtime.state = state.clone();
        if !matches!(state, WorkshopVisualCheckState::Running { .. }) {
            runtime.token = None;
        }
    }
    ctx.emit(&WorkshopVisualCheckStateEvent { state });
}

fn path(units: &[u16]) -> Result<PathBuf, CommandError> {
    path_from_units(units)
}
fn normalized_json_path(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}
fn win32_normalize(path: &str) -> String {
    let replaced = path.replace('/', "\\");
    let (prefix, rest) = if let Some(rest) = replaced.strip_prefix("\\\\") {
        ("\\\\".to_string(), rest)
    } else if replaced.as_bytes().get(1) == Some(&b':') {
        (replaced[..2].to_string(), &replaced[2..])
    } else if let Some(rest) = replaced.strip_prefix('\\') {
        ("\\".to_string(), rest)
    } else {
        (String::new(), replaced.as_str())
    };
    let mut components: Vec<&str> = Vec::new();
    for component in rest.split('\\') {
        match component {
            "" | "." => {}
            ".." if components.last().is_some_and(|last| *last != "..") => {
                components.pop();
            }
            ".." if prefix.is_empty() => components.push(component),
            ".." => {}
            value => components.push(value),
        }
    }
    let joined = components.join("\\");
    if prefix == "\\\\" {
        format!("\\\\{joined}")
    } else if prefix.ends_with(':') && !joined.is_empty() {
        format!("{prefix}\\{joined}")
    } else if prefix.is_empty() {
        joined
    } else {
        format!("{prefix}{joined}")
    }
}
fn report_file_name(name: &str, path: &str) -> String {
    let basename = if name
        .get(name.len().saturating_sub(5)..)
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".pack"))
    {
        &name[..name.len() - 5]
    } else {
        name
    };
    let safe: String = basename
        .chars()
        .map(|ch| {
            if ch.is_control() || "<>:\"/\\|?*".contains(ch) {
                '_'
            } else {
                ch
            }
        })
        .collect();
    let normalized = win32_normalize(path).to_lowercase();
    let digest = whmm_core::sha1::sha1_hex(normalized.as_bytes());
    format!("{safe}.{}.check.txt", &digest[..8])
}

fn check_request(
    args: &WorkshopVisualCheckRunArgs,
    report: &std::path::Path,
    host_cache: &std::path::Path,
) -> Result<Json, CommandError> {
    let data = path(&args.data_folder_units)?;
    let mut request = JsonObject::new();
    request.insert("schemaVersion", Json::Num(1.0));
    request.insert("gameDirectory", Json::from(normalized_json_path(&data)));
    let vanilla_index_path = match &args.vanilla_file_index_path_units {
        Some(units) => path(units)?,
        None => path(&args.user_data_units)?.join("vanilla-pack-files-cache.bin"),
    };
    request.insert(
        "vanillaFileIndexPath",
        Json::from(normalized_json_path(&vanilla_index_path)),
    );
    request.insert(
        "sourcePackPath",
        Json::from(normalized_json_path(&path(&args.mod_path_units)?)),
    );
    request.insert("reportPath", Json::from(normalized_json_path(report)));
    request.insert(
        "cacheDirectory",
        Json::from(normalized_json_path(host_cache)),
    );
    if let Some(schema) = &args.schema_path_units {
        request.insert(
            "dbSchemaPath",
            Json::from(normalized_json_path(&path(schema)?)),
        );
    }
    let dependencies: Result<Vec<_>, _> = args
        .dependency_pack_paths_units
        .iter()
        .map(|units| path(units).map(|p| Json::from(normalized_json_path(&p))))
        .collect();
    let dependencies = dependencies?;
    if !dependencies.is_empty() {
        request.insert("dependencyPackPaths", Json::Arr(dependencies));
    }
    Ok(Json::Obj(request))
}

#[specta::specta]
pub async fn workshop_visual_check_run(
    ctx: CommandContext,
    args: WorkshopVisualCheckRunArgs,
) -> Result<WorkshopVisualCheckResult, CommandError> {
    let args = resolve_app_context(&ctx, args);
    // WH3AssetHost is a Windows program.
    if !cfg!(windows) && !path(&args.host_exe_units)?.is_file() {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "WINDOWS_ONLY".into(),
            message: ctx.backend().app().windows_only_text(),
        });
    }
    run_visual_check(&ctx, &args, &ProcessHostRunner, None, current_time_ms).await
}

#[specta::specta]
pub async fn workshop_visual_check_start(
    ctx: CommandContext,
    args: WorkshopVisualCheckRunArgs,
) -> Result<WorkshopVisualCheckStartResult, CommandError> {
    let token = CancelToken::new();
    {
        let mut state = runtime().lock().map_err(|_| CommandError::internal("visual-check state is unavailable"))?;
        if matches!(state.state, WorkshopVisualCheckState::Running { .. }) {
            return Ok(WorkshopVisualCheckStartResult { success: false, code: Some("BUSY".into()) });
        }
        state.state = WorkshopVisualCheckState::Running {
            mod_name: args.mod_name.clone(),
            mod_path: path(&args.mod_path_units)?.to_string_lossy().into_owned(),
            stage: None,
            item: None,
            fraction: 0.0,
        };
        state.token = Some(token.clone());
        state.last_progress_event = None;
    }
    let task_ctx = ctx.with_cancel_token(token);
    publish_state(&ctx, WorkshopVisualCheckState::Running {
        mod_name: args.mod_name.clone(),
        mod_path: path(&args.mod_path_units)?.to_string_lossy().into_owned(),
        stage: None,
        item: None,
        fraction: 0.0,
    });
    tokio::spawn(async move {
        let mod_name = args.mod_name.clone();
        let mod_path = path(&args.mod_path_units).map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        let result = workshop_visual_check_run(task_ctx.clone(), args).await;
        let state = match result {
            Ok(WorkshopVisualCheckResult::Done { report }) => WorkshopVisualCheckState::Done { report },
            Ok(WorkshopVisualCheckResult::Failed { code, message }) => WorkshopVisualCheckState::Failed { mod_name, mod_path, code, message },
            Ok(WorkshopVisualCheckResult::Canceled) => WorkshopVisualCheckState::Idle,
            Err(error) if error.code == crate::error::CANCELLED => WorkshopVisualCheckState::Idle,
            Err(error) => WorkshopVisualCheckState::Failed { mod_name, mod_path, code: "HOST_FAILED".into(), message: error.message },
        };
        publish_state(&task_ctx, state);
    });
    Ok(WorkshopVisualCheckStartResult { success: true, code: None })
}

#[specta::specta]
pub async fn workshop_visual_check_cancel(
    ctx: CommandContext,
    _args: (),
) -> Result<(), CommandError> {
    let token = runtime().lock().ok().and_then(|state| state.token.clone());
    if let Some(token) = token {
        token.cancel();
    } else {
        publish_state(&ctx, WorkshopVisualCheckState::Idle);
    }
    Ok(())
}

#[specta::specta]
pub async fn workshop_visual_check_state(
    _ctx: CommandContext,
    _args: (),
) -> Result<WorkshopVisualCheckStateResult, CommandError> {
    let state = runtime().lock().map_err(|_| CommandError::internal("visual-check state is unavailable"))?.state.clone();
    Ok(WorkshopVisualCheckStateResult { state })
}

#[specta::specta]
pub async fn workshop_visual_check_set_failure(
    ctx: CommandContext,
    args: WorkshopVisualCheckFailureArgs,
) -> Result<(), CommandError> {
    publish_state(&ctx, WorkshopVisualCheckState::Failed {
        mod_name: args.mod_name,
        mod_path: args.mod_path,
        code: args.code,
        message: args.message,
    });
    Ok(())
}

/// Resource and game identity values belong to AppState. Keep the mod selection in the request, but do not let an
/// Electron adapter supply stale paths or cache generations for a visual-check session.
fn resolve_app_context(ctx: &CommandContext, mut args: WorkshopVisualCheckRunArgs) -> WorkshopVisualCheckRunArgs {
    let backend = ctx.backend();
    let app = &backend.shared.app;
    let game = app.current_game();
    let fields = app.fields_snapshot();
    let facts = app.facts();
    let user_data = facts.as_ref().map(|facts| facts.user_data_dir.as_str()).unwrap_or_default();
    let exe_dir = facts.as_ref().map(|facts| facts.exe_dir.as_str()).unwrap_or_default();
    if let Some(game_paths) = fields.get("gamesToGameFolderPaths").and_then(|games| games.get(&game)) {
        if let Some(path) = game_paths.get("dataFolder").and_then(whmm_core::json::Json::as_str) {
            args.data_folder_units = path.encode_utf16().collect();
        }
    }
    args.game = game.clone();
    args.user_data_units = user_data.encode_utf16().collect();
    if let Some(host) = crate::app::launch_resources::asset_host(None, exe_dir, facts.as_ref().is_some_and(|facts| facts.is_packaged)) {
        args.host_exe_units = host.to_string_lossy().encode_utf16().collect();
    }
    if let Some(facts) = facts.as_ref() {
        if let Some(schema_file) = crate::app::games::schema_file_name(&game) {
            let schema_path = std::path::Path::new(&facts.schema_dir).join(schema_file);
            args.schema_path_units = Some(schema_path.to_string_lossy().encode_utf16().collect());
        }
    }
    if let Some(names) = fields.get("allVanillaPackNames").and_then(whmm_core::json::Json::as_arr) {
        args.vanilla_pack_names = names.iter().filter_map(whmm_core::json::Json::as_str).map(str::to_owned).collect();
    }
    let cache_path = std::path::Path::new(user_data).join("vanilla-pack-files-cache.bin");
    args.vanilla_file_index_path_units = Some(cache_path.to_string_lossy().encode_utf16().collect());
    args.wvfc_generation = std::fs::metadata(cache_path)
        .and_then(|metadata| metadata.modified())
        .ok()
        .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |duration| duration.as_nanos().min(u128::from(u64::MAX)) as u64);
    args.parent_pid = Some(std::process::id());
    let checks = std::path::Path::new(user_data).join("visual-asset-checks");
    args.reports_dir_units = checks.join("reports").to_string_lossy().encode_utf16().collect();
    args.temp_dir_units = checks.join("tmp").to_string_lossy().encode_utf16().collect();
    args.host_cache_dir_units = checks.join("host-cache").to_string_lossy().encode_utf16().collect();
    args
}

fn current_time_ms() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}

async fn run_visual_check(
    ctx: &CommandContext,
    args: &WorkshopVisualCheckRunArgs,
    runner: &dyn HostRunner,
    index_override: Option<
        Result<crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureResult, CommandError>,
    >,
    now_ms: fn() -> f64,
) -> Result<WorkshopVisualCheckResult, CommandError> {
    let host = path(&args.host_exe_units)?;
    let data = path(&args.data_folder_units)?;
    let user_data = path(&args.user_data_units)?;
    let reports_dir = path(&args.reports_dir_units)?;
    let temp_dir = path(&args.temp_dir_units)?;
    let host_cache = path(&args.host_cache_dir_units)?;
    if !host.is_file() {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_MISSING".into(),
            message: format!(
                "WH3AssetHost.exe was not found at '{}'.",
                host.to_string_lossy()
            ),
        });
    }
    let version_collector = Arc::new(Mutex::new(HostRunCollector::new(None)));
    let version_lines = Arc::clone(&version_collector);
    let version = runner
        .run(
            &host,
            &super::host_lines::version_args(),
            false,
            Box::new(move |event| {
                if let HostEvent::Line(line) = event {
                    if let Ok(mut collector) = version_lines.lock() {
                        collector.handle_line(&line);
                    }
                }
            }),
            Box::pin(ctx.cancelled()),
        )
        .await;
    let version = match version {
        Ok(v) => v,
        Err(error) if error.code == crate::error::CANCELLED => {
            return Ok(WorkshopVisualCheckResult::Canceled);
        }
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.message,
            });
        }
    };
    if let Ok(mut collector) = version_collector.lock() {
        collector.set_version_text(&version.version_text);
    }
    let versions = parse_host_version_line(&version.version_text);
    if versions
        .as_ref()
        .is_none_or(|v| v.check_version.unwrap_or(0.0) < f64::from(REQUIRED_HOST_CHECK_VERSION))
    {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_TOO_OLD".into(),
            message: versions.map_or_else(
                || "The installed WH3AssetHost could not be queried for its version.".into(),
                |v| {
                    format!(
                        "The installed WH3AssetHost ({}) does not support the visual asset check.",
                        v.host_version
                    )
                },
            ),
        });
    }
    if ctx.is_cancelled() {
        return Ok(WorkshopVisualCheckResult::Canceled);
    }
    let vanilla_args = crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureArgs {
        game: args.game.clone(),
        data_folder: data.to_string_lossy().into_owned(),
        pack_names: args.vanilla_pack_names.clone(),
        pack_paths: None,
        user_data_path: user_data.to_string_lossy().into_owned(),
        generation: args.wvfc_generation,
    };
    let index_result = match index_override {
        Some(result) => result,
        None => {
            crate::vanilla_pack_files_store::vanilla_pack_files_cache_ensure(
                ctx.clone(),
                vanilla_args,
            )
            .await
        }
    };
    let index = match index_result {
        Ok(index) => index,
        Err(error) if error.code == crate::error::CANCELLED => {
            return Ok(WorkshopVisualCheckResult::Canceled);
        }
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "INDEX_FAILED".into(),
                message: error.message,
            });
        }
    };
    if index.status == "cancelled" {
        return Ok(WorkshopVisualCheckResult::Canceled);
    }
    if index.status != "hit" && index.status != "written" {
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "INDEX_FAILED".into(),
            message: index
                .detail
                .unwrap_or_else(|| "The vanilla pack index could not be prepared.".into()),
        });
    }
    for directory in [&reports_dir, &temp_dir, &host_cache] {
        if let Err(error) = fs::create_dir_all(directory) {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.to_string(),
            });
        }
    }
    let mod_path = path(&args.mod_path_units)?;
    let path_text = mod_path.to_string_lossy();
    let mod_basename = path_text
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(&args.mod_name);
    let report_path = reports_dir.join(report_file_name(mod_basename, &path_text));
    let request_path = temp_dir.join(format!(
        "{}-check-request.json",
        whmm_native_patches::helper::host::random_uuid()
    ));
    let request = match check_request(args, &report_path, &host_cache) {
        Ok(request) => request,
        Err(error) => {
            return Ok(WorkshopVisualCheckResult::Failed {
                code: "HOST_FAILED".into(),
                message: error.message,
            });
        }
    };
    if let Err(error) = fs::write(&request_path, request.to_json_string()) {
        let _ = fs::remove_file(&request_path);
        return Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_FAILED".into(),
            message: error.to_string(),
        });
    }
    let req_text = request_path.to_string_lossy().into_owned();
    let command = super::host_lines::check_args(&req_text, args.parent_pid);
    let progress_context = ctx.clone();
    let tracker = HostProgressTracker::new(Some(super::host_lines::CHECK_STAGE_SECONDS));
    let progress_callback = Box::new({
        let mut tracker = tracker;
        let progress_context = progress_context.clone();
        let progress_mod_name = args.mod_name.clone();
        let progress_mod_path = path(&args.mod_path_units).map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        move |progress: &super::host_lines::HostProgressLine| {
            let fraction = tracker.update(&progress.stage, progress.current, progress.total);
            if let Some(request_id) = progress_context.request_id() {
                progress_context.emit(&WorkshopVisualCheckProgress {
                    request_id: request_id.to_string(),
                    stage: progress.stage.clone(),
                    item: progress.item.clone(),
                    fraction,
                });
            }
            let mut emit_state = false;
            if let Ok(mut runtime) = runtime().lock() {
                if matches!(runtime.state, WorkshopVisualCheckState::Running { .. }) {
                    runtime.state = WorkshopVisualCheckState::Running {
                        mod_name: progress_mod_name.clone(),
                        mod_path: progress_mod_path.clone(),
                        stage: Some(progress.stage.clone()),
                        item: progress.item.clone(),
                        fraction,
                    };
                    let now = std::time::Instant::now();
                    emit_state = runtime.last_progress_event.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_millis(100));
                    if emit_state { runtime.last_progress_event = Some(now); }
                }
            }
            if emit_state {
                if let Ok(runtime) = runtime().lock() {
                    progress_context.emit(&WorkshopVisualCheckStateEvent { state: runtime.state.clone() });
                }
            }
        }
    });
    let collector = Arc::new(Mutex::new(HostRunCollector::new(Some(progress_callback))));
    let line_collector = Arc::clone(&collector);
    let result = runner
        .run(
            &host,
            &command,
            true,
            Box::new(move |event| {
                if let HostEvent::Line(line) = event {
                    if let Ok(mut collector) = line_collector.lock() {
                        collector.handle_line(&line);
                    }
                }
            }),
            Box::pin(ctx.cancelled()),
        )
        .await;
    let _ = fs::remove_file(&request_path);
    match result {
        Err(error) if error.code == crate::error::CANCELLED => {
            let _ = fs::remove_file(report_path.with_extension("txt.checking"));
            Ok(WorkshopVisualCheckResult::Canceled)
        }
        Err(error) => Ok(WorkshopVisualCheckResult::Failed {
            code: "HOST_FAILED".into(),
            message: error.message,
        }),
        Ok(exit) => {
            let outcome = match collector.lock() {
                Ok(mut collector) => {
                    collector.set_version_text(&exit.version_text);
                    collector.outcome(exit.code, false, &exit.stderr_tail)
                }
                Err(_) => HostRunOutcome::Failed {
                    exit_code: exit.code,
                    message: "The visual check collector was unavailable.".into(),
                    stderr: None,
                },
            };
            let _ = fs::remove_file(report_path.with_extension("txt.checking"));
            match outcome {
                HostRunOutcome::Canceled => Ok(WorkshopVisualCheckResult::Canceled),
                HostRunOutcome::Check(check) => {
                    let findings = check
                        .findings
                        .iter()
                        .map(|finding| VisualCheckFinding {
                            severity: finding.severity.clone(),
                            code: finding.code.clone(),
                            category: finding.category.clone(),
                            message: finding.message.clone(),
                            path: finding.path.clone(),
                            related_paths: finding.related_paths.clone(),
                            related_count: finding.related_count,
                            details: finding.details.clone(),
                            used_by_game: finding.used_by_game,
                        })
                        .collect();
                    let counts = |values: &whmm_core::json::JsonObject| {
                        values
                            .iter()
                            .map(|(key, value)| {
                                (
                                    key.clone(),
                                    match value {
                                        Json::Num(number) => *number,
                                        _ => 0.0,
                                    },
                                )
                            })
                            .collect()
                    };
                    let summary = VisualCheckSummary {
                        errors: check.summary.errors,
                        warnings: check.summary.warnings,
                        infos: check.summary.infos,
                        by_code: counts(&check.summary.by_code),
                        by_category: counts(&check.summary.by_category),
                        findings_used: check.summary.findings_used,
                        findings_unused: check.summary.findings_unused,
                        findings_unknown: check.summary.findings_unknown,
                        usage_known: check.summary.usage_known,
                        vmds_used: check.summary.vmds_used,
                        vmds_unused: check.summary.vmds_unused,
                    };
                    let report = VisualCheckReport {
                        mod_name: args.mod_name.clone(),
                        mod_path: mod_path.to_string_lossy().into_owned(),
                        generated_at: now_ms(),
                        elapsed_seconds: check.elapsed_seconds.unwrap_or(0.0),
                        host_version: check.host_version,
                        summary,
                        findings,
                        report_path: check.report_path,
                        vmd_count: check.vmd_count,
                        ws_model_count: check.ws_model_count,
                        rigid_count: check.rigid_count,
                        material_count: check.material_count,
                    };
                    Ok(WorkshopVisualCheckResult::Done {
                        report: Box::new(report),
                    })
                }
                HostRunOutcome::Failed {
                    exit_code,
                    message,
                    stderr,
                } => Ok(WorkshopVisualCheckResult::Failed {
                    code: super::host_lines::describe_check_failure(
                        exit_code,
                        &message,
                        stderr.as_deref(),
                    )
                    .into(),
                    message,
                }),
                _ => Ok(WorkshopVisualCheckResult::Failed {
                    code: "HOST_FAILED".into(),
                    message: "The host finished without reporting a check result.".into(),
                }),
            }
        }
    }
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![
        workshop_visual_check_run,
        workshop_visual_check_start,
        workshop_visual_check_cancel,
        workshop_visual_check_state,
        workshop_visual_check_set_failure
    ]
}

#[cfg(test)]
mod tests {
    use super::super::optimizer::scripted_fake::{ScriptedHostRunner, ScriptedHostStep};
    use super::*;

    #[test]
    fn visual_check_state_keeps_renderer_field_names() {
        let state = WorkshopVisualCheckState::Running {
            mod_name: "test.pack".into(),
            mod_path: "mods/test.pack".into(),
            stage: None,
            item: None,
            fraction: 0.0,
        };
        let payload = serde_json::to_value(state).unwrap();
        assert_eq!(payload["modName"], "test.pack");
        assert_eq!(payload["modPath"], "mods/test.pack");
        assert!(payload.get("mod_name").is_none());
        assert!(payload.get("mod_path").is_none());
    }

    #[tokio::test]
    async fn cancel_idle_visual_check_keeps_state_idle() {
        let ctx = CommandContext::for_test();
        workshop_visual_check_cancel(ctx.clone(), ()).await.unwrap();
        let state = workshop_visual_check_state(ctx, ()).await.unwrap();
        assert!(matches!(state.state, WorkshopVisualCheckState::Idle));
    }
    use crate::vanilla_pack_files_store::{
        VanillaPackFilesCacheEnsureResult, VanillaPackFilesCacheSkipped,
    };
    use std::path::Path;

    #[derive(Default)]
    struct CaptureEvents(Mutex<Vec<(String, String)>>);
    impl crate::events::EventSink for CaptureEvents {
        fn emit(&self, name: &str, payload_json: String) {
            self.0
                .lock()
                .unwrap()
                .push((name.to_string(), payload_json));
        }
    }

    fn fixture_time() -> f64 {
        1_700_000_123_456.0
    }

    fn units(value: &str) -> Vec<u16> {
        value.encode_utf16().collect()
    }

    fn scripted_step(value: &serde_json::Value) -> ScriptedHostStep {
        ScriptedHostStep {
            lines: value
                .get("lines")
                .and_then(serde_json::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            code: value
                .get("exitCode")
                .and_then(serde_json::Value::as_i64)
                .map(|code| code as i32)
                .or_else(|| {
                    if value
                        .get("exitCode")
                        .is_some_and(serde_json::Value::is_null)
                    {
                        None
                    } else {
                        Some(0)
                    }
                }),
            version_text: value
                .get("versionText")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            stderr_tail: value
                .get("stderr")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .into(),
            cancel_immediately: value.get("abort").is_some(),
            error: value
                .get("throws")
                .or_else(|| value.get("spawnError"))
                .and_then(serde_json::Value::as_str)
                .map(CommandError::internal),
            ..Default::default()
        }
    }

    fn result_json(result: WorkshopVisualCheckResult) -> serde_json::Value {
        serde_json::to_value(result).unwrap()
    }

    fn remove_null_values(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(object) => {
                object.retain(|_, value| !value.is_null());
                for value in object.values_mut() {
                    remove_null_values(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    remove_null_values(value);
                }
            }
            _ => {}
        }
    }

    fn normalize_numbers(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Number(number) => {
                if let Some(value) = number.as_f64() {
                    *number = serde_json::Number::from_f64(value).unwrap();
                }
            }
            serde_json::Value::Object(object) => {
                for value in object.values_mut() {
                    normalize_numbers(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    normalize_numbers(value);
                }
            }
            _ => {}
        }
    }

    #[tokio::test]
    async fn visual_check_fixture_rows_match_outcome_status_and_failure_details() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["cases"].as_array().unwrap() {
            let root = std::env::temp_dir().join(format!(
                "whmm-visual-check-{}",
                whmm_native_patches::helper::host::random_uuid()
            ));
            let host_dir = root.join("host");
            let reports = root.join("reports");
            let temp = root.join("temp");
            let cache = root.join("host-cache");
            let data = root.join("game-data");
            let user_data = root.join("user-data");
            for directory in [&host_dir, &reports, &temp, &cache, &data, &user_data] {
                fs::create_dir_all(directory).unwrap();
            }
            let host = host_dir.join("WH3AssetHost.exe");
            if row.get("hostExists").and_then(serde_json::Value::as_bool) != Some(false) {
                fs::write(&host, b"fixture host").unwrap();
            }
            let mod_info = &row["mod"];
            let mod_path = mod_info["path"].as_str().unwrap();
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: units(&host.to_string_lossy()),
                data_folder_units: units(&data.to_string_lossy()),
                schema_path_units: row
                    .get("dbSchemaPath")
                    .and_then(serde_json::Value::as_str)
                    .map(units),
                user_data_units: units(&user_data.to_string_lossy()),
                vanilla_file_index_path_units: Some(units("K:\\ud\\vanilla.bin")),
                reports_dir_units: units(&reports.to_string_lossy()),
                temp_dir_units: units(&temp.to_string_lossy()),
                host_cache_dir_units: units(&cache.to_string_lossy()),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: mod_info["name"].as_str().unwrap().into(),
                mod_path_units: units(mod_path),
                dependency_pack_paths_units: row
                    .get("dependencyPackPaths")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: row
                    .get("parentProcessId")
                    .and_then(serde_json::Value::as_u64)
                    .map(|pid| pid as u32),
            };
            let host_spec = &row["host"];
            let version = host_spec.get("version").cloned().unwrap_or_else(
                || serde_json::json!({"versionText":"0.6.0+c output=1 scan=1 check=2"}),
            );
            let check = host_spec.get("check");
            let mut steps = vec![scripted_step(&version)];
            steps.push(
                check
                    .map(scripted_step)
                    .unwrap_or_else(|| scripted_step(&serde_json::json!({"exitCode":0}))),
            );
            let runner = ScriptedHostRunner::new(steps);
            let index_override = if row.get("indexFails").is_some() {
                Some(Err(CommandError::internal("vanilla index failed")))
            } else if row.get("abortDuringIndex").is_some() {
                Some(Err(CommandError::cancelled()))
            } else {
                Some(Ok(VanillaPackFilesCacheEnsureResult {
                    status: "hit".into(),
                    path: "K:\\ud\\vanilla.bin".into(),
                    refreshed: 0,
                    kept: 1,
                    skipped: Vec::<VanillaPackFilesCacheSkipped>::new(),
                    detail: None,
                }))
            };
            let events = Arc::new(CaptureEvents::default());
            let ctx = CommandContext::for_test_with_sink(events.clone());
            let actual = result_json(
                run_visual_check(&ctx, &args, &runner, index_override, fixture_time)
                    .await
                    .unwrap(),
            );
            let expected = &row["expect"]["outcome"];
            assert_eq!(
                actual["status"],
                expected["status"],
                "{}",
                row["name"].as_str().unwrap()
            );
            if expected["status"] == "done" {
                let mut expected_report = expected["report"].clone();
                remove_null_values(&mut expected_report);
                normalize_numbers(&mut expected_report);
                assert_eq!(
                    actual["report"],
                    expected_report,
                    "{} report",
                    row["name"].as_str().unwrap()
                );
            }
            for field in ["code", "message"] {
                if let Some(expected_value) = expected.get(field) {
                    let mut expected_value = expected_value.clone();
                    if field == "message"
                        && expected_value
                            .as_str()
                            .is_some_and(|message| message.contains("$HOST"))
                    {
                        expected_value = serde_json::Value::String(
                            expected_value
                                .as_str()
                                .unwrap()
                                .replace("$HOST/WH3AssetHost.exe", &host.to_string_lossy()),
                        );
                    }
                    assert_eq!(
                        actual.get(field),
                        Some(&expected_value),
                        "{} field {field}",
                        row["name"].as_str().unwrap()
                    );
                }
            }
            let actual_progress: Vec<serde_json::Value> = events
                .0
                .lock()
                .unwrap()
                .iter()
                .filter(|(name, _)| name == "workshop_visual_check_progress")
                .map(|(_, payload)| {
                    let mut event: serde_json::Value = serde_json::from_str(payload).unwrap();
                    event.as_object_mut().unwrap().remove("requestId");
                    if event.get("item").is_none() {
                        event["item"] = serde_json::Value::Null;
                    }
                    event
                })
                .collect();
            let mut expected_progress: Vec<serde_json::Value> =
                row["expect"]["progress"].as_array().unwrap().to_vec();
            for event in &mut expected_progress {
                if let Some(fraction) = event["fraction"]
                    .as_str()
                    .and_then(|value| value.parse::<f64>().ok())
                {
                    event["fraction"] = serde_json::json!(fraction);
                }
            }
            assert_eq!(
                actual_progress,
                expected_progress,
                "{} progress",
                row["name"].as_str().unwrap()
            );
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn visual_check_report_names_match_all_fixture_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["reportNames"].as_array().unwrap() {
            let input = row["input"].as_str().unwrap();
            let expected = row["name"].as_str().unwrap();
            let name = input.rsplit(['\\', '/']).next().unwrap_or(input);
            assert_eq!(report_file_name(name, input), expected, "{input}");
        }
    }

    #[test]
    fn visual_check_request_text_matches_all_fixture_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/visualCheckCases.json"
        ))
        .unwrap();
        for row in fixture["requests"].as_array().unwrap() {
            let input = &row["input"];
            let str_units = |value: &str| value.encode_utf16().collect::<Vec<_>>();
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: str_units("C:\\host\\WH3AssetHost.exe"),
                data_folder_units: str_units("K:\\game\\data"),
                schema_path_units: input
                    .get("schema")
                    .and_then(serde_json::Value::as_str)
                    .map(str_units),
                user_data_units: str_units("K:\\ud"),
                reports_dir_units: str_units("K:\\ud\\reports"),
                vanilla_file_index_path_units: Some(str_units("K:\\ud\\vanilla.bin")),
                temp_dir_units: str_units("K:\\ud\\tmp"),
                host_cache_dir_units: str_units("K:\\ud\\host-cache"),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: "x.pack".into(),
                mod_path_units: str_units("C:\\ws\\x.pack"),
                dependency_pack_paths_units: input
                    .get("deps")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(str_units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: None,
            };
            let request = check_request(
                &args,
                Path::new("K:\\ud\\reports\\x.check.txt"),
                Path::new("K:\\ud\\host-cache"),
            )
            .unwrap();
            assert_eq!(
                request.to_json_string(),
                row["requestText"].as_str().unwrap()
            );
        }
    }

    #[test]
    fn request_cases_check_text_matches_all_rows() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/requestCases.json"
        ))
        .unwrap();
        for row in fixture["check"].as_array().unwrap() {
            let input = &row["input"];
            let args = WorkshopVisualCheckRunArgs {
                host_exe_units: units("C:\\host\\WH3AssetHost.exe"),
                data_folder_units: units("K:\\game\\data"),
                schema_path_units: input
                    .get("schema")
                    .and_then(serde_json::Value::as_str)
                    .map(units),
                user_data_units: units("K:\\ud"),
                vanilla_file_index_path_units: Some(units("K:\\ud\\vanilla.bin")),
                reports_dir_units: units("K:\\ud\\reports"),
                temp_dir_units: units("K:\\ud\\tmp"),
                host_cache_dir_units: units("K:\\ud\\host-cache"),
                game: "warhammer3".into(),
                vanilla_pack_names: Vec::new(),
                wvfc_generation: 1,
                mod_name: "x.pack".into(),
                mod_path_units: units("C:\\ws\\x.pack"),
                dependency_pack_paths_units: input
                    .get("deps")
                    .and_then(serde_json::Value::as_array)
                    .map(|paths| {
                        paths
                            .iter()
                            .filter_map(serde_json::Value::as_str)
                            .map(units)
                            .collect()
                    })
                    .unwrap_or_default(),
                parent_pid: None,
            };
            let request = check_request(
                &args,
                Path::new("K:\\ud\\reports\\x.check.txt"),
                Path::new("K:\\ud\\host-cache"),
            )
            .unwrap();
            assert_eq!(
                request.to_json_string(),
                row["requestText"].as_str().unwrap()
            );
        }
    }
}
