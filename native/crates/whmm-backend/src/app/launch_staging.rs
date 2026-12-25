//! The Workshop staging section of `startGame` (T6a4): staging (copy, symlink), compression and the optimizer join, skip
//! and cancel through the active staging run, the progress events of the launch card, the summary line and run report,
//! and the cleanup of the staged mods after a failed launch. Child of `launch.rs`.
//!
//! One run record (`StagingRun`) lives in the launch host while a launch stages: its run id, the sender it belongs to,
//! the cancel token of the staging command, the "launch without optimizing" request and the last progress. The shells
//! cancel or skip through [`AppApi::cancel_workshop_staging`] / [`AppApi::skip_workshop_optimization`]. Progress
//! (`workshopModStagingProgress`) goes to the main window.
use std::collections::HashSet;
use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Map, Value};
use whmm_core::json::Json;

use super::super::AppApi;
use super::{Captured, Launch, LaunchMod, StartGameResult, WORKSHOP_MOD_STAGING_FOLDER};
use crate::backend::{Backend, CancelToken, CommandContext, EventTap};
use crate::error::CommandError;
use crate::registry::args_from_json;
use crate::workshop_optimizer::background::report::workshop_optimizer_launch_report;
use crate::workshop_optimizer::background::scheduler::{
    workshop_optimizer_background_launch_active, workshop_optimizer_background_staging_active,
    workshop_optimizer_background_staging_completed, FlagArgs, StagingCompletedArgs,
};
use crate::workshop_optimizer::background::selection::workshop_optimizer_select_custom_folders;
use crate::workshop_optimizer::optimizer::{
    workshop_optimizer_cache_evict, workshop_optimizer_cache_remove_legacy, workshop_optimizer_cache_unpin_all,
    workshop_optimizer_close, workshop_optimizer_open, WorkshopOptimizerCacheArgs, WorkshopOptimizerHandleArgs,
    WorkshopOptimizerLegacyArgs,
};
use crate::workshop_staging::fs::{workshop_staging_cleanup_root, workshop_staging_folder_info, PathArgs};
use crate::workshop_staging::workshop_staging_stage;

/// The message of a second launch that stages while one does.
pub(super) const ALREADY_STAGING_MESSAGE: &str =
    "Another Workshop mod staging launch is already in progress.";
const STAGING_CANCELED_MESSAGE: &str = "Workshop mod staging canceled.";
const OPTIMIZER_MISSING_WARNING: &str =
    "The mod optimizer (WH3AssetHost.exe) was not found; plain copies are used.";
const PREPARING_DETAIL: &str = "Preparing Workshop mods…";

// ---------------------------------------------------------------------------------------------------------------
// The run record

/// `ActiveWorkshopStagingRun`.
pub(crate) struct StagingRun {
    run_id: String,
    /// The window that started the launch (`event.sender.id`); only it may cancel or skip.
    sender: Option<String>,
    token: CancelToken,
    skip: AtomicBool,
    canceled: AtomicBool,
    /// The foreground "Optimize now" run, not a launch: it does not touch the staging folder in the game folder.
    optimizer: bool,
    /// A launch that optimizes took the run over.
    preempted: AtomicBool,
    last_progress: Mutex<Value>,
    /// The request id of the optimizer part of the staging command, once it runs (the skip cancels it).
    skip_request_id: Mutex<Option<String>>,
}

impl StagingRun {
    fn new(run_id: String, sender: Option<String>) -> Self {
        Self {
            run_id,
            sender,
            token: CancelToken::new(),
            skip: AtomicBool::new(false),
            canceled: AtomicBool::new(false),
            optimizer: false,
            preempted: AtomicBool::new(false),
            last_progress: Mutex::new(json!({ "phase": "planning", "current": 0, "total": 0 })),
            skip_request_id: Mutex::new(None),
        }
    }

    fn canceled(&self) -> bool {
        self.canceled.load(Ordering::SeqCst) || self.token.is_cancelled()
    }

    fn skip_requested(&self) -> bool {
        self.skip.load(Ordering::SeqCst)
    }

    fn last(&self) -> Value {
        self.last_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_last(&self, progress: Value) {
        *self
            .last_progress
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = progress;
    }

    fn skip_request_id(&self) -> Option<String> {
        self.skip_request_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    /// Whether a cancel or skip addressed to (`sender`, `run_id`) is for this run.
    fn addressed_by(&self, sender: Option<&str>, run_id: Option<&str>, any_sender: bool) -> bool {
        if !any_sender && self.sender.as_deref() != sender {
            return false;
        }
        run_id.is_none_or(|id| id.is_empty() || id == self.run_id)
    }
}

/// What the launch host keeps for staging: the active run, the cleanup the next game exit owes, and the savings line.
#[derive(Default)]
pub(crate) struct StagingHost {
    run: Mutex<Option<Arc<StagingRun>>>,
    cleanup_lock: tokio::sync::Mutex<()>,
    /// The game folder whose staging folder is removed after the game exits (`workshopStagingCleanupGamePath`).
    cleanup_game_path: Mutex<Option<String>>,
    /// `lastOptimizerRunText`.
    last_run_text: Mutex<Option<String>>,
    legacy_cache_checked: AtomicBool,
    /// Test seam for "is the game process running": the real process list is never read when set.
    #[cfg(test)]
    game_process_probe: Mutex<Option<bool>>,
}

impl StagingHost {
    fn active(&self) -> Option<Arc<StagingRun>> {
        self.run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn active_for_test(&self) -> Option<Arc<StagingRun>> {
        self.active()
    }

    /// Whether the active run stops a launch that stages. A foreground optimizer run that the launch takes over is
    /// marked instead, and the launch records its own run in its place.
    fn refuses_launch(&self, takes_over: bool) -> bool {
        self.active().is_some_and(|active| {
            if !(takes_over && active.optimizer) {
                return true;
            }
            active.preempted.store(true, Ordering::SeqCst);
            active.canceled.store(true, Ordering::SeqCst);
            false
        })
    }

    #[cfg(test)]
    pub(crate) fn set_optimizer_run_for_test(&self, sender: &str) -> Arc<StagingRun> {
        let mut run = StagingRun::new("optimizer-run".into(), Some(sender.to_owned()));
        run.optimizer = true;
        let run = Arc::new(run);
        self.set_active(Some(run.clone()));
        run
    }

    #[cfg(test)]
    pub(crate) fn refuses_launch_for_test(&self, takes_over: bool) -> bool {
        self.refuses_launch(takes_over)
    }

    #[cfg(test)]
    pub(crate) fn clear_for_test(&self) {
        self.set_active(None);
    }

    /// A launch is staging into the game folder (the foreground optimizer run does not).
    fn launch_is_staging(&self) -> bool {
        self.active().is_some_and(|run| !run.optimizer)
    }

    #[cfg(test)]
    pub(crate) fn set_game_process_for_test(&self, running: bool) {
        *self.game_process_probe.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(running);
    }

    #[cfg(test)]
    pub(crate) fn set_launch_staging_for_test(&self) {
        self.set_active(Some(Arc::new(StagingRun::new("launch-run".into(), None))));
    }

    fn set_active(&self, run: Option<Arc<StagingRun>>) {
        *self
            .run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = run;
    }

    fn clear_if(&self, run: &Arc<StagingRun>) {
        let mut guard = self
            .run
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, run))
        {
            *guard = None;
        }
    }

    pub(crate) fn cleanup_game_path(&self) -> Option<String> {
        self.cleanup_game_path
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(crate) fn set_cleanup_game_path(&self, path: Option<String>) {
        *self
            .cleanup_game_path
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = path;
    }

    pub(crate) fn last_run_text(&self) -> Option<String> {
        self.last_run_text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn set_last_run_text(&self, text: String) {
        *self
            .last_run_text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(text);
    }
}

/// The staging state of one launch.
#[derive(Default)]
pub(super) struct LaunchStaging {
    run: Option<Arc<StagingRun>>,
    /// `workshopStagingResult` is set: the staged mods exist and a failed launch removes them.
    staged: bool,
    /// `stagingCompleted`.
    completed: bool,
    failure_message: Option<String>,
    /// The folder the staged mods are in (`workshopStagingResult.destinationPath`).
    pub destination_path: Option<String>,
    /// Lower-cased names of the mods staged this launch.
    pub staged_mod_names: Vec<String>,
    /// Lower-cased names of the packs really in the data folder (and its `modding` folder).
    pub real_data_pack_names: Vec<String>,
    /// Folders the optimizer stages as a whole, resolved and lower-cased.
    pub staged_directories: Vec<String>,
    /// The game folder the launch staged for.
    staged_game_path: Option<String>,
    cleanup_after_exit: bool,
    background_staging_active: bool,
    background_launch_active: bool,
    /// What this launch changed about the cleanup the game exit owes (`None`: nothing).
    pub cleanup_change: Option<Option<String>>,
    /// The savings line of this launch's optimizer run.
    run_text: Option<String>,
}

/// What the staging left, for the packs the native patch helper is handed.
#[derive(Clone, Default)]
pub(super) struct StagedView {
    pub destination_path: Option<String>,
    pub staged_mod_names: Vec<String>,
    pub real_data_pack_names: Vec<String>,
    pub staged_directories: Vec<String>,
}

impl LaunchStaging {
    pub(super) fn view(&self) -> StagedView {
        StagedView {
            destination_path: self.destination_path.clone(),
            staged_mod_names: self.staged_mod_names.clone(),
            real_data_pack_names: self.real_data_pack_names.clone(),
            staged_directories: self.staged_directories.clone(),
        }
    }

    pub(super) fn optimizer_run_text(&self) -> Option<String> {
        self.run_text.clone()
    }

    fn working_directory_destination(&self, game_path: &str) -> String {
        self.destination_path.clone().unwrap_or_else(|| {
            Path::new(game_path)
                .join(WORKSHOP_MOD_STAGING_FOLDER)
                .to_string_lossy()
                .into_owned()
        })
    }
}

impl Launch<'_> {
    pub(super) fn staging_destination(&self, game_path: &str) -> String {
        self.staging.working_directory_destination(game_path)
    }

    /// `cleanStagingAfterFailedLaunch`.
    pub(super) async fn clean_staging_after_failed_launch(&mut self) {
        // The helper may still hold the game: its files and the staged mods stay.
        if self.helper_may_run || !self.staging.staged {
            return;
        }
        let Some(game_path) = self.staging.staged_game_path.clone() else {
            return;
        };
        match cleanup_staging_folder(self.backend, &game_path).await {
            Ok(_) => {
                self.state.launch.staging.set_cleanup_game_path(None);
                self.staging.cleanup_change = Some(None);
                self.log(&format!(
                    "Cleaned {WORKSHOP_MOD_STAGING_FOLDER} after the game failed to launch."
                ));
            }
            Err(error) => self.report_cleanup_failure(&error.message),
        }
    }

    /// `reportWorkshopCleanupFailure`.
    fn report_cleanup_failure(&self, detail: &str) {
        let message = self.translate(
            "automaticWorkshopStagingCleanupFailed",
            None,
            &[("error", detail.to_owned())],
        );
        log::error!("{message}");
        self.log(&message);
        self.toast("warning", &message);
    }

    pub(super) fn translate(
        &self,
        key: &str,
        count: Option<u64>,
        vars: &[(&str, String)],
    ) -> String {
        let language = self.state.read(|inner| {
            inner
                .fields
                .get("currentLanguage")
                .and_then(Json::as_str)
                .unwrap_or("en")
                .to_owned()
        });
        super::super::launch_i18n::translate(&language, key, count, vars)
    }

    fn send_progress(&self, event: &Value) {
        self.state.send_to_main("workshopModStagingProgress", event);
    }

    fn report_stage_progress(&self, progress: &Value, status: &str, overrides: &[(&str, Value)]) {
        let Some(run) = &self.staging.run else { return };
        run.set_last(progress.clone());
        self.send_progress(&progress_event(&run.run_id, progress, status, overrides));
    }
}

/// `cleanupWorkshopModStaging`.
async fn cleanup_staging_folder(backend: &Backend, game_path: &str) -> Result<bool, CommandError> {
    let destination = Path::new(game_path).join(WORKSHOP_MOD_STAGING_FOLDER);
    let args = PathArgs { path_units: units(&destination.to_string_lossy()) };
    run_standalone(backend, |ctx| workshop_staging_cleanup_root(ctx, args)).await
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

// ---------------------------------------------------------------------------------------------------------------
// Progress events

fn number(value: &Value, key: &str) -> Option<f64> {
    value.get(key).and_then(Value::as_f64)
}

fn js_number(value: f64) -> Value {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 9.0e15 {
        Value::from(value as i64)
    } else {
        json!(value)
    }
}

/// `Math.round` for the non-negative numbers of a percent.
fn round_half_up(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `workshopStagingStageForPhase`.
fn stage_for_phase(phase: &str) -> &str {
    match phase {
        "planning" => "preparing",
        "pruning" => "cleaning",
        "copying" => "copying",
        "compressing" => "compressing",
        "optimizing" => "optimizing",
        "checkpointing" => "saving",
        "completed" => "complete",
        "canceled" => "cleaning",
        other => other,
    }
}

/// `makeWorkshopStagingProgressEvent`: what the renderer's progress card shows for a staging update.
pub(super) fn progress_event(
    run_id: &str,
    progress: &Value,
    status: &str,
    overrides: &[(&str, Value)],
) -> Value {
    let phase = progress.get("phase").and_then(Value::as_str).unwrap_or("");
    let total = number(progress, "total")
        .filter(|total| total.is_finite())
        .map_or(0.0, |total| total.max(0.0));
    let completed = number(progress, "current")
        .filter(|current| current.is_finite())
        .map_or(0.0, |current| current.clamp(0.0, total));
    let byte_fraction = match (
        number(progress, "bytesCopied"),
        number(progress, "totalBytes"),
    ) {
        (Some(copied), Some(all)) if all > 0.0 => Some((copied / all).clamp(0.0, 1.0)),
        _ => None,
    };
    let file_fraction = match (number(progress, "fileIndex"), number(progress, "fileCount")) {
        (Some(index), Some(count)) if count > 0.0 => Some((index / count).clamp(0.0, 1.0)),
        _ => None,
    };
    let item_fraction = byte_fraction.or(file_fraction).unwrap_or(0.0);
    let planning = phase == "planning";
    let overall = number(progress, "fraction")
        .filter(|fraction| fraction.is_finite())
        .map(|fraction| fraction.clamp(0.0, 1.0));
    let mut event = Map::new();
    event.insert("runId".into(), run_id.into());
    event.insert("status".into(), status.into());
    event.insert("stage".into(), stage_for_phase(phase).into());
    if !planning {
        if let Some(overall) = overall {
            event.insert("percent".into(), js_number(round_half_up(overall * 100.0)));
        } else if total > 0.0 {
            let percent = round_half_up(((completed + item_fraction) / total) * 100.0);
            event.insert("percent".into(), js_number(percent));
        }
        let mods_done = number(progress, "modsDone");
        let mods_total = number(progress, "modsTotal");
        event.insert(
            "completedMods".into(),
            js_number(match (overall, mods_done) {
                (Some(_), Some(done)) => done,
                _ => completed,
            }),
        );
        event.insert(
            "totalMods".into(),
            js_number(match (overall, mods_total) {
                (Some(_), Some(all)) => all,
                _ => total,
            }),
        );
    }
    if progress.get("fromCache").and_then(Value::as_bool) == Some(true) {
        event.insert("fromCache".into(), true.into());
    }
    for (source, target) in [
        ("bytesCopied", "bytesCopied"),
        ("totalBytes", "totalBytes"),
        ("fileIndex", "fileIndex"),
        ("fileCount", "fileCount"),
    ] {
        if let Some(value) = number(progress, source) {
            event.insert(target.into(), js_number(value));
        }
    }
    let text = |key: &str| {
        progress
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
    };
    if let Some(name) = text("modName") {
        event.insert("currentMod".into(), name.into());
    }
    if phase == "compressing" {
        if let Some(message) = text("message") {
            event.insert("currentFile".into(), message.into());
        }
    }
    if let Some(message) = text("message") {
        event.insert("detail".into(), message.into());
    }
    for (key, value) in overrides {
        event.insert((*key).into(), value.clone());
    }
    Value::Object(event)
}

// ---------------------------------------------------------------------------------------------------------------
// The run: begin, cancel, skip, finish

/// The staging mode the request asks for: `copy`, `symlink`, or `disabled`.
pub(super) fn requested_mode(options: &Json) -> &'static str {
    match options.get("workshopModStagingMode").and_then(Json::as_str) {
        Some("copy") => "copy",
        Some("symlink") => "symlink",
        _ => "disabled",
    }
}

/// The run id of a launch that stages: the renderer's when it is usable, else a new one.
pub(super) fn run_id_for(requested: Option<&str>) -> String {
    match requested {
        Some(id) if !id.trim().is_empty() && id.chars().count() <= 128 => id.to_owned(),
        _ => new_id(),
    }
}

/// A random lower-case hex id (the run ids and request ids are opaque).
pub(super) fn new_id() -> String {
    use std::sync::atomic::AtomicU64;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mix = (nanos as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add(counter.wrapping_mul(0xBF58_476D_1CE4_E5B9))
        ^ u64::from(std::process::id());
    format!(
        "{:016x}{:016x}",
        mix,
        (nanos >> 64) as u64 ^ counter ^ mix.rotate_left(17)
    )
}

/// The refusal of a launch that wants to stage while another run is active (`alreadyRunning`).
pub(super) fn send_already_running(state: &super::AppState, run_id: &str) -> Value {
    let event = json!({
        "runId": run_id,
        "status": "failed",
        "stage": "preparing",
        "completedMods": 0,
        "totalMods": 0,
        "detail": ALREADY_STAGING_MESSAGE,
        "error": "alreadyRunning",
    });
    state.send_to_main("workshopModStagingProgress", &event);
    event
}

/// Step 4 of the TypeScript handler: the run record of a launch that stages. `Err` ends the launch (another run is
/// active).
pub(super) fn begin_run(
    launch: &mut Launch<'_>,
    options: &Json,
    run_id: Option<&str>,
    sender: Option<&str>,
    external_run_active: bool,
) -> Result<(), StartGameResult> {
    if requested_mode(options) == "disabled" {
        return Ok(());
    }
    let run_id = run_id_for(run_id);
    // A launch that optimizes takes over a foreground optimizer run: its open command preempts the pass, so the run is
    // only marked here (cancelling it would cancel the scheduler's job, which the launch joins).
    let takes_over = requested_mode(options) == "copy"
        && launch.state.current_game() == "wh3"
        && matches!(options.get("optimizeWorkshopModsOnStart"), Some(Json::Bool(true)));
    if external_run_active || launch.state.launch.staging.refuses_launch(takes_over) {
        send_already_running(launch.state, &run_id);
        return Err(StartGameResult::failed(ALREADY_STAGING_MESSAGE));
    }
    let run = Arc::new(StagingRun::new(run_id, sender.map(str::to_owned)));
    launch.state.launch.staging.set_active(Some(run.clone()));
    launch.staging.run = Some(run.clone());
    launch.send_progress(&json!({
        "runId": run.run_id,
        "status": "running",
        "stage": "preparing",
        "completedMods": 0,
        "totalMods": 0,
        "detail": PREPARING_DETAIL,
    }));
    Ok(())
}

/// The `finally` of the TypeScript handler for staging: releases the optimizer scheduler gates, tells the launch card
/// how a run that did not finish ended, and frees the run record.
pub(super) async fn finish(launch: &mut Launch<'_>, result: &StartGameResult) {
    release_background(launch).await;
    let Some(run) = launch.staging.run.clone() else {
        return;
    };
    if !launch.staging.completed {
        let canceled = run.canceled() || launch.canceled();
        let mut last = run.last();
        if canceled {
            if let Some(object) = last.as_object_mut() {
                object.insert("phase".into(), "canceled".into());
                object.insert("message".into(), STAGING_CANCELED_MESSAGE.into());
            }
            launch.report_stage_progress(
                &last,
                "cancelled",
                &[
                    ("stage", "canceled".into()),
                    ("detail", STAGING_CANCELED_MESSAGE.into()),
                ],
            );
        } else {
            let detail = launch
                .staging
                .failure_message
                .clone()
                .or_else(|| {
                    result
                        .message
                        .clone()
                        .filter(|message| message != super::STOPPED_MESSAGE)
                })
                .unwrap_or_else(|| "Workshop mod staging failed.".to_owned());
            if let Some(object) = last.as_object_mut() {
                object.insert("message".into(), detail.clone().into());
            }
            launch.report_stage_progress(
                &last,
                "failed",
                &[
                    ("stage", "failed".into()),
                    ("detail", detail.clone().into()),
                    ("error", detail.into()),
                ],
            );
        }
    }
    launch.state.launch.staging.clear_if(&run);
}

async fn release_background(launch: &mut Launch<'_>) {
    for (flag, gate) in [
        (std::mem::take(&mut launch.staging.background_launch_active), Gate::Launch),
        (std::mem::take(&mut launch.staging.background_staging_active), Gate::Staging),
    ] {
        if flag {
            background_gate(launch.backend, gate, false).await;
        }
    }
}

/// The optimizer scheduler's flags a launch holds.
#[derive(Clone, Copy)]
enum Gate {
    Launch,
    Staging,
}

async fn background_gate(backend: &Backend, gate: Gate, active: bool) {
    let args = FlagArgs { active };
    let (command, result) = match gate {
        Gate::Launch => (
            "workshop_optimizer_background_launch_active",
            run_standalone(backend, |ctx| workshop_optimizer_background_launch_active(ctx, args)).await,
        ),
        Gate::Staging => (
            "workshop_optimizer_background_staging_active",
            run_standalone(backend, |ctx| workshop_optimizer_background_staging_active(ctx, args)).await,
        ),
    };
    if let Err(error) = result {
        log::warn!(
            "Could not update the optimizer scheduler ({command}): {}",
            error.message
        );
    }
}

/// `{ runId?, senderId?, senderDestroyed? }` of a cancel or skip.
struct Address {
    run_id: Option<String>,
    sender: Option<String>,
    destroyed: bool,
}

impl Address {
    fn parse(request_json: &str) -> Self {
        let value = serde_json::from_str::<Value>(request_json).unwrap_or(Value::Null);
        let text = |key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        Self {
            run_id: text("runId"),
            sender: text("senderId"),
            destroyed: value.get("senderDestroyed").and_then(Value::as_bool) == Some(true),
        }
    }
}

impl AppApi<'_> {
    /// `cancelWorkshopModStaging`: cancels the launch's staging when the request comes from the window that started it
    /// (`{ runId?, senderId?, senderDestroyed? }`). A window that went away cancels without an event.
    pub fn cancel_workshop_staging(&self, request_json: &str) {
        let address = Address::parse(request_json);
        let state = &self.backend.shared.app;
        let Some(run) = state.launch.staging.active() else {
            return;
        };
        if !run.addressed_by(
            address.sender.as_deref(),
            address.run_id.as_deref(),
            address.destroyed,
        ) || run.canceled.load(Ordering::SeqCst)
        {
            return;
        }
        run.canceled.store(true, Ordering::SeqCst);
        run.token.cancel();
        if address.destroyed {
            return;
        }
        let event = progress_event(
            &run.run_id,
            &run.last(),
            "canceling",
            &[
                ("stage", "cleaning".into()),
                ("detail", "Canceling Workshop mod staging…".into()),
            ],
        );
        state.send_to_main("workshopModStagingProgress", &event);
    }

    /// `skipWorkshopModOptimization`: the launch goes on without the optimizer.
    pub fn skip_workshop_optimization(&self, request_json: &str) {
        let address = Address::parse(request_json);
        let Some(run) = self.backend.shared.app.launch.staging.active() else {
            return;
        };
        if !run.addressed_by(address.sender.as_deref(), address.run_id.as_deref(), false)
            || run.canceled()
        {
            return;
        }
        run.skip.store(true, Ordering::SeqCst);
        if let Some(request_id) = run.skip_request_id() {
            self.backend.cancel(&request_id);
        }
    }

    /// The game folder whose staging folder the game's exit removes (`workshopStagingCleanupGamePath`), if one is owed.
    pub fn workshop_staging_cleanup_game_path(&self) -> Option<String> {
        self.backend.shared.app.launch.staging.cleanup_game_path()
    }

    /// Cleanup information owned by Rust; shells can mirror it into their existing UI state.
    pub fn workshop_staging_cleanup_info(&self) -> Value {
        let path = self.workshop_staging_cleanup_game_path();
        json!({ "pending": path.is_some(), "gamePath": path })
    }

    /// True while the launch-owned staging run is still in flight.
    pub fn workshop_staging_is_active(&self) -> bool {
        self.backend.shared.app.launch.staging.active().is_some()
    }

    /// The shell-independent running flag used by cache guards and scheduler decisions.
    pub fn game_is_running(&self) -> bool {
        self.state().is_game_running()
    }

    pub fn clear_workshop_staging_cleanup(&self) {
        self.backend.shared.app.launch.staging.set_cleanup_game_path(None);
    }

    /// `getWorkshopModStagingInfo`: the size of the current game's staging folder. The walk runs on the CPU pool.
    pub async fn workshop_staging_folder_info(&self) -> Value {
        let Some(game_path) = self.current_game_folder_path().filter(|path| !path.is_empty()) else {
            return json!({ "success": true, "size": 0, "hasContents": false });
        };
        let destination = Path::new(&game_path).join(WORKSHOP_MOD_STAGING_FOLDER);
        let args = PathArgs { path_units: units(&destination.to_string_lossy()) };
        match run_standalone(self.backend, |ctx| workshop_staging_folder_info(ctx, args)).await {
            Ok(info) => json!({ "success": true, "size": info.size, "hasContents": info.has_contents }),
            Err(error) => {
                let message = self.translated("automaticWorkshopStagingFolderSizeFailed", &[("error", error.message)]);
                log::error!("{message}");
                json!({ "success": false, "size": 0, "hasContents": false, "error": message })
            }
        }
    }

    /// `clearWorkshopModStaging`: removes the current game's staging folder. Refused while the game runs or a launch is
    /// staging. The cleanup owed to the game's exit stays as it is, whatever happens here.
    pub async fn clear_workshop_staging_folder(&self) -> Value {
        let failed = |code: &str, message: String| {
            self.state().report_config_problem(std::slice::from_ref(&message));
            json!({ "success": false, "code": code, "error": message })
        };
        let clear_failed = |detail: String| {
            failed("CLEANUP_FAILED", self.translated("automaticWorkshopStagingClearFailed", &[("error", detail)]))
        };
        let game_running =
            || failed("GAME_RUNNING", self.translated("automaticWorkshopStagingGameRunning", &[]));
        let Some(game_path) = self.current_game_folder_path().filter(|path| !path.is_empty()) else {
            return clear_failed("No game folder is configured.".to_owned());
        };
        let _cleanup = self.backend.shared.app.launch.staging.cleanup_lock.lock().await;
        if self.backend.shared.app.launch.staging.launch_is_staging() {
            return clear_failed(ALREADY_STAGING_MESSAGE.to_owned());
        }
        if self.game_runs_now().await {
            return game_running();
        }
        match cleanup_staging_folder(self.backend, &game_path).await {
            Ok(removed) => json!({ "success": true, "removed": removed }),
            Err(error) => {
                log::error!("Could not clear the Workshop staging folder: {}", error.message);
                if self.game_runs_now().await {
                    game_running()
                } else {
                    clear_failed(error.message)
                }
            }
        }
    }

    /// The state flag, or the process list. A process list that cannot be read counts as not running.
    async fn game_runs_now(&self) -> bool {
        if self.state().is_game_running() {
            return true;
        }
        self.game_process_running().await.unwrap_or_else(|error| {
            log::warn!("Could not check whether the game is running before Workshop staging cleanup: {}", error.message);
            false
        })
    }

    async fn game_process_running(&self) -> Result<bool, CommandError> {
        #[cfg(test)]
        if let Some(running) = *self
            .backend
            .shared
            .app
            .launch
            .staging
            .game_process_probe
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
        {
            return Ok(running);
        }
        let Some(process_name) = super::games::process_name(&self.state().current_game()) else {
            return Ok(false);
        };
        let name = process_name.to_owned();
        let platform = if cfg!(windows) { "win32" } else if cfg!(target_os = "macos") { "darwin" } else { "linux" };
        Ok(!self.backend.spawn_cpu(move || crate::launch_io::find_game_processes(&name, platform)).await??.is_empty())
    }

    /// `i18n.t` in the language of the app.
    pub(in crate::app) fn translated(&self, key: &str, vars: &[(&str, String)]) -> String {
        let language = self.state().read(|inner| {
            inner.fields.get("currentLanguage").and_then(Json::as_str).unwrap_or("en").to_owned()
        });
        super::super::launch_i18n::translate(&language, key, None, vars)
    }

    pub fn clear_last_optimizer_run_text(&self) {
        *self
            .backend
            .shared
            .app
            .launch
            .staging
            .last_run_text
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    /// `runWorkshopOptimizerBackgroundNow`: the background pass at normal priority, shown on the launch progress card,
    /// which can cancel it. Returns the pass result, `notStarted` while another staging run is active.
    pub async fn optimize_workshop_now(&self, sender: &str) -> String {
        use crate::events::BackendEvent;
        use crate::workshop_optimizer::background::scheduler::{BackgroundStatus, ContextArgs, RunArgs};
        let state = &self.backend.shared.app;
        let run = {
            let mut slot = state.launch.staging.run.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if slot.is_some() {
                return "notStarted".to_owned();
            }
            let mut run = StagingRun::new(new_id(), Some(sender.to_owned()));
            run.optimizer = true;
            let run = Arc::new(run);
            *slot = Some(run.clone());
            run
        };
        state.send_to_main(
            "workshopModStagingProgress",
            &json!({ "runId": run.run_id, "status": "running", "stage": "preparing", "completedMods": 0, "totalMods": 0, "detail": "Preparing…" }),
        );
        // The folders, the game and the optimizer's host as they are now, with the options last sent.
        if let Some(open_args) = self.backend.shared.workshop_optimizer_background.context() {
            let args = ContextArgs { open_args, data_pack_names: Vec::new() };
            if let Err(error) = self.workshop_optimizer_background_context(args).await {
                log::warn!("Could not refresh the optimizer context: {}", error.message);
            }
        }
        let tap: EventTap = {
            let run = run.clone();
            let backend = self.backend.clone();
            Arc::new(move |name, payload| {
                if name != BackgroundStatus::NAME || run.canceled() {
                    return;
                }
                let status: Value = serde_json::from_str(payload).unwrap_or_default();
                if status["state"] != "running" {
                    return;
                }
                let total = number(&status, "total").unwrap_or(0.0);
                let done = number(&status, "done").unwrap_or(0.0);
                let fraction = number(&status, "fraction").unwrap_or(0.0);
                let percent = if total > 0.0 { round_half_up((done + fraction) / total * 100.0) } else { 0.0 };
                let mut event = json!({
                    "runId": run.run_id, "status": "running", "stage": "optimizing",
                    "percent": js_number(percent), "completedMods": status["done"], "totalMods": status["total"],
                });
                if status["currentMod"].is_string() {
                    event["currentMod"] = status["currentMod"].clone();
                }
                backend.shared.app.send_to_main("workshopModStagingProgress", &event);
            })
        };
        let ctx = self.backend.tapped_context(run.token.clone(), &format!("optimize-now-{}", run.run_id), tap);
        let outcome = crate::workshop_optimizer::background::scheduler::workshop_optimizer_background_run_now(
            ctx,
            RunArgs { foreground: true },
        )
        .await
        .map_or_else(|_| "unavailable".to_owned(), |result| result.result);
        state.launch.staging.clear_if(&run);
        let canceled = run.canceled.load(Ordering::SeqCst) || run.token.is_cancelled();
        let preempted = run.preempted.load(Ordering::SeqCst);
        if canceled && !preempted {
            let _ = self.workshop_optimizer_background_cancel().await;
        }
        state.send_to_main(
            "workshopModStagingProgress",
            &json!({
                "runId": run.run_id,
                "status": if canceled { "cancelled" } else { "complete" },
                "stage": if canceled { "cleaning" } else { "complete" },
                "percent": 100,
            }),
        );
        if !preempted && outcome == "nothingToDo" {
            let message = self.translated("optimizeNowUpToDate", &[]);
            state.send_to_main(
                "addToast",
                &json!({ "type": "info", "messages": [message], "startTime": super::super::log::now_ms() }),
            );
        }
        outcome
    }

    /// Rehydrates cleanup state at config load and cleans stale staging if the game is stopped.
    pub async fn check_workshop_staging_cleanup_on_startup(
        &self,
        enabled: bool,
        game_path: Option<&str>,
    ) -> Result<(), CommandError> {
        // A launch that stages owns the folder and the pending cleanup.
        if self.backend.shared.app.launch.staging.launch_is_staging() {
            return Ok(());
        }
        if !enabled || game_path.is_none_or(str::is_empty) {
            self.clear_workshop_staging_cleanup();
            return Ok(());
        }
        let game_path = game_path.unwrap().to_owned();
        self.backend.shared.app.launch.staging.set_cleanup_game_path(Some(game_path.clone()));
        if self.game_process_running().await? {
            self.log_write_now("info", "Workshop staging cleanup is waiting for the running game to exit.");
        } else {
            self.cleanup_workshop_staging_after_game_exit().await?;
        }
        Ok(())
    }

    /// Cleanup after process detection checks both the state flag and the real process list to avoid deleting live staging.
    pub async fn cleanup_workshop_staging_after_game_exit(&self) -> Result<(), CommandError> {
        let _cleanup = self.backend.shared.app.launch.staging.cleanup_lock.lock().await;
        if self.state().is_game_running() || self.backend.shared.app.launch.staging.launch_is_staging() {
            return Ok(());
        }
        let Some(game_path) = self.workshop_staging_cleanup_game_path() else {
            return Ok(());
        };
        if self.game_process_running().await? {
            return Ok(());
        }
        cleanup_staging_folder(self.backend, &game_path).await?;
        self.clear_workshop_staging_cleanup();
        self.log_write_now("info", &format!("Cleaned {WORKSHOP_MOD_STAGING_FOLDER} after game exit."));
        Ok(())
    }

    /// `lastOptimizerRunText`: the savings line of the latest launch that optimized mods.
    pub fn last_optimizer_run_text(&self) -> Option<String> {
        self.backend.shared.app.launch.staging.last_run_text()
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Staging

const DEFAULT_OPTION_FLAGS: [(&str, bool); 15] = [
    ("mergeCompatibleMeshes", true),
    ("shareAtlasesAcrossVmds", true),
    ("optimizeGeometry", true),
    ("atlasAllVmds", false),
    ("scoreAllGameUnits", false),
    ("lodAwareAtlasPlanning", true),
    ("crossRigidOnly", false),
    ("crossRigidMerges", true),
    ("buildAtlases", false),
    ("downscaleTextures", true),
    ("sharedTextureRepack", true),
    ("compactTextures", true),
    ("dropUnreadAlpha", true),
    ("remakeEditorLods", true),
    ("pruneDeadFiles", true),
];

/// `normalizeWorkshopOptimizerOptions`: unknown keys and invalid values fall back to the defaults.
fn normalize_optimizer_options(value: Option<&Json>) -> Value {
    let get = |key: &str| value.and_then(|options| options.get(key));
    let mut result = Map::new();
    let mut flag = |key: &str, default: bool| {
        let chosen = match get(key) {
            Some(Json::Bool(candidate)) => *candidate,
            _ => default,
        };
        result.insert(key.into(), chosen.into());
    };
    for (key, default) in DEFAULT_OPTION_FLAGS {
        flag(key, default);
    }
    flag("switchOpaqueAlphaShaders", true);
    flag("reportDiagnostics", false);
    let scope = |key: &str, allowed: [&str; 2], default: &str| {
        get(key)
            .and_then(Json::as_str)
            .filter(|candidate| allowed.contains(candidate))
            .unwrap_or(default)
            .to_owned()
    };
    result.insert(
        "armyScope".into(),
        scope("armyScope", ["subculture", "culture"], "subculture").into(),
    );
    result.insert(
        "siblingScope".into(),
        scope("siblingScope", ["model", "pack"], "model").into(),
    );
    Value::Object(result)
}

fn as_serde(value: &Json) -> Value {
    serde_json::from_str(&value.to_json_string()).unwrap_or(Value::Null)
}

fn text_of(value: &Json, key: &str) -> String {
    value.get(key).map(Json::to_js_string).unwrap_or_default()
}

fn string_pairs(value: Option<&Json>) -> Value {
    value.map_or(Value::Null, as_serde)
}

/// `getModSourceKind`.
fn source_kind(value: &Json) -> String {
    match value.get("sourceKind") {
        Some(kind) if kind.is_truthy() => kind.to_js_string(),
        _ => if value.get("isInData").is_some_and(Json::is_truthy) {
            "data"
        } else {
            "workshop"
        }
        .to_owned(),
    }
}

/// A `SelectionMod` of the optimizer commands.
fn selection_mod(value: &Json) -> Value {
    json!({
        "name": text_of(value, "name"),
        "path": text_of(value, "path"),
        "modDirectory": text_of(value, "modDirectory"),
        "sourceKind": source_kind(value),
        "isInModding": value.get("isInModding").is_some_and(Json::is_truthy),
        "isInData": value.get("isInData").is_some_and(Json::is_truthy),
        "humanName": value.get("humanName").filter(|name| name.is_truthy()).map_or(Value::Null, as_serde),
        "workshopId": value.get("workshopId").filter(|id| id.is_truthy()).map_or(Value::Null, as_serde),
        "reqModIdToName": string_pairs(value.get("reqModIdToName").filter(|v| !matches!(v, Json::Null))),
        "dependencyPacks": string_pairs(value.get("dependencyPacks").filter(|v| !matches!(v, Json::Null))),
    })
}

/// `getRealDataPackNames`: the packs the data folder really holds, lower-cased.
fn real_data_pack_names(state: &super::AppState, data_folder: &str) -> Vec<String> {
    let mut names: Vec<String> = state.read(|inner| {
        inner
            .fields
            .get("allMods")
            .and_then(Json::as_arr)
            .map(|mods| {
                mods.iter()
                    .filter(|item| item.get("isInData").is_some_and(Json::is_truthy))
                    .map(|item| text_of(item, "name").to_lowercase())
                    .collect()
            })
            .unwrap_or_default()
    });
    let mut seen: HashSet<String> = names.iter().cloned().collect();
    for folder in [
        Path::new(data_folder).to_path_buf(),
        Path::new(data_folder).join("modding"),
    ] {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if (kind.is_file() || kind.is_symlink())
                && name.ends_with(".pack")
                && seen.insert(name.clone())
            {
                names.push(name);
            }
        }
    }
    names
}

/// The vanilla pack names (relative to the data folder) that exist, in manifest order (`getVanillaPackPathsFor`).
fn existing_vanilla_pack_names(state: &super::AppState, data_folder: &str) -> Vec<String> {
    state.read(|inner| {
        inner
            .fields
            .get("allVanillaPackNames")
            .and_then(Json::as_arr)
            .map(|names| {
                names
                    .iter()
                    .map(Json::to_js_string)
                    .filter(|name| Path::new(data_folder).join(name).exists())
                    .collect()
            })
            .unwrap_or_default()
    })
}

fn comparable_directory(directory: &str) -> String {
    crate::file_identity::node_resolve(directory).to_lowercase()
}

fn comparable_record_path(path: &str) -> String {
    path.replace('/', "\\").to_lowercase()
}

/// How staging ended when it did not produce a result.
struct StagingFailure {
    /// `INSUFFICIENT_SPACE`, `SYMLINK_UNAVAILABLE`, `CANCELED`, ...
    code: String,
    message: String,
    required_bytes: Option<f64>,
    available_bytes: Option<f64>,
    destination_path: Option<String>,
}

impl StagingFailure {
    fn plain(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            required_bytes: None,
            available_bytes: None,
            destination_path: None,
        }
    }

    fn canceled() -> Self {
        Self::plain("CANCELED", "Workshop mod staging was canceled.")
    }
}

/// `formatWorkshopStagingBytes` (the English number format).
fn format_bytes(bytes: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes.max(0.0);
    let mut index = 0;
    while value >= 1024.0 && index < units.len() - 1 {
        value /= 1024.0;
        index += 1;
    }
    let rounded = (value * 10.0 + 0.5).floor() / 10.0;
    let whole = rounded.trunc() as u64;
    let mut grouped = String::new();
    for (position, digit) in whole.to_string().chars().enumerate() {
        if position > 0 && (whole.to_string().len() - position).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let tenths = ((rounded - rounded.trunc()) * 10.0).round() as u64;
    if tenths > 0 {
        format!("{grouped}.{tenths} {}", units[index])
    } else {
        format!("{grouped} {}", units[index])
    }
}

/// `formatSavedBytes`.
fn format_saved_bytes(bytes: f64) -> String {
    let megabytes = bytes / (1024.0 * 1024.0);
    if megabytes >= 1024.0 {
        format!("{:.1} GB", megabytes / 1024.0)
    } else {
        format!("{} MB", round_half_up(megabytes))
    }
}

/// Runs a command in-process with a plain context.
async fn run_standalone<T, F>(backend: &Backend, command: impl FnOnce(CommandContext) -> F) -> Result<T, CommandError>
where
    F: Future<Output = Result<T, CommandError>> + Send + 'static,
{
    backend.run_in(&backend.standalone_context(), command).await
}

/// A reply the launch reads field by field, as the value its JSON text holds.
fn reply_value(reply: &impl Serialize) -> Result<Value, CommandError> {
    serde_json::to_value(reply).map_err(|error| CommandError::internal(error.to_string()))
}

/// What the optimizer part of the launch holds while staging runs.
struct Optimizer {
    handle_id: String,
    opened: bool,
    warnings: Vec<String>,
    /// The per-mod records the session handed back on close, by comparable path.
    records: Vec<(String, Value)>,
}

/// The staging block of `startGame` (step 8): everything between "the mods are sorted" and "the mods are staged".
/// `Err` is the finished launch (canceled or failed, already reported).
pub(super) async fn stage_mods(
    launch: &mut Launch<'_>,
    captured: &Captured,
    options: &Json,
    sorted: &[Json],
) -> Result<(), StartGameResult> {
    // The run is recorded, so no cleanup starts any more; one that is under way finishes first.
    if launch.staging.run.is_some() {
        drop(launch.state.launch.staging.cleanup_lock.lock().await);
    }
    let mode = requested_mode(options);
    let game = captured.game.as_str();
    let optimize = game == "wh3"
        && mode == "copy"
        && options
            .get("optimizeWorkshopModsOnStart")
            .is_some_and(|value| matches!(value, Json::Bool(true)));
    let compress = game == "wh3"
        && mode == "copy"
        && (options
            .get("compressWorkshopModsOnStart")
            .is_some_and(|value| matches!(value, Json::Bool(true)))
            || optimize);
    let backend = launch.backend;
    let state = launch.state.clone();
    if optimize {
        remove_legacy_cache_once(launch).await;
    }
    // The optimizer needs WH3AssetHost; without it the launch says so and goes on with plain copies.
    let host = if optimize {
        let exe_dir = state.facts().map(|facts| facts.exe_dir).unwrap_or_default();
        let is_packaged = state.facts().is_some_and(|facts| facts.is_packaged);
        // WH3AssetHost is a Windows program: elsewhere only a path given by the shell is looked at.
        let explicit = launch.env.asset_host.as_deref();
        let found = (cfg!(windows) || explicit.is_some())
            .then(|| super::super::launch_resources::asset_host(explicit, &exe_dir, is_packaged))
            .flatten();
        if found.is_none() {
            let mut message =
                launch.translate("automaticWorkshopStagingOptimizeUnavailable", None, &[]);
            if !cfg!(windows) {
                message = format!("{message} {}", launch.translate("windowsOnlyFeature", None, &[]));
            }
            launch.toast("warning", &message);
        }
        found
    } else {
        None
    };
    let want_optimizer = host.is_some();
    if mode == "disabled" {
        return Ok(());
    }

    if launch
        .staging
        .run
        .as_ref()
        .is_some_and(|run| run.canceled())
    {
        return Err(fail_staging(launch, StagingFailure::canceled()).await);
    }
    background_gate(backend, Gate::Staging, true).await;
    launch.staging.background_staging_active = true;
    if want_optimizer {
        background_gate(backend, Gate::Launch, true).await;
        launch.staging.background_launch_active = true;
    }
    let real_data = real_data_pack_names(&state, &captured.data_folder);
    launch.staging.staged_game_path = Some(captured.game_path.clone());
    launch.staging.real_data_pack_names = real_data.clone();

    // Custom folders the optimizer stages as a whole.
    let mut staged_custom_paths: HashSet<String> = HashSet::new();
    let mut staged_directories: Vec<String> = Vec::new();
    let mut custom_selection: Option<Value> = None;
    if want_optimizer {
        let args = json!({
            "mods": sorted.iter().map(selection_mod).collect::<Vec<_>>(),
            "dataPackNames": real_data,
        });
        let selected = match args_from_json(&args.to_string()) {
            Ok(args) => run_standalone(backend, |ctx| workshop_optimizer_select_custom_folders(ctx, args)).await,
            Err(error) => Err(error),
        };
        match selected.and_then(|selection| reply_value(&selection)) {
            Ok(selection) => {
                for item in selection["mods"].as_array().into_iter().flatten() {
                    if let Some(path) = item["path"].as_str() {
                        staged_custom_paths.insert(path.to_owned());
                    }
                }
                staged_directories = selection["stagedDirectories"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|directory| directory.as_str().map(str::to_owned))
                    .collect();
                for pair in selection["folderReasons"].as_array().into_iter().flatten() {
                    if let (Some(directory), Some(reason)) = (pair[0].as_str(), pair[1].as_str()) {
                        log::info!(
                            "Optimizer: custom folder {directory} is staged this launch ({reason}); its line is dropped."
                        );
                    }
                }
                custom_selection = Some(selection);
            }
            Err(error) => {
                return Err(fail_other(launch, &error.message).await);
            }
        }
    }
    launch.staging.staged_directories = staged_directories.clone();

    // The optimizer session, then the staging command.
    let mut optimizer = if want_optimizer {
        open_optimizer(launch, captured, options, sorted, host.as_deref()).await
    } else {
        None
    };
    let to_stage: Vec<Value> = sorted
        .iter()
        .filter(|item| {
            LaunchMod::from_json(item).is_workshop || staged_custom_paths.contains(&text_of(item, "path"))
        })
        .map(|item| json!({ "name": text_of(item, "name"), "path": text_of(item, "path"), "isEnabled": true }))
        .collect();
    let exe_dir = state.facts().map(|facts| facts.exe_dir).unwrap_or_default();
    let is_packaged = launch.state.facts().is_some_and(|facts| facts.is_packaged);
    let csv = super::super::launch_resources::compression_csv(
        launch.env.compression_csv.as_deref(),
        &exe_dir,
        is_packaged,
    );
    let (can_symlink, rigid_default) = state.read(|inner| {
        (
            inner
                .fields
                .get("canCreateSymbolicLinks")
                .is_some_and(Json::is_truthy),
            inner
                .fields
                .get("isRigidModelV2CompressionEnabled")
                .is_some_and(Json::is_truthy),
        )
    });
    let include_rigid = match options.get("isRigidModelV2CompressionEnabled") {
        Some(Json::Null) | None => rigid_default,
        Some(value) => value.is_truthy(),
    };
    let handle = optimizer
        .as_ref()
        .filter(|opt| opt.opened)
        .map(|opt| opt.handle_id.clone());
    let skip_request_id = handle.as_ref().map(|_| new_id());
    let run = launch.staging.run.clone();
    let cleanup_after_exit = options
        .get("cleanUpWorkshopModStagingAfterGameExit")
        .is_some_and(Json::is_truthy);
    let args = json!({
        "gameFolder": captured.game_path,
        "dataFolder": captured.data_folder,
        "mode": mode,
        "mods": to_stage,
        "realDataPackNames": launch.staging.real_data_pack_names,
        "compressMods": compress,
        "includeRigidModelV2": include_rigid,
        "canCreateSymbolicLinks": can_symlink,
        "recreateDestination": cleanup_after_exit,
        "optimizerHandle": handle,
        "csvPath": csv.map(|path| path.to_string_lossy().into_owned()),
        "skipOptimization": run.as_ref().is_some_and(|run| run.skip_requested()),
        "skipRequestId": skip_request_id,
    });
    let outcome = run_stage_command(launch, run.as_ref(), &args, skip_request_id.as_deref()).await;

    // `finally`: the session closes whatever happened.
    if let Some(optimizer) = optimizer.as_mut() {
        close_optimizer(backend, optimizer).await;
    }
    let reply = match outcome {
        Ok(reply) => reply,
        Err(failure) => return Err(fail_staging(launch, failure).await),
    };

    // The staged mods exist from here on: a later failure removes them.
    launch.staging.staged = true;
    let destination = reply["destinationPath"].as_str().map_or_else(
        || launch.staging_destination(&captured.game_path),
        str::to_owned,
    );
    launch.staging.destination_path = Some(destination.clone());
    launch.staging.cleanup_after_exit = cleanup_after_exit;
    let mut warnings: Vec<String> = reply["compressionWarnings"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|warning| warning.as_str().map(str::to_owned))
        .collect();
    if let Some(optimizer) = &optimizer {
        warnings.extend(optimizer.warnings.iter().cloned());
    }
    let outcomes: Vec<Value> = reply["optimizerResults"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for outcome in &outcomes {
        if outcome["status"] != "failed" {
            continue;
        }
        let message = launch.translate(
            "automaticWorkshopStagingOptimizeFailed",
            None,
            &[
                (
                    "mod",
                    outcome["name"].as_str().unwrap_or_default().to_owned(),
                ),
                (
                    "error",
                    outcome["message"].as_str().unwrap_or_default().to_owned(),
                ),
            ],
        );
        launch.log(&message);
        launch.toast("warning", &message);
    }
    let cache_args = WorkshopOptimizerCacheArgs {
        game_folder_units: units(&captured.game_path),
        cache_root_units: None,
    };
    let unpin_args = cache_args.clone();
    if let Err(error) = run_standalone(backend, |ctx| workshop_optimizer_cache_unpin_all(ctx, unpin_args)).await
    {
        log::warn!("Optimizer cache unpin failed: {}", error.message);
    }
    if want_optimizer {
        if let Err(error) = run_standalone(backend, |ctx| workshop_optimizer_cache_evict(ctx, cache_args)).await
        {
            log::warn!("Optimizer cache eviction failed: {}", error.message);
        }
        let skipped = launch
            .staging
            .run
            .as_ref()
            .is_some_and(|run| run.skip_requested());
        launch_report(
            launch,
            captured,
            sorted,
            optimizer.as_ref(),
            custom_selection.as_ref(),
            &outcomes,
            skipped,
        )
        .await;
        report_summary(launch, &outcomes);
    } else if options
        .get("optimizeWorkshopModsOnStart")
        .is_some_and(|value| matches!(value, Json::Bool(true)))
    {
        let reason = if game != "wh3" {
            "only available for Warhammer III".to_owned()
        } else if mode != "copy" {
            format!(
                "{} mode, copy mode is required",
                if mode == "symlink" {
                    "symlink"
                } else {
                    "staging off"
                }
            )
        } else {
            "the optimizer is unavailable".to_owned()
        };
        log::info!("Optimizer: not run ({reason}).");
    }

    // Staging is done.
    launch.staging.completed = true;
    let entries = reply["entries"].as_array().map_or(0, Vec::len);
    launch.report_stage_progress(
        &json!({ "phase": "completed", "current": entries, "total": entries, "message": "Workshop mods ready" }),
        "complete",
        &[
            ("stage", "complete".into()),
            ("percent", 100.into()),
            ("detail", "Workshop mods ready".into()),
        ],
    );
    if optimizer.as_ref().is_some_and(|opt| opt.opened) {
        let args = StagingCompletedArgs { success: true };
        let _ = run_standalone(backend, |ctx| workshop_optimizer_background_staging_completed(ctx, args)).await;
    }
    launch.staging.staged_mod_names = reply["stagedModNames"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|name| name.as_str().map(str::to_lowercase))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    launch.staging.staged_directories = staged_directories
        .iter()
        .map(|directory| comparable_directory(directory))
        .collect();
    let changed = reply["changedEntries"].as_array().map_or(0, Vec::len);
    launch.log(&format!(
        "Prepared {} Workshop mod(s) in {destination}; {changed} changed entr{}.",
        launch.staging.staged_mod_names.len(),
        if changed == 1 { "y" } else { "ies" },
    ));
    for warning in &warnings {
        let localized = launch.translate(
            "automaticWorkshopStagingWarning",
            None,
            &[("warning", warning.clone())],
        );
        log::warn!("{localized}");
        launch.log(&localized);
        launch.toast("warning", &localized);
    }
    release_background(launch).await;
    if let Some(run) = launch.staging.run.clone() {
        launch.state.launch.staging.clear_if(&run);
    }
    Ok(())
}

/// A staging failure of the catch block: canceled launches end silently, the others toast and clean up.
async fn fail_staging(launch: &mut Launch<'_>, failure: StagingFailure) -> StartGameResult {
    let canceled = failure.code == "CANCELED"
        || launch
            .staging
            .run
            .as_ref()
            .is_some_and(|run| run.canceled());
    if canceled {
        if let Some(run) = &launch.staging.run {
            run.canceled.store(true, Ordering::SeqCst);
        }
        launch.staging.failure_message = Some(STAGING_CANCELED_MESSAGE.to_owned());
        return StartGameResult::failed(STAGING_CANCELED_MESSAGE);
    }
    launch.clean_staging_after_failed_launch().await;
    let message = match failure.code.as_str() {
        "INSUFFICIENT_SPACE" => launch.translate(
            "automaticWorkshopStagingInsufficientSpace",
            None,
            &[
                (
                    "required",
                    format_bytes(failure.required_bytes.unwrap_or(0.0)),
                ),
                (
                    "available",
                    format_bytes(failure.available_bytes.unwrap_or(0.0)),
                ),
                (
                    "destination",
                    failure
                        .destination_path
                        .filter(|path| !path.is_empty())
                        .unwrap_or_else(|| WORKSHOP_MOD_STAGING_FOLDER.to_owned()),
                ),
            ],
        ),
        "SYMLINK_UNAVAILABLE" => {
            launch.translate("automaticWorkshopStagingSymlinkUnavailable", None, &[])
        }
        _ => launch.translate(
            "automaticWorkshopStagingFailed",
            None,
            &[("error", failure.message.clone())],
        ),
    };
    launch.staging.failure_message = Some(message.clone());
    launch.report_error(&message);
    StartGameResult::failed(message)
}

/// A failure that is not a staging error: logged, no toast (`console.log(e)`).
async fn fail_other(launch: &mut Launch<'_>, message: &str) -> StartGameResult {
    launch.clean_staging_after_failed_launch().await;
    log::info!("{message}");
    launch.staging.failure_message = Some(message.to_owned());
    StartGameResult::failed(message)
}

async fn remove_legacy_cache_once(launch: &Launch<'_>) {
    if launch
        .state
        .launch
        .staging
        .legacy_cache_checked
        .swap(true, Ordering::SeqCst)
    {
        return;
    }
    let Some(facts) = launch.state.facts() else {
        return;
    };
    let args = WorkshopOptimizerLegacyArgs { user_data_units: units(&facts.user_data_dir) };
    match run_standalone(launch.backend, |ctx| workshop_optimizer_cache_remove_legacy(ctx, args)).await {
        Ok(true) => {
            log::info!("Optimizer: removed the old optimized mods cache from the app data folder (it is not migrated).");
        }
        Ok(_) => {}
        Err(error) => log::warn!(
            "Optimizer: could not remove the old optimized mods cache: {}",
            error.message
        ),
    }
}

async fn open_optimizer(
    launch: &Launch<'_>,
    captured: &Captured,
    options: &Json,
    sorted: &[Json],
    host: Option<&Path>,
) -> Option<Optimizer> {
    let host = host?;
    let state = &launch.state;
    let facts = state.facts()?;
    let schema = Path::new(&facts.schema_dir).join("schema_wh3.json.zst");
    let (rigid_default, generation) = (
        state.read(|inner| {
            inner
                .fields
                .get("isRigidModelV2CompressionEnabled")
                .is_some_and(Json::is_truthy)
        }),
        state.feature.cache_generation(),
    );
    let compress_rigid = match options.get("isRigidModelV2CompressionEnabled") {
        Some(value) if !matches!(value, Json::Null) => value.is_truthy(),
        _ => rigid_default,
    };
    let handle_id = new_id();
    let load_order: Vec<Value> = sorted
        .iter()
        .map(|item| {
            json!({
                "name": text_of(item, "name"),
                "pathUnits": units(&text_of(item, "path")),
                "workshopId": item.get("workshopId").filter(|id| id.is_truthy()).map_or(Value::Null, as_serde),
                "reqModIdToName": string_pairs(item.get("reqModIdToName").filter(|v| !matches!(v, Json::Null))),
                "dependencyPacks": string_pairs(item.get("dependencyPacks").filter(|v| !matches!(v, Json::Null))),
            })
        })
        .collect();
    let args = json!({
        "handleId": handle_id,
        "gameFolderUnits": units(&captured.game_path),
        "cacheRootUnits": null,
        "dataFolderUnits": units(&captured.data_folder),
        "hostExeUnits": units(&host.to_string_lossy()),
        "schemaPathUnits": schema.is_file().then(|| units(&schema.to_string_lossy())),
        "userDataUnits": units(&facts.user_data_dir),
        "game": captured.game,
        "vanillaPackNames": existing_vanilla_pack_names(state, &captured.data_folder),
        "wvfcGeneration": generation,
        "options": normalize_optimizer_options(options.get("workshopOptimizerOptions")),
        "compressRigidModels": compress_rigid,
        "lowPriority": false,
        "parentPid": std::process::id(),
        "loadOrder": load_order,
    });
    let mut optimizer = Optimizer {
        handle_id,
        opened: false,
        warnings: Vec::new(),
        records: Vec::new(),
    };
    let opened = match args_from_json(&args.to_string()) {
        Ok(args) => run_standalone(launch.backend, |ctx| workshop_optimizer_open(ctx, args)).await,
        Err(error) => Err(error),
    };
    match opened {
        Ok(reply) => optimizer.opened = reply.ok,
        Err(error) => log::warn!("Optimizer: could not open the session: {}", error.message),
    }
    if !optimizer.opened {
        optimizer
            .warnings
            .push(OPTIMIZER_MISSING_WARNING.to_owned());
    }
    Some(optimizer)
}

async fn close_optimizer(backend: &Backend, optimizer: &mut Optimizer) {
    if !optimizer.opened {
        return;
    }
    let args = WorkshopOptimizerHandleArgs { handle_id: optimizer.handle_id.clone() };
    let closed = run_standalone(backend, |ctx| workshop_optimizer_close(ctx, args)).await;
    match closed.and_then(|reply| reply_value(&reply)) {
        Ok(reply) => {
            for record in reply["records"].as_array().into_iter().flatten() {
                if let Some(path) = record["path"].as_str().filter(|path| !path.is_empty()) {
                    optimizer
                        .records
                        .push((comparable_record_path(path), record.clone()));
                }
            }
            for warning in reply["warnings"].as_array().into_iter().flatten() {
                if let Some(warning) = warning.as_str() {
                    if !optimizer.warnings.iter().any(|known| known == warning) {
                        optimizer.warnings.push(warning.to_owned());
                    }
                }
            }
        }
        Err(error) if error.code == "HANDLE_GONE" => {}
        Err(error) => log::warn!(
            "Could not close the workshop optimizer session: {}",
            error.message
        ),
    }
}

/// Runs `workshop_staging_stage` under the run's cancel token, forwarding its progress to the launch card.
async fn run_stage_command(
    launch: &Launch<'_>,
    run: Option<&Arc<StagingRun>>,
    args: &Value,
    skip_request_id: Option<&str>,
) -> Result<Value, StagingFailure> {
    let backend = launch.backend;
    let request_id = format!("workshop-launch-stage-{}", new_id());
    let token = run.map_or_else(CancelToken::new, |run| run.token.clone());
    let progress_sink: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let tap: EventTap = {
        let state = launch.state.clone();
        let run = run.cloned();
        let request_id = request_id.clone();
        let sink = progress_sink.clone();
        Arc::new(move |name: &str, payload: &str| {
            if name != "workshop_staging_progress" {
                return;
            }
            let Ok(progress) = serde_json::from_str::<Value>(payload) else {
                return;
            };
            if progress.get("requestId").and_then(Value::as_str) != Some(request_id.as_str()) {
                return;
            }
            let Some(run) = &run else { return };
            // The command's own "canceled" cleanup progress is not shown: the launch ends with the cancel events.
            if run.canceled() {
                return;
            }
            run.set_last(progress.clone());
            let event = progress_event(&run.run_id, &progress, "running", &[]);
            state.send_to_main("workshopModStagingProgress", &event);
            sink.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(event);
        })
    };
    if let (Some(run), Some(id)) = (run, skip_request_id) {
        *run.skip_request_id
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(id.to_owned());
    }
    let ctx = backend.tapped_context(token.clone(), &request_id, tap);
    // The launch's own cancel (a quit) cancels the staging; a skip that came before the optimizer registered is
    // repeated until the command has finished.
    let finished = CancelToken::new();
    let watchdog = {
        let (quit, token, finished) = (launch.token.clone(), token.clone(), finished.clone());
        let (backend, run, skip_id) = (
            backend.clone(),
            run.cloned(),
            skip_request_id.map(str::to_owned),
        );
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = finished.cancelled() => return,
                    () = quit.cancelled() => token.cancel(),
                    () = tokio::time::sleep(Duration::from_millis(50)) => {}
                }
                if let (Some(run), Some(id)) = (&run, &skip_id) {
                    if run.skip_requested() {
                        backend.cancel(id);
                    }
                }
            }
        })
    };
    let reply = match args_from_json(&args.to_string()) {
        Ok(args) => backend.run_in(&ctx, |ctx| workshop_staging_stage(ctx, args)).await,
        Err(error) => Err(error),
    };
    finished.cancel();
    watchdog.abort();
    let reply = reply.map_err(|error| {
        if error.code == crate::error::CANCELLED {
            StagingFailure::canceled()
        } else {
            StagingFailure::plain("STAGING_FAILED", error.message)
        }
    })?;
    let value = reply_value(&reply).map_err(|error| StagingFailure::plain("STAGING_FAILED", error.message))?;
    if let Some(code) = value.get("code").and_then(Value::as_str) {
        let known = [
            "INSUFFICIENT_SPACE",
            "SYMLINK_UNAVAILABLE",
            "INVALID_DESTINATION",
            "CLEANUP_FAILED",
            "CANCELED",
        ];
        return Err(StagingFailure {
            code: if known.contains(&code) {
                code.to_owned()
            } else {
                "STAGING_FAILED".to_owned()
            },
            message: value["message"].as_str().unwrap_or_default().to_owned(),
            required_bytes: value["requiredBytes"].as_f64(),
            available_bytes: value["availableBytes"].as_f64(),
            destination_path: value["destinationPath"].as_str().map(str::to_owned),
        });
    }
    Ok(value)
}

/// `workshopOptimizerLaunchReport`: the run report (the renderer gets `workshopOptimizerRunReport` from the report
/// event) and its log lines.
async fn launch_report(
    launch: &Launch<'_>,
    captured: &Captured,
    sorted: &[Json],
    optimizer: Option<&Optimizer>,
    selection: Option<&Value>,
    outcomes: &[Value],
    user_skipped: bool,
) {
    let Some(facts) = launch.state.facts() else {
        return;
    };
    let records: Vec<Value> = sorted
        .iter()
        .filter_map(|item| {
            let key = comparable_record_path(&text_of(item, "path"));
            optimizer?
                .records
                .iter()
                .find(|(path, _)| *path == key)
                .map(|(_, record)| record.clone())
        })
        .collect();
    let args = json!({
        "game": captured.game,
        "userDataDir": facts.user_data_dir,
        "mods": sorted.iter().map(selection_mod).collect::<Vec<_>>(),
        "dataPackNames": launch.staging.real_data_pack_names,
        "stagedDirectories": selection.map_or_else(Vec::new, |selection| {
            selection["stagedDirectories"].as_array().cloned().unwrap_or_default()
        }),
        "records": records,
        "outcomes": outcomes.iter().map(|outcome| json!({
            "name": outcome["name"],
            "status": outcome["status"],
            "message": outcome.get("message").cloned().unwrap_or(Value::Null),
            "summary": outcome.get("summary").cloned().unwrap_or(Value::Null),
            "placement": outcome.get("placement").cloned().unwrap_or(Value::Null),
            "placementReason": outcome.get("placementReason").cloned().unwrap_or(Value::Null),
        })).collect::<Vec<_>>(),
        "userSkipped": user_skipped,
    });
    let written = match args_from_json(&args.to_string()) {
        Ok(args) => run_standalone(launch.backend, |ctx| workshop_optimizer_launch_report(ctx, args)).await,
        Err(error) => Err(error),
    };
    if let Err(error) = written {
        log::warn!(
            "Could not write the optimizer run report: {}",
            error.message
        );
    }
}

/// `reportOptimizerSummary`: the savings line of the optimized mods.
fn report_summary(launch: &mut Launch<'_>, outcomes: &[Value]) {
    let summaries: Vec<&Value> = outcomes
        .iter()
        .filter(|outcome| matches!(outcome["status"].as_str(), Some("optimized" | "restored")))
        .filter_map(|outcome| outcome.get("summary").filter(|summary| summary.is_object()))
        .collect();
    if summaries.is_empty() {
        return;
    }
    let mut saved = 0.0_f64;
    let mut draw_calls = 0.0_f64;
    for summary in &summaries {
        let source = summary["sourceBytes"].as_f64().unwrap_or(0.0);
        let output = summary["outputBytes"].as_f64().unwrap_or(0.0);
        saved += (source - output).max(0.0);
        draw_calls += summary["drawCallsEliminated"]
            .as_f64()
            .unwrap_or(0.0)
            .max(0.0);
    }
    let text = launch.translate(
        "optimizerSummaryLine",
        Some(summaries.len() as u64),
        &[
            ("size", format_saved_bytes(saved)),
            ("draws", js_number(round_half_up(draw_calls)).to_string()),
        ],
    );
    log::info!("Optimizer: {text}");
    launch.state.launch.staging.set_last_run_text(text.clone());
    launch.staging.run_text = Some(text.clone());
    launch.state.send_to_main("workshopOptimizerLastRun", &text);
}

/// What a successful launch owes the staging folder: removal after the game exits, when the option is on.
pub(super) fn note_launch_started(launch: &mut Launch<'_>, game_path: &str) {
    if launch.staging.cleanup_after_exit && launch.staging.staged {
        launch
            .state
            .launch
            .staging
            .set_cleanup_game_path(Some(game_path.to_owned()));
        launch.staging.cleanup_change = Some(Some(game_path.to_owned()));
    }
}

#[cfg(test)]
mod summary_tests {
    #[test]
    fn saved_sizes_are_binary_megabytes_then_gigabytes() {
        const MB: f64 = 1024.0 * 1024.0;
        assert_eq!(super::format_saved_bytes(336.0 * MB), "336 MB");
        assert_eq!(super::format_saved_bytes(1536.0 * MB), "1.5 GB");
    }
}
