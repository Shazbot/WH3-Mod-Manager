//! S15-1 step 3: the WH3AssetHost serve process, its named pipe and the backend commands around the session core.
//!
//! `asset_host_serve_start` spawns `WH3AssetHost.exe serve --pipe <name> --parent-pid <pid>`, connects to the pipe
//! (Windows only), runs a [`Session`] over it and stays alive for the session's whole life: it registers the session
//! for `asset_host_serve_request` / `asset_host_serve_decide`, emits `asset_host_serve_connected` and
//! `asset_host_serve_decision`, and returns when the session ends (cancel, shutdown or failure). Mirrors `start`,
//! `bindChildProcess` and `dispose` of `src/wh3AssetHostClient.ts`.
//!
//! Everything except the pipe itself (`open_pipe`, `cfg(windows)`) is generic over the connector, so the process and
//! session logic is tested on every platform.
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Command as ProcessCommand;

use crate::asset_host_run::{host_command, host_path, read_tail, tail_text};
use crate::asset_host_serve::{not_connected, Session, SessionOptions};
use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::events::BackendEvent;
use crate::registry::Command;
use crate::steam_worker::{exit_of, spawn_error};

/// `MAX_STDERR_TAIL_CHARS` of `wh3AssetHostClient.ts`.
const MAX_STDERR_TAIL_CHARS: usize = 32 * 1024;
/// Upper bound on how long, after the host exits, the stderr pipe is read to its end before the `ProcessExited`
/// message is built. Node builds it from whatever stderr arrived before the `exit` event; reading to EOF includes late
/// bytes, and the bound keeps a grandchild that inherited the pipe from stalling the failure.
const STDERR_DRAIN_BOUND: Duration = Duration::from_millis(500);
/// After the host exits unexpectedly the start command waits this long for a cancel before reporting `ProcessExited`:
/// the TypeScript `dispose` kills the pid synchronously and only then cancels, so a cancel may trail the exit.
const CANCEL_GRACE: Duration = Duration::from_millis(50);
/// How long the session reader waits after a pipe EOF or error before failing itself, so a child exit (observed by the
/// watcher, with the stderr tail) wins over the pipe breaking at the same moment. Covers the drain bound plus slack.
const PIPE_FAILURE_GRACE: Duration = Duration::from_millis(800);
const REQUEST_COMMANDS: [&str; 8] = [
    "hello",
    "initialize",
    "getAnimationCatalog",
    "exportModel",
    "exportModelBatch",
    "exportAnimations",
    "exportPaintedVariant",
    "shutdown",
];

fn client_error(code: &str, message: impl Into<String>) -> CommandError {
    CommandError::new(code, message)
}

/// Live sessions of the running `asset_host_serve_start` commands, by session (= start request) id. Lookups are
/// get-only: a request for an ended or unknown session never creates an entry.
#[derive(Default)]
pub(crate) struct AssetHostSessions {
    sessions: Mutex<HashMap<String, Session>>,
}

impl AssetHostSessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    pub(crate) fn get(&self, id: &str) -> Option<Session> {
        self.lock().get(id).cloned()
    }
    fn insert(&self, id: &str, session: Session) {
        self.lock().insert(id.to_string(), session);
    }
    fn remove(&self, id: &str) {
        self.lock().remove(id);
    }
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }
}

/// Removes the registry entry however the start command ends.
struct RegistryGuard<'a> {
    registry: &'a AssetHostSessions,
    id: &'a str,
}

impl Drop for RegistryGuard<'_> {
    fn drop(&mut self) {
        self.registry.remove(self.id);
    }
}

/// `asset_host_serve_connected`: the session is registered and usable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeConnected {
    pub request_id: String,
    pub pid: u32,
    pub pipe_name: String,
}
impl BackendEvent for AssetHostServeConnected {
    const NAME: &'static str = "asset_host_serve_connected";
}

/// `asset_host_serve_decision`: a validated `decisionRequest` frame from the host, raw. `request_id` is the session id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeDecision {
    pub request_id: String,
    pub decision_json: String,
}
impl BackendEvent for AssetHostServeDecision {
    const NAME: &'static str = "asset_host_serve_decision";
}

/// What a finished serve session reports: how the host exited after `shutdown`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeExit {
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
}

pub(crate) enum ServeEvent {
    Connected { pid: u32 },
    Decision(String),
}

/// Everything `serve_core` needs besides the connector and the cancel future.
pub(crate) struct ServeParams {
    pub(crate) command: ProcessCommand,
    pub(crate) executable: PathBuf,
    pub(crate) session_id: String,
    /// `\\.\pipe\<name>`, as shown in `ConnectionFailed`.
    pub(crate) pipe_path: String,
    pub(crate) connect_timeout: Duration,
    pub(crate) retry_delay: Duration,
}

pub(crate) fn pipe_path(pipe_name: &str) -> String {
    format!("\\\\.\\pipe\\{pipe_name}")
}

/// `serve --pipe <name> --parent-pid <pid>`, no stdin or stdout, stderr piped, no window, killed when dropped.
pub(crate) fn serve_command(executable: &Path, pipe_name: &str, parent_pid: u32) -> ProcessCommand {
    let args = vec![
        "serve".to_string(),
        "--pipe".to_string(),
        pipe_name.to_string(),
        "--parent-pid".to_string(),
        parent_pid.to_string(),
    ];
    let mut command = host_command(executable, &args, false);
    command.stdout(Stdio::null());
    command
}

/// The `ProcessExited` text of `bindChildProcess`.
pub(crate) fn process_exited(code: Option<i32>, signal: Option<&str>, stderr_tail: &str) -> CommandError {
    // JS `trim` also strips U+FEFF.
    let stderr = stderr_tail.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    let code = code.map_or_else(|| "null".to_string(), |code| code.to_string());
    client_error(
        "ProcessExited",
        format!(
            "WH3AssetHost exited unexpectedly (code {code}, signal {}).{}",
            signal.unwrap_or("none"),
            if stderr.is_empty() { String::new() } else { format!("\n{stderr}") }
        ),
    )
}

async fn kill_and_reap(child: &mut tokio::process::Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

enum ConnectPhase<P> {
    Cancelled,
    Exited(io::Result<std::process::ExitStatus>),
    Done(Result<P, Option<io::Error>>),
}

enum Running {
    Cancelled,
    Exited(io::Result<std::process::ExitStatus>),
    Closed,
}

/// The whole life of one serve session: spawn, connect, run, tear down. `connect` opens the pipe (once per attempt).
pub(crate) async fn serve_core<R, W, C, Fut>(
    params: ServeParams,
    registry: &AssetHostSessions,
    emit: Arc<dyn Fn(ServeEvent) + Send + Sync>,
    mut connect: C,
    cancel: impl Future<Output = ()>,
) -> Result<AssetHostServeExit, CommandError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
    C: FnMut() -> Fut,
    Fut: Future<Output = io::Result<(R, W)>>,
{
    tokio::pin!(cancel);
    let ServeParams { mut command, executable, session_id, pipe_path, connect_timeout, retry_delay } = params;
    let mut child = command.spawn().map_err(|error| {
        let spawn = spawn_error(&executable, &error);
        log::debug!("WH3AssetHost serve spawn failed: {}", spawn.message);
        client_error("ProcessError", "WH3AssetHost failed to start or run.")
    })?;
    let pid = child.id().ok_or_else(|| client_error("ProcessError", "WH3AssetHost failed to start or run."))?;
    let stderr_sink = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut stderr_task = child.stderr.take().map(|stderr| {
        let sink = stderr_sink.clone();
        tokio::spawn(async move { read_tail(stderr, MAX_STDERR_TAIL_CHARS, &sink).await })
    });
    // The stderr after the host exits: read to EOF within `STDERR_DRAIN_BOUND`, then the tail text.
    let finish_stderr = |task: &mut Option<tokio::task::JoinHandle<()>>| {
        let sink = stderr_sink.clone();
        let task = task.take();
        async move {
            if let Some(mut task) = task {
                let _ = tokio::time::timeout(STDERR_DRAIN_BOUND, &mut task).await;
                task.abort();
            }
            let bytes = sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
            tail_text(&bytes, MAX_STDERR_TAIL_CHARS)
        }
    };

    // Phase 1: connect, until the deadline, retrying every error (as Node does).
    let connect_loop = async {
        let deadline = Instant::now() + connect_timeout;
        let mut last_error: Option<io::Error> = None;
        while Instant::now() <= deadline {
            match connect().await {
                Ok(pair) => return Ok(pair),
                Err(error) => {
                    last_error = Some(error);
                    if Instant::now() >= deadline {
                        break;
                    }
                    tokio::time::sleep(retry_delay).await;
                }
            }
        }
        Err(last_error)
    };
    let phase = tokio::select! {
        biased;
        _ = &mut cancel => ConnectPhase::Cancelled,
        status = child.wait() => ConnectPhase::Exited(status),
        connected = connect_loop => ConnectPhase::Done(connected),
    };
    let (reader, writer) = match phase {
        ConnectPhase::Cancelled => {
            kill_and_reap(&mut child).await;
            return Err(CommandError::cancelled());
        }
        ConnectPhase::Exited(status) => {
            let (tail, cancelled) = tokio::join!(finish_stderr(&mut stderr_task), tokio::time::timeout(CANCEL_GRACE, &mut cancel));
            if cancelled.is_ok() {
                return Err(CommandError::cancelled());
            }
            return Err(match status {
                Ok(status) => {
                    let exit = exit_of(status);
                    process_exited(exit.code, exit.signal.as_deref(), &tail)
                }
                Err(_) => client_error("ProcessError", "WH3AssetHost failed to start or run."),
            });
        }
        ConnectPhase::Done(Err(last_error)) => {
            kill_and_reap(&mut child).await;
            if let Some(task) = stderr_task.take() {
                task.abort();
            }
            return Err(client_error(
                "ConnectionFailed",
                format!(
                    "Unable to connect to WH3AssetHost pipe '{pipe_path}'.{}",
                    last_error.map_or_else(String::new, |error| format!(" {error}"))
                ),
            ));
        }
        ConnectPhase::Done(Ok(pair)) => pair,
    };

    // Phase 2: connected. Register before announcing, remove on every exit path.
    let decision_emit = emit.clone();
    let session = Session::new(
        reader,
        writer,
        SessionOptions {
            on_decision: Arc::new(move |json| decision_emit(ServeEvent::Decision(json))),
            end_grace: PIPE_FAILURE_GRACE,
        },
    );
    registry.insert(&session_id, session.clone());
    let _registered = RegistryGuard { registry, id: &session_id };
    emit(ServeEvent::Connected { pid });

    let running = tokio::select! {
        biased;
        _ = &mut cancel => Running::Cancelled,
        status = child.wait() => Running::Exited(status),
        _ = session.closed() => Running::Closed,
    };
    let result = match running {
        Running::Cancelled => {
            session.dispose();
            kill_and_reap(&mut child).await;
            Err(CommandError::cancelled())
        }
        Running::Exited(status) => {
            let status = match status {
                Ok(status) => status,
                Err(error) => {
                    session.dispose();
                    return Err(CommandError::internal(format!("WH3AssetHost wait failed: {error}")));
                }
            };
            let exit = exit_of(status);
            let (tail, cancelled) =
                tokio::join!(finish_stderr(&mut stderr_task), tokio::time::timeout(CANCEL_GRACE, &mut cancel));
            if cancelled.is_ok() {
                // TypeScript killed the pid first and then disposed: a cancel, not an unexpected exit.
                session.dispose();
                return Err(CommandError::cancelled());
            }
            // An exit during `shutdown`, or after the session already ended, is expected.
            if session.is_connected() && !session.is_shutting_down() {
                session.fail(process_exited(exit.code, exit.signal.as_deref(), &tail));
            }
            tokio::select! {
                biased;
                _ = &mut cancel => {
                    session.dispose();
                    Err(CommandError::cancelled())
                }
                failure = session.closed() => match failure {
                    Some(error) => Err(error),
                    None => Ok(AssetHostServeExit { exit_code: exit.code, signal: exit.signal }),
                },
            }
        }
        Running::Closed => match session.closed().await {
            Some(error) => {
                kill_and_reap(&mut child).await;
                Err(error)
            }
            None => {
                // A clean `shutdown`: the host exits by itself.
                tokio::select! {
                    biased;
                    _ = &mut cancel => {
                        kill_and_reap(&mut child).await;
                        Err(CommandError::cancelled())
                    }
                    status = child.wait() => match status {
                        Ok(status) => {
                            let exit = exit_of(status);
                            Ok(AssetHostServeExit { exit_code: exit.code, signal: exit.signal })
                        }
                        Err(error) => Err(CommandError::internal(format!("WH3AssetHost wait failed: {error}"))),
                    },
                }
            }
        },
    };
    session.dispose();
    if let Some(task) = stderr_task.take() {
        task.abort();
    }
    result
}

#[cfg(windows)]
pub(crate) async fn open_pipe(
    path: &str,
) -> io::Result<(tokio::io::ReadHalf<tokio::net::windows::named_pipe::NamedPipeClient>, tokio::io::WriteHalf<tokio::net::windows::named_pipe::NamedPipeClient>)> {
    let client = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    Ok(tokio::io::split(client))
}

pub(crate) fn valid_pipe_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeStartArgs {
    pub executable_units: Vec<u16>,
    pub pipe_name: String,
    pub parent_pid: u32,
    pub connect_timeout_ms: u32,
    pub connect_retry_delay_ms: u32,
}

/// Starts `WH3AssetHost serve`, connects to its pipe and keeps the session until it ends. Needs a request id, which is
/// the session id used by `asset_host_serve_request` and `asset_host_serve_decide`. Windows only.
#[specta::specta]
pub async fn asset_host_serve_start(
    ctx: CommandContext,
    args: AssetHostServeStartArgs,
) -> Result<AssetHostServeExit, CommandError> {
    let Some(session_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args("asset_host_serve_start needs a request id"));
    };
    let executable = host_path(&args.executable_units)?;
    if !valid_pipe_name(&args.pipe_name) {
        return Err(CommandError::invalid_args("WH3AssetHost pipe name must match [A-Za-z0-9._-]+"));
    }
    if args.parent_pid == 0 {
        return Err(CommandError::invalid_args("WH3AssetHost parentPid must be a positive integer"));
    }
    #[cfg(not(windows))]
    {
        let _ = (session_id, executable);
        Err(client_error("UNSUPPORTED_PLATFORM", "WH3AssetHost serve mode requires Windows."))
    }
    #[cfg(windows)]
    {
        let path = pipe_path(&args.pipe_name);
        let params = ServeParams {
            command: serve_command(&executable, &args.pipe_name, args.parent_pid),
            executable,
            session_id: session_id.clone(),
            pipe_path: path.clone(),
            connect_timeout: Duration::from_millis(u64::from(args.connect_timeout_ms)),
            retry_delay: Duration::from_millis(u64::from(args.connect_retry_delay_ms.max(1))),
        };
        let emit_ctx = ctx.clone();
        let emit_id = session_id.clone();
        let pipe_name = args.pipe_name.clone();
        let emit: Arc<dyn Fn(ServeEvent) + Send + Sync> = Arc::new(move |event| match event {
            ServeEvent::Connected { pid } => emit_ctx.emit(&AssetHostServeConnected {
                request_id: emit_id.clone(),
                pid,
                pipe_name: pipe_name.clone(),
            }),
            ServeEvent::Decision(decision_json) => {
                emit_ctx.emit(&AssetHostServeDecision { request_id: emit_id.clone(), decision_json })
            }
        });
        let registry = &ctx.backend().shared.asset_host_sessions;
        serve_core(params, registry, emit, || open_pipe(&path), ctx.cancelled()).await
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeRequestArgs {
    pub session_id: String,
    pub command: String,
    /// A JSON object whose members follow the envelope; it must not contain `protocolVersion`, `requestId` or `command`.
    pub fields_json: String,
    pub timeout_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeRequestResult {
    /// The host's response frame, raw (`success:false` included); TypeScript builds its remote errors.
    pub response_json: String,
}

pub(crate) async fn serve_request(
    registry: &AssetHostSessions,
    args: AssetHostServeRequestArgs,
    cancel: impl Future<Output = ()>,
) -> Result<AssetHostServeRequestResult, CommandError> {
    if !REQUEST_COMMANDS.contains(&args.command.as_str()) {
        return Err(CommandError::invalid_args(format!("Unsupported WH3AssetHost command {:?}", args.command)));
    }
    let session = registry.get(&args.session_id).ok_or_else(not_connected)?;
    let timeout = Duration::from_millis(u64::from(args.timeout_ms));
    let call = async {
        if args.command == "shutdown" {
            // `shutdown` marks the session so the host's exit is expected, then closes the writer.
            if args.fields_json.trim() != "{}" {
                session.request("shutdown", &args.fields_json, timeout).await
            } else {
                session.shutdown(timeout).await?.ok_or_else(not_connected)
            }
        } else {
            session.request(&args.command, &args.fields_json, timeout).await
        }
    };
    tokio::select! {
        biased;
        _ = cancel => Err(CommandError::cancelled()),
        reply = call => reply.map(|response_json| AssetHostServeRequestResult { response_json }),
    }
}

/// Sends one request to a running serve session and returns the host's raw response frame. Main-only.
#[specta::specta]
pub async fn asset_host_serve_request(
    ctx: CommandContext,
    args: AssetHostServeRequestArgs,
) -> Result<AssetHostServeRequestResult, CommandError> {
    let registry = &ctx.backend().shared.asset_host_sessions;
    serve_request(registry, args, ctx.cancelled()).await
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeDecideArgs {
    pub session_id: String,
    pub decision_request_id: String,
    pub action: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostServeDecideResult {}

pub(crate) fn serve_decide(registry: &AssetHostSessions, args: &AssetHostServeDecideArgs) -> Result<(), CommandError> {
    // A session that is gone is not an error: the TypeScript client returns silently.
    match registry.get(&args.session_id) {
        Some(session) => session.decide(&args.decision_request_id, &args.action),
        None => Ok(()),
    }
}

/// Answers a host `decisionRequest` (`continueWithoutSkeleton`, anything else is `cancelExport`). Main-only.
#[specta::specta]
pub async fn asset_host_serve_decide(
    ctx: CommandContext,
    args: AssetHostServeDecideArgs,
) -> Result<AssetHostServeDecideResult, CommandError> {
    serve_decide(&ctx.backend().shared.asset_host_sessions, &args)?;
    Ok(AssetHostServeDecideResult {})
}

pub(crate) fn commands() -> Vec<Command> {
    collect_commands![asset_host_serve_start, asset_host_serve_request, asset_host_serve_decide]
}

#[cfg(test)]
#[path = "asset_host_serve_run_tests.rs"]
mod tests;
