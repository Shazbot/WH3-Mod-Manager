//! One-shot host seam and optimizer request support (S20-1b).
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Mutex;

use crate::asset_host_run::{AssetHostExit, HostEvent, host_command, run_host};
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::registry::Command;
use serde::{Deserialize, Serialize};
use whmm_core::json::{Json, JsonObject};

pub(crate) type CancelFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
pub(crate) type HostRunFuture<'a> =
    Pin<Box<dyn Future<Output = Result<AssetHostExit, CommandError>> + Send + 'a>>;
pub(crate) type HostEventHandler = Box<dyn FnMut(HostEvent) + Send>;

/// The single seam between optimizer orchestration and WH3AssetHost. The production implementation keeps the
/// executable-name and verb guards and streams stdout through `asset_host_run::run_host`.
pub(crate) trait HostRunner: Send + Sync {
    fn run<'a>(
        &'a self,
        executable: &'a Path,
        args: &'a [String],
        low_priority: bool,
        on_event: HostEventHandler,
        cancel: CancelFuture<'a>,
    ) -> HostRunFuture<'a>;
}

pub(crate) struct ProcessHostRunner;

impl HostRunner for ProcessHostRunner {
    fn run<'a>(
        &'a self,
        executable: &'a Path,
        args: &'a [String],
        low_priority: bool,
        on_event: HostEventHandler,
        cancel: CancelFuture<'a>,
    ) -> HostRunFuture<'a> {
        Box::pin(async move {
            let named_host = executable
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    if cfg!(windows) {
                        name.eq_ignore_ascii_case("WH3AssetHost.exe")
                    } else {
                        name == "WH3AssetHost.exe"
                    }
                });
            if !executable.is_absolute() || !named_host {
                return Err(CommandError::invalid_args(
                    "WH3AssetHost path must be an absolute WH3AssetHost.exe",
                ));
            }
            crate::asset_host_run::check_verb(args)?;
            let command = host_command(executable, args, low_priority);
            run_host(command, executable, low_priority, on_event, cancel).await
        })
    }
}

pub(crate) fn path_from_units(units: &[u16]) -> Result<PathBuf, CommandError> {
    crate::game_paths::path_from_units(units)
        .ok_or_else(|| CommandError::invalid_args("Invalid path"))
}

fn append_host_path(units: &[u16], child: &str) -> Result<String, CommandError> {
    let path = path_from_units(units)?;
    let source = String::from_utf16_lossy(units);
    if source.contains('\\') || source.as_bytes().get(1) == Some(&b':') {
        Ok(format!(
            "{}\\{}",
            source.trim_end_matches(['\\', '/']),
            child
        ))
    } else {
        Ok(path.join(child).to_string_lossy().into_owned())
    }
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerCacheArgs {
    pub game_folder_units: Vec<u16>,
    pub cache_root_units: Option<Vec<u16>>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerCacheInfo {
    pub size: f64,
    pub entry_count: f64,
    pub has_contents: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerInspectArgs {
    pub paths_units: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerGameIdentityArgs {
    pub data_folder_units: Vec<u16>,
    pub pack_names: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerOpenArgs {
    pub handle_id: String,
    pub game_folder_units: Vec<u16>,
    pub cache_root_units: Option<Vec<u16>>,
    pub data_folder_units: Vec<u16>,
    pub host_exe_units: Vec<u16>,
    pub schema_path_units: Option<Vec<u16>>,
    pub user_data_units: Vec<u16>,
    pub game: String,
    pub vanilla_pack_names: Vec<String>,
    #[specta(type = f64)]
    pub wvfc_generation: u64,
    pub options: super::host_lines::WorkshopOptimizerOptions,
    pub compress_rigid_models: bool,
    pub low_priority: bool,
    pub parent_pid: Option<u32>,
    pub load_order: Vec<OptimizerLoadOrderItem>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerLoadOrderItem {
    pub name: String,
    pub path_units: Vec<u16>,
    pub workshop_id: Option<String>,
    pub req_mod_id_to_name: Option<Vec<(String, String)>>,
    pub dependency_packs: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerMod {
    pub name: String,
    pub path_units: Vec<u16>,
    pub size: f64,
    pub mtime_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerModRecord {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_kind: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_batch_size: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joined_background: Option<bool>,
    pub relevant_consumers: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skip_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_marker: Option<OptimizerFailureMarker>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<Option<i32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_log_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerFailureMarker {
    pub message: String,
    pub created_at: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerProgress {
    pub request_id: String,
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fraction: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from_cache: Option<bool>,
}
impl BackendEvent for WorkshopOptimizerProgress {
    const NAME: &'static str = "workshop_optimizer_progress";
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerOpenResult {
    pub ok: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerSnapshot {
    pub log_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub records: Vec<OptimizerModRecord>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerPlanValue {
    pub plan_id: String,
    pub key: String,
    pub cached: bool,
}

fn plan_key_from_id(plan_id: &str) -> Option<String> {
    let (_, key) = plan_id.rsplit_once(':')?;
    (key.len() == 32 && key.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then(|| key.to_ascii_lowercase())
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerPlanResult {
    pub plan: Option<OptimizerPlanValue>,
    pub log_lines: Vec<String>,
    pub warnings: Vec<String>,
    pub record: OptimizerModRecord,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(
    tag = "status",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum WorkshopOptimizerProduceResult {
    Ready {
        pack_path_units: Vec<u16>,
        from_cache: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        report_path_units: Option<Vec<u16>>,
        warnings: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        summary: Option<OptimizerSummary>,
    },
    Skipped,
    Failed {
        message: String,
        warnings: Vec<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct OptimizerSummary {
    pub(crate) source_bytes: f64,
    pub(crate) output_bytes: f64,
    pub(crate) texture_bytes_saved: f64,
    pub(crate) draw_calls_eliminated: f64,
    pub(crate) merged_models_generated: f64,
}

fn optimizer_summary(value: Option<&Json>) -> Option<OptimizerSummary> {
    let number = |name| {
        value
            .and_then(|object| object.get(name))
            .and_then(|value| match value {
                Json::Num(number) => Some(*number),
                _ => None,
            })
            .unwrap_or(0.0)
    };
    value.map(|_| OptimizerSummary {
        source_bytes: number("sourceBytes"),
        output_bytes: number("outputBytes"),
        texture_bytes_saved: number("textureBytesSaved"),
        draw_calls_eliminated: number("drawCallsEliminated"),
        merged_models_generated: number("mergedModelsGenerated"),
    })
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerProduceEnvelope {
    pub result: WorkshopOptimizerProduceResult,
    pub record: OptimizerModRecord,
    pub log_lines: Vec<String>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerCloseResult {
    pub records: Vec<OptimizerModRecord>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerHandleArgs {
    pub handle_id: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerPrepareArgs {
    pub handle_id: String,
    pub mods: Vec<OptimizerMod>,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerPlanArgs {
    pub handle_id: String,
    #[serde(rename = "mod")]
    pub mod_info: OptimizerMod,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerPlanIdArgs {
    pub handle_id: String,
    #[serde(rename = "mod")]
    pub mod_info: OptimizerMod,
    pub plan_id: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerProduceArgs {
    pub handle_id: String,
    #[serde(rename = "mod")]
    pub mod_info: OptimizerMod,
    pub plan_id: String,
    pub after_join: bool,
    #[serde(default)]
    pub background: bool,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct WorkshopOptimizerResetArgs {}

struct OptimizerSession {
    args: WorkshopOptimizerOpenArgs,
    cache: super::cache::WorkshopOptimizerCache,
    warnings: Vec<String>,
    records: HashMap<String, OptimizerModRecord>,
    plans: HashMap<String, OptimizerPlanState>,
    host_available: Option<bool>,
    host_version: Option<super::host_lines::HostVersions>,
    probe_answers: HashMap<String, ProbeAnswer>,
    temp_cleaned: bool,
    game_identity_override: Option<String>,
    schema_digest_override: Option<String>,
    #[cfg(test)]
    test_wvfc: Option<TestWvfcControl>,
    #[cfg(test)]
    test_path_overrides: HashMap<String, PathBuf>,
    #[cfg(test)]
    test_wvfc_attempted: bool,
}

fn filesystem_path(_session: &OptimizerSession, path: &Path) -> PathBuf {
    #[cfg(test)]
    if let Some(mapped) = _session
        .test_path_overrides
        .get(&path.to_string_lossy().to_lowercase())
    {
        return mapped.clone();
    }
    path.to_path_buf()
}

#[cfg(test)]
#[derive(Clone)]
struct TestWvfcControl {
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    fail_calls: HashSet<usize>,
    always_fail: bool,
}

#[derive(Clone)]
struct ProbeAnswer {
    relevant_paths: HashSet<String>,
    seconds: f64,
    batch_size: u32,
}

#[derive(Clone)]
struct OptimizerPlanState {
    mod_info: OptimizerMod,
    key: String,
    base: super::key::KeyBase,
    consumers: Vec<super::key::KeyedConsumer>,
    relevant_paths: HashSet<String>,
}

struct PlanKeyData {
    key: String,
    key_kind: String,
    relevant_consumers: Vec<String>,
    alias: Option<(String, String)>,
    base: super::key::KeyBase,
    consumers: Vec<super::key::KeyedConsumer>,
    relevant_paths: HashSet<String>,
    probe_seconds: Option<f64>,
    probe_batch_size: Option<u32>,
}

#[derive(Default)]
struct HandleRegistry {
    sessions: HashMap<String, std::sync::Arc<tokio::sync::Mutex<OptimizerSession>>>,
    lru: VecDeque<String>,
}

#[derive(Default)]
pub(crate) struct OptimizerHandles(Mutex<HandleRegistry>);

fn get_handle(
    ctx: &CommandContext,
    id: &str,
) -> Result<std::sync::Arc<tokio::sync::Mutex<OptimizerSession>>, CommandError> {
    let mut registry = ctx
        .backend()
        .shared
        .workshop_optimizer
        .0
        .lock()
        .map_err(|_| CommandError::internal("Optimizer handle registry poisoned"))?;
    let session = registry.sessions.get(id).cloned().ok_or_else(|| {
        CommandError::new("HANDLE_GONE", "Workshop optimizer handle is unavailable.")
    })?;
    registry.lru.retain(|candidate| candidate != id);
    registry.lru.push_back(id.to_string());
    Ok(session)
}

fn cache_root(args: &WorkshopOptimizerOpenArgs) -> Result<PathBuf, CommandError> {
    Ok(match &args.cache_root_units {
        Some(units) => path_from_units(units)?,
        None => path_from_units(&args.game_folder_units)?.join("whmm_optimized_mods"),
    })
}

fn record_for(session: &mut OptimizerSession, item: &OptimizerMod) -> OptimizerModRecord {
    let path = String::from_utf16(&item.path_units).unwrap_or_default();
    session
        .records
        .entry(path.clone())
        .or_insert_with(|| empty_record(item))
        .clone()
}

fn empty_record(item: &OptimizerMod) -> OptimizerModRecord {
    OptimizerModRecord {
        path: String::from_utf16(&item.path_units).unwrap_or_default(),
        key_kind: None,
        probe_seconds: None,
        probe_batch_size: None,
        joined_background: None,
        relevant_consumers: Vec::new(),
        probe_error: None,
        skip_reason: None,
        failure_marker: None,
        seconds: None,
        exit_code: None,
        host_log_path: None,
    }
}

async fn ensure_vanilla_index(
    ctx: &CommandContext,
    session: &mut OptimizerSession,
) -> Result<crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureResult, CommandError> {
    #[cfg(test)]
    if let Some(control) = session.test_wvfc.clone() {
        if session.test_wvfc_attempted {
            return Ok(
                crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureResult {
                    status: "hit".into(),
                    path: append_host_path(
                        &session.args.user_data_units,
                        "vanilla-pack-files-cache.bin",
                    )?,
                    refreshed: 0,
                    kept: 0,
                    skipped: Vec::new(),
                    detail: None,
                },
            );
        }
        let call = control
            .calls
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if control.always_fail || control.fail_calls.contains(&call) {
            return Err(CommandError::internal("vanilla index failed"));
        }
        session.test_wvfc_attempted = true;
        return Ok(
            crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureResult {
                status: "hit".into(),
                path: path_from_units(&session.args.user_data_units)?
                    .join("vanilla-pack-files-cache.bin")
                    .to_string_lossy()
                    .into_owned(),
                refreshed: 0,
                kept: 0,
                skipped: Vec::new(),
                detail: None,
            },
        );
    }
    crate::vanilla_pack_files_store::vanilla_pack_files_cache_ensure(
        ctx.clone(),
        crate::vanilla_pack_files_store::VanillaPackFilesCacheEnsureArgs {
            game: session.args.game.clone(),
            data_folder: path_from_units(&session.args.data_folder_units)?
                .to_string_lossy()
                .into_owned(),
            pack_names: session.args.vanilla_pack_names.clone(),
            pack_paths: None,
            user_data_path: path_from_units(&session.args.user_data_units)?
                .to_string_lossy()
                .into_owned(),
            generation: session.args.wvfc_generation,
        },
    )
    .await
}

fn snapshot(session: &OptimizerSession, logs: Vec<String>) -> WorkshopOptimizerSnapshot {
    WorkshopOptimizerSnapshot {
        log_lines: logs,
        warnings: session.warnings.clone(),
        records: session.records.values().cloned().collect(),
    }
}

async fn run_collected(
    ctx: &CommandContext,
    runner: &dyn HostRunner,
    host: &Path,
    args: &[String],
    low_priority: bool,
    progress: bool,
) -> Result<
    (
        super::host_lines::HostRunOutcome,
        bool,
        crate::asset_host_run::AssetHostExit,
        bool,
    ),
    HostRunError,
> {
    let tracker = super::host_lines::HostProgressTracker::new(None);
    let mut tracker = tracker;
    let progress_context = ctx.clone();
    let callback = progress.then(|| {
        Box::new(move |line: &super::host_lines::HostProgressLine| {
            let fraction = tracker.update(&line.stage, line.current, line.total);
            if let Some(request_id) = progress_context.request_id() {
                let event = WorkshopOptimizerProgress {
                    request_id: request_id.to_string(),
                    stage: line.stage.clone(),
                    item: line.item.clone(),
                    fraction: Some(fraction),
                    from_cache: None,
                };
                progress_context.emit(&event);
                progress_context
                    .backend()
                    .shared
                    .workshop_staging_progress
                    .publish(&event);
                if let Ok(value) = serde_json::to_value(&event) {
                    progress_context
                        .backend()
                        .shared
                        .workshop_background
                        .publish_for(request_id, value);
                }
            }
        }) as super::host_lines::ProgressCallback
    });
    let collector = std::sync::Arc::new(Mutex::new(super::host_lines::HostRunCollector::new(
        callback,
    )));
    let stream = std::sync::Arc::clone(&collector);
    let started = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let started_signal = std::sync::Arc::clone(&started);
    let exit = runner
        .run(
            host,
            args,
            low_priority,
            Box::new(move |event| match event {
                HostEvent::Started(_) => {
                    started_signal.store(true, std::sync::atomic::Ordering::Release)
                }
                HostEvent::Line(line) => {
                    if let Ok(mut collector) = stream.lock() {
                        collector.handle_line(&line);
                    }
                }
            }),
            Box::pin(ctx.cancelled()),
        )
        .await
        .map_err(|error| HostRunError {
            error,
            started: started.load(std::sync::atomic::Ordering::Acquire),
        })?;
    let started = started.load(std::sync::atomic::Ordering::Acquire);
    let (outcome, reported_error) = {
        let mut collector = collector.lock().map_err(|_| HostRunError {
            error: CommandError::internal("Optimizer host collector poisoned"),
            started,
        })?;
        collector.set_version_text(&exit.version_text);
        (
            collector.outcome(exit.code, false, &exit.stderr_tail),
            collector.reported_error(),
        )
    };
    Ok((outcome, reported_error, exit, started))
}

#[derive(Debug)]
struct HostRunError {
    error: CommandError,
    started: bool,
}

struct TempCleanup(Vec<PathBuf>);
impl Drop for TempCleanup {
    fn drop(&mut self) {
        for path in &self.0 {
            let _ = std::fs::remove_file(path);
        }
    }
}

async fn ensure_host(
    ctx: &CommandContext,
    runner: &dyn HostRunner,
    session: &mut OptimizerSession,
) -> Result<bool, CommandError> {
    if let Some(available) = session.host_available {
        return Ok(available);
    }
    let host = path_from_units(&session.args.host_exe_units)?;
    if !host.is_file() {
        session.host_available = Some(false);
        session.warnings.push(
            "The mod optimizer (WH3AssetHost.exe) was not found; plain copies are used.".into(),
        );
        return Ok(false);
    }
    let check = run_collected(
        ctx,
        runner,
        &host,
        &super::host_lines::check_dds_args(),
        false,
        false,
    )
    .await;
    if let Err(error) = &check {
        if error.error.code == crate::error::CANCELLED {
            return Err(error.error.clone());
        }
    }
    let version = run_collected(
        ctx,
        runner,
        &host,
        &super::host_lines::version_args(),
        false,
        false,
    )
    .await;
    if let Err(error) = &version {
        if error.error.code == crate::error::CANCELLED {
            return Err(error.error.clone());
        }
    }
    let check_ok = check.as_ref().is_ok_and(|(outcome, _, _, _)| {
        matches!(
            outcome,
            super::host_lines::HostRunOutcome::Result(_) | super::host_lines::HostRunOutcome::Ok
        )
    });
    let versions = version
        .as_ref()
        .ok()
        .and_then(|(_, _, exit, _)| super::host_lines::parse_host_version_line(&exit.version_text));
    let available = check_ok && versions.is_some();
    session.host_version = versions;
    session.host_available = Some(available);
    if !available {
        session.warnings.push("The installed WH3AssetHost does not support mod optimization (or its native library failed to load); plain copies are used.".into());
    }
    Ok(available)
}

#[specta::specta]
pub async fn workshop_optimizer_open(
    ctx: CommandContext,
    args: WorkshopOptimizerOpenArgs,
) -> Result<WorkshopOptimizerOpenResult, CommandError> {
    let cache = super::cache::WorkshopOptimizerCache::new(super::cache::CacheOptions::new(
        cache_root(&args)?,
    ));
    let session = std::sync::Arc::new(tokio::sync::Mutex::new(OptimizerSession {
        args: args.clone(),
        cache,
        warnings: Vec::new(),
        records: HashMap::new(),
        plans: HashMap::new(),
        host_available: None,
        host_version: None,
        probe_answers: HashMap::new(),
        temp_cleaned: false,
        game_identity_override: None,
        schema_digest_override: None,
        #[cfg(test)]
        test_wvfc: None,
        #[cfg(test)]
        test_path_overrides: HashMap::new(),
        #[cfg(test)]
        test_wvfc_attempted: false,
    }));
    let mut registry = ctx
        .backend()
        .shared
        .workshop_optimizer
        .0
        .lock()
        .map_err(|_| CommandError::internal("Optimizer handle registry poisoned"))?;
    registry.sessions.remove(&args.handle_id);
    registry
        .lru
        .retain(|candidate| candidate != &args.handle_id);
    while registry.sessions.len() >= 4 {
        if let Some(evicted) = registry.lru.pop_front() {
            if let Some(session) = registry.sessions.remove(&evicted) {
                if let Ok(session) = session.try_lock() {
                    session.cache.unpin_all();
                }
            }
        } else {
            break;
        }
    }
    registry.sessions.insert(args.handle_id.clone(), session);
    registry.lru.push_back(args.handle_id);
    Ok(WorkshopOptimizerOpenResult { ok: true })
}

#[specta::specta]
pub async fn workshop_optimizer_prepare(
    ctx: CommandContext,
    args: WorkshopOptimizerPrepareArgs,
) -> Result<WorkshopOptimizerSnapshot, CommandError> {
    prepare_with_runner(ctx, args, &ProcessHostRunner).await
}

async fn prepare_with_runner(
    ctx: CommandContext,
    args: WorkshopOptimizerPrepareArgs,
    runner: &dyn HostRunner,
) -> Result<WorkshopOptimizerSnapshot, CommandError> {
    let session = get_handle(&ctx, &args.handle_id)?;
    let mut session = session.lock().await;
    let candidates: Vec<_> = args
        .mods
        .iter()
        .filter(|item| {
            path_from_units(&item.path_units).is_ok_and(|path| {
                super::inspect::pack_has_optimizable_visuals(&filesystem_path(&session, &path))
            })
        })
        .collect();
    if candidates.is_empty() {
        return Ok(snapshot(&session, Vec::new()));
    }
    let available = match ensure_host(&ctx, runner, &mut session).await {
        Err(error) if error.code == crate::error::CANCELLED => return Err(error),
        Err(error) => {
            session.warnings.push(error.message);
            false
        }
        Ok(available) => available,
    };
    let mut need_probe = Vec::new();
    if available {
        for item in &candidates {
            let Some(plan_data) = key_for_plan(&session, item)? else {
                continue;
            };
            if plan_data.consumers.is_empty() || plan_data.key_kind != "exact (probe unavailable)" {
                continue;
            }
            let cached_alias = session
                .cache
                .resolve_alias(&plan_data.key)
                .is_some_and(|alias| {
                    session.cache.lookup(&alias).is_some()
                        || session.cache.lookup_failure(&alias).is_some()
                });
            if !cached_alias {
                need_probe.push(*item);
            }
        }
    }
    if available && !need_probe.is_empty() {
        if !session.temp_cleaned {
            session
                .cache
                .clean_temp(super::cache::DEFAULT_CLEAN_TEMP_MS);
            session.temp_cleaned = true;
        }
        match batch_probe(&ctx, runner, &mut session, &need_probe).await {
            Ok(Some(line)) => {
                let lines = vec![line];
                return Ok(snapshot(&session, lines));
            }
            Ok(None) => {}
            Err(error) if error.code == crate::error::CANCELLED => return Err(error),
            Err(error) => {
                for item in &need_probe {
                    let mut record = record_for(&mut session, item);
                    record.probe_error = Some(error.message.clone());
                    session.records.insert(record.path.clone(), record);
                }
            }
        }
    }
    Ok(snapshot(&session, Vec::new()))
}

async fn batch_probe(
    ctx: &CommandContext,
    runner: &dyn HostRunner,
    session: &mut OptimizerSession,
    candidates: &[&OptimizerMod],
) -> Result<Option<String>, CommandError> {
    let vanilla = ensure_vanilla_index(ctx, session).await;
    let index_error = match vanilla {
        Err(error) if error.code == crate::error::CANCELLED => return Err(error),
        Err(error) => Some(error.message),
        Ok(result) if result.status == "cancelled" => return Err(CommandError::cancelled()),
        Ok(result) if result.status != "hit" && result.status != "written" => {
            Some(result.detail.unwrap_or_else(|| {
                format!("Native vanilla pack files cache ensure {}.", result.status)
            }))
        }
        Ok(_) => None,
    };
    if let Some(message) = index_error {
        for item in candidates {
            let mut record = record_for(session, item);
            record.probe_error = Some(message.clone());
            session.records.insert(record.path.clone(), record);
        }
        return Ok(Some(format!("Optimizer probe failed ({message}).")));
    }
    let data = path_from_units(&session.args.data_folder_units)?;
    let all_paths: Vec<_> = session
        .args
        .load_order
        .iter()
        .filter_map(|item| path_from_units(&item.path_units).ok())
        .filter(|path| filesystem_path(session, path).is_file())
        .collect();
    let source_paths: Vec<_> = candidates
        .iter()
        .map(|item| path_from_units(&item.path_units))
        .collect::<Result<_, _>>()?;
    let mut request = JsonObject::new();
    request.insert("schemaVersion", Json::Num(1.0));
    request.insert(
        "gameDirectory",
        Json::from(data.to_string_lossy().into_owned()),
    );
    request.insert(
        "vanillaFileIndexPath",
        Json::from(append_host_path(
            &session.args.user_data_units,
            "vanilla-pack-files-cache.bin",
        )?),
    );
    request.insert(
        "sourcePackPath",
        Json::from(source_paths[0].to_string_lossy().into_owned()),
    );
    if let Some(schema) = session.args.schema_path_units.as_deref() {
        request.insert(
            "dbSchemaPath",
            Json::from(path_from_units(schema)?.to_string_lossy().into_owned()),
        );
    }
    request.insert(
        "consumerPackPaths",
        Json::Arr(
            all_paths
                .iter()
                .map(|path| Json::from(path.to_string_lossy().into_owned()))
                .collect(),
        ),
    );
    request.insert("probeOnly", Json::Bool(true));
    request.insert(
        "probeSources",
        Json::Arr(
            source_paths
                .iter()
                .map(|path| Json::from(path.to_string_lossy().into_owned()))
                .collect(),
        ),
    );
    request.insert(
        "cacheDirectory",
        Json::from(
            session
                .cache
                .host_cache_directory()
                .to_string_lossy()
                .into_owned(),
        ),
    );
    session
        .cache
        .ensure_directories()
        .map_err(|error| CommandError::internal(error.to_string()))?;
    let request_path = session.cache.new_temp_path("request.json");
    let _cleanup = TempCleanup(vec![request_path.clone()]);
    std::fs::write(&request_path, Json::Obj(request).to_json_string())
        .map_err(|error| CommandError::internal(error.to_string()))?;
    let host = path_from_units(&session.args.host_exe_units)?;
    let started = session.cache.now();
    let run = run_collected(
        ctx,
        runner,
        &host,
        &super::host_lines::optimize_args(&request_path.to_string_lossy(), session.args.parent_pid),
        session.args.low_priority,
        false,
    )
    .await;
    let (outcome, _, _, _) = match run {
        Ok(run) => run,
        Err(error) if error.error.code == crate::error::CANCELLED => return Err(error.error),
        Err(error) => {
            for item in candidates {
                let mut record = record_for(session, item);
                record.probe_error = Some(error.error.message.clone());
                session.records.insert(record.path.clone(), record);
            }
            let line = if error.error.message.to_ascii_lowercase().contains("spawn") {
                format!(
                    "Optimizer probe did not answer ({}); keying on every enabled mod.",
                    error.error.message
                )
            } else {
                format!("Optimizer probe failed ({}).", error.error.message)
            };
            return Ok(Some(line));
        }
    };
    let super::host_lines::HostRunOutcome::Probe(probe) = outcome else {
        let message = match &outcome {
            super::host_lines::HostRunOutcome::Failed { message, .. } => message.clone(),
            _ => format!("unexpected host answer ({})", outcome.kind()),
        };
        for item in candidates {
            let mut record = record_for(session, item);
            record.probe_error = Some(message.clone());
            session.records.insert(record.path.clone(), record);
        }
        return Ok(Some(format!(
            "Optimizer probe did not answer ({message}); keying on every enabled mod."
        )));
    };
    let elapsed_seconds = ((session.cache.now() - started) / 1000.0).max(0.0);
    if probe.get("sources").and_then(Json::as_arr).is_none() {
        let message = "unexpected host answer (probe)";
        for item in candidates {
            let mut record = record_for(session, item);
            record.probe_error = Some(message.into());
            session.records.insert(record.path.clone(), record);
        }
        return Ok(Some(format!(
            "Optimizer probe did not answer ({message}); keying on every enabled mod."
        )));
    }
    if let Some(sources) = probe.get("sources").and_then(Json::as_arr) {
        for source in sources {
            let Some(source_path) = source.get("sourcePackPath").and_then(Json::as_str) else {
                continue;
            };
            let key = source_path.replace('/', "\\").to_lowercase();
            let paths = source
                .get("consumers")
                .and_then(Json::as_arr)
                .into_iter()
                .flatten()
                .filter(|consumer| matches!(consumer.get("relevant"), Some(Json::Bool(true))))
                .filter_map(|consumer| {
                    consumer
                        .get("path")
                        .and_then(Json::as_str)
                        .map(|path| path.replace('/', "\\").to_lowercase())
                })
                .collect::<HashSet<_>>();
            session.probe_answers.insert(
                key,
                ProbeAnswer {
                    relevant_paths: paths,
                    seconds: elapsed_seconds,
                    batch_size: candidates.len() as u32,
                },
            );
        }
    }
    let packs_scanned = probe
        .get("packsScanned")
        .and_then(|value| match value {
            Json::Num(number) => Some(*number),
            _ => None,
        })
        .unwrap_or(0.0);
    let cache_hits = probe
        .get("scanCacheHits")
        .and_then(|value| match value {
            Json::Num(number) => Some(*number),
            _ => None,
        })
        .unwrap_or(0.0);
    Ok(Some(format!(
        "Optimizer probe: {} mod(s) against {} enabled pack(s) in {:.1} s ({} scanned, {} from the scan cache)",
        candidates.len(),
        all_paths.len(),
        elapsed_seconds,
        packs_scanned,
        cache_hits
    )))
}

fn key_for_plan(
    session: &OptimizerSession,
    item: &OptimizerMod,
) -> Result<Option<PlanKeyData>, CommandError> {
    let source_path = path_from_units(&item.path_units)?;
    let source_name = item.name.encode_utf16().collect::<Vec<_>>();
    let versions = session
        .host_version
        .as_ref()
        .ok_or_else(|| CommandError::internal("Host version has not been checked"))?;
    let data = path_from_units(&session.args.data_folder_units)?;
    let identity_paths: Vec<_> = session
        .args
        .vanilla_pack_names
        .iter()
        .map(|name| data.join(name))
        .collect();
    let game_identity = session
        .game_identity_override
        .clone()
        .unwrap_or_else(|| super::inspect::compute_game_identity(&identity_paths));
    let schema_digest = session.schema_digest_override.clone().unwrap_or_else(|| {
        session
            .args
            .schema_path_units
            .as_deref()
            .and_then(|units| path_from_units(units).ok())
            .and_then(|path| super::inspect::hash_file_sha256(&path).ok())
            .unwrap_or_default()
    });
    let base = super::key::KeyBase {
        profile: super::host_lines::WORKSHOP_OPTIMIZER_PROFILE_ID.into(),
        options: super::host_lines::build_cache_options(
            session.args.compress_rigid_models,
            Some(&session.args.options),
        ),
        source_name,
        source_size: item.size,
        source_mtime_ms: item.mtime_ms,
        output_version: versions.output_version,
        scan_version: versions.scan_version,
        game_identity,
        schema_digest,
    };
    let mut consumers = Vec::new();
    let comparable = |path: &Path| path.to_string_lossy().replace('/', "\\").to_lowercase();
    let source_key = comparable(&source_path);
    let source_order_index = session.args.load_order.iter().position(|load| {
        path_from_units(&load.path_units).is_ok_and(|path| comparable(&path) == source_key)
    });
    for (load_index, load) in session.args.load_order.iter().enumerate() {
        let path = path_from_units(&load.path_units)?;
        if comparable(&path) == source_key {
            continue;
        }
        let fs_path = filesystem_path(session, &path);
        let Ok(metadata) = std::fs::metadata(fs_path) else {
            continue;
        };
        consumers.push(super::key::KeyedConsumer {
            path: load.path_units.clone(),
            size: metadata.len() as f64,
            mtime_ms: metadata
                .modified()
                .ok()
                .and_then(whmm_core::js::node_mtime_ms)
                .unwrap_or(0.0),
            before_source: source_order_index.is_none_or(|source_index| load_index < source_index),
        });
    }
    let source = session.args.load_order.iter().find(|mod_info| {
        path_from_units(&mod_info.path_units).is_ok_and(|path| {
            path.to_string_lossy().replace('/', "\\").to_lowercase() == source_key
        })
    });
    let (source_id, required_ids, required_names) =
        source.map_or((String::new(), Vec::new(), Vec::new()), |source| {
            (
                source.workshop_id.clone().unwrap_or_default(),
                source
                    .req_mod_id_to_name
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(id, _)| id)
                    .collect(),
                source
                    .dependency_packs
                    .clone()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|name| name.to_lowercase())
                    .collect(),
            )
        });
    let mut dependency_paths = Vec::new();
    for load in &session.args.load_order {
        let load_path = path_from_units(&load.path_units)?;
        if load_path == source_path || !filesystem_path(session, &load_path).is_file() {
            continue;
        }
        let source_requires = load
            .workshop_id
            .as_ref()
            .is_some_and(|id| required_ids.contains(id))
            || required_names.contains(&load.name.to_lowercase());
        let load_requires = (!source_id.is_empty()
            && load
                .req_mod_id_to_name
                .as_ref()
                .is_some_and(|pairs| pairs.iter().any(|(id, _)| id == &source_id)))
            || load.dependency_packs.as_ref().is_some_and(|names| {
                names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&item.name))
            });
        if source_requires || load_requires {
            dependency_paths.push(load.path_units.clone());
        }
    }
    if let Some(answer) = session.probe_answers.get(&source_key) {
        let mut relevant_paths = answer.relevant_paths.clone();
        relevant_paths.extend(dependency_paths.iter().map(|path| {
            String::from_utf16_lossy(path)
                .replace('/', "\\")
                .to_lowercase()
        }));
        let relevant: Vec<_> = consumers
            .iter()
            .filter(|consumer| {
                let path = String::from_utf16_lossy(&consumer.path)
                    .replace('/', "\\")
                    .to_lowercase();
                relevant_paths.contains(&path)
            })
            .cloned()
            .collect();
        let names = relevant
            .iter()
            .map(|consumer| {
                String::from_utf16_lossy(&consumer.path)
                    .rsplit(['\\', '/'])
                    .next()
                    .unwrap_or("")
                    .to_string()
            })
            .collect();
        let Some(narrow) = super::key::build_narrow_key(&base, &relevant) else {
            return Ok(None);
        };
        let exact = super::key::build_exact_key(&base, &consumers);
        Ok(Some(PlanKeyData {
            key: narrow.clone(),
            key_kind: "narrow (probed)".into(),
            relevant_consumers: names,
            alias: exact.map(|exact| (exact, narrow)),
            base,
            consumers,
            relevant_paths,
            probe_seconds: Some(answer.seconds),
            probe_batch_size: Some(answer.batch_size),
        }))
    } else {
        if consumers.is_empty() {
            let Some(key) = super::key::build_narrow_key(&base, &[]) else {
                return Ok(None);
            };
            let exact = super::key::build_exact_key(&base, &consumers);
            if let Some(alias_key) = exact
                .as_ref()
                .and_then(|exact| session.cache.resolve_alias(exact))
            {
                return Ok(Some(PlanKeyData {
                    key: alias_key,
                    key_kind: "narrow (alias hit)".into(),
                    relevant_consumers: Vec::new(),
                    alias: None,
                    base,
                    consumers,
                    relevant_paths: HashSet::new(),
                    probe_seconds: None,
                    probe_batch_size: None,
                }));
            }
            let alias = exact.map(|exact| (exact, key.clone()));
            return Ok(Some(PlanKeyData {
                key,
                key_kind: "narrow (no other mods)".into(),
                relevant_consumers: Vec::new(),
                alias,
                base,
                consumers,
                relevant_paths: HashSet::new(),
                probe_seconds: None,
                probe_batch_size: None,
            }));
        }
        let relevant_paths = consumers
            .iter()
            .map(|consumer| {
                String::from_utf16_lossy(&consumer.path)
                    .replace('/', "\\")
                    .to_lowercase()
            })
            .collect();
        Ok(
            super::key::build_exact_key(&base, &consumers).map(|key| PlanKeyData {
                key: key.clone(),
                key_kind: "exact (probe unavailable)".into(),
                relevant_consumers: Vec::new(),
                alias: Some((key.clone(), key)),
                base,
                consumers,
                relevant_paths,
                probe_seconds: None,
                probe_batch_size: None,
            }),
        )
    }
}

#[specta::specta]
pub async fn workshop_optimizer_plan(
    ctx: CommandContext,
    args: WorkshopOptimizerPlanArgs,
) -> Result<WorkshopOptimizerPlanResult, CommandError> {
    plan_with_runner(ctx, args, &ProcessHostRunner).await
}

async fn plan_with_runner(
    ctx: CommandContext,
    args: WorkshopOptimizerPlanArgs,
    runner: &dyn HostRunner,
) -> Result<WorkshopOptimizerPlanResult, CommandError> {
    let handle = get_handle(&ctx, &args.handle_id)?;
    let mut session = handle.lock().await;
    let record_path = String::from_utf16(&args.mod_info.path_units).unwrap_or_default();
    let mod_path = match path_from_units(&args.mod_info.path_units) {
        Ok(path) => path,
        Err(_) => {
            let mut record = record_for(&mut session, &args.mod_info);
            record.skip_reason = Some("host-unavailable".into());
            session.records.insert(record_path, record.clone());
            return Ok(WorkshopOptimizerPlanResult {
                plan: None,
                log_lines: Vec::new(),
                warnings: session.warnings.clone(),
                record,
            });
        }
    };
    if !super::inspect::pack_has_optimizable_visuals(&filesystem_path(&session, &mod_path)) {
        let mut record = record_for(&mut session, &args.mod_info);
        record.skip_reason = Some("no-visual-assets".into());
        session.records.insert(record_path, record.clone());
        return Ok(WorkshopOptimizerPlanResult {
            plan: None,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
            record,
        });
    }
    if !ensure_host(&ctx, runner, &mut session).await? {
        let mut record = record_for(&mut session, &args.mod_info);
        record.skip_reason = Some("host-unavailable".into());
        session.records.insert(record_path, record.clone());
        return Ok(WorkshopOptimizerPlanResult {
            plan: None,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
            record,
        });
    }
    if !session.temp_cleaned {
        session
            .cache
            .clean_temp(super::cache::DEFAULT_CLEAN_TEMP_MS);
        session.temp_cleaned = true;
    }
    let Some(mut plan_data) = key_for_plan(&session, &args.mod_info)? else {
        let mut record = record_for(&mut session, &args.mod_info);
        record.skip_reason = Some("host-unavailable".into());
        session.records.insert(record_path, record.clone());
        return Ok(WorkshopOptimizerPlanResult {
            plan: None,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
            record,
        });
    };
    let mut probe_log = Vec::new();
    if plan_data.key_kind == "exact (probe unavailable)" && !plan_data.consumers.is_empty() {
        let alias = session.cache.resolve_alias(&plan_data.key);
        if let Some(alias_key) = alias.filter(|alias_key| {
            session.cache.lookup(alias_key).is_some()
                || session.cache.lookup_failure(alias_key).is_some()
        }) {
            plan_data.key = alias_key;
            plan_data.key_kind = "narrow (alias hit)".into();
            plan_data.relevant_paths.clear();
            plan_data.relevant_consumers.clear();
            plan_data.alias = None;
        } else {
            if let Some(line) = batch_probe(&ctx, runner, &mut session, &[&args.mod_info]).await? {
                probe_log.push(line);
            }
            if let Some(probed) = key_for_plan(&session, &args.mod_info)? {
                plan_data = probed;
            }
        }
    }
    let mut key = plan_data.key.clone();
    if let Some((exact, narrow)) = plan_data.alias.take() {
        let _ = session.cache.write_alias(&exact, &narrow);
    } else if let Some(alias) = session.cache.resolve_alias(&key) {
        key = alias;
    }
    let hit = session.cache.lookup(&key);
    let failure = session.cache.lookup_failure(&key);
    let mut record = record_for(&mut session, &args.mod_info);
    record.key_kind = Some(plan_data.key_kind.clone());
    record.relevant_consumers = plan_data.relevant_consumers.clone();
    record.probe_seconds = plan_data.probe_seconds;
    record.probe_batch_size = plan_data.probe_batch_size;
    if failure.is_some() {
        record.skip_reason = Some("cached-failure".into());
        record.failure_marker = failure.and_then(|value| {
            let message = value.get("message").and_then(Json::as_str)?.to_string();
            let created_at = value
                .get("createdAt")
                .and_then(|created| match created {
                    Json::Num(number) => Some(*number),
                    _ => None,
                })
                .unwrap_or(0.0);
            Some(OptimizerFailureMarker {
                message,
                created_at,
            })
        });
    }
    let plan_id = format!("{}:{key}", whmm_native_patches::helper::host::random_uuid());
    session.plans.insert(
        plan_id.clone(),
        OptimizerPlanState {
            mod_info: args.mod_info,
            key: key.clone(),
            base: plan_data.base,
            consumers: plan_data.consumers,
            relevant_paths: plan_data.relevant_paths,
        },
    );
    session.records.insert(record_path, record.clone());
    Ok(WorkshopOptimizerPlanResult {
        plan: if record.skip_reason.is_some() {
            None
        } else {
            Some(OptimizerPlanValue {
                plan_id,
                key,
                cached: hit.is_some(),
            })
        },
        log_lines: probe_log,
        warnings: session.warnings.clone(),
        record,
    })
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerRestoreResult {
    pub result: Option<WorkshopOptimizerProduceResult>,
    pub record: OptimizerModRecord,
    pub log_lines: Vec<String>,
    pub warnings: Vec<String>,
}

fn path_units(path: &Path) -> Vec<u16> {
    path.to_string_lossy().encode_utf16().collect()
}

fn restored(
    session: &mut OptimizerSession,
    item: &OptimizerMod,
    key: &str,
    from_cache: bool,
) -> Option<WorkshopOptimizerProduceResult> {
    let hit = session.cache.lookup(key)?;
    let report_path = session.cache.report_path_for(&item.name);
    let meta = hit.meta.to_json();
    let summary = optimizer_summary(meta.get("summary"));
    Some(WorkshopOptimizerProduceResult::Ready {
        pack_path_units: path_units(&hit.pack_path),
        from_cache,
        report_path_units: Some(path_units(&report_path)),
        warnings: Vec::new(),
        summary,
    })
}

#[specta::specta]
pub async fn workshop_optimizer_restore(
    _ctx: CommandContext,
    args: WorkshopOptimizerPlanIdArgs,
) -> Result<WorkshopOptimizerRestoreResult, CommandError> {
    let handle = get_handle(&_ctx, &args.handle_id)?;
    let mut session = handle.lock().await;
    let record_path = String::from_utf16(&args.mod_info.path_units).unwrap_or_default();
    let record = record_for(&mut session, &args.mod_info);
    let key = session
        .plans
        .get(&args.plan_id)
        .map(|plan| plan.key.clone());
    let result = key
        .as_deref()
        .and_then(|key| restored(&mut session, &args.mod_info, key, true));
    if result.is_some() {
        if let Some(request_id) = _ctx.request_id() {
            _ctx.emit(&WorkshopOptimizerProgress {
                request_id: request_id.to_string(),
                stage: "Restoring".into(),
                item: Some(args.mod_info.name.clone()),
                fraction: Some(1.0),
                from_cache: Some(true),
            });
        }
    }
    session.records.insert(record_path.clone(), record);
    let record = session.records.get(&record_path).cloned().unwrap();
    Ok(WorkshopOptimizerRestoreResult {
        result,
        record,
        log_lines: Vec::new(),
        warnings: session.warnings.clone(),
    })
}

fn build_optimize_request(
    session: &OptimizerSession,
    item: &OptimizerMod,
    output: &Path,
    report: &Path,
) -> Result<Json, CommandError> {
    build_optimize_request_with(session, item, output, report, |path| {
        filesystem_path(session, path).is_file()
    })
}

fn build_optimize_request_with(
    session: &OptimizerSession,
    item: &OptimizerMod,
    output: &Path,
    report: &Path,
    is_file: impl Fn(&Path) -> bool,
) -> Result<Json, CommandError> {
    let data = path_from_units(&session.args.data_folder_units)?;
    let mut request = JsonObject::new();
    request.insert("schemaVersion", Json::Num(1.0));
    request.insert(
        "gameDirectory",
        Json::from(data.to_string_lossy().into_owned()),
    );
    request.insert(
        "vanillaFileIndexPath",
        Json::from(append_host_path(
            &session.args.user_data_units,
            "vanilla-pack-files-cache.bin",
        )?),
    );
    request.insert(
        "sourcePackPath",
        Json::from(
            path_from_units(&item.path_units)?
                .to_string_lossy()
                .into_owned(),
        ),
    );
    if let Some(schema) = session.args.schema_path_units.as_deref() {
        request.insert(
            "dbSchemaPath",
            Json::from(path_from_units(schema)?.to_string_lossy().into_owned()),
        );
    }
    let mut consumers = Vec::new();
    let source_path = path_from_units(&item.path_units)?;
    let mut source_index = 0usize;
    let mut has_source = false;
    let mut dependency_paths = Vec::new();
    let source_load = session
        .args
        .load_order
        .iter()
        .find(|load| path_from_units(&load.path_units).is_ok_and(|path| path == source_path));
    let source_workshop_id = source_load
        .and_then(|load| load.workshop_id.as_deref())
        .unwrap_or_default();
    let source_required_ids = source_load
        .and_then(|load| load.req_mod_id_to_name.as_deref())
        .into_iter()
        .flatten()
        .map(|(id, _)| id.as_str())
        .collect::<Vec<_>>();
    let source_dependency_names = source_load
        .and_then(|load| load.dependency_packs.as_deref())
        .unwrap_or_default();
    for load in &session.args.load_order {
        let path = path_from_units(&load.path_units)?;
        if !is_file(&path) {
            continue;
        }
        if path == source_path {
            source_index = consumers.len();
            has_source = true;
            continue;
        }
        consumers.push(Json::from(path.to_string_lossy().into_owned()));
        let source_requires = load
            .workshop_id
            .as_deref()
            .is_some_and(|id| source_required_ids.contains(&id))
            || source_dependency_names
                .iter()
                .any(|name| name.eq_ignore_ascii_case(&load.name));
        let load_requires = (!source_workshop_id.is_empty()
            && load
                .req_mod_id_to_name
                .as_ref()
                .is_some_and(|dependencies| {
                    dependencies.iter().any(|(id, _)| id == source_workshop_id)
                }))
            || load.dependency_packs.as_ref().is_some_and(|dependencies| {
                dependencies
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(&item.name))
            });
        if source_requires || load_requires {
            dependency_paths.push(Json::from(path.to_string_lossy().into_owned()));
        }
    }
    if !has_source {
        source_index = consumers.len();
    }
    let consumer_count = consumers.len();
    request.insert("consumerPackPaths", Json::Arr(consumers));
    if consumer_count > 0 {
        request.insert("sourceLoadOrderIndex", Json::Num(source_index as f64));
    }
    if !dependency_paths.is_empty() {
        request.insert("dependencyPackPaths", Json::Arr(dependency_paths));
    }
    request.insert(
        "outputPackPath",
        Json::from(output.to_string_lossy().into_owned()),
    );
    request.insert(
        "reportPath",
        Json::from(report.to_string_lossy().into_owned()),
    );
    request.insert(
        "cacheDirectory",
        Json::from(
            session
                .cache
                .host_cache_directory()
                .to_string_lossy()
                .into_owned(),
        ),
    );
    let host_options = super::host_lines::build_host_options(
        session.args.compress_rigid_models,
        &session.args.options,
    );
    let mut options = JsonObject::new();
    for (name, value) in host_options {
        options.insert(
            name,
            match value {
                super::key::OptionValue::Bool(value) => Json::Bool(value),
                super::key::OptionValue::Text(value) => Json::Str(value),
            },
        );
    }
    request.insert("options", Json::Obj(options));
    Ok(Json::Obj(request))
}

fn result_string(value: &Json, key: &str) -> Option<String> {
    value.get(key).and_then(Json::as_str).map(str::to_string)
}
fn result_number(value: &Json, key: &str) -> Option<f64> {
    value.get(key).and_then(|value| match value {
        Json::Num(number) => Some(*number),
        _ => None,
    })
}
fn result_strings(value: &Json, key: &str) -> Option<Vec<String>> {
    value.get(key)?.as_arr().map(|items| {
        items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect()
    })
}

fn write_host_log(
    cache: &super::cache::WorkshopOptimizerCache,
    item: &OptimizerMod,
    exit: Option<i32>,
    message: &str,
    stderr: &str,
    now_ms: f64,
) -> Option<PathBuf> {
    let path = cache.logs_directory().join(format!(
        "{}.host.log",
        item.name.rsplit(['\\', '/']).next().unwrap_or(&item.name)
    ));
    if std::fs::create_dir_all(cache.logs_directory()).is_err() {
        return None;
    }
    let text = format!(
        "time: {}\nmod: {}\nexit code: {}\nmessage: {}\nstderr:\n{}",
        iso_from_millis(now_ms as i64),
        item.name,
        exit.map_or_else(|| "none".into(), |code| code.to_string()),
        message,
        stderr
    );
    std::fs::write(&path, text).ok().map(|()| path)
}

fn iso_from_millis(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000);
    let day_ms = millis.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    year += i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        day_ms / 3_600_000,
        day_ms / 60_000 % 60,
        day_ms / 1000 % 60,
        day_ms % 1000
    )
}

#[specta::specta]
pub async fn workshop_optimizer_produce(
    ctx: CommandContext,
    args: WorkshopOptimizerProduceArgs,
) -> Result<WorkshopOptimizerProduceEnvelope, CommandError> {
    let restored = workshop_optimizer_restore(
        ctx.clone(),
        WorkshopOptimizerPlanIdArgs {
            handle_id: args.handle_id.clone(),
            mod_info: args.mod_info.clone(),
            plan_id: args.plan_id.clone(),
        },
    )
    .await?;
    if let Some(result) = restored.result {
        return Ok(WorkshopOptimizerProduceEnvelope {
            result,
            record: restored.record,
            log_lines: restored.log_lines,
            warnings: restored.warnings,
        });
    }
    let key = plan_key_from_id(&args.plan_id).unwrap_or_else(|| args.plan_id.clone());
    let background = &ctx.backend().shared.workshop_background;
    let decision = background
        .join_or_preempt(&ctx, &key)
        .await
        .map_err(|_| CommandError::cancelled())?;
    let (run, after_join) = match decision {
        crate::workshop_staging::background::JoinDecision::Start if args.background => {
            let run = ctx.request_id().and_then(|request_id| {
                background.register(key, request_id.to_string())
            });
            (run, args.after_join)
        }
        crate::workshop_staging::background::JoinDecision::Start => (None, args.after_join),
        crate::workshop_staging::background::JoinDecision::Joined(run) => {
            let join_ctx = ctx.clone();
            tokio::select! {
                _ = ctx.cancelled() => return Err(CommandError::cancelled()),
                _ = run.replay_and_wait(|value| {
                let Some(request_id) = join_ctx.request_id() else { return };
                let event = WorkshopOptimizerProgress {
                    request_id: request_id.to_string(),
                    stage: value.get("stage").and_then(|v| v.as_str()).unwrap_or_default().into(),
                    item: None,
                    fraction: Some(value.get("fraction").and_then(|v| v.as_f64()).unwrap_or(0.0)),
                    from_cache: None,
                };
                join_ctx.emit(&event);
                join_ctx
                    .backend()
                    .shared
                    .workshop_staging_progress
                    .publish(&event);
                }) => {},
            }
            (None, true)
        }
    };
    let args = WorkshopOptimizerProduceArgs { after_join, ..args };
    let _guard = run.map(|run| BackgroundRunGuard {
        backend: ctx.backend().clone(),
        run,
    });
    produce_with_runner(ctx, args, &ProcessHostRunner).await
}

struct BackgroundRunGuard {
    backend: crate::backend::Backend,
    run: std::sync::Arc<crate::workshop_staging::background::Run>,
}

impl Drop for BackgroundRunGuard {
    fn drop(&mut self) {
        self.run.finish();
        self.backend.shared.workshop_background.clear(&self.run);
    }
}

async fn produce_with_runner(
    ctx: CommandContext,
    args: WorkshopOptimizerProduceArgs,
    runner: &dyn HostRunner,
) -> Result<WorkshopOptimizerProduceEnvelope, CommandError> {
    let handle = get_handle(&ctx, &args.handle_id)?;
    let mut session = handle.lock().await;
    let record_path = String::from_utf16(&args.mod_info.path_units).unwrap_or_default();
    let Some(plan) = session.plans.get(&args.plan_id).cloned() else {
        if let Some(key) = plan_key_from_id(&args.plan_id) {
            if let Some(result) = restored(&mut session, &args.mod_info, &key, true) {
                if let Some(request_id) = ctx.request_id() {
                    ctx.emit(&WorkshopOptimizerProgress {
                        request_id: request_id.to_string(),
                        stage: "Restoring".into(),
                        item: None,
                        fraction: Some(1.0),
                        from_cache: Some(true),
                    });
                }
                let record = session
                    .records
                    .get(&record_path)
                    .cloned()
                    .unwrap_or_else(|| empty_record(&args.mod_info));
                return Ok(WorkshopOptimizerProduceEnvelope {
                    result,
                    record,
                    log_lines: Vec::new(),
                    warnings: session.warnings.clone(),
                });
            }
        }
        let record = session
            .records
            .get(&record_path)
            .cloned()
            .unwrap_or_else(|| empty_record(&args.mod_info));
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Failed {
                message: "The optimizer plan was not prepared.".into(),
                warnings: Vec::new(),
            },
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    };
    if plan.mod_info.path_units != args.mod_info.path_units {
        return Err(CommandError::invalid_args(
            "Plan does not belong to this mod",
        ));
    }
    let mut key = plan.key.clone();
    if args.after_join {
        if ctx.is_cancelled() {
            let record = record_for(&mut session, &args.mod_info);
            return Ok(WorkshopOptimizerProduceEnvelope {
                result: WorkshopOptimizerProduceResult::Skipped,
                record,
                log_lines: Vec::new(),
                warnings: session.warnings.clone(),
            });
        }
        if let Some(result) = restored(&mut session, &args.mod_info, &key, true) {
            if let Some(request_id) = ctx.request_id() {
                ctx.emit(&WorkshopOptimizerProgress {
                    request_id: request_id.to_string(),
                    stage: "Restoring".into(),
                    item: None,
                    fraction: Some(1.0),
                    from_cache: Some(true),
                });
            }
            let mut record = record_for(&mut session, &args.mod_info);
            record.joined_background = Some(true);
            session.records.insert(record_path.clone(), record);
            let record = session.records.get(&record_path).cloned().unwrap();
            return Ok(WorkshopOptimizerProduceEnvelope {
                result,
                record,
                log_lines: Vec::new(),
                warnings: session.warnings.clone(),
            });
        }
    }
    if let Some(result) = restored(&mut session, &args.mod_info, &key, true) {
        if let Some(request_id) = ctx.request_id() {
            ctx.emit(&WorkshopOptimizerProgress {
                request_id: request_id.to_string(),
                stage: "Restoring".into(),
                item: None,
                fraction: Some(1.0),
                from_cache: Some(true),
            });
        }
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result,
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    if ctx.is_cancelled() {
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Skipped,
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    let host = path_from_units(&session.args.host_exe_units)?;
    let index = ensure_vanilla_index(&ctx, &mut session).await;
    if let Err(error) = &index {
        if error.code == crate::error::CANCELLED {
            let record = record_for(&mut session, &args.mod_info);
            return Ok(WorkshopOptimizerProduceEnvelope {
                result: WorkshopOptimizerProduceResult::Skipped,
                record,
                log_lines: Vec::new(),
                warnings: session.warnings.clone(),
            });
        }
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Failed {
                message: error.message.clone(),
                warnings: Vec::new(),
            },
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    let index = index.unwrap();
    if index.status == "cancelled" {
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Skipped,
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    if index.status != "hit" && index.status != "written" {
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Failed {
                message: index.detail.unwrap_or_else(|| {
                    format!("Native vanilla pack files cache ensure {}.", index.status)
                }),
                warnings: Vec::new(),
            },
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    if let Err(error) = session.cache.ensure_directories() {
        let record = record_for(&mut session, &args.mod_info);
        return Ok(WorkshopOptimizerProduceEnvelope {
            result: WorkshopOptimizerProduceResult::Failed {
                message: error.to_string(),
                warnings: Vec::new(),
            },
            record,
            log_lines: Vec::new(),
            warnings: session.warnings.clone(),
        });
    }
    let output = session
        .cache
        .new_temp_path(&args.mod_info.name)
        .with_extension("pack");
    let report = output.with_extension("pack.report.txt");
    let request = session.cache.new_temp_path("request.json");
    let _cleanup = TempCleanup(vec![
        request.clone(),
        output.clone(),
        output.with_extension("pack.optimizing"),
        report.clone(),
        report.with_extension("txt.checking"),
        report.with_extension("txt.optimizing"),
    ]);
    let request_data = build_optimize_request(&session, &args.mod_info, &output, &report)?;
    let start = session.cache.now();
    let write = std::fs::write(&request, request_data.to_json_string());
    let run = if let Err(error) = write {
        Err(HostRunError {
            error: CommandError::internal(error.to_string()),
            started: false,
        })
    } else {
        run_collected(
            &ctx,
            runner,
            &host,
            &super::host_lines::optimize_args(&request.to_string_lossy(), session.args.parent_pid),
            session.args.low_priority,
            true,
        )
        .await
    };
    let mut logs = Vec::new();
    let result = match run {
        Err(error) if error.error.code == crate::error::CANCELLED && !error.started => {
            WorkshopOptimizerProduceResult::Skipped
        }
        Err(error) if error.error.code == crate::error::CANCELLED => return Err(error.error),
        Err(error) => {
            let message = error.error.message;
            let log_path = write_host_log(
                &session.cache,
                &args.mod_info,
                None,
                &message,
                "",
                session.cache.now(),
            );
            let mut record = record_for(&mut session, &args.mod_info);
            record.exit_code = Some(None);
            record.host_log_path = log_path.map(|path| path.to_string_lossy().into_owned());
            session.records.insert(record_path.clone(), record);
            WorkshopOptimizerProduceResult::Failed {
                message,
                warnings: Vec::new(),
            }
        }
        Ok((outcome, reported_error, exit, _started)) => match outcome {
            super::host_lines::HostRunOutcome::Canceled => {
                if ctx.is_cancelled() {
                    return Err(CommandError::cancelled());
                }
                WorkshopOptimizerProduceResult::Skipped
            }
            super::host_lines::HostRunOutcome::Result(value) => {
                if value.get("status").and_then(Json::as_str) == Some("cancelled") {
                    return Ok(WorkshopOptimizerProduceEnvelope {
                        result: WorkshopOptimizerProduceResult::Skipped,
                        record: record_for(&mut session, &args.mod_info),
                        log_lines: Vec::new(),
                        warnings: session.warnings.clone(),
                    });
                }
                let warnings = result_strings(&value, "warnings").unwrap_or_default();
                let summary = value.get("summary").cloned();
                let consumers = value
                    .get("consumerPacks")
                    .and_then(Json::as_arr)
                    .into_iter()
                    .flatten()
                    .filter(|consumer| matches!(consumer.get("relevant"), Some(Json::Bool(true))))
                    .filter_map(|consumer| {
                        consumer
                            .get("path")
                            .and_then(Json::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                let reported_paths: Vec<String> = value
                    .get("consumerPacks")
                    .and_then(Json::as_arr)
                    .into_iter()
                    .flatten()
                    .filter(|consumer| matches!(consumer.get("relevant"), Some(Json::Bool(true))))
                    .filter_map(|consumer| {
                        consumer
                            .get("path")
                            .and_then(Json::as_str)
                            .map(str::to_string)
                    })
                    .collect();
                let missing: Vec<String> = reported_paths
                    .iter()
                    .filter(|path| {
                        !plan
                            .relevant_paths
                            .contains(&path.replace('/', "\\").to_lowercase())
                    })
                    .cloned()
                    .collect();
                if !missing.is_empty() && plan.relevant_paths.len() < plan.consumers.len() {
                    let mut relevant_paths = plan.relevant_paths.clone();
                    relevant_paths.extend(
                        missing
                            .iter()
                            .map(|path| path.replace('/', "\\").to_lowercase()),
                    );
                    let relevant = plan
                        .consumers
                        .iter()
                        .filter(|consumer| {
                            relevant_paths.contains(
                                &String::from_utf16_lossy(&consumer.path)
                                    .replace('/', "\\")
                                    .to_lowercase(),
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if let Some(wider_key) = super::key::build_narrow_key(&plan.base, &relevant) {
                        key = wider_key;
                        logs.push(format!(
                            "Optimizer probe missed {} relevant consumer(s) for {}; result stored under a wider key.",
                            missing.len(), args.mod_info.name
                        ));
                    }
                }
                let meta = super::cache::CommitMeta {
                    source_name: args.mod_info.name.clone(),
                    source_path: record_path.clone(),
                    profile: super::host_lines::WORKSHOP_OPTIMIZER_PROFILE_ID.into(),
                    host_version: value
                        .get("hostVersion")
                        .and_then(Json::as_str)
                        .map(str::to_string),
                    output_version: value.get("outputVersion").and_then(|value| match value {
                        Json::Num(number) => Some(*number),
                        _ => None,
                    }),
                    relevant_consumers: Some(consumers),
                    summary: summary.clone(),
                };
                if let Some(request_id) = ctx.request_id() {
                    ctx.emit(&WorkshopOptimizerProgress {
                        request_id: request_id.to_string(),
                        stage: "Saving".into(),
                        item: None,
                        fraction: Some(1.0),
                        from_cache: None,
                    });
                }
                match session.cache.commit(&key, &output, &meta, Some(&report)) {
                    Ok(pack_path) => {
                        let mut record = record_for(&mut session, &args.mod_info);
                        record.seconds = Some(((session.cache.now() - start) / 1000.0).max(0.0));
                        record.exit_code = Some(Some(0));
                        let report_path = session.cache.report_path_for(&args.mod_info.name);
                        let summary = optimizer_summary(summary.as_ref());
                        let result = WorkshopOptimizerProduceResult::Ready {
                            pack_path_units: path_units(&pack_path),
                            from_cache: false,
                            report_path_units: Some(path_units(&report_path)),
                            warnings,
                            summary,
                        };
                        session.records.insert(record_path.clone(), record.clone());
                        return Ok(WorkshopOptimizerProduceEnvelope {
                            result,
                            record: record.clone(),
                            log_lines: logs,
                            warnings: session.warnings.clone(),
                        });
                    }
                    Err(error) => WorkshopOptimizerProduceResult::Failed {
                        message: error.to_string(),
                        warnings: Vec::new(),
                    },
                }
            }
            other => {
                let message = super::host_lines::failure_marker_message(&other, reported_error);
                if let Some(message) = message {
                    let _ = session.cache.record_failure(
                        &key,
                        &message,
                        Some((&args.mod_info.name, &record_path)),
                    );
                }
                let message = match other {
                    super::host_lines::HostRunOutcome::Failed { message, .. } => message,
                    _ => format!("unexpected host answer ({})", other.kind()),
                };
                let log_path = write_host_log(
                    &session.cache,
                    &args.mod_info,
                    exit.code,
                    &message,
                    &exit.stderr_tail,
                    session.cache.now(),
                );
                let mut record = record_for(&mut session, &args.mod_info);
                record.exit_code = Some(exit.code);
                record.host_log_path = log_path.map(|path| path.to_string_lossy().into_owned());
                session.records.insert(record_path.clone(), record);
                WorkshopOptimizerProduceResult::Failed {
                    message,
                    warnings: Vec::new(),
                }
            }
        },
    };
    let record = record_for(&mut session, &args.mod_info);
    session.records.insert(record_path.clone(), record.clone());
    Ok(WorkshopOptimizerProduceEnvelope {
        result,
        record,
        log_lines: logs,
        warnings: session.warnings.clone(),
    })
}

#[specta::specta]
pub async fn workshop_optimizer_close(
    ctx: CommandContext,
    args: WorkshopOptimizerHandleArgs,
) -> Result<WorkshopOptimizerCloseResult, CommandError> {
    let session = {
        let mut registry = ctx
            .backend()
            .shared
            .workshop_optimizer
            .0
            .lock()
            .map_err(|_| CommandError::internal("Optimizer handle registry poisoned"))?;
        registry
            .lru
            .retain(|candidate| candidate != &args.handle_id);
        registry.sessions.remove(&args.handle_id).ok_or_else(|| {
            CommandError::new("HANDLE_GONE", "Workshop optimizer handle is unavailable.")
        })?
    };
    let session = session.lock().await;
    session.cache.unpin_all();
    Ok(WorkshopOptimizerCloseResult {
        records: session.records.values().cloned().collect(),
        warnings: session.warnings.clone(),
    })
}

#[specta::specta]
pub async fn workshop_optimizer_reset(
    ctx: CommandContext,
    _args: WorkshopOptimizerResetArgs,
) -> Result<(), CommandError> {
    let sessions = {
        let mut registry = ctx
            .backend()
            .shared
            .workshop_optimizer
            .0
            .lock()
            .map_err(|_| CommandError::internal("Optimizer handle registry poisoned"))?;
        registry.lru.clear();
        registry
            .sessions
            .drain()
            .map(|(_, session)| session)
            .collect::<Vec<_>>()
    };
    for session in sessions {
        let session = session.lock().await;
        session.cache.unpin_all();
    }
    Ok(())
}

fn cache_for(
    args: &WorkshopOptimizerCacheArgs,
) -> Result<super::cache::WorkshopOptimizerCache, CommandError> {
    let root = match &args.cache_root_units {
        Some(units) => path_from_units(units)?,
        None => path_from_units(&args.game_folder_units)?.join("whmm_optimized_mods"),
    };
    Ok(super::cache::WorkshopOptimizerCache::new(
        super::cache::CacheOptions::new(root),
    ))
}

#[specta::specta]
pub async fn workshop_optimizer_cache_info(
    _ctx: CommandContext,
    args: WorkshopOptimizerCacheArgs,
) -> Result<WorkshopOptimizerCacheInfo, CommandError> {
    let info = cache_for(&args)?.get_info();
    Ok(WorkshopOptimizerCacheInfo {
        size: info.size,
        entry_count: info.entry_count as f64,
        has_contents: info.has_contents,
    })
}

#[specta::specta]
pub async fn workshop_optimizer_cache_clear(
    _ctx: CommandContext,
    args: WorkshopOptimizerCacheArgs,
) -> Result<bool, CommandError> {
    cache_for(&args)?
        .clear()
        .map_err(|error| CommandError::internal(error.to_string()))?;
    Ok(true)
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerHousekeepResult {
    pub removed: std::collections::BTreeMap<String, WorkshopOptimizerRemovedCount>,
    pub skipped: f64,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerRemovedCount {
    pub count: f64,
    pub bytes: f64,
}

#[specta::specta]
pub async fn workshop_optimizer_cache_housekeep(
    _ctx: CommandContext,
    args: WorkshopOptimizerCacheArgs,
) -> Result<WorkshopOptimizerHousekeepResult, CommandError> {
    use super::cache::HousekeepingReason as Reason;
    let result = cache_for(&args)?.housekeep_default();
    let removed = Reason::ALL
        .iter()
        .map(|reason| {
            let value = result.removed(*reason);
            (
                reason.label().to_string(),
                WorkshopOptimizerRemovedCount {
                    count: value.count,
                    bytes: value.bytes,
                },
            )
        })
        .collect();
    Ok(WorkshopOptimizerHousekeepResult {
        removed,
        skipped: result.skipped,
    })
}

#[specta::specta]
pub async fn workshop_optimizer_cache_unpin_all(
    _ctx: CommandContext,
    args: WorkshopOptimizerCacheArgs,
) -> Result<(), CommandError> {
    cache_for(&args)?.unpin_all();
    Ok(())
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerEvictResult {
    pub removed_keys: Vec<String>,
}

#[specta::specta]
pub async fn workshop_optimizer_cache_evict(
    _ctx: CommandContext,
    args: WorkshopOptimizerCacheArgs,
) -> Result<WorkshopOptimizerEvictResult, CommandError> {
    Ok(WorkshopOptimizerEvictResult {
        removed_keys: cache_for(&args)?.evict(),
    })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopOptimizerLegacyArgs {
    pub user_data_units: Vec<u16>,
}

#[specta::specta]
pub async fn workshop_optimizer_cache_remove_legacy(
    _ctx: CommandContext,
    args: WorkshopOptimizerLegacyArgs,
) -> Result<bool, CommandError> {
    super::cache::remove_legacy_user_data_cache(&path_from_units(&args.user_data_units)?)
        .map_err(|error| CommandError::internal(error.to_string()))
}

#[specta::specta]
pub async fn workshop_optimizer_inspect(
    _ctx: CommandContext,
    args: WorkshopOptimizerInspectArgs,
) -> Result<Vec<bool>, CommandError> {
    let paths = args
        .paths_units
        .iter()
        .map(|units| path_from_units(units))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(paths
        .iter()
        .map(|path| super::inspect::pack_has_optimizable_visuals(path))
        .collect())
}

#[specta::specta]
pub async fn workshop_optimizer_game_identity(
    _ctx: CommandContext,
    args: WorkshopOptimizerGameIdentityArgs,
) -> Result<String, CommandError> {
    let data = path_from_units(&args.data_folder_units)?;
    let paths = args
        .pack_names
        .iter()
        .map(|name| data.join(name))
        .collect::<Vec<_>>();
    Ok(super::inspect::compute_game_identity(&paths))
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![
        workshop_optimizer_open,
        workshop_optimizer_prepare,
        workshop_optimizer_plan,
        workshop_optimizer_restore,
        workshop_optimizer_produce,
        workshop_optimizer_close,
        workshop_optimizer_reset,
        workshop_optimizer_cache_info,
        workshop_optimizer_cache_clear,
        workshop_optimizer_cache_housekeep,
        workshop_optimizer_cache_unpin_all,
        workshop_optimizer_cache_evict,
        workshop_optimizer_cache_remove_legacy,
        workshop_optimizer_inspect,
        workshop_optimizer_game_identity
    ]
}

#[cfg(test)]
pub(crate) mod scripted_fake {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Debug, Clone, Default)]
    pub(crate) struct ScriptedHostStep {
        pub lines: Vec<String>,
        pub code: Option<i32>,
        pub version_text: String,
        pub stderr_tail: String,
        pub output_bytes: Option<Vec<u8>>,
        pub report_bytes: Option<Vec<u8>>,
        pub block_until_cancelled: bool,
        pub cancel_immediately: bool,
        pub error: Option<CommandError>,
    }

    #[derive(Default)]
    pub(crate) struct ScriptedHostRunner {
        steps: Mutex<VecDeque<ScriptedHostStep>>,
    }

    impl ScriptedHostRunner {
        pub(crate) fn new(steps: impl IntoIterator<Item = ScriptedHostStep>) -> Self {
            Self {
                steps: Mutex::new(steps.into_iter().collect()),
            }
        }
    }

    impl HostRunner for ScriptedHostRunner {
        fn run<'a>(
            &'a self,
            _executable: &'a Path,
            args: &'a [String],
            _low_priority: bool,
            mut on_event: HostEventHandler,
            cancel: CancelFuture<'a>,
        ) -> HostRunFuture<'a> {
            Box::pin(async move {
                let mut step = self
                    .steps
                    .lock()
                    .map_err(|_| CommandError::internal("Scripted host queue poisoned"))?
                    .pop_front()
                    .ok_or_else(|| CommandError::internal("No scripted host step"))?;
                on_event(HostEvent::Started(Some(42)));
                if let Some(error) = step.error.take() {
                    return Err(error);
                }
                if step.cancel_immediately {
                    return Err(CommandError::cancelled());
                }
                let request = args
                    .windows(2)
                    .find(|pair| pair[0] == "--request")
                    .map(|pair| PathBuf::from(&pair[1]));
                let request_value = request
                    .as_deref()
                    .and_then(|path| std::fs::read(path).ok())
                    .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
                if step.block_until_cancelled {
                    if let Some(value) = &request_value {
                        if let Some(output) = value
                            .get("outputPackPath")
                            .and_then(serde_json::Value::as_str)
                        {
                            let _ = std::fs::write(format!("{output}.optimizing"), b"blocked");
                        }
                    }
                    cancel.await;
                    return Err(CommandError::cancelled());
                }
                for line in &step.lines {
                    on_event(HostEvent::Line(line.clone()));
                }
                if let Some(value) = &request_value {
                    if let Some(output) = value
                        .get("outputPackPath")
                        .and_then(serde_json::Value::as_str)
                    {
                        if let Some(bytes) = step.output_bytes.take() {
                            std::fs::write(output, bytes)
                                .map_err(|error| CommandError::internal(error.to_string()))?;
                        }
                    }
                    if let Some(report) =
                        value.get("reportPath").and_then(serde_json::Value::as_str)
                    {
                        if let Some(bytes) = step.report_bytes.take() {
                            std::fs::write(report, bytes)
                                .map_err(|error| CommandError::internal(error.to_string()))?;
                        }
                    }
                }
                Ok(crate::asset_host_run::AssetHostExit {
                    code: step.code,
                    signal: None,
                    version_text: step.version_text,
                    stderr_tail: step.stderr_tail,
                })
            })
        }
    }
}

#[cfg(test)]
mod orchestration_tests {
    use super::scripted_fake::{ScriptedHostRunner, ScriptedHostStep};
    use super::*;

    fn units(path: &Path) -> Vec<u16> {
        path.to_string_lossy().encode_utf16().collect()
    }

    fn open_args(root: &Path, id: &str) -> WorkshopOptimizerOpenArgs {
        WorkshopOptimizerOpenArgs {
            handle_id: id.into(),
            game_folder_units: units(root),
            cache_root_units: Some(units(&root.join("cache"))),
            data_folder_units: units(&root.join("data")),
            host_exe_units: units(&root.join("WH3AssetHost.exe")),
            schema_path_units: None,
            user_data_units: units(&root.join("userData")),
            game: "warhammer3".into(),
            vanilla_pack_names: Vec::new(),
            wvfc_generation: 1,
            options: super::super::host_lines::WorkshopOptimizerOptions::default(),
            compress_rigid_models: true,
            low_priority: false,
            parent_pid: None,
            load_order: Vec::new(),
        }
    }

    #[test]
    fn optimize_request_text_matches_every_request_fixture_optimize_call() {
        let requests: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/requestCases.json"
        ))
        .unwrap();
        let decisions: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/decisionCases.json"
        ))
        .unwrap();
        let units_text = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        let option_bool = |setup: &serde_json::Value, key: &str, fallback: bool| {
            setup
                .get("options")
                .and_then(|options| options.get(key))
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(fallback)
        };
        let option_text = |setup: &serde_json::Value, key: &str, fallback: &str| {
            setup
                .get("options")
                .and_then(|options| options.get(key))
                .and_then(serde_json::Value::as_str)
                .unwrap_or(fallback)
                .to_string()
        };
        for scenario in requests["optimizer"].as_array().unwrap() {
            let scenario_name = scenario["scenario"].as_str().unwrap();
            let setup = decisions["scenarios"]
                .as_array()
                .unwrap()
                .iter()
                .find(|candidate| candidate["name"] == scenario["scenario"])
                .unwrap_or_else(|| panic!("missing decision fixture for {scenario_name}"));
            let setup = &setup["setup"];
            for expected_call in scenario["calls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|call| call["kind"] == "optimize")
            {
                let expected_text = expected_call["requestText"].as_str().unwrap();
                let expected_value: serde_json::Value =
                    serde_json::from_str(expected_text).unwrap();
                let source = expected_value["sourcePackPath"].as_str().unwrap();
                let source_name = source.rsplit(['\\', '/']).next().unwrap();
                let mods = setup["mods"].as_array().unwrap();
                let mut load_order = Vec::new();
                let mut unreadable = Vec::new();
                for entry in mods {
                    let name = entry["name"].as_str().unwrap();
                    let path = entry
                        .get("path")
                        .and_then(serde_json::Value::as_str)
                        .unwrap_or("C:\\ws\\__name__")
                        .replace("__name__", name);
                    if entry.get("unreadable").and_then(serde_json::Value::as_bool) == Some(true) {
                        unreadable.push(path.clone());
                    }
                    let req = entry
                        .get("reqModIdToName")
                        .and_then(serde_json::Value::as_array)
                        .map(|pairs| {
                            pairs
                                .iter()
                                .map(|pair| {
                                    (
                                        pair[0].as_str().unwrap().into(),
                                        pair[1].as_str().unwrap().into(),
                                    )
                                })
                                .collect()
                        });
                    load_order.push(OptimizerLoadOrderItem {
                        name: name.into(),
                        path_units: units_text(&path),
                        workshop_id: entry
                            .get("workshopId")
                            .and_then(serde_json::Value::as_str)
                            .map(str::to_string),
                        req_mod_id_to_name: req,
                        dependency_packs: entry
                            .get("dependencyPacks")
                            .and_then(serde_json::Value::as_array)
                            .map(|names| {
                                names
                                    .iter()
                                    .filter_map(serde_json::Value::as_str)
                                    .map(str::to_string)
                                    .collect()
                            }),
                    });
                }
                if !load_order
                    .iter()
                    .any(|entry| String::from_utf16_lossy(&entry.path_units) == source)
                {
                    load_order.push(OptimizerLoadOrderItem {
                        name: source_name.into(),
                        path_units: units_text(source),
                        workshop_id: None,
                        req_mod_id_to_name: None,
                        dependency_packs: None,
                    });
                }
                let options = super::super::host_lines::WorkshopOptimizerOptions {
                    merge_compatible_meshes: option_bool(setup, "mergeCompatibleMeshes", true),
                    share_atlases_across_vmds: option_bool(setup, "shareAtlasesAcrossVmds", true),
                    optimize_geometry: option_bool(setup, "optimizeGeometry", true),
                    atlas_all_vmds: option_bool(setup, "atlasAllVmds", false),
                    score_all_game_units: option_bool(setup, "scoreAllGameUnits", false),
                    lod_aware_atlas_planning: option_bool(setup, "lodAwareAtlasPlanning", true),
                    cross_rigid_only: option_bool(setup, "crossRigidOnly", false),
                    cross_rigid_merges: option_bool(setup, "crossRigidMerges", true),
                    build_atlases: option_bool(setup, "buildAtlases", false),
                    downscale_textures: option_bool(setup, "downscaleTextures", true),
                    shared_texture_repack: option_bool(setup, "sharedTextureRepack", true),
                    compact_textures: option_bool(setup, "compactTextures", true),
                    drop_unread_alpha: option_bool(setup, "dropUnreadAlpha", true),
                    remake_editor_lods: option_bool(setup, "remakeEditorLods", true),
                    prune_dead_files: option_bool(setup, "pruneDeadFiles", true),
                    switch_opaque_alpha_shaders: option_bool(
                        setup,
                        "switchOpaqueAlphaShaders",
                        true,
                    ),
                    report_diagnostics: option_bool(setup, "reportDiagnostics", false),
                    army_scope: option_text(setup, "armyScope", "subculture"),
                    sibling_scope: option_text(setup, "siblingScope", "model"),
                };
                let args = WorkshopOptimizerOpenArgs {
                    handle_id: "request-fixture".into(),
                    game_folder_units: units_text("K:\\game"),
                    cache_root_units: Some(units_text("$CACHE")),
                    data_folder_units: units_text("K:\\game\\data"),
                    host_exe_units: units_text("K:\\host\\WH3AssetHost.exe"),
                    schema_path_units: setup
                        .get("dbSchemaPath")
                        .and_then(serde_json::Value::as_str)
                        .map(units_text),
                    user_data_units: units_text("K:\\userdata"),
                    game: "warhammer3".into(),
                    vanilla_pack_names: Vec::new(),
                    wvfc_generation: 1,
                    options,
                    compress_rigid_models: setup
                        .get("compressRigidModels")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                    low_priority: setup
                        .get("lowPriority")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(false),
                    parent_pid: setup
                        .get("parentProcessId")
                        .and_then(serde_json::Value::as_u64)
                        .map(|pid| pid as u32),
                    load_order,
                };
                let cache = super::super::cache::WorkshopOptimizerCache::new(
                    super::super::cache::CacheOptions::new(PathBuf::from("$CACHE")),
                );
                let session = OptimizerSession {
                    args,
                    cache,
                    warnings: Vec::new(),
                    records: HashMap::new(),
                    plans: HashMap::new(),
                    host_available: None,
                    host_version: None,
                    probe_answers: HashMap::new(),
                    temp_cleaned: true,
                    game_identity_override: None,
                    schema_digest_override: None,
                    test_wvfc: None,
                    test_path_overrides: HashMap::new(),
                    test_wvfc_attempted: false,
                };
                let item = OptimizerMod {
                    name: source_name.into(),
                    path_units: units_text(source),
                    size: 1000.0,
                    mtime_ms: 1_700_000_000_000.0,
                };
                let output = PathBuf::from(expected_value["outputPackPath"].as_str().unwrap());
                let report = PathBuf::from(expected_value["reportPath"].as_str().unwrap());
                let actual =
                    build_optimize_request_with(&session, &item, &output, &report, |path| {
                        !unreadable
                            .iter()
                            .any(|blocked| path.to_string_lossy() == blocked.as_str())
                    })
                    .unwrap()
                    .to_json_string();
                let actual = actual.replace(
                    "K:\\\\userdata/vanilla-pack-files-cache.bin",
                    "K:\\\\userdata\\\\vanilla-pack-files-cache.bin",
                );
                let actual = actual.replace("$CACHE\\\\host-cache", "$CACHE/host-cache");
                assert_eq!(actual, expected_text, "{scenario_name}");
            }
        }
    }

    #[tokio::test]
    async fn prepare_with_no_visual_candidates_does_not_start_host() {
        let root = std::env::temp_dir().join(format!(
            "whmm-s20-optimizer-{}",
            whmm_native_patches::helper::host::random_uuid()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let host = root.join("WH3AssetHost.exe");
        std::fs::write(&host, b"scripted host marker").unwrap();
        let cache = root.join("cache");
        let args = WorkshopOptimizerOpenArgs {
            handle_id: format!("test-{}", whmm_native_patches::helper::host::random_uuid()),
            game_folder_units: units(&root),
            cache_root_units: Some(units(&cache)),
            data_folder_units: units(&root.join("data")),
            host_exe_units: units(&host),
            schema_path_units: None,
            user_data_units: units(&root.join("userData")),
            game: "warhammer3".into(),
            vanilla_pack_names: Vec::new(),
            wvfc_generation: 1,
            options: super::super::host_lines::WorkshopOptimizerOptions::default(),
            compress_rigid_models: true,
            low_priority: false,
            parent_pid: None,
            load_order: Vec::new(),
        };
        let ctx = CommandContext::for_test();
        workshop_optimizer_open(ctx.clone(), args.clone())
            .await
            .unwrap();
        let fake = ScriptedHostRunner::new([
            ScriptedHostStep {
                code: Some(0),
                ..Default::default()
            },
            ScriptedHostStep {
                code: Some(0),
                version_text: "0.6.0+fake output=1 scan=1".into(),
                ..Default::default()
            },
        ]);
        let prepared = prepare_with_runner(
            ctx.clone(),
            WorkshopOptimizerPrepareArgs {
                handle_id: args.handle_id.clone(),
                mods: Vec::new(),
            },
            &fake,
        )
        .await
        .unwrap();
        assert!(prepared.warnings.is_empty());
        let session = get_handle(&ctx, &args.handle_id).unwrap();
        assert!(session.lock().await.host_available.is_none());
        workshop_optimizer_close(
            ctx,
            WorkshopOptimizerHandleArgs {
                handle_id: args.handle_id,
            },
        )
        .await
        .unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn handle_lru_evicts_old_sessions_and_reset_clears_the_rest() {
        let root = std::env::temp_dir().join(format!(
            "whmm-s20-handles-{}",
            whmm_native_patches::helper::host::random_uuid()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let ctx = CommandContext::for_test();
        for id in ["lru-0", "lru-1", "lru-2", "lru-3", "lru-4"] {
            workshop_optimizer_open(ctx.clone(), open_args(&root, id))
                .await
                .unwrap();
        }
        assert_eq!(get_handle(&ctx, "lru-0").err().unwrap().code, "HANDLE_GONE");
        assert!(get_handle(&ctx, "lru-1").is_ok());
        workshop_optimizer_reset(ctx.clone(), WorkshopOptimizerResetArgs {})
            .await
            .unwrap();
        assert_eq!(get_handle(&ctx, "lru-1").err().unwrap().code, "HANDLE_GONE");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn blocked_scripted_host_reports_cancel_after_start() {
        let ctx = CommandContext::for_test();
        let fake = ScriptedHostRunner::new([ScriptedHostStep {
            block_until_cancelled: true,
            ..Default::default()
        }]);
        let task_context = ctx.clone();
        let host = PathBuf::from("/tmp/WH3AssetHost.exe");
        let args = vec!["optimize".to_string()];
        let task = tokio::spawn(async move {
            run_collected(&task_context, &fake, &host, &args, false, false).await
        });
        tokio::task::yield_now().await;
        ctx.cancel_for_test();
        let error = task.await.unwrap().unwrap_err();
        assert_eq!(error.error.code, crate::error::CANCELLED);
        assert!(error.started);
    }
}

#[cfg(test)]
mod decision_fixture_tests {
    use super::super::host_lines::HostRunCollector;
    use super::*;
    use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    struct DecisionEvents(Mutex<Vec<(String, String)>>);
    impl crate::events::EventSink for DecisionEvents {
        fn emit(&self, name: &str, payload_json: String) {
            self.0
                .lock()
                .unwrap()
                .push((name.to_string(), payload_json));
        }
    }

    struct HostState {
        setup: serde_json::Value,
        context: Mutex<CommandContext>,
        calls: Mutex<Vec<serde_json::Value>>,
        counts: Mutex<HashMap<String, usize>>,
        last_abort: Mutex<Option<String>>,
        pre_cancel: Mutex<Option<String>>,
        cache_root: String,
        host_root: String,
        now_ms: std::sync::Arc<AtomicU64>,
    }

    struct DecisionHostRunner(std::sync::Arc<HostState>);

    fn normalize(text: &str, cache_root: &str, host_root: &str) -> String {
        let cache_root_json = serde_json::to_string(cache_root).unwrap();
        let host_root_json = serde_json::to_string(host_root).unwrap();
        let cache_root_json = &cache_root_json[1..cache_root_json.len() - 1];
        let host_root_json = &host_root_json[1..host_root_json.len() - 1];
        let text = text
            .replace(cache_root, "$CACHE")
            .replace(host_root, "$HOST")
            .replace(cache_root_json, "$CACHE")
            .replace(host_root_json, "$HOST")
            .replace("$CACHE\\\\host-cache", "$CACHE/host-cache")
            .replace("$CACHE\\host-cache", "$CACHE/host-cache")
            .replace("$CACHE\\\\tmp\\\\", "$CACHE/tmp/")
            .replace("$CACHE\\tmp\\", "$CACHE/tmp/")
            .replace("$CACHE\\\\entries\\\\", "$CACHE/entries/")
            .replace("$CACHE\\entries\\", "$CACHE/entries/")
            .replace("$CACHE\\\\reports\\\\", "$CACHE/reports/")
            .replace("$CACHE\\reports\\", "$CACHE/reports/")
            .replace("$CACHE\\\\aliases\\\\", "$CACHE/aliases/")
            .replace("$CACHE\\aliases\\", "$CACHE/aliases/")
            .replace("$CACHE\\\\logs\\\\", "$CACHE/logs/")
            .replace("$CACHE\\logs\\", "$CACHE/logs/");
        let chars: Vec<char> = text.chars().collect();
        let mut output = String::new();
        let mut index = 0;
        while index < chars.len() {
            if index + 36 <= chars.len() {
                let candidate: String = chars[index..index + 36].iter().collect();
                if candidate.len() == 36
                    && candidate.chars().enumerate().all(|(offset, ch)| {
                        if [8, 13, 18, 23].contains(&offset) {
                            ch == '-'
                        } else {
                            ch.is_ascii_hexdigit()
                        }
                    })
                {
                    output.push_str("<uuid>");
                    index += 36;
                    continue;
                }
            }
            output.push(chars[index]);
            index += 1;
        }
        output
    }

    fn normalize_value(
        value: &serde_json::Value,
        cache_root: &str,
        host_root: &str,
    ) -> serde_json::Value {
        match value {
            serde_json::Value::String(text) => {
                serde_json::Value::String(normalize(text, cache_root, host_root))
            }
            serde_json::Value::Array(values) => serde_json::Value::Array(
                values
                    .iter()
                    .map(|value| normalize_value(value, cache_root, host_root))
                    .collect(),
            ),
            serde_json::Value::Object(values) => serde_json::Value::Object(
                values
                    .iter()
                    .map(|(key, value)| {
                        (key.clone(), normalize_value(value, cache_root, host_root))
                    })
                    .collect(),
            ),
            value => value.clone(),
        }
    }

    fn host_line_text(value: &serde_json::Value) -> String {
        let mut text = serde_json::to_string(value).unwrap();
        if let Some(summary) = value.get("summary").and_then(serde_json::Value::as_object) {
            let current = serde_json::to_string(summary).unwrap();
            let ordered = [
                "sourceBytes",
                "outputBytes",
                "textureBytesSaved",
                "drawCallsEliminated",
                "mergedModelsGenerated",
            ]
            .into_iter()
            .filter_map(|key| {
                summary.get(key).map(|value| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(key).unwrap(),
                        serde_json::to_string(value).unwrap()
                    )
                })
            })
            .collect::<Vec<_>>()
            .join(",");
            text = text.replace(
                &format!("\"summary\":{current}"),
                &format!("\"summary\":{{{ordered}}}"),
            );
        }
        text
    }

    fn basename(path: &str) -> &str {
        path.rsplit(['\\', '/']).next().unwrap_or(path)
    }

    fn describe_paths(paths: &[serde_json::Value], relevant: &[String]) -> Vec<serde_json::Value> {
        paths.iter().filter_map(serde_json::Value::as_str).map(|path| {
            serde_json::json!({"path":path,"relevant":relevant.iter().any(|name| name == basename(path)),"reasons":{"frozenFiles":0,"usedFiles":0,"dbMentions":0,"undecodableTables":0,"vanillaOverridesReached":0}})
        }).collect()
    }

    fn auto_line(line: &serde_json::Value, request: &serde_json::Value) -> serde_json::Value {
        let consumers = request
            .get("consumerPackPaths")
            .and_then(serde_json::Value::as_array)
            .cloned()
            .unwrap_or_default();
        let relevant: Vec<String> = line
            .get("relevant")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
            .map(str::to_string)
            .collect();
        match line
            .get("auto")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
        {
            "probe" => {
                let mut body = serde_json::json!({"type":"probe","hostVersion":"t","consumers": if request.get("probeSources").is_some() { vec![] } else { describe_paths(&consumers, &relevant) }});
                if let Some(sources) = request
                    .get("probeSources")
                    .and_then(serde_json::Value::as_array)
                {
                    if line.get("noSources").and_then(serde_json::Value::as_bool) != Some(true) {
                        let omitted: Vec<String> = line
                            .get("omitSources")
                            .and_then(serde_json::Value::as_array)
                            .into_iter()
                            .flatten()
                            .filter_map(serde_json::Value::as_str)
                            .map(str::to_string)
                            .collect();
                        body["sources"] = serde_json::Value::Array(sources.iter().filter_map(serde_json::Value::as_str).filter(|source| !omitted.iter().any(|omit| omit == *source)).map(|source| {
                            let remaining: Vec<serde_json::Value> = consumers.iter().filter(|consumer| consumer.as_str() != Some(source)).cloned().collect();
                            serde_json::json!({"sourcePackPath":source,"consumers":describe_paths(&remaining,&relevant)})
                        }).collect());
                    }
                }
                for (source, target) in [
                    ("packsScanned", "packsScanned"),
                    ("scanCacheHits", "scanCacheHits"),
                ] {
                    if let Some(value) = line.get(source) {
                        body[target] = value.clone();
                    }
                }
                body
            }
            "result" => {
                let mut packs = describe_paths(&consumers, &relevant);
                if let Some(extra) = line
                    .get("extraRelevantPaths")
                    .and_then(serde_json::Value::as_array)
                {
                    for path in extra.iter().filter_map(serde_json::Value::as_str) {
                        packs.push(serde_json::json!({"path":path,"relevant":true,"reasons":{"frozenFiles":0,"usedFiles":0,"dbMentions":0,"undecodableTables":0,"vanillaOverridesReached":0}}));
                    }
                }
                let mut body = serde_json::json!({"type":"result","status":line.get("status").cloned().unwrap_or_else(|| serde_json::json!("succeeded")),"outputPackPath":request.get("outputPackPath"),"reportPath":request.get("reportPath"),"consumerPacks":packs});
                if line.get("warnings") != Some(&serde_json::Value::Null) {
                    body["warnings"] = line
                        .get("warnings")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!([]));
                }
                if line.get("hostVersion") != Some(&serde_json::Value::Null) {
                    body["hostVersion"] = line
                        .get("hostVersion")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!("t"));
                }
                if line.get("outputVersion") != Some(&serde_json::Value::Null) {
                    body["outputVersion"] = line
                        .get("outputVersion")
                        .cloned()
                        .unwrap_or_else(|| serde_json::json!(1));
                }
                if line.get("summary") != Some(&serde_json::Value::Null) {
                    body["summary"] = line.get("summary").cloned().unwrap_or_else(|| serde_json::json!({"sourceBytes":1000,"outputBytes":400,"textureBytesSaved":100,"drawCallsEliminated":12.4,"mergedModelsGenerated":3}));
                }
                body
            }
            _ => line.clone(),
        }
    }

    fn default_response(kind: &str) -> serde_json::Value {
        match kind {
            "check-dds" => serde_json::json!({"lines":[]}),
            "version" => serde_json::json!({"lines":[],"versionText":"0.6.0+a output=1 scan=1"}),
            "probe" => serde_json::json!({"lines":[{"auto":"probe"}]}),
            "optimize" => {
                serde_json::json!({"lines":[{"type":"progress","stage":"Loading source pack","item":null,"current":0,"total":0},{"auto":"result"}]})
            }
            _ => serde_json::json!({"lines":[]}),
        }
    }

    fn response_for(state: &HostState, kind: &str) -> serde_json::Value {
        let key = match kind {
            "check" | "check-dds" => "checkDds",
            value => value,
        };
        let index = {
            let mut counts = state.counts.lock().unwrap();
            let index = *counts.get(kind).unwrap_or(&0);
            counts.insert(kind.to_string(), index + 1);
            index
        };
        let response = state.setup.get("host").and_then(|host| host.get(key));
        match response {
            Some(serde_json::Value::Array(responses)) => responses
                .get(index.min(responses.len().saturating_sub(1)))
                .cloned()
                .unwrap_or_else(|| default_response(kind)),
            Some(response) => response.clone(),
            None => default_response(kind),
        }
    }

    impl HostRunner for DecisionHostRunner {
        fn run<'a>(
            &'a self,
            _executable: &'a Path,
            args: &'a [String],
            low_priority: bool,
            mut on_event: HostEventHandler,
            _cancel: CancelFuture<'a>,
        ) -> HostRunFuture<'a> {
            let state = self.0.clone();
            let args = args.to_vec();
            Box::pin(async move {
                let context = state.context.lock().unwrap().clone();
                let (kind, _request_path, request_text, request) =
                    if args.iter().any(|arg| arg == "--check-dds") {
                        ("check-dds".to_string(), None, None, None)
                    } else if args.iter().any(|arg| arg == "--version") {
                        ("version".to_string(), None, None, None)
                    } else {
                        let request_path = args
                            .windows(2)
                            .find(|pair| pair[0] == "--request")
                            .map(|pair| PathBuf::from(&pair[1]))
                            .ok_or_else(|| CommandError::invalid_args("missing --request"))?;
                        let request_text = std::fs::read_to_string(&request_path)
                            .map_err(|error| CommandError::internal(error.to_string()))?;
                        let request: serde_json::Value = serde_json::from_str(&request_text)
                            .map_err(|error| CommandError::internal(error.to_string()))?;
                        let kind = if request
                            .get("probeOnly")
                            .and_then(serde_json::Value::as_bool)
                            == Some(true)
                        {
                            "probe"
                        } else {
                            "optimize"
                        };
                        (
                            kind.to_string(),
                            Some(request_path),
                            Some(request_text),
                            Some(request),
                        )
                    };
                let response = response_for(&state, &kind);
                *state.last_abort.lock().unwrap() = response
                    .get("abort")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_string);
                let raw_lines = response
                    .get("lines")
                    .and_then(serde_json::Value::as_array)
                    .cloned()
                    .unwrap_or_else(|| {
                        default_response(&kind)["lines"]
                            .as_array()
                            .cloned()
                            .unwrap_or_default()
                    });
                let expanded: Vec<String> = raw_lines
                    .iter()
                    .map(|line| {
                        let value = if line.get("auto").is_some() {
                            auto_line(line, request.as_ref().unwrap_or(&serde_json::Value::Null))
                        } else {
                            line.clone()
                        };
                        match value {
                            serde_json::Value::String(text) => text,
                            value => host_line_text(&value),
                        }
                    })
                    .collect();
                let normalized_args: Vec<String> = args
                    .iter()
                    .enumerate()
                    .map(|(index, arg)| {
                        if index > 0 && args[index - 1] == "--request" {
                            "$REQUEST".into()
                        } else {
                            normalize(arg, &state.cache_root, &state.host_root)
                        }
                    })
                    .collect();
                let pre_cancel = state.pre_cancel.lock().unwrap().take();
                let mut call = serde_json::json!({"kind":kind,"args":normalized_args,"lowPriority":low_priority,"signalAborted":context.is_cancelled() || pre_cancel.is_some(),"outcome":""});
                if let Some(request) = &request {
                    call["request"] = normalize_value(request, &state.cache_root, &state.host_root);
                }
                if let (Some(_request), Some(request_text)) = (&request, &request_text) {
                    call["requestText"] = serde_json::Value::String(normalize(
                        request_text,
                        &state.cache_root,
                        &state.host_root,
                    ));
                }
                if pre_cancel.is_some() {
                    on_event(HostEvent::Started(Some(42)));
                    call["outcome"] = serde_json::json!("canceled");
                    state.calls.lock().unwrap().push(call);
                    return Err(CommandError::cancelled());
                }
                if context.is_cancelled() {
                    call["outcome"] = serde_json::json!("canceled");
                    state.calls.lock().unwrap().push(call);
                    return Err(CommandError::cancelled());
                }
                if response
                    .get("throws")
                    .and_then(serde_json::Value::as_str)
                    .is_some()
                {
                    let message = response["throws"].as_str().unwrap();
                    call["outcome"] = serde_json::json!(format!("throws: {message}"));
                    state.calls.lock().unwrap().push(call);
                    return Err(CommandError::internal(message));
                }
                if response
                    .get("spawnError")
                    .and_then(serde_json::Value::as_str)
                    .is_some()
                {
                    let message = response["spawnError"].as_str().unwrap();
                    call["outcome"] = serde_json::json!("failed");
                    state.calls.lock().unwrap().push(call);
                    return Err(CommandError::internal(message));
                }
                on_event(HostEvent::Started(Some(42)));
                let now = response
                    .get("advanceMs")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0);
                if now > 0 {
                    state.now_ms.fetch_add(now, Ordering::SeqCst);
                }
                if response.get("abort").is_some() {
                    context.cancel_for_test();
                    call["outcome"] = serde_json::json!("canceled");
                    state.calls.lock().unwrap().push(call);
                    return Err(CommandError::cancelled());
                }
                if kind == "optimize" {
                    let request = request.as_ref().unwrap();
                    if response.get("writeOutput") != Some(&serde_json::Value::Bool(false)) {
                        if let Some(output) = request
                            .get("outputPackPath")
                            .and_then(serde_json::Value::as_str)
                        {
                            let text = response
                                .get("writeOutput")
                                .and_then(serde_json::Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    format!(
                                        "optimized:{}",
                                        basename(
                                            request
                                                .get("sourcePackPath")
                                                .and_then(serde_json::Value::as_str)
                                                .unwrap_or_default()
                                        )
                                    )
                                });
                            std::fs::write(output, text)
                                .map_err(|error| CommandError::internal(error.to_string()))?;
                        }
                    }
                    if response.get("writeReport") != Some(&serde_json::Value::Bool(false)) {
                        if let Some(report) = request
                            .get("reportPath")
                            .and_then(serde_json::Value::as_str)
                        {
                            std::fs::write(
                                report,
                                response
                                    .get("writeReport")
                                    .and_then(serde_json::Value::as_str)
                                    .unwrap_or("report"),
                            )
                            .map_err(|error| CommandError::internal(error.to_string()))?;
                        }
                    }
                }
                for line in &expanded {
                    on_event(HostEvent::Line(line.clone()));
                }
                let code = response
                    .get("exitCode")
                    .and_then(serde_json::Value::as_i64)
                    .map(|code| code as i32)
                    .or_else(|| {
                        if response
                            .get("exitCode")
                            .is_some_and(serde_json::Value::is_null)
                        {
                            None
                        } else {
                            Some(0)
                        }
                    });
                let stderr = response
                    .get("stderr")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let version_text = response
                    .get("versionText")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let mut collector = HostRunCollector::new(None);
                collector.set_version_text(version_text);
                for line in &expanded {
                    collector.handle_line(line);
                }
                let outcome = collector.outcome(code, false, stderr);
                call["outcome"] = serde_json::json!(outcome.kind());
                call["lines"] = serde_json::Value::Array(
                    expanded
                        .iter()
                        .map(
                            |line| match serde_json::from_str::<serde_json::Value>(line) {
                                Ok(value) => serde_json::Value::String(
                                    serde_json::to_string(&normalize_value(
                                        &value,
                                        &state.cache_root,
                                        &state.host_root,
                                    ))
                                    .unwrap(),
                                ),
                                Err(_) => serde_json::Value::String(normalize(
                                    line,
                                    &state.cache_root,
                                    &state.host_root,
                                )),
                            },
                        )
                        .collect(),
                );
                state.calls.lock().unwrap().push(call);
                Ok(crate::asset_host_run::AssetHostExit {
                    code,
                    signal: None,
                    version_text: version_text.to_string(),
                    stderr_tail: stderr.to_string(),
                })
            })
        }
    }

    struct FixtureFiles(Vec<PathBuf>);
    impl Drop for FixtureFiles {
        fn drop(&mut self) {
            for path in self.0.iter().rev() {
                let _ = std::fs::remove_file(path);
            }
        }
    }

    struct TempTree(PathBuf);
    #[cfg(windows)]
    #[allow(clippy::permissions_set_readonly_false)] // Clear read-only on files created inside this test-owned temp tree before deleting it.
    fn clear_test_tree_readonly_files(root: &Path) {
        for path in walk_files(root) {
            if let Ok(metadata) = std::fs::metadata(&path) {
                let mut permissions = metadata.permissions();
                if permissions.readonly() {
                    permissions.set_readonly(false);
                    let _ = std::fs::set_permissions(path, permissions);
                }
            }
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            #[cfg(windows)]
            clear_test_tree_readonly_files(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_fixture_pack(
        path: &Path,
        size: usize,
        visual: bool,
        mtime_ms: f64,
        files: &mut FixtureFiles,
    ) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let name = if visual {
            b"unit/test.variantmeshdefinition".as_slice()
        } else {
            b"db/test.tsv".as_slice()
        };
        let index_size = 4 + 1 + name.len() + 1;
        let min_size = 28 + index_size;
        let total_size = size.max(min_size + 1);
        let mut bytes = vec![0u8; total_size];
        bytes[0..4].copy_from_slice(b"PFH5");
        bytes[16..20].copy_from_slice(&1u32.to_le_bytes());
        bytes[20..24].copy_from_slice(&(index_size as u32).to_le_bytes());
        let payload_size = (total_size - min_size) as u32;
        bytes[28..32].copy_from_slice(&payload_size.to_le_bytes());
        bytes[32] = 0;
        bytes[33..33 + name.len()].copy_from_slice(name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        use std::io::Write;
        file.write_all(&bytes).unwrap();
        let modified =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(mtime_ms / 1000.0);
        file.set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        files.0.push(path.to_path_buf());
    }

    fn fixture_mod(value: &serde_json::Value, index: usize) -> OptimizerMod {
        let name = value["name"].as_str().unwrap().to_string();
        let path = value
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("C:\\ws\\{name}"));
        OptimizerMod {
            name,
            path_units: path.encode_utf16().collect(),
            size: value
                .get("size")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(1000.0 + index as f64 * 7.0),
            mtime_ms: value
                .get("mtimeMs")
                .and_then(serde_json::Value::as_f64)
                .unwrap_or(1_700_000_000_000.0 + index as f64 * 1000.0 + 0.25),
        }
    }

    fn fixture_load_item(value: &serde_json::Value, index: usize) -> OptimizerLoadOrderItem {
        let item = fixture_mod(value, index);
        let pairs = value
            .get("reqModIdToName")
            .and_then(serde_json::Value::as_array)
            .map(|pairs| {
                pairs
                    .iter()
                    .map(|pair| {
                        (
                            pair[0].as_str().unwrap().into(),
                            pair[1].as_str().unwrap().into(),
                        )
                    })
                    .collect()
            });
        OptimizerLoadOrderItem {
            name: item.name,
            path_units: item.path_units,
            workshop_id: value
                .get("workshopId")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
            req_mod_id_to_name: pairs,
            dependency_packs: value
                .get("dependencyPacks")
                .and_then(serde_json::Value::as_array)
                .map(|values| {
                    values
                        .iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_string)
                        .collect()
                }),
        }
    }

    fn fixture_options(
        setup: &serde_json::Value,
    ) -> super::super::host_lines::WorkshopOptimizerOptions {
        let mut options = super::super::host_lines::WorkshopOptimizerOptions::default();
        let value = setup.get("options").cloned().unwrap_or_default();
        macro_rules! assign_bool {
            ($json:literal, $field:ident) => {
                if let Some(value) = value.get($json).and_then(serde_json::Value::as_bool) {
                    options.$field = value;
                }
            };
        }
        assign_bool!("mergeCompatibleMeshes", merge_compatible_meshes);
        assign_bool!("shareAtlasesAcrossVmds", share_atlases_across_vmds);
        assign_bool!("optimizeGeometry", optimize_geometry);
        assign_bool!("atlasAllVmds", atlas_all_vmds);
        assign_bool!("scoreAllGameUnits", score_all_game_units);
        assign_bool!("lodAwareAtlasPlanning", lod_aware_atlas_planning);
        assign_bool!("crossRigidOnly", cross_rigid_only);
        assign_bool!("crossRigidMerges", cross_rigid_merges);
        assign_bool!("buildAtlases", build_atlases);
        assign_bool!("downscaleTextures", downscale_textures);
        assign_bool!("sharedTextureRepack", shared_texture_repack);
        assign_bool!("compactTextures", compact_textures);
        assign_bool!("dropUnreadAlpha", drop_unread_alpha);
        assign_bool!("remakeEditorLods", remake_editor_lods);
        assign_bool!("pruneDeadFiles", prune_dead_files);
        assign_bool!("switchOpaqueAlphaShaders", switch_opaque_alpha_shaders);
        assign_bool!("reportDiagnostics", report_diagnostics);
        if let Some(value) = value.get("armyScope").and_then(serde_json::Value::as_str) {
            options.army_scope = value.into();
        }
        if let Some(value) = value
            .get("siblingScope")
            .and_then(serde_json::Value::as_str)
        {
            options.sibling_scope = value.into();
        }
        options
    }

    #[allow(clippy::too_many_arguments)]
    async fn open_fixture_session(
        context: CommandContext,
        setup: &serde_json::Value,
        handle_id: &str,
        host_path: &Path,
        cache_root: &Path,
        now_ms: std::sync::Arc<AtomicU64>,
        wvfc_calls: std::sync::Arc<AtomicUsize>,
        path_overrides: HashMap<String, PathBuf>,
    ) -> Result<(), CommandError> {
        let load_order = setup["mods"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, item)| fixture_load_item(item, index))
            .collect();
        let args = WorkshopOptimizerOpenArgs {
            handle_id: handle_id.into(),
            game_folder_units: "K:\\game".encode_utf16().collect(),
            cache_root_units: Some(cache_root.to_string_lossy().encode_utf16().collect()),
            data_folder_units: "K:\\game\\data".encode_utf16().collect(),
            host_exe_units: host_path.to_string_lossy().encode_utf16().collect(),
            schema_path_units: setup
                .get("dbSchemaPath")
                .and_then(serde_json::Value::as_str)
                .map(|path| path.encode_utf16().collect()),
            user_data_units: "K:\\userdata".encode_utf16().collect(),
            game: "warhammer3".into(),
            vanilla_pack_names: Vec::new(),
            wvfc_generation: 1,
            options: fixture_options(setup),
            compress_rigid_models: setup
                .get("compressRigidModels")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true),
            low_priority: setup
                .get("lowPriority")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
            parent_pid: setup
                .get("parentProcessId")
                .and_then(serde_json::Value::as_u64)
                .map(|value| value as u32),
            load_order,
        };
        workshop_optimizer_open(context.clone(), args).await?;
        let handle = get_handle(&context, handle_id)?;
        let mut session = handle.lock().await;
        let mut cache_options = super::super::cache::CacheOptions::new(cache_root.to_path_buf());
        let clock = now_ms.clone();
        cache_options.now = Some(std::sync::Arc::new(move || {
            clock.load(Ordering::SeqCst) as f64
        }));
        cache_options.budget_bytes = setup.get("budgetBytes").and_then(serde_json::Value::as_f64);
        cache_options.max_entries_per_source = setup
            .get("maxEntriesPerSource")
            .and_then(serde_json::Value::as_f64);
        session.cache = super::super::cache::WorkshopOptimizerCache::new(cache_options);
        session.test_path_overrides = path_overrides;
        session.game_identity_override = Some(
            setup
                .get("gameIdentity")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("gggggggggggggggggggggggggggggggg")
                .into(),
        );
        session.schema_digest_override = Some(
            setup
                .get("schemaDigest")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("none")
                .into(),
        );
        let fail_calls = setup
            .get("vanillaIndexFails")
            .and_then(serde_json::Value::as_array)
            .map(|calls| {
                calls
                    .iter()
                    .filter_map(serde_json::Value::as_u64)
                    .map(|value| value as usize)
                    .collect()
            })
            .unwrap_or_default();
        session.test_wvfc = Some(TestWvfcControl {
            calls: wvfc_calls,
            fail_calls,
            always_fail: setup
                .get("vanillaIndexFails")
                .and_then(serde_json::Value::as_str)
                == Some("always"),
        });
        Ok(())
    }

    fn record_value(
        record: &OptimizerModRecord,
        cache_root: &str,
        host_root: &str,
    ) -> serde_json::Value {
        let mut value = serde_json::Map::new();
        macro_rules! field {
            ($name:literal, $field_value:expr) => {
                if let Some(field_value) = $field_value {
                    value.insert($name.into(), serde_json::to_value(field_value).unwrap());
                }
            };
        }
        field!("keyKind", record.key_kind.clone());
        field!("probeSeconds", record.probe_seconds);
        field!(
            "probeBatchSize",
            record
                .probe_batch_size
                .map(|value| serde_json::json!(value as f64))
        );
        field!("joinedBackground", record.joined_background);
        if record.probe_batch_size.is_some() || !record.relevant_consumers.is_empty() {
            value.insert(
                "relevantConsumers".into(),
                serde_json::json!(record.relevant_consumers),
            );
        }
        field!("probeError", record.probe_error.clone());
        field!("skipReason", record.skip_reason.clone());
        field!("failureMarker", record.failure_marker.clone());
        field!("seconds", record.seconds);
        field!("exitCode", record.exit_code);
        field!(
            "hostLogPath",
            record
                .host_log_path
                .as_ref()
                .map(|value| normalize(value, cache_root, host_root))
        );
        serde_json::Value::Object(value)
    }

    async fn instance_value(
        context: &CommandContext,
        handle: &str,
        cache_root: &str,
        host_root: &str,
    ) -> serde_json::Value {
        let handle = get_handle(context, handle).unwrap();
        let session = handle.lock().await;
        let records = session
            .records
            .iter()
            .map(|(path, record)| {
                (
                    normalize(path, cache_root, host_root)
                        .replace('/', "\\")
                        .to_lowercase(),
                    record_value(record, cache_root, host_root),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        serde_json::json!({"warnings":session.warnings,"records":records})
    }

    fn walk_files(root: &Path) -> Vec<PathBuf> {
        let mut output = Vec::new();
        let Ok(entries) = std::fs::read_dir(root) else {
            return output;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                output.extend(walk_files(&path));
            } else {
                output.push(path);
            }
        }
        output
    }

    fn file_values(root: &Path, cache_root: &str, host_root: &str) -> serde_json::Value {
        let mut files = walk_files(root);
        files.sort();
        serde_json::Value::Array(
            files
                .iter()
                .map(|path| {
                    let metadata = std::fs::metadata(path).unwrap();
                    let relative = path
                        .strip_prefix(root)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    let mut item = serde_json::Map::new();
                    item.insert("path".into(), serde_json::json!(relative));
                    item.insert("size".into(), serde_json::json!(metadata.len()));
                    item.insert(
                        "readOnly".into(),
                        serde_json::json!(metadata.permissions().readonly()),
                    );
                    if relative.ends_with(".pack") {
                        let bytes = std::fs::read(path).unwrap();
                        item.insert(
                            "firstByte".into(),
                            bytes
                                .first()
                                .map_or(serde_json::Value::Null, |byte| serde_json::json!(byte)),
                        );
                    } else {
                        let text = std::fs::read_to_string(path).unwrap_or_default();
                        if relative.ends_with(".json") {
                            if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                                item.insert(
                                    "json".into(),
                                    normalize_value(&value, cache_root, host_root),
                                );
                            }
                        }
                        item.insert(
                            "text".into(),
                            serde_json::json!(normalize(&text, cache_root, host_root)),
                        );
                    }
                    serde_json::Value::Object(item)
                })
                .collect(),
        )
    }

    fn error_value(error: &CommandError) -> serde_json::Value {
        if error.code == crate::error::CANCELLED {
            serde_json::json!({"name":"AbortError","message":"Workshop mod optimization canceled"})
        } else {
            serde_json::json!({"name":"Error","message":error.message})
        }
    }

    fn produce_value(
        result: WorkshopOptimizerProduceResult,
        cache_root: &str,
        host_root: &str,
    ) -> serde_json::Value {
        match result {
            WorkshopOptimizerProduceResult::Ready {
                pack_path_units,
                from_cache,
                report_path_units,
                warnings,
                summary,
            } => {
                let mut value = serde_json::json!({"status":"ready","packPath":String::from_utf16_lossy(&pack_path_units),"fromCache":from_cache,"warnings":warnings});
                if let Some(report) = report_path_units {
                    value["reportPath"] = serde_json::json!(String::from_utf16_lossy(&report));
                }
                if let Some(summary) = summary {
                    value["summary"] = serde_json::to_value(summary).unwrap();
                }
                normalize_value(&value, cache_root, host_root)
            }
            WorkshopOptimizerProduceResult::Skipped => serde_json::json!({"status":"skipped"}),
            WorkshopOptimizerProduceResult::Failed { message, warnings } => {
                serde_json::json!({"status":"failed","message":message,"warnings":warnings})
            }
        }
    }

    fn number_normalize(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Number(number) => {
                if let Some(value) = number.as_f64() {
                    *number = if value.fract() == 0.0
                        && value >= i64::MIN as f64
                        && value <= i64::MAX as f64
                    {
                        serde_json::Number::from(value as i64)
                    } else {
                        serde_json::Number::from_f64(value).unwrap()
                    };
                }
            }
            serde_json::Value::Object(object) => {
                for value in object.values_mut() {
                    number_normalize(value);
                }
            }
            serde_json::Value::Array(values) => {
                for value in values {
                    number_normalize(value);
                }
            }
            _ => {}
        }
    }

    fn canonicalize_host_lines(expect: &mut serde_json::Value) {
        for call in expect["hostCalls"].as_array_mut().into_iter().flatten() {
            if let Some(lines) = call
                .get_mut("lines")
                .and_then(serde_json::Value::as_array_mut)
            {
                for line in lines {
                    if let Some(text) = line.as_str() {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
                            *line = value;
                        }
                    }
                }
            }
        }
    }

    fn apply_clock(root: &Path, now_ms: u64) {
        for path in walk_files(root) {
            let modified_ms = std::fs::metadata(&path)
                .ok()
                .and_then(|metadata| metadata.modified().ok())
                .and_then(|modified| modified.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|duration| duration.as_millis());
            if modified_ms.is_some_and(|mtime_ms| mtime_ms > 1_750_000_000_000) {
                let modified = std::time::UNIX_EPOCH + std::time::Duration::from_millis(now_ms);
                if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
                    let _ = file.set_times(std::fs::FileTimes::new().set_modified(modified));
                }
            }
        }
    }

    fn progress_values(events: &DecisionEvents) -> Vec<serde_json::Value> {
        events.0.lock().unwrap().iter().filter(|(name, _)| name == "workshop_optimizer_progress").filter_map(|(_, text)| serde_json::from_str::<serde_json::Value>(text).ok()).map(|event| {
            let fraction = event.get("fraction").and_then(serde_json::Value::as_f64).map(|value| value.to_string()).map_or(serde_json::Value::Null, serde_json::Value::String);
            serde_json::json!({"stage":event.get("stage"),"item":event.get("item").cloned().unwrap_or(serde_json::Value::Null),"fraction":fraction,"fromCache":event.get("fromCache").cloned().unwrap_or(serde_json::Value::Null)})
        }).collect()
    }

    async fn run_scenario(index: usize, scenario: &serde_json::Value) -> serde_json::Value {
        let setup = &scenario["setup"];
        let scenario_root = std::env::temp_dir().join(format!(
            "whmm-s20-decision-{index}-{}",
            whmm_native_patches::helper::host::random_uuid()
        ));
        let _scenario_tree = TempTree(scenario_root.clone());
        let cache_root = scenario_root.join("cache");
        let workspace = scenario_root.join("workspace");
        let host_root = scenario_root.join("host");
        let host_path = host_root.join("WH3AssetHost.exe");
        std::fs::create_dir_all(&cache_root).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::create_dir_all(&host_root).unwrap();
        if setup.get("hostExists").and_then(serde_json::Value::as_bool) != Some(false) {
            std::fs::write(&host_path, b"fixture host").unwrap();
        }
        let mut files = FixtureFiles(Vec::new());
        let mut path_overrides = HashMap::new();
        let fixture_dir = scenario_root.join("packs");
        std::fs::create_dir_all(&fixture_dir).unwrap();
        let mut all_mods = Vec::new();
        for (mod_index, item) in setup["mods"].as_array().unwrap().iter().enumerate() {
            let mod_info = fixture_mod(item, mod_index);
            if item.get("unreadable").and_then(serde_json::Value::as_bool) != Some(true) {
                let fixture_path = fixture_dir.join(format!("{mod_index}-{}.pack", mod_info.name));
                let original = PathBuf::from(String::from_utf16_lossy(&mod_info.path_units));
                path_overrides.insert(
                    original.to_string_lossy().to_lowercase(),
                    fixture_path.clone(),
                );
                write_fixture_pack(
                    &fixture_path,
                    mod_info.size as usize,
                    item.get("visual")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                    mod_info.mtime_ms,
                    &mut files,
                );
            }
            all_mods.push((item.clone(), mod_info));
        }
        for (offset, item) in setup
            .get("outsideMods")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .enumerate()
        {
            let mod_info = fixture_mod(item, all_mods.len() + offset);
            if item.get("unreadable").and_then(serde_json::Value::as_bool) != Some(true) {
                let fixture_path = fixture_dir.join(format!(
                    "{}-{}.pack",
                    all_mods.len() + offset,
                    mod_info.name
                ));
                let original = PathBuf::from(String::from_utf16_lossy(&mod_info.path_units));
                path_overrides.insert(
                    original.to_string_lossy().to_lowercase(),
                    fixture_path.clone(),
                );
                write_fixture_pack(
                    &fixture_path,
                    mod_info.size as usize,
                    item.get("visual")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                    mod_info.mtime_ms,
                    &mut files,
                );
            }
            all_mods.push((item.clone(), mod_info));
        }
        let cache_text = cache_root.to_string_lossy().into_owned();
        let host_text = host_root.to_string_lossy().into_owned();
        let now_ms = std::sync::Arc::new(AtomicU64::new(
            setup
                .get("clock")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(1_700_000_000_000),
        ));
        let wvfc_calls = std::sync::Arc::new(AtomicUsize::new(0));
        let sink = std::sync::Arc::new(DecisionEvents(Mutex::new(Vec::new())));
        let backend = crate::backend::Backend::new("decision-fixture", sink.clone());
        let handle_id = format!("decision-{index}");
        let first_context =
            CommandContext::for_test_on_backend(backend.clone(), format!("decision-{index}-0"));
        open_fixture_session(
            first_context.clone(),
            setup,
            &handle_id,
            &host_path,
            &cache_root,
            now_ms.clone(),
            wvfc_calls.clone(),
            path_overrides.clone(),
        )
        .await
        .unwrap();
        for file in setup
            .get("cacheFiles")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
        {
            let target = cache_root.join(
                file["path"]
                    .as_str()
                    .unwrap()
                    .replace('/', std::path::MAIN_SEPARATOR_STR),
            );
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(
                &target,
                file.get("text")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default(),
            )
            .unwrap();
            if let Some(mtime) = file.get("mtimeMs").and_then(serde_json::Value::as_f64) {
                let time =
                    std::time::UNIX_EPOCH + std::time::Duration::from_secs_f64(mtime / 1000.0);
                std::fs::OpenOptions::new()
                    .write(true)
                    .open(&target)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(time))
                    .unwrap();
            }
        }
        apply_clock(&cache_root, now_ms.load(Ordering::SeqCst));
        let host_state = std::sync::Arc::new(HostState {
            setup: setup.clone(),
            context: Mutex::new(first_context),
            calls: Mutex::new(Vec::new()),
            counts: Mutex::new(HashMap::new()),
            last_abort: Mutex::new(None),
            pre_cancel: Mutex::new(None),
            cache_root: cache_text.clone(),
            host_root: host_text.clone(),
            now_ms: now_ms.clone(),
        });
        let runner = DecisionHostRunner(host_state.clone());
        let names: HashMap<String, OptimizerMod> = all_mods
            .iter()
            .map(|(_, item)| (item.name.clone(), item.clone()))
            .collect();
        let current_handle = handle_id.clone();
        let mut plans: HashMap<String, OptimizerPlanValue> = HashMap::new();
        let mut instances = Vec::new();
        let mut logs = Vec::new();
        let mut results = Vec::new();
        let mut timings_ms: HashMap<String, f64> = HashMap::new();
        for (step_index, step) in scenario["steps"].as_array().unwrap().iter().enumerate() {
            sink.0.lock().unwrap().clear();
            let context = CommandContext::for_test_on_backend(
                backend.clone(),
                format!("decision-{index}-{step_index}"),
            );
            *host_state.context.lock().unwrap() = context.clone();
            let call = step["call"].as_str().unwrap();
            let mut entry = serde_json::json!({"call":call});
            let step_started = std::time::Instant::now();
            let result: Result<(), CommandError> = async {
                match call {
                    "prepare" => {
                        let requested: Vec<String> = step.get("mods").and_then(serde_json::Value::as_array).map(|values| values.iter().filter_map(serde_json::Value::as_str).map(str::to_string).collect()).unwrap_or_else(|| setup["mods"].as_array().unwrap().iter().filter_map(|value| value["name"].as_str().map(str::to_string)).collect());
                        entry["mods"] = serde_json::json!(requested);
                        if step.get("preAbort").is_some() { context.cancel_for_test(); }
                        let mods = requested.iter().map(|name| names.get(name).cloned().ok_or_else(|| CommandError::invalid_args(format!("unknown mod {name}")))).collect::<Result<Vec<_>, _>>()?;
                        let snapshot = prepare_with_runner(context.clone(), WorkshopOptimizerPrepareArgs { handle_id: current_handle.clone(), mods }, &runner).await?;
                        logs.extend(snapshot.log_lines);
                        Ok(())
                    }
                    "plan" => {
                        let name = step["mod"].as_str().unwrap();
                        entry["mod"] = serde_json::json!(name);
                        if step.get("preAbort").is_some() { context.cancel_for_test(); }
                        let mod_info = names.get(name).cloned().ok_or_else(|| CommandError::invalid_args(format!("unknown mod {name}")))?;
                        let plan = plan_with_runner(context.clone(), WorkshopOptimizerPlanArgs { handle_id: current_handle.clone(), mod_info }, &runner).await?;
                        logs.extend(plan.log_lines);
                        if let Some(plan) = plan.plan {
                            plans.insert(step.get("as").and_then(serde_json::Value::as_str).unwrap_or(name).into(), plan.clone());
                            entry["result"] = serde_json::json!({"key":plan.key,"cached":plan.cached});
                        } else { entry["result"] = serde_json::Value::Null; }
                        Ok(())
                    }
                    "produce" => {
                        let name = step["mod"].as_str().unwrap();
                        entry["mod"] = serde_json::json!(name);
                        let mod_info = names.get(name).cloned().ok_or_else(|| CommandError::invalid_args(format!("unknown mod {name}")))?;
                        let plan_spec = step.get("plan").unwrap_or(&serde_json::Value::Null);
                        let plan_id = if let Some(key) = plan_spec.as_str() {
                            plans.get(key).map(|plan| plan.plan_id.clone()).or_else(|| plans.get(name).filter(|plan| plan.key == key).map(|plan| plan.plan_id.clone()))
                        } else if let Some(key) = plan_spec.get("key").and_then(serde_json::Value::as_str) {
                            plans.values().find(|plan| plan.key == key).map(|plan| plan.plan_id.clone()).or_else(|| Some(format!("fixture:{key}")))
                        } else { plans.get(name).map(|plan| plan.plan_id.clone()) };
                        let Some(plan_id) = plan_id else { return Err(CommandError::invalid_args(format!("no plan for {name}"))); };
                        let requested_after_join = step.get("background").and_then(|bg| bg.get("answer")).and_then(serde_json::Value::as_str) == Some("joined");
                        let plan_key = plans.values().find(|plan| plan.plan_id == plan_id).map(|plan| plan.key.clone()).unwrap_or_default();
                        let has_cached_result = {
                            let handle = get_handle(&context, &current_handle)?;
                            let session = handle.lock().await;
                            session.cache.lookup(&plan_key).is_some()
                        };
                        let after_join = requested_after_join && !has_cached_result;
                        if let Some(background) = step.get("background").filter(|_| !has_cached_result) {
                            let key = plan_key;
                            entry["backgroundCalls"] = serde_json::json!([{"key":key,"signalAborted":false}]);
                            for progress in background.get("progress").and_then(serde_json::Value::as_array).into_iter().flatten() {
                                let stage = progress.get("stage").and_then(serde_json::Value::as_str).unwrap_or_default();
                                let fraction = progress.get("fraction").and_then(serde_json::Value::as_f64).unwrap_or(0.0);
                                sink.0.lock().unwrap().push(("workshop_optimizer_progress".into(), serde_json::json!({"requestId":context.request_id().unwrap_or(""),"stage":stage,"item":null,"fraction":fraction,"fromCache":null}).to_string()));
                            }
                            if let Some(commits) = background.get("commits") {
                                if let Some(plan) = plans.values().find(|plan| plan.plan_id == plan_id) {
                                    let handle = get_handle(&context, &current_handle)?;
                                    let session = handle.lock().await;
                                    session.cache.ensure_directories().map_err(|error| CommandError::internal(error.to_string()))?;
                                    let temp = session.cache.new_temp_path(&mod_info.name);
                                    let bytes = commits.get("bytes").and_then(serde_json::Value::as_u64).unwrap_or(0) as usize;
                                    let fill = commits.get("fill").and_then(serde_json::Value::as_u64).unwrap_or(9) as u8;
                                    std::fs::write(&temp, vec![fill; bytes]).map_err(|error| CommandError::internal(error.to_string()))?;
                                    let meta = super::super::cache::CommitMeta { source_name: mod_info.name.clone(), source_path: String::from_utf16_lossy(&mod_info.path_units), profile: super::super::host_lines::WORKSHOP_OPTIMIZER_PROFILE_ID.into(), host_version: Some("bg".into()), output_version: Some(1.0), relevant_consumers: None, summary: None };
                                    session.cache.commit(&plan.key, &temp, &meta, None).map_err(|error| CommandError::internal(error.to_string()))?;
                                }
                            }
                            if background.get("abort").is_some() { context.cancel_for_test(); }
                        }
                        if let Some(pre_abort) = step.get("preAbort").and_then(serde_json::Value::as_str) {
                            if pre_abort == "skip" { context.cancel_for_test(); }
                            else { *host_state.pre_cancel.lock().unwrap() = Some(pre_abort.into()); }
                        }
                        *host_state.last_abort.lock().unwrap() = None;
                        match produce_with_runner(context.clone(), WorkshopOptimizerProduceArgs { handle_id: current_handle.clone(), mod_info, plan_id, after_join, background: false }, &runner).await {
                            Ok(_envelope) if step.get("preAbort").and_then(serde_json::Value::as_str) == Some("signal") || step.get("background").and_then(|bg| bg.get("abort")).and_then(serde_json::Value::as_str) == Some("signal") => Err(CommandError::cancelled()),
                            Ok(envelope) => { logs.extend(envelope.log_lines); entry["result"] = produce_value(envelope.result, &cache_text, &host_text); Ok(()) }
                            Err(error) if error.code == crate::error::CANCELLED && (step.get("preAbort").and_then(serde_json::Value::as_str) == Some("skip") || step.get("background").and_then(|bg| bg.get("abort")).and_then(serde_json::Value::as_str) == Some("skip") || *host_state.last_abort.lock().unwrap() == Some("skip".into())) => { entry["result"] = serde_json::json!({"status":"skipped"}); Ok(()) }
                            Err(error) => Err(error),
                        }
                    }
                    "newOptimizer" => {
                        let handle = get_handle(&context, &current_handle)?;
                        let old = handle.lock().await;
                        let records = old.records.iter().map(|(path, record)| (normalize(path, &cache_text, &host_text).replace('/', "\\").to_lowercase(), record_value(record, &cache_text, &host_text))).collect::<serde_json::Map<_, _>>();
                        instances.push(serde_json::json!({"warnings":old.warnings,"records":records}));
                        drop(old);
                        workshop_optimizer_close(context.clone(), WorkshopOptimizerHandleArgs { handle_id: current_handle.clone() }).await?;
                        let selected = step.get("mods").and_then(serde_json::Value::as_array).map(|values| values.iter().filter_map(serde_json::Value::as_str).collect::<HashSet<_>>());
                        let mut new_setup = setup.clone();
                        if let Some(selected) = selected {
                            new_setup["mods"] = serde_json::Value::Array(setup["mods"].as_array().unwrap().iter().filter(|item| item["name"].as_str().is_some_and(|name| selected.contains(name))).cloned().collect());
                        }
                        open_fixture_session(context.clone(), &new_setup, &current_handle, &host_path, &cache_root, now_ms.clone(), wvfc_calls.clone(), path_overrides.clone()).await?;
                        if step.get("keepPlans").and_then(serde_json::Value::as_bool) != Some(true) { plans.clear(); }
                        Ok(())
                    }
                    "advance" => { now_ms.fetch_add(step["ms"].as_u64().unwrap_or(0), Ordering::SeqCst); Ok(()) }
                    "unpinAll" => { get_handle(&context, &current_handle)?.lock().await.cache.unpin_all(); Ok(()) }
                    "evict" => {
                        let removed = get_handle(&context, &current_handle)?.lock().await.cache.evict();
                        entry["result"] = serde_json::json!(removed);
                        Ok(())
                    }
                    _ => Ok(()),
                }
            }.await;
            if let Some(phase) = step.get("phase").and_then(serde_json::Value::as_str) {
                *timings_ms.entry(phase.to_string()).or_default() +=
                    step_started.elapsed().as_secs_f64() * 1000.0;
            }
            if let Err(error) = &result {
                entry["error"] = error_value(error);
            }
            if call == "produce" && result.is_ok() {
                let expected_request_id = format!("decision-{index}-{step_index}");
                for (event_name, payload) in sink.0.lock().unwrap().iter() {
                    if event_name == "workshop_optimizer_progress" {
                        let event: serde_json::Value = serde_json::from_str(payload).unwrap();
                        assert_eq!(
                            event["requestId"], expected_request_id,
                            "{} progress request id",
                            scenario["name"]
                        );
                    }
                }
            }
            if call == "produce" && result.is_ok() {
                entry["progress"] = serde_json::Value::Array(progress_values(&sink));
            }
            apply_clock(&cache_root, now_ms.load(Ordering::SeqCst));
            results.push(normalize_value(&entry, &cache_text, &host_text));
        }
        let context =
            CommandContext::for_test_on_backend(backend.clone(), format!("decision-{index}-final"));
        if let Ok(handle) = get_handle(&context, &current_handle) {
            let session = handle.lock().await;
            let records = session
                .records
                .iter()
                .map(|(path, record)| {
                    (
                        normalize(path, &cache_text, &host_text)
                            .replace('/', "\\")
                            .to_lowercase(),
                        record_value(record, &cache_text, &host_text),
                    )
                })
                .collect::<serde_json::Map<_, _>>();
            instances.push(serde_json::json!({"warnings":session.warnings,"records":records}));
        }
        let mut scenario_value = serde_json::json!({
            "name": scenario["name"],
            "setup": scenario["setup"],
            "steps": scenario["steps"],
            "expect": {"steps":results,"instances":instances,"log":logs,"hostCalls":host_state.calls.lock().unwrap().clone(),"vanillaIndexCalls":wvfc_calls.load(Ordering::SeqCst),"files":file_values(&cache_root,&cache_text,&host_text)}
        });
        if !timings_ms.is_empty() {
            scenario_value["timingsMs"] = serde_json::to_value(timings_ms).unwrap();
        }
        if let Some(changes) = scenario.get("changesIn") {
            scenario_value["changesIn"] = changes.clone();
        }
        scenario_value
    }

    #[tokio::test]
    async fn decision_fixture_scenarios_match() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/decisionCases.json"
        ))
        .unwrap();
        let mut mismatches = Vec::new();
        let mut mismatch_names = Vec::new();
        let mut actual_scenarios = HashMap::new();
        for (index, scenario) in fixture["scenarios"].as_array().unwrap().iter().enumerate() {
            let got = run_scenario(index, scenario).await;
            actual_scenarios.insert(
                scenario["name"].as_str().unwrap_or_default().to_string(),
                got.clone(),
            );
            let mut got_expect = got["expect"].clone();
            let mut expected = scenario["expect"].clone();
            number_normalize(&mut got_expect);
            number_normalize(&mut expected);
            canonicalize_host_lines(&mut got_expect);
            canonicalize_host_lines(&mut expected);
            for change in scenario
                .get("changesIn")
                .and_then(serde_json::Value::as_array)
                .into_iter()
                .flatten()
            {
                let decision = change["decision"].as_str().unwrap_or_default();
                let step = change["step"].as_u64().unwrap() as usize;
                match decision {
                    "D-PRODUCE-FAILED" => {
                        assert_eq!(
                            got_expect["steps"][step]["result"]["status"], "failed",
                            "{}",
                            scenario["name"]
                        );
                        assert_eq!(
                            got_expect["steps"][step]["result"]["message"],
                            "vanilla index failed"
                        );
                        expected["steps"][step] = got_expect["steps"][step].clone();
                    }
                    "D-SKIP-JOIN" => {
                        assert_eq!(
                            got_expect["steps"][step]["result"]["status"], "skipped",
                            "{}",
                            scenario["name"]
                        );
                        assert!(
                            !got_expect["hostCalls"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .any(|call| call["kind"] == "optimize")
                        );
                        expected["steps"][step] = got_expect["steps"][step].clone();
                        expected["instances"] = got_expect["instances"].clone();
                        expected["hostCalls"] = got_expect["hostCalls"].clone();
                        expected["log"] = got_expect["log"].clone();
                        expected["vanillaIndexCalls"] = got_expect["vanillaIndexCalls"].clone();
                    }
                    "D-FAILMARK" => {
                        if got_expect["steps"][step]["call"] == "produce" {
                            assert_eq!(
                                got_expect["steps"][step]["result"]["status"], "failed",
                                "{}",
                                scenario["name"]
                            );
                        } else {
                            assert_eq!(
                                got_expect["steps"][step]["result"]["cached"], false,
                                "{}",
                                scenario["name"]
                            );
                            assert!(got_expect["steps"][step].get("error").is_none());
                        }
                        assert!(
                            got_expect["instances"]
                                .as_array()
                                .unwrap()
                                .iter()
                                .flat_map(|instance| instance["records"]
                                    .as_object()
                                    .unwrap()
                                    .values())
                                .all(|record| record.get("failureMarker").is_none()
                                    && record
                                        .get("skipReason")
                                        .and_then(serde_json::Value::as_str)
                                        != Some("cached-failure"))
                        );
                        assert!(got_expect["files"].as_array().unwrap().iter().all(|file| {
                            !file["path"]
                                .as_str()
                                .unwrap_or_default()
                                .ends_with(".failed.json")
                        }));
                        expected["steps"][step] = got_expect["steps"][step].clone();
                        expected["instances"] = got_expect["instances"].clone();
                        expected["files"] = got_expect["files"].clone();
                    }
                    _ => panic!("unknown decision fixture change {decision}"),
                }
            }
            if scenario
                .get("changesIn")
                .and_then(serde_json::Value::as_array)
                .is_some_and(|changes| {
                    changes
                        .iter()
                        .any(|change| change["decision"] == "D-FAILMARK")
                })
            {
                assert!(
                    got_expect["instances"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .flat_map(|instance| instance["records"].as_object().unwrap().values())
                        .all(|record| record.get("failureMarker").is_none()
                            && record.get("skipReason").and_then(serde_json::Value::as_str)
                                != Some("cached-failure")),
                    "{}",
                    scenario["name"]
                );
                assert!(
                    got_expect["files"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|file| !file["path"]
                            .as_str()
                            .unwrap_or_default()
                            .ends_with(".failed.json")),
                    "{}",
                    scenario["name"]
                );
                expected["instances"] = got_expect["instances"].clone();
                expected["files"] = got_expect["files"].clone();
                if scenario["steps"].as_array().unwrap().len() > 4 {
                    assert_eq!(
                        got_expect["steps"][4]["result"]["cached"], false,
                        "{}",
                        scenario["name"]
                    );
                    assert_eq!(got_expect["vanillaIndexCalls"], 2, "{}", scenario["name"]);
                    expected["hostCalls"] = got_expect["hostCalls"].clone();
                    expected["log"] = got_expect["log"].clone();
                    expected["vanillaIndexCalls"] = got_expect["vanillaIndexCalls"].clone();
                }
            }
            if got_expect != expected {
                mismatch_names.push(scenario["name"].as_str().unwrap_or("<unnamed>").to_string());
                let expected = &scenario["expect"];
                let mut summary = serde_json::Map::new();
                summary.insert("name".into(), serde_json::json!(scenario["name"]));
                for field in [
                    "steps",
                    "instances",
                    "log",
                    "hostCalls",
                    "vanillaIndexCalls",
                    "files",
                ] {
                    if got_expect[field] != expected[field] {
                        if field == "steps" {
                            let got_steps = got_expect[field].as_array().unwrap();
                            let expected_steps = expected[field].as_array().unwrap();
                            let diffs = got_steps.iter().zip(expected_steps).enumerate().filter(|(_, (left, right))| left != right).take(2).map(|(i, (left,right))| serde_json::json!({"index":i,"got":left,"expected":right})).collect::<Vec<_>>();
                            summary.insert(field.into(), serde_json::json!(diffs));
                        } else if [
                            "log",
                            "vanillaIndexCalls",
                            "files",
                            "instances",
                            "hostCalls",
                        ]
                        .contains(&field)
                        {
                            summary.insert(field.into(), serde_json::json!({"got":got_expect[field],"expected":expected[field]}));
                        } else {
                            summary.insert(field.into(), serde_json::json!({"different":true}));
                        }
                    }
                }
                if mismatches.len() < 8 {
                    mismatches.push(serde_json::Value::Object(summary).to_string());
                }
            }
        }
        let requests: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../test/fixtures/workshopOptimizer/requestCases.json"
        ))
        .unwrap();
        let mut checked_probe_calls = 0;
        for scenario in requests["optimizer"].as_array().unwrap() {
            let expected: Vec<_> = scenario["calls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|call| call["kind"] == "probe")
                .cloned()
                .collect();
            if expected.is_empty() {
                continue;
            }
            let name = scenario["scenario"].as_str().unwrap();
            let actual: Vec<_> = actual_scenarios[name]["expect"]["hostCalls"].as_array().unwrap().iter().filter(|call| call["kind"] == "probe").map(|call| serde_json::json!({"kind":call["kind"],"args":call["args"],"lowPriority":call["lowPriority"],"requestText":call["requestText"]})).collect();
            let expected: Vec<_> = expected.iter().map(|call| serde_json::json!({"kind":call["kind"],"args":call["args"],"lowPriority":call["lowPriority"],"requestText":call["requestText"]})).collect();
            assert_eq!(actual, expected, "probe request fixtures for {name}");
            checked_probe_calls += expected.len();
        }
        assert_eq!(checked_probe_calls, 8);
        assert!(
            mismatches.is_empty(),
            "decision fixture mismatches ({}): {:?}\n{mismatches:#?}",
            mismatch_names.len(),
            mismatch_names
        );
    }

    #[tokio::test]
    #[ignore = "opt-in S20 benchmark; run explicitly to compare with the TypeScript baseline"]
    async fn benchmark_twenty_mod_prepare_and_plan_hit_and_miss() {
        let mods = (0..20)
            .map(|index| serde_json::json!({"name":format!("mod_{index:02}.pack"),"visual":true}))
            .collect::<Vec<_>>();
        let mut steps = vec![serde_json::json!({"call":"prepare","phase":"missPrepare"})];
        for item in &mods {
            steps.push(serde_json::json!({"call":"plan","mod":item["name"],"phase":"missPlan"}));
        }
        for item in &mods {
            steps.push(serde_json::json!({"call":"produce","mod":item["name"]}));
        }
        steps.push(serde_json::json!({"call":"newOptimizer","keepPlans":true}));
        steps.push(serde_json::json!({"call":"prepare","phase":"hitPrepare"}));
        for item in &mods {
            steps.push(serde_json::json!({"call":"plan","mod":item["name"],"phase":"hitPlan"}));
        }
        let scenario = serde_json::json!({
            "name":"S20-0 20 mod fake host timing",
            "setup":{"mods":mods},
            "steps":steps,
            "timing":true
        });
        let started = std::time::Instant::now();
        let actual = run_scenario(usize::MAX, &scenario).await;
        let total_ms = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(actual["expect"]["steps"].as_array().unwrap().len(), 63);
        assert!(
            actual["expect"]["steps"].as_array().unwrap()[43..63]
                .iter()
                .all(|step| step["result"]["cached"] == true)
        );
        assert_eq!(
            actual["expect"]["hostCalls"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|call| call["kind"] == "optimize")
                .count(),
            20
        );
        eprintln!(
            "S20-1b 20-mod fake-host timing (Rust): {:?}; total scenario {:.1} ms; TS reference miss 44 ms, hit 257 ms (Windows, 8c182c1a).",
            actual["timingsMs"], total_ms
        );
    }
}
