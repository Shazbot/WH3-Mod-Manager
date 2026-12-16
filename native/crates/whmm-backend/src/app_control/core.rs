//! The control protocol: request gates, `status`, forwarding to the renderer, the stop-game loop, the launch with its
//! outcome wait and the campaign-load wait. Ported from `src/appControl/server.ts`; everything the OS or Electron
//! provides sits behind [`Env`] so tests drive it with a virtual clock.
use std::future::Future;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use whmm_core::js::number_to_string;

use super::hub::{Hub, LaunchOutcome};
use super::wire::{
    failure, failure_raw_id, js_string, js_truthy, json_string, param, parse_json, success, Ordered, PROTOCOL_VERSION,
};
use crate::campaign_load::{CampaignLoadResult, MAX_TIMEOUT_MS};

pub const RENDERER_REPLY_TIMEOUT_MS: f64 = 30_000.0;
pub const DEFAULT_LAUNCH_TIMEOUT_SECONDS: f64 = 15.0 * 60.0;
pub const DEFAULT_STOP_TIMEOUT_SECONDS: f64 = 30.0;
pub const DEFAULT_CAMPAIGN_LOAD_TIMEOUT_SECONDS: f64 = 10.0 * 60.0;
/// How long the running-game poll (about every 2 s in the Electron main process) may take to notice the exit.
pub const EXIT_NOTICE_TIMEOUT_MS: f64 = 15_000.0;
/// Same pause the Play button leaves between the game exiting and relaunching it.
pub const RELAUNCH_DELAY_MS: f64 = 1500.0;
/// `waitUntil` poll interval.
pub const POLL_INTERVAL_MS: f64 = 500.0;
/// D-NUMERIC-EDGE: no request timeout is longer than this (the campaign-load cap).
pub const MAX_TIMEOUT_SECONDS: f64 = MAX_TIMEOUT_MS / 1000.0;

/// What the server tells its host.
#[derive(Debug, Clone, PartialEq)]
pub enum Outbound {
    /// Send this request (its `id` is the renderer-side id) to the main window as `appControlRequest` (`emit_window`).
    Forward { request: Value },
    /// A main.log line: `text`, then `detail` after a space when present.
    Log { text: String, detail: Option<String> },
}

/// Everything outside the protocol: time, the game process, the campaign wait and the adapter.
pub trait Env: Send + Sync + 'static {
    fn now_ms(&self) -> f64;
    fn sleep(&self, ms: f64) -> impl Future<Output = ()> + Send;
    /// Whether a game process with this name is running (`findGameProcessIds(...).length > 0`).
    fn process_alive(&self, process_name: &str) -> impl Future<Output = Result<bool, String>> + Send;
    fn terminate(&self, process_name: &str) -> impl Future<Output = Result<(), String>> + Send;
    fn campaign_wait(
        &self,
        game_path: PathBuf,
        since_ms: f64,
        timeout_ms: f64,
    ) -> impl Future<Output = Result<CampaignLoadResult, String>> + Send;
    /// The post-exit work of a stopped game (the `afterGameExit` app hook: Workshop staging cleanup in Electron, nothing
    /// in Tauri). An error message becomes an `INTERNAL` answer.
    fn after_game_exit(&self) -> impl Future<Output = Result<(), String>> + Send;
    fn emit(&self, event: Outbound);
}

/// The only timer rule of Node's `setTimeout` that matters here: a fractional delay truncates (Node also rounds a
/// delay under 1 ms up to 1, which nothing observes).
pub fn timer_ms(ms: f64) -> f64 {
    ms.max(0.0).trunc()
}

/// `positiveSeconds`: a number above zero, else the fallback. D-NUMERIC-EDGE: it must be finite (an overflowing JSON
/// number reaches here as `null`) and is capped at 7 days.
pub fn positive_seconds(value: Option<&Value>, fallback: f64) -> f64 {
    match value.and_then(Value::as_f64) {
        Some(seconds) if seconds > 0.0 && seconds.is_finite() => seconds.min(MAX_TIMEOUT_SECONDS),
        _ => fallback,
    }
}

enum Fail {
    /// A `StopError`: becomes `STOP_FAILED`.
    Stop(String),
    /// Anything else thrown: becomes `INTERNAL`.
    Internal(String),
}

impl From<String> for Fail {
    fn from(message: String) -> Self {
        Fail::Internal(message)
    }
}

/// `AppControlCampaignLoad` as JavaScript prints it (`2`, not `2.0`).
fn campaign_load_json(result: &CampaignLoadResult) -> String {
    match result {
        CampaignLoadResult::Measured(measured) => Ordered::new()
            .with("measured", "true")
            .with("seconds", number_to_string(measured.seconds))
            .with("scriptLog", json_string(&measured.script_log)),
        CampaignLoadResult::Failed(failed) => {
            Ordered::new().with("measured", "false").with("reason", json_string(&failed.reason))
        }
    }
    .to_json()
}

fn is_ok(response: &Ordered) -> bool {
    js_truthy(response.get_value("ok").as_ref())
}

pub struct Core<E: Env> {
    pub env: E,
    pub hub: Arc<Hub>,
}

impl<E: Env> Core<E> {
    pub fn new(env: E, hub: Arc<Hub>) -> Self {
        Self { env, hub }
    }

    fn log(&self, text: &str, detail: Option<String>) {
        self.env.emit(Outbound::Log { text: text.to_owned(), detail });
    }

    /// One request line in, one response line (without the newline) out.
    pub async fn handle_line(&self, line: &str) -> String {
        let Some(request) = parse_json(line) else {
            return failure("", "INVALID_ARGUMENT", "Request is not valid JSON.").to_json();
        };
        match self.handle_request(&request).await {
            Ok(response) => response.to_json(),
            Err(message) => {
                let id = match request.get("id") {
                    None | Some(Value::Null) => "\"\"".to_owned(),
                    Some(id) => id.to_string(),
                };
                failure_raw_id(Some(id), "INTERNAL", &message).to_json()
            }
        }
    }

    fn status(&self) -> String {
        let state = self.hub.state();
        Ordered::new()
            .with("appVersion", json_string(&state.app_version))
            .with("ready", state.ready.to_string())
            .with("controlEnabled", state.control_enabled.to_string())
            .with("game", json_string(&state.game))
            .with("isGameRunning", state.is_game_running.to_string())
            .with("launchInProgress", self.hub.status_launch_in_progress().to_string())
            .with("enabledModCount", state.enabled_mod_count.to_string())
            .to_json()
    }

    async fn handle_request(&self, request: &Value) -> Result<Ordered, String> {
        let id = request.get("id").and_then(Value::as_str).unwrap_or("");
        if request.get("v").and_then(Value::as_f64) != Some(f64::from(PROTOCOL_VERSION)) {
            return Ok(failure(
                id,
                "INVALID_ARGUMENT",
                &format!(
                    "Protocol version {} is not supported; the app speaks version {PROTOCOL_VERSION}. Use a matching CLI.",
                    js_string(request.get("v"))
                ),
            ));
        }
        let method = request.get("method").and_then(Value::as_str);
        if method == Some("status") {
            return Ok(success(id, &self.status()));
        }
        if !matches!(method, Some("listMods" | "listPresets" | "setMods" | "launch" | "stopGame")) {
            return Ok(failure(id, "INVALID_ARGUMENT", &format!("Unknown method: {}", js_string(request.get("method")))));
        }
        let state = self.hub.state();
        if !state.control_enabled {
            return Ok(failure(id, "DISABLED", "Command-line control is turned off in WHMM's options."));
        }
        if !state.ready {
            return Ok(failure(id, "NOT_READY", "WHMM is still loading."));
        }
        if matches!(method, Some("listMods" | "listPresets" | "setMods")) {
            return Ok(self.forward(request).await);
        }

        if method == Some("launch") {
            // A shell that cannot start the game says so before anything is applied or touched.
            if let Some(reason) = self.hub.launch_unsupported() {
                return Ok(failure(id, "LAUNCH_FAILED", &reason));
            }
        }
        let Some(guard) = self.hub.try_acquire() else {
            return Ok(failure(id, "CONFLICT", "A game launch or stop is already in progress."));
        };
        let handled = self.handle_game_request(request, id).await;
        drop(guard);
        let (response, since_ms) = handled?;
        // Runs outside the busy section so game stop still works while the load is awaited.
        let launch_params = request.get("params");
        if method == Some("launch")
            && is_ok(&response)
            && js_truthy(param(param(launch_params, "options"), "timeCampaignLoad"))
        {
            return self.with_campaign_load(response, launch_params, since_ms).await;
        }
        Ok(response)
    }

    /// `forward`: hands the request to the renderer through the adapter and waits for its reply (30 s).
    async fn forward(&self, request: &Value) -> Ordered {
        let id_raw = request.get("id").map(Value::to_string);
        let renderer_id = whmm_native_patches::helper::host::random_uuid();
        let reply = self.hub.register_forward(renderer_id.clone());
        let mut outgoing = request.clone();
        if let Some(object) = outgoing.as_object_mut() {
            object.insert("id".to_owned(), Value::String(renderer_id.clone()));
        }
        self.env.emit(Outbound::Forward { request: outgoing });
        tokio::select! {
            biased;
            reply = reply => match reply {
                Ok(mut response) => {
                    match &id_raw {
                        Some(id) => response.set("id", id.clone()),
                        None => response.remove("id"),
                    }
                    response
                }
                Err(_) => failure_raw_id(id_raw, "INTERNAL", "WHMM is shutting down."),
            },
            () = self.env.sleep(RENDERER_REPLY_TIMEOUT_MS) => {
                self.hub.remove_forward(&renderer_id);
                failure_raw_id(id_raw, "INTERNAL", "The app did not answer the request in time.")
            }
        }
    }

    async fn wait_until<F, Fut>(&self, mut check: F, timeout_ms: f64) -> Result<bool, String>
    where
        F: FnMut() -> Fut,
        Fut: Future<Output = Result<bool, String>>,
    {
        let deadline = self.env.now_ms() + timeout_ms;
        while !check().await? {
            if self.env.now_ms() >= deadline {
                return Ok(false);
            }
            self.env.sleep(POLL_INTERVAL_MS).await;
        }
        Ok(true)
    }

    async fn after_game_exit(&self) -> Result<(), String> {
        self.env.after_game_exit().await
    }

    /// Force-kills the game like the sidebar's terminate button, then waits until the process is gone, the app has
    /// noticed, and its post-exit cleanup has finished, so a launch can follow safely. Returns `wasRunning`.
    async fn stop_game(&self, timeout_seconds: f64) -> Result<(String, bool), Fail> {
        let state = self.hub.state();
        let (game, process_name) = (state.game, state.process_name);
        if !state.is_game_running && !self.env.process_alive(&process_name).await? {
            return Ok((game, false));
        }
        // The kill also fails when the game exited on its own meanwhile; the wait below decides.
        if let Err(message) = self.env.terminate(&process_name).await {
            self.log("[appControl] Kill failed:", Some(message));
        }
        let gone = self
            .wait_until(
                || async { self.env.process_alive(&process_name).await.map(|alive| !alive) },
                timeout_seconds * 1000.0,
            )
            .await?;
        if !gone {
            return Err(Fail::Stop(format!(
                "The game is still running {} seconds after being stopped.",
                number_to_string(timeout_seconds)
            )));
        }
        let noticed = self
            .wait_until(|| async { Ok(!self.hub.state().is_game_running) }, EXIT_NOTICE_TIMEOUT_MS)
            .await?;
        if !noticed {
            return Err(Fail::Stop("The game stopped, but WHMM did not notice it exit.".to_owned()));
        }
        self.after_game_exit().await?;
        Ok((game, true))
    }

    /// Returns the response and when the launch was handed to the renderer (the campaign wait reads logs after it).
    async fn handle_game_request(&self, request: &Value, id: &str) -> Result<(Ordered, f64), String> {
        let params = request.get("params");
        if request.get("method").and_then(Value::as_str) == Some("stopGame") {
            let seconds = positive_seconds(param(params, "timeoutSeconds"), DEFAULT_STOP_TIMEOUT_SECONDS);
            return match self.stop_game(seconds).await {
                Ok((game, was_running)) => {
                    let result = Ordered::new()
                        .with("game", json_string(&game))
                        .with("wasRunning", was_running.to_string())
                        .to_json();
                    Ok((success(id, &result), 0.0))
                }
                Err(Fail::Stop(message)) => Ok((failure(id, "STOP_FAILED", &message), 0.0)),
                Err(Fail::Internal(message)) => Err(message),
            };
        }

        let restart = js_truthy(param(params, "restart"));
        let mut restarted = false;
        let running = self.hub.state().is_game_running;
        // D-AC-RESTART: restart also covers a game process the app has not noticed (the running flag is polled).
        let stop_first = if running {
            if !restart {
                return Ok((
                    failure(id, "CONFLICT", "The game is already running. Use restart to stop it and launch again."),
                    0.0,
                ));
            }
            true
        } else {
            restart && self.env.process_alive(&self.hub.state().process_name).await.unwrap_or(false)
        };
        if stop_first {
            // Check everything first, so a mistyped mod or save doesn't stop the game for nothing.
            let mut validate_params = params.and_then(Value::as_object).cloned().unwrap_or_default();
            validate_params.insert("validateOnly".to_owned(), Value::Bool(true));
            let mut validate = request.clone();
            validate["params"] = Value::Object(validate_params);
            let validation = self.forward(&validate).await;
            if !is_ok(&validation) {
                return Ok((validation, 0.0));
            }
            let seconds = positive_seconds(param(params, "stopTimeoutSeconds"), DEFAULT_STOP_TIMEOUT_SECONDS);
            match self.stop_game(seconds).await {
                Ok((_, was_running)) => restarted = was_running,
                Err(Fail::Stop(message)) => return Ok((failure(id, "STOP_FAILED", &message), 0.0)),
                Err(Fail::Internal(message)) => return Err(message),
            }
            self.env.sleep(RELAUNCH_DELAY_MS).await;
        }

        let timeout_seconds = positive_seconds(param(params, "timeoutSeconds"), DEFAULT_LAUNCH_TIMEOUT_SECONDS);
        let mut waiter = self.hub.wait_for_outcome();
        // After any restart stop, so a killed game's script log can't count as this launch's.
        let since_ms = self.env.now_ms();
        let response = self.forward(request).await;
        if !is_ok(&response) {
            return Ok((response, since_ms));
        }
        let outcome = tokio::select! {
            biased;
            outcome = &mut waiter.rx => outcome.unwrap_or(LaunchOutcome { started: false, message: None }),
            () = self.env.sleep(timeout_seconds * 1000.0) => {
                self.hub.clear_launch();
                LaunchOutcome {
                    started: false,
                    message: Some(format!(
                        "No launch result within {} seconds.",
                        number_to_string((timeout_seconds * 1000.0 / 1000.0 + 0.5).floor())
                    )),
                }
            }
        };
        drop(waiter);
        if !outcome.started {
            let message = outcome.message.filter(|message| !message.is_empty());
            return Ok((
                failure(id, "LAUNCH_FAILED", message.as_deref().unwrap_or("The game did not start.")),
                since_ms,
            ));
        }
        let mut result = response
            .get("result")
            .and_then(Ordered::parse)
            .unwrap_or_default();
        result.set("started", "true");
        result.set("restarted", restarted.to_string());
        let mut response = response;
        response.set("result", result.to_json());
        Ok((response, since_ms))
    }

    async fn with_campaign_load(
        &self,
        mut response: Ordered,
        params: Option<&Value>,
        since_ms: f64,
    ) -> Result<Ordered, String> {
        let state = self.hub.state();
        let campaign_load = match state.game_path {
            Some(game_path) => {
                let seconds =
                    positive_seconds(param(params, "campaignLoadTimeoutSeconds"), DEFAULT_CAMPAIGN_LOAD_TIMEOUT_SECONDS);
                self.env.campaign_wait(game_path, since_ms, seconds * 1000.0).await?
            }
            None => CampaignLoadResult::Failed(crate::campaign_load::CampaignLoadFailed {
                measured: false,
                reason: "The game folder is not set.".to_owned(),
            }),
        };
        let mut result = response.get("result").and_then(Ordered::parse).unwrap_or_default();
        result.set("campaignLoad", campaign_load_json(&campaign_load));
        if let CampaignLoadResult::Failed(failed) = &campaign_load {
            let mut warnings: Vec<Value> = match result.get_value("warnings") {
                Some(Value::Array(items)) => items,
                _ => Vec::new(),
            };
            warnings.push(Value::String(format!("Campaign load not timed: {}", failed.reason)));
            result.set("warnings", Value::Array(warnings).to_string());
        }
        response.set("result", result.to_json());
        Ok(response)
    }
}
