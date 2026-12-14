//! Command-line control server (S24-1b): the Rust side of `src/appControl/server.ts`. It owns the named pipe or Unix
//! socket, the line protocol with its gates, the stop-game loop, the launch outcome wait, the campaign-load wait and the
//! endpoint info file. Electron stays a thin adapter (decision D-SCOPE-APPCONTROL = B): it pushes the app state, forwards
//! mod and launch requests to the renderer, runs the post-exit cleanup and prints the main.log lines.
//!
//! # Adapter contract (main-only; the renderer sees none of these)
//!
//! Commands, in the order the adapter must issue them (they are dispatched concurrently, so the adapter serialises
//! `app_control_set_state`, `app_control_launch_begin` and `app_control_launch_outcome` through one promise chain):
//! - `app_control_serve {endpoint, infoFile?}`: long-lived, request id required; cancel it on `will-quit` (it removes the
//!   socket file it created) and wait for it to settle. Resolves `{listening}`; `listening: false` means bind failed and
//!   the reason was already sent as a log event. One server per backend.
//! - `app_control_set_state {...}`: the whole snapshot, pushed after every change of any field and once before serving.
//! - `app_control_forward_reply {response}`: every `appControlResponse` the renderer sends, unfiltered (matching by id,
//!   duplicates and unknown ids are ignored in Rust).
//! - `app_control_after_game_exit_reply {exitId, error?}`: the answer to an `app_control_after_game_exit` event.
//! - `app_control_launch_begin {launchId}` / `app_control_launch_outcome {launchId, started, message?}`: `beginGameLaunch()`
//!   and its reporter; `launchId` is a counter in the adapter, so a late outcome of an old launch is ignored.
//!
//! Events (each carries the serve request's `requestId`; ignore events of other ids):
//! - `app_control_forward {request}`: `webContents.send("appControlRequest", request)`; `request.id` is the renderer id.
//! - `app_control_after_game_exit {exitId}`: run `cleanupWorkshopStagingAfterGameExit()`, then reply.
//! - `app_control_log {text, detail?}`: `console.log(text, ...(detail === undefined ? [] : [detail]))`.

pub mod core;
pub mod hub;
pub mod transport;
pub mod wire;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::Value;
use specta_typescript::Unknown;

use self::core::{timer_ms, Core, Env, Outbound};
use self::hub::{AppState, LaunchOutcome};
use self::transport::{InfoFile, ServeConfig};
use crate::backend::CommandContext;
use crate::campaign_load::CampaignLoadResult;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::game_paths::path_from_units;
use crate::registry::Command;

#[cfg(windows)]
const PLATFORM: &str = "win32";
#[cfg(not(windows))]
const PLATFORM: &str = if cfg!(target_os = "macos") { "darwin" } else { "linux" };

// ---------------------------------------------------------------------------------------------------------------
// Events

/// Send `request` to the main window as `appControlRequest`; the renderer answers `appControlResponse`.
#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlForward {
    pub request_id: Option<String>,
    #[specta(type = Unknown)]
    pub request: Value,
}
impl BackendEvent for AppControlForward {
    const NAME: &'static str = "app_control_forward";
}

/// The game was stopped on request: run the post-exit work (Workshop staging cleanup) and reply.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlAfterGameExit {
    pub request_id: Option<String>,
    pub exit_id: u32,
}
impl BackendEvent for AppControlAfterGameExit {
    const NAME: &'static str = "app_control_after_game_exit";
}

/// One main.log line: `console.log(text, detail)` (`detail` only when present).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlLog {
    pub request_id: Option<String>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}
impl BackendEvent for AppControlLog {
    const NAME: &'static str = "app_control_log";
}

// ---------------------------------------------------------------------------------------------------------------
// Production environment

struct RealEnv {
    ctx: CommandContext,
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |elapsed| elapsed.as_secs_f64() * 1000.0)
}

impl Env for RealEnv {
    fn now_ms(&self) -> f64 {
        now_ms()
    }

    async fn sleep(&self, ms: f64) {
        tokio::time::sleep(Duration::from_secs_f64(timer_ms(ms) / 1000.0)).await;
    }

    async fn process_alive(&self, process_name: &str) -> Result<bool, String> {
        let name = process_name.to_owned();
        let pids = self
            .ctx
            .backend()
            .spawn_cpu(move || crate::launch_io::find_game_processes(&name, PLATFORM))
            .await
            .map_err(|error| error.message)?
            .map_err(|error| error.message)?;
        Ok(!pids.is_empty())
    }

    async fn terminate(&self, process_name: &str) -> Result<(), String> {
        let name = process_name.to_owned();
        self.ctx
            .backend()
            .spawn_cpu(move || crate::launch_io::terminate_game_process(&name, PLATFORM))
            .await
            .map_err(|error| error.message)?
            .map_err(|error| error.message)
    }

    async fn campaign_wait(
        &self,
        game_path: PathBuf,
        since_ms: f64,
        timeout_ms: f64,
    ) -> Result<CampaignLoadResult, String> {
        crate::campaign_load::wait_for_campaign_load(&self.ctx, game_path, since_ms, timeout_ms)
            .await
            .map_err(|error| error.message)
    }

    fn emit(&self, event: Outbound) {
        let request_id = self.ctx.request_id().map(str::to_owned);
        match event {
            Outbound::Forward { request } => self.ctx.emit(&AppControlForward { request_id, request }),
            Outbound::AfterGameExit { exit_id } => self.ctx.emit(&AppControlAfterGameExit { request_id, exit_id }),
            Outbound::Log { text, detail } => self.ctx.emit(&AppControlLog { request_id, text, detail }),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlInfoFileArgs {
    /// UTF-16 code units of `<userData>/app-control.json`.
    pub path_units: Vec<u16>,
    /// `process.execPath`.
    pub exe_path: String,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlServeArgs {
    /// `\\.\pipe\wh3mm-control-<user>` or `<runtimeDir>/wh3mm-control-<user>.sock` (`endpoint.ts` stays the one source).
    pub endpoint: String,
    /// Packaged builds only: record the app path for the CLI after listening.
    #[serde(default)]
    #[specta(optional)]
    pub info_file: Option<AppControlInfoFileArgs>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlServeResult {
    /// False when the endpoint could not be bound (a log event says why).
    pub listening: bool,
}

/// Serves the control endpoint until cancelled. Needs a request id (events are scoped by it).
#[specta::specta]
pub async fn app_control_serve(
    ctx: CommandContext,
    args: AppControlServeArgs,
) -> Result<AppControlServeResult, CommandError> {
    if ctx.request_id().is_none() {
        return Err(CommandError::invalid_args("app_control_serve needs a request id"));
    }
    let hub = ctx.backend().shared.app_control.clone();
    let Some(_serving) = hub.try_serve() else {
        return Err(CommandError::invalid_args("The control server is already running"));
    };
    let info_file = match args.info_file {
        Some(info) => Some(InfoFile {
            path: path_from_units(&info.path_units)
                .ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))?,
            exe_path: info.exe_path,
        }),
        None => None,
    };
    let core = Arc::new(Core::new(RealEnv { ctx: ctx.clone() }, hub.clone()));
    let listening = transport::run(core, ServeConfig { endpoint: args.endpoint, info_file }, ctx.cancelled()).await;
    hub.clear_pending();
    Ok(AppControlServeResult { listening })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlSetStateArgs {
    pub app_version: String,
    /// The main window's renderer reported ready and has not navigated or crashed since.
    pub ready: bool,
    pub control_enabled: bool,
    pub game: String,
    /// `gameToProcessName[game]`.
    pub process_name: String,
    /// UTF-16 units of the current game's folder, or null when it is not set.
    pub game_path_units: Option<Vec<u16>>,
    pub is_game_running: bool,
    pub enabled_mod_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlEmptyResult {}

/// Replaces the pushed state (and the game-running flag of the campaign-load wait).
#[specta::specta]
pub async fn app_control_set_state(
    ctx: CommandContext,
    args: AppControlSetStateArgs,
) -> Result<AppControlEmptyResult, CommandError> {
    let game_path = match args.game_path_units {
        Some(units) if !units.is_empty() => Some(
            path_from_units(&units)
                .ok_or_else(|| CommandError::new("INVALID_PATH", "The path is not valid on this platform"))?,
        ),
        _ => None,
    };
    ctx.backend().shared.app_control.set_state(AppState {
        app_version: args.app_version,
        ready: args.ready,
        control_enabled: args.control_enabled,
        game: args.game,
        process_name: args.process_name,
        game_path,
        is_game_running: args.is_game_running,
        enabled_mod_count: args.enabled_mod_count,
    });
    Ok(AppControlEmptyResult {})
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlForwardReplyArgs {
    /// The renderer's `AppControlResponse`, exactly as it sent it.
    #[specta(type = Unknown)]
    pub response: Box<RawValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlMatched {
    /// Whether the reply matched a pending request.
    pub matched: bool,
}

/// An `appControlResponse` from the renderer.
#[specta::specta]
pub async fn app_control_forward_reply(
    ctx: CommandContext,
    args: AppControlForwardReplyArgs,
) -> Result<AppControlMatched, CommandError> {
    Ok(AppControlMatched { matched: ctx.backend().shared.app_control.forward_reply(args.response.get()) })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlAfterGameExitReplyArgs {
    pub exit_id: u32,
    /// The message of the error the cleanup threw; absent on success.
    #[serde(default)]
    #[specta(optional)]
    pub error: Option<String>,
}

/// The answer to `app_control_after_game_exit`.
#[specta::specta]
pub async fn app_control_after_game_exit_reply(
    ctx: CommandContext,
    args: AppControlAfterGameExitReplyArgs,
) -> Result<AppControlMatched, CommandError> {
    Ok(AppControlMatched { matched: ctx.backend().shared.app_control.exit_reply(args.exit_id, args.error) })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlLaunchBeginArgs {
    pub launch_id: u32,
}

/// `beginGameLaunch()`: a launch is in progress until its outcome is reported.
#[specta::specta]
pub async fn app_control_launch_begin(
    ctx: CommandContext,
    args: AppControlLaunchBeginArgs,
) -> Result<AppControlEmptyResult, CommandError> {
    ctx.backend().shared.app_control.launch_begin(args.launch_id);
    Ok(AppControlEmptyResult {})
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlLaunchOutcomeArgs {
    pub launch_id: u32,
    pub started: bool,
    #[serde(default)]
    #[specta(optional)]
    pub message: Option<String>,
}

/// The reporter `beginGameLaunch()` returned. `matched` is false for a launch that is no longer the current one.
#[specta::specta]
pub async fn app_control_launch_outcome(
    ctx: CommandContext,
    args: AppControlLaunchOutcomeArgs,
) -> Result<AppControlMatched, CommandError> {
    let outcome = LaunchOutcome { started: args.started, message: args.message };
    Ok(AppControlMatched { matched: ctx.backend().shared.app_control.launch_outcome(args.launch_id, outcome) })
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        app_control_serve,
        app_control_set_state,
        app_control_forward_reply,
        app_control_after_game_exit_reply,
        app_control_launch_begin,
        app_control_launch_outcome
    ]
}
