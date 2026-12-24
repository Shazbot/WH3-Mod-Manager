//! Command-line control server: the Rust host of the local control pipe for the headless CLI and MCP, in both shells.
//! It owns the named pipe or Unix socket, the endpoint name (`endpoint.rs`, identical to `src/appControl/endpoint.ts`),
//! the line protocol with its gates, the stop-game loop, the launch outcome wait, the campaign-load wait and the
//! endpoint info file. The snapshot `status` reports is built from `AppState` (`app/state.rs` refreshes it on every
//! change, see `Hub::apply_app_fields`); the shells only report what Rust cannot see.
//!
//! # Shell contract
//!
//! - Start `AppApi::app_control_serve(packaged, shutdown)` (Tauri) or the main-only command `app_control_serve {packaged}`
//!   (Electron: long-lived, request id required, cancel it on `will-quit` and wait for it to settle, which removes the
//!   Unix socket). Resolves `{listening}`; `listening: false` means the bind failed and the reason is in `main.log`.
//!   `packaged` is the shell's `app.isPackaged`: only then the app path is recorded in `<userData>/app-control.json`.
//! - `app_control_ready {source}` when the main window's renderer reports ready, `app_control_not_ready {source}` on a
//!   reload (main frame, not a same-document navigation), a render-process crash or the window's destruction. `source`
//!   identifies the page; a reset from another page than the ready one is ignored.
//! - `app_control_forward_reply {response}`: every `appControlResponse` the renderer sends, unfiltered (matching by id,
//!   duplicates and unknown ids are ignored in Rust).
//! - `app_control_launch_begin {launchId}` / `app_control_launch_outcome {launchId, started, message?}`: Electron's
//!   `startGame` handler (`beginGameLaunch()` and its reporter). A shell without a game launch calls
//!   `AppApi::set_game_launch_unsupported(reason)`: `launch` and `relaunch` then fail at once with `LAUNCH_FAILED`.
//! - Requests for the renderer go out as `emit_window(Main, "appControlRequest", request)`; log lines go to the app log
//!   file; the post-exit work of a stopped game is the `afterGameExit` app hook.

pub mod core;
pub mod endpoint;
pub mod hub;
pub mod transport;
pub mod wire;

#[cfg(test)]
mod tests;

use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use specta_typescript::Unknown;

use self::core::{timer_ms, Core, Env, Outbound};
use self::hub::LaunchOutcome;
use self::transport::{InfoFile, ServeConfig};
use crate::backend::{Backend, CommandContext};
use crate::campaign_load::CampaignLoadResult;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::WindowTarget;
use crate::registry::Command;

#[cfg(windows)]
const PLATFORM: &str = "win32";
#[cfg(not(windows))]
const PLATFORM: &str = if cfg!(target_os = "macos") { "darwin" } else { "linux" };

/// Name of the file that tells the CLI where to find the app (`APP_CONTROL_INFO_FILE_NAME` in `protocol.ts`).
pub const INFO_FILE_NAME: &str = "app-control.json";

// ---------------------------------------------------------------------------------------------------------------
// Production environment

struct RealEnv {
    /// Cancelled on shutdown, which also ends a campaign-load wait.
    ctx: CommandContext,
}

impl RealEnv {
    fn backend(&self) -> &Backend {
        self.ctx.backend()
    }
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
            .backend()
            .spawn_cpu(move || crate::launch_io::find_game_processes(&name, PLATFORM))
            .await
            .map_err(|error| error.message)?
            .map_err(|error| error.message)?;
        Ok(!pids.is_empty())
    }

    async fn terminate(&self, process_name: &str) -> Result<(), String> {
        let name = process_name.to_owned();
        self.backend()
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

    async fn after_game_exit(&self) -> Result<(), String> {
        self.backend().app().run_after_game_exit_hook().await
    }

    fn emit(&self, event: Outbound) {
        match event {
            Outbound::Forward { request } => {
                self.backend().shared.sink.emit_window(WindowTarget::Main, "appControlRequest", request.to_string());
            }
            Outbound::Log { text, detail } => {
                let line = match detail {
                    Some(detail) => format!("{text} {detail}"),
                    None => text,
                };
                self.backend().app().log_write_now("info", &line);
            }
        }
    }
}

/// Serves the control endpoint until `shutdown` resolves. `endpoint` overrides the per-user name (tests); `packaged`
/// is the shell's `app.isPackaged`. Returns whether the endpoint was bound.
pub(crate) async fn serve(
    ctx: CommandContext,
    endpoint: Option<String>,
    packaged: bool,
    shutdown: impl Future<Output = ()>,
) -> Result<bool, CommandError> {
    let backend = ctx.backend().clone();
    let hub = backend.shared.app_control.clone();
    let Some(_serving) = hub.try_serve() else {
        return Err(CommandError::invalid_args("The control server is already running"));
    };
    let info_file = if packaged {
        let user_data = backend.app().user_data_dir();
        // The Linux package is started through its launcher, not the program that is running.
        let launcher = std::env::var_os("WHMM_LAUNCHER").map(PathBuf::from);
        match (user_data, launcher.map_or_else(std::env::current_exe, Ok)) {
            (Some(dir), Ok(exe)) => Some(InfoFile {
                path: PathBuf::from(dir).join(INFO_FILE_NAME),
                exe_path: exe.to_string_lossy().into_owned(),
            }),
            _ => None,
        }
    } else {
        None
    };
    let endpoint = endpoint.unwrap_or_else(endpoint::current_endpoint);
    let core = Arc::new(Core::new(RealEnv { ctx }, hub.clone()));
    let listening = transport::run(core, ServeConfig { endpoint, info_file }, shutdown).await;
    hub.clear_pending();
    Ok(listening)
}

// ---------------------------------------------------------------------------------------------------------------
// Commands

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlServeArgs {
    /// The shell's `app.isPackaged`: only then the app path is recorded for the CLI after listening.
    #[serde(default)]
    pub packaged: bool,
    /// Replaces the per-user endpoint name (tests only).
    #[serde(default)]
    #[specta(optional)]
    pub endpoint: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlServeResult {
    /// False when the endpoint could not be bound (the app log says why).
    pub listening: bool,
}

/// Serves the control endpoint until cancelled. Needs a request id.
#[specta::specta]
pub async fn app_control_serve(
    ctx: CommandContext,
    args: AppControlServeArgs,
) -> Result<AppControlServeResult, CommandError> {
    if ctx.request_id().is_none() {
        return Err(CommandError::invalid_args("app_control_serve needs a request id"));
    }
    let listening = serve(ctx.clone(), args.endpoint, args.packaged, ctx.cancelled()).await?;
    Ok(AppControlServeResult { listening })
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlSourceArgs {
    /// The page: the Electron `webContents` id, 1 in Tauri.
    #[specta(type = f64)]
    pub source: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlEmptyResult {}

/// The main window's renderer reports ready (`appControlReady`).
#[specta::specta]
pub async fn app_control_ready(
    ctx: CommandContext,
    args: AppControlSourceArgs,
) -> Result<AppControlEmptyResult, CommandError> {
    ctx.backend().shared.app_control.set_ready(args.source);
    Ok(AppControlEmptyResult {})
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlMatched {
    /// Whether the call changed anything (a reply matched a pending request, a reset cleared the ready flag...).
    pub matched: bool,
}

/// A reload, crash or destroy of page `source`: it is not ready until it reports again.
#[specta::specta]
pub async fn app_control_not_ready(
    ctx: CommandContext,
    args: AppControlSourceArgs,
) -> Result<AppControlMatched, CommandError> {
    Ok(AppControlMatched { matched: ctx.backend().shared.app_control.clear_ready(Some(args.source)) })
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppControlForwardReplyArgs {
    /// The renderer's `AppControlResponse`, exactly as it sent it.
    #[specta(type = Unknown)]
    pub response: Box<RawValue>,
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
        app_control_ready,
        app_control_not_ready,
        app_control_forward_reply,
        app_control_launch_begin,
        app_control_launch_outcome
    ]
}
