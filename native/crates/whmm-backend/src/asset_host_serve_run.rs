//! WH3AssetHost serve process, transport and session core used internally by the asset-host manager.
//!
//! Everything except the pipe itself (`open_pipe`, `cfg(windows)`) is generic over the connector, so the process and
//! session logic is tested on every platform. The connector is the named pipe on Windows and the loopback listener of
//! `asset_host_loopback` elsewhere, where the host may also run under Proton (`own_group`).
use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::Command as ProcessCommand;

use crate::asset_host_run::{host_command, read_tail, tail_text};
use crate::asset_host_serve::{Session, SessionOptions};
use crate::error::CommandError;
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
/// The `end_grace` of a session that nothing delays the process exit of. How long the session reader waits after a pipe EOF or error before failing itself, so a child exit (observed by the
/// watcher, with the stderr tail) wins over the pipe breaking at the same moment. Covers the drain bound plus slack.
pub(crate) const PIPE_FAILURE_GRACE: Duration = Duration::from_millis(800);
fn client_error(code: &str, message: impl Into<String>) -> CommandError {
    CommandError::new(code, message)
}

/// Live manager-owned serve sessions, keyed by the manager's private launch ID.
#[derive(Default)]
pub(crate) struct AssetHostSessions {
    sessions: Mutex<HashMap<String, Session>>,
}

impl AssetHostSessions {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Session>> {
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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

/// Host exit information retained for the manager's internal launcher task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ServeExit {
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
    /// Where the connection is awaited, as shown in `ConnectionFailed`.
    pub(crate) endpoint: String,
    pub(crate) connect_timeout: Duration,
    pub(crate) retry_delay: Duration,
    /// How long a broken connection waits for the process exit to explain it.
    pub(crate) end_grace: Duration,
    /// The host runs in a process group of its own (Protontricks and Wine start many processes): it is stopped as a
    /// group, its stdout is kept for failure messages and the run counts towards the ones a game launch waits for.
    pub(crate) own_group: bool,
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
pub(crate) fn process_exited(
    code: Option<i32>,
    signal: Option<&str>,
    stderr_tail: &str,
) -> CommandError {
    let stderr = whmm_core::js::js_trim(stderr_tail);
    let code = code.map_or_else(|| "null".to_string(), |code| code.to_string());
    client_error(
        "ProcessExited",
        format!(
            "WH3AssetHost exited unexpectedly (code {code}, signal {}).{}",
            signal.unwrap_or("none"),
            if stderr.is_empty() {
                String::new()
            } else {
                format!("\n{stderr}")
            }
        ),
    )
}

/// The host process, or the launcher of its group.
struct HostProcess {
    child: tokio::process::Child,
    #[cfg(unix)]
    group: Option<crate::asset_host_proton::Group>,
}

impl HostProcess {
    async fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        let status = self.child.wait().await;
        #[cfg(unix)]
        if let Some(group) = &mut self.group {
            group.done = true;
        }
        status
    }

    async fn kill_and_reap(&mut self) {
        #[cfg(unix)]
        if let Some(group) = &mut self.group {
            crate::asset_host_proton::stop(group, &mut self.child).await;
            return;
        }
        let _ = self.child.start_kill();
        let _ = self.child.wait().await;
    }
}

/// The last lines of stdout, which only a group run keeps (Protontricks prints its own errors there).
const MAX_STDOUT_LINES: usize = 5;

async fn read_last_lines(stdout: tokio::process::ChildStdout, lines: &Mutex<Vec<String>>) {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let line = String::from_utf8_lossy(&buffer).trim().to_string();
        if !line.is_empty() {
            let mut lines = lines.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            if lines.len() == MAX_STDOUT_LINES {
                lines.remove(0);
            }
            lines.push(line);
        }
    }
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
) -> Result<ServeExit, CommandError>
where
    R: AsyncRead + Send + Unpin + 'static,
    W: AsyncWrite + Send + Unpin + 'static,
    C: FnMut() -> Fut,
    Fut: Future<Output = io::Result<(R, W)>>,
{
    tokio::pin!(cancel);
    let ServeParams {
        mut command,
        executable,
        session_id,
        endpoint,
        connect_timeout,
        retry_delay,
        end_grace,
        own_group,
    } = params;
    #[cfg(unix)]
    if own_group {
        command.process_group(0);
        command.stdout(Stdio::piped());
    }
    let mut child = command.spawn().map_err(|error| {
        let spawn = spawn_error(&executable, &error);
        log::debug!("WH3AssetHost serve spawn failed: {}", spawn.message);
        client_error("ProcessError", "WH3AssetHost failed to start or run.")
    })?;
    let pid = child
        .id()
        .ok_or_else(|| client_error("ProcessError", "WH3AssetHost failed to start or run."))?;
    let stdout_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let stdout_task = child.stdout.take().map(|stdout| {
        let lines = stdout_lines.clone();
        tokio::spawn(async move { read_last_lines(stdout, &lines).await })
    });
    let stderr_sink = Arc::new(Mutex::new(Vec::<u8>::new()));
    let mut stderr_task = child.stderr.take().map(|stderr| {
        let sink = stderr_sink.clone();
        tokio::spawn(async move { read_tail(stderr, MAX_STDERR_TAIL_CHARS, &sink).await })
    });
    // The stderr after the host exits: read to EOF within `STDERR_DRAIN_BOUND`, then the tail text.
    let finish_stderr = |task: &mut Option<tokio::task::JoinHandle<()>>| {
        let sink = stderr_sink.clone();
        let stdout_lines = stdout_lines.clone();
        let task = task.take();
        async move {
            if let Some(mut task) = task {
                let _ = tokio::time::timeout(STDERR_DRAIN_BOUND, &mut task).await;
                task.abort();
            }
            let bytes = sink
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            let tail = tail_text(&bytes, MAX_STDERR_TAIL_CHARS);
            if !own_group {
                return tail;
            }
            let stdout = stdout_lines.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
            crate::asset_host_proton::failure_tail(&tail, &stdout)
        }
    };
    let mut process = HostProcess {
        #[cfg(unix)]
        group: own_group.then(|| {
            crate::asset_host_proton::Group::new(libc::pid_t::try_from(pid).unwrap_or(0))
        }),
        child,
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
        status = process.wait() => ConnectPhase::Exited(status),
        connected = connect_loop => ConnectPhase::Done(connected),
    };
    let (reader, writer) = match phase {
        ConnectPhase::Cancelled => {
            process.kill_and_reap().await;
            return Err(CommandError::cancelled());
        }
        ConnectPhase::Exited(status) => {
            let (tail, cancelled) = tokio::join!(
                finish_stderr(&mut stderr_task),
                tokio::time::timeout(CANCEL_GRACE, &mut cancel)
            );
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
            process.kill_and_reap().await;
            // Under Proton the output is the only clue why nothing connected.
            let mut message = format!(
                "Unable to connect to WH3AssetHost {endpoint}.{}",
                last_error.map_or_else(String::new, |error| format!(" {error}"))
            );
            if own_group {
                let tail = finish_stderr(&mut stderr_task).await;
                if !tail.trim().is_empty() {
                    message = format!("{message}\n{}", tail.trim());
                }
            } else if let Some(task) = stderr_task.take() {
                task.abort();
            }
            return Err(client_error("ConnectionFailed", message));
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
            end_grace,
        },
    );
    registry.insert(&session_id, session.clone());
    let _registered = RegistryGuard {
        registry,
        id: &session_id,
    };
    emit(ServeEvent::Connected { pid });

    let running = tokio::select! {
        biased;
        _ = &mut cancel => Running::Cancelled,
        status = process.wait() => Running::Exited(status),
        _ = session.closed() => Running::Closed,
    };
    let result = match running {
        Running::Cancelled => {
            session.dispose();
            process.kill_and_reap().await;
            Err(CommandError::cancelled())
        }
        Running::Exited(status) => {
            let status = match status {
                Ok(status) => status,
                Err(error) => {
                    session.dispose();
                    return Err(CommandError::internal(format!(
                        "WH3AssetHost wait failed: {error}"
                    )));
                }
            };
            let exit = exit_of(status);
            let (tail, cancelled) = tokio::join!(
                finish_stderr(&mut stderr_task),
                tokio::time::timeout(CANCEL_GRACE, &mut cancel)
            );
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
                    None => Ok(ServeExit { exit_code: exit.code, signal: exit.signal }),
                },
            }
        }
        Running::Closed => match session.closed().await {
            Some(error) => {
                process.kill_and_reap().await;
                Err(error)
            }
            None => {
                // A clean `shutdown`: the host exits by itself.
                tokio::select! {
                    biased;
                    _ = &mut cancel => {
                        process.kill_and_reap().await;
                        Err(CommandError::cancelled())
                    }
                    status = process.wait() => match status {
                        Ok(status) => {
                            let exit = exit_of(status);
                            Ok(ServeExit { exit_code: exit.code, signal: exit.signal })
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
    if let Some(task) = stdout_task {
        task.abort();
    }
    result
}

#[cfg(windows)]
pub(crate) async fn open_pipe(
    path: &str,
) -> io::Result<(
    tokio::io::ReadHalf<tokio::net::windows::named_pipe::NamedPipeClient>,
    tokio::io::WriteHalf<tokio::net::windows::named_pipe::NamedPipeClient>,
)> {
    let client = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    Ok(tokio::io::split(client))
}

#[cfg(test)]
const REQUEST_COMMANDS: &[&str] = &[
    "hello",
    "initialize",
    "getAnimationCatalog",
    "exportModel",
    "exportModelBatch",
    "exportAnimations",
    "exportPaintedVariant",
    "shutdown",
];

#[cfg(test)]
fn valid_pipe_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct AssetHostServeRequestArgs {
    session_id: String,
    command: String,
    fields_json: String,
    timeout_ms: u32,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
struct AssetHostServeRequestResult {
    response_json: String,
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct AssetHostServeDecideArgs {
    session_id: String,
    decision_request_id: String,
    action: String,
}

#[cfg(test)]
fn not_connected() -> CommandError {
    client_error("NotConnected", "WH3AssetHost is not connected.")
}

#[cfg(test)]
async fn serve_request(
    registry: &AssetHostSessions,
    args: AssetHostServeRequestArgs,
    cancel: impl Future<Output = ()>,
) -> Result<AssetHostServeRequestResult, CommandError> {
    if !REQUEST_COMMANDS.contains(&args.command.as_str()) {
        return Err(CommandError::invalid_args(format!(
            "Unsupported WH3AssetHost command {:?}",
            args.command
        )));
    }
    let session = registry.get(&args.session_id).ok_or_else(not_connected)?;
    let timeout = Duration::from_millis(u64::from(args.timeout_ms));
    let call = async {
        if args.command == "shutdown" && args.fields_json.trim() == "{}" {
            session.shutdown(timeout).await?.ok_or_else(not_connected)
        } else {
            session
                .request(&args.command, &args.fields_json, timeout)
                .await
        }
    };
    tokio::select! {
        biased;
        _ = cancel => Err(CommandError::cancelled()),
        reply = call => reply.map(|response_json| AssetHostServeRequestResult { response_json }),
    }
}

#[cfg(test)]
fn serve_decide(
    registry: &AssetHostSessions,
    args: &AssetHostServeDecideArgs,
) -> Result<(), CommandError> {
    match registry.get(&args.session_id) {
        Some(session) => session.decide(&args.decision_request_id, &args.action),
        None => Ok(()),
    }
}

#[cfg(test)]
#[path = "asset_host_serve_run_tests.rs"]
mod tests;

#[cfg(test)]
mod js_alignment_tests {
    use super::*;

    #[test]
    fn the_stderr_tail_is_trimmed_like_javascript() {
        let error = process_exited(Some(1), None, " boom\u{85}\n");
        assert!(error.message.ends_with("\nboom\u{85}"), "{:?}", error.message);
    }
}
