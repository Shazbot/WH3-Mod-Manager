//! S14: one-shot `WH3AssetHost` runs (`optimize --request`, `optimize --check-dds`, `--version`, `check`) supervised
//! by the backend instead of Node `child_process`.
//!
//! `asset_host_run` spawns the host, announces its pid (`asset_host_started`), streams every stdout line that is a
//! JSON object as `asset_host_line` and reads stderr into a 16 KiB tail concurrently. It returns once both pipes are
//! drained and the child is reaped, so every event precedes the result. The last other non-empty stdout line is the
//! version text. Classifying the lines and the exit is the caller's job. Cancellation kills the
//! child. Serve mode and its pipe are not part of this command.
//!
//! Main-only: the executable must be an absolute `WH3AssetHost.exe` and the first argument a one-shot verb.
use std::future::Future;
use std::path::Path;
#[cfg(any(test, feature = "test-harness"))]
use std::path::PathBuf;
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, BufReader};
use tokio::process::Command as ProcessCommand;

#[cfg(any(test, feature = "test-harness"))]
use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::events::BackendEvent;
#[cfg(any(test, feature = "test-harness"))]
use crate::game_paths::path_from_units;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;
use crate::steam_worker::{exit_of, spawn_error};

#[cfg(any(test, feature = "test-harness"))]
const HOST_FILE_NAME: &str = "WH3AssetHost.exe";
const VERBS: [&str; 3] = ["optimize", "check", "--version"];
/// `MAX_STDERR_CHARS` of `hostRunner.ts`.
const MAX_STDERR_CHARS: usize = 16 * 1024;

#[cfg(any(test, feature = "test-harness"))]
/// The host started; `pid` is absent only if the platform cannot report it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostStarted {
    pub request_id: String,
    pub pid: Option<u32>,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for AssetHostStarted {
    const NAME: &'static str = "asset_host_started";
}

#[cfg(any(test, feature = "test-harness"))]
/// One stdout line that starts with `{` (after trimming), without its line ending; TypeScript parses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostLine {
    pub request_id: String,
    pub line_json: String,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for AssetHostLine {
    const NAME: &'static str = "asset_host_line";
}

/// How the host ended, plus what the one-shot modes need besides the JSON lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostExit {
    pub code: Option<i32>,
    pub signal: Option<String>,
    /// The last non-empty stdout line that is not a JSON object, trimmed (`--version` prints it).
    pub version_text: String,
    /// The last 16 Ki characters of stderr (lossy UTF-8).
    pub stderr_tail: String,
}

/// What `run_host` reports while the host runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum HostEvent {
    Started(Option<u32>),
    Line(String),
}

#[cfg(any(test, feature = "test-harness"))]
/// The absolute path of `WH3AssetHost.exe`; nothing else can be run through this main-only command.
pub(crate) fn host_path(units: &[u16]) -> Result<PathBuf, CommandError> {
    let path = path_from_units(units)
        .ok_or_else(|| CommandError::invalid_args("Invalid WH3AssetHost path"))?;
    let named = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            if cfg!(windows) {
                name.eq_ignore_ascii_case(HOST_FILE_NAME)
            } else {
                name == HOST_FILE_NAME
            }
        });
    if !path.is_absolute() || !named {
        return Err(CommandError::invalid_args(format!(
            "WH3AssetHost path must be an absolute {HOST_FILE_NAME}"
        )));
    }
    Ok(path)
}

pub(crate) fn check_verb(args: &[String]) -> Result<(), CommandError> {
    match args.first() {
        Some(verb) if VERBS.contains(&verb.as_str()) => Ok(()),
        _ => Err(CommandError::invalid_args(format!(
            "WH3AssetHost verb must be one of {}",
            VERBS.join(", ")
        ))),
    }
}

/// No stdin, piped stdout and stderr, no console window, killed when dropped. On Windows a low-priority run starts
/// at `BELOW_NORMAL_PRIORITY_CLASS`; on Unix `run_host` lowers it after the spawn.
pub(crate) fn host_command(executable: &Path, args: &[String], low_priority: bool) -> ProcessCommand {
    let mut command = ProcessCommand::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    whmm_core::host_env::restore(command.as_std_mut());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        let mut flags = CREATE_NO_WINDOW;
        if low_priority {
            flags |= BELOW_NORMAL_PRIORITY_CLASS;
        }
        command.creation_flags(flags);
    }
    let _ = low_priority;
    command
}

#[cfg(unix)]
fn lower_priority(pid: u32) {
    // Best effort, like `os.setPriority` in a try block: a host that cannot be lowered still runs.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, 10);
    }
}

/// Reads `stdout` to its end, handing each line (a last one without `\n` included) to `on_line`.
async fn drain_stdout<R: AsyncRead + Unpin>(
    stdout: R,
    version_text: &mut String,
    mut on_event: impl FnMut(HostEvent),
) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) => return,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buffer);
                let line = line.strip_suffix('\n').unwrap_or(&line);
                let line = line.strip_suffix('\r').unwrap_or(line);
                let trimmed = line.trim();
                if trimmed.starts_with('{') {
                    on_event(HostEvent::Line(line.to_string()));
                } else if !trimmed.is_empty() {
                    *version_text = trimmed.to_string();
                }
            }
            Err(error) => {
                log::warn!("WH3AssetHost stdout read failed: {error}");
                return;
            }
        }
    }
}

/// Reads `stderr` to its end into `sink`, keeping only a bounded byte tail (enough for `max_chars` characters).
pub(crate) async fn read_tail<R: AsyncRead + Unpin>(
    mut stderr: R,
    max_chars: usize,
    sink: &std::sync::Mutex<Vec<u8>>,
) {
    let keep_bytes = max_chars * 4;
    let mut chunk = [0u8; 8192];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) => break,
            Ok(read) => {
                let mut tail = sink.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > keep_bytes * 2 {
                    let excess = tail.len() - keep_bytes;
                    tail.drain(..excess);
                }
            }
            Err(error) => {
                log::warn!("WH3AssetHost stderr read failed: {error}");
                break;
            }
        }
    }
}

/// The last `max_chars` characters of `bytes`, lossy UTF-8.
pub(crate) fn tail_text(bytes: &[u8], max_chars: usize) -> String {
    let keep_bytes = max_chars * 4;
    let mut tail = bytes;
    if tail.len() > keep_bytes {
        tail = &tail[tail.len() - keep_bytes..];
    }
    // Skip the bytes of a character the cut split.
    let start = tail.iter().position(|b| (b & 0xC0) != 0x80).unwrap_or(tail.len());
    let text = String::from_utf8_lossy(&tail[start..]);
    let count = text.chars().count();
    if count > max_chars {
        text.chars().skip(count - max_chars).collect()
    } else {
        text.into_owned()
    }
}

/// The last `max_chars` characters of everything read, lossy UTF-8. Only a bounded byte tail is kept.
async fn drain_stderr<R: AsyncRead + Unpin>(stderr: R, max_chars: usize) -> String {
    let sink = std::sync::Mutex::new(Vec::new());
    read_tail(stderr, max_chars, &sink).await;
    let bytes = sink.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    tail_text(&bytes, max_chars)
}

/// Spawns `command`, reports its events, drains both pipes and reaps it. Dropping the future kills the child
/// (`kill_on_drop`); `cancel` resolving kills it and waits for it before returning `CANCELLED`.
pub(crate) async fn run_host(
    mut command: ProcessCommand,
    executable: &Path,
    low_priority: bool,
    mut on_event: impl FnMut(HostEvent),
    cancel: impl Future<Output = ()>,
) -> Result<AssetHostExit, CommandError> {
    let mut child = command
        .spawn()
        .map_err(|error| spawn_error(executable, &error))?;
    let pid = child.id();
    #[cfg(unix)]
    if let (true, Some(pid)) = (low_priority, pid) {
        lower_priority(pid);
    }
    let _ = low_priority;
    on_event(HostEvent::Started(pid));
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let mut version_text = String::new();
    let run = async {
        let out = async {
            if let Some(stdout) = stdout {
                drain_stdout(stdout, &mut version_text, &mut on_event).await;
            }
        };
        let err = async {
            match stderr {
                Some(stderr) => drain_stderr(stderr, MAX_STDERR_CHARS).await,
                None => String::new(),
            }
        };
        let ((), stderr_tail) = tokio::join!(out, err);
        let status = child.wait().await;
        (status, stderr_tail)
    };
    let finished = tokio::select! {
        finished = run => Some(finished),
        _ = cancel => None,
    };
    match finished {
        Some((Ok(status), stderr_tail)) => {
            let exit = exit_of(status);
            Ok(AssetHostExit {
                code: exit.code,
                signal: exit.signal,
                version_text,
                stderr_tail,
            })
        }
        Some((Err(error), _)) => Err(CommandError::internal(format!(
            "WH3AssetHost wait failed: {error}"
        ))),
        None => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(CommandError::cancelled())
        }
    }
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetHostRunArgs {
    pub executable_units: Vec<u16>,
    /// The host's command line: a verb (`optimize`, `check` or `--version`) and its options.
    pub args: Vec<String>,
    pub low_priority: bool,
}

#[cfg(any(test, feature = "test-harness"))]
/// Runs one WH3AssetHost invocation until it exits; needs a request id (events and cancellation are scoped to it).
#[specta::specta]
pub async fn asset_host_run(
    ctx: CommandContext,
    args: AssetHostRunArgs,
) -> Result<AssetHostExit, CommandError> {
    let Some(request_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args(
            "asset_host_run needs a request id",
        ));
    };
    let executable = host_path(&args.executable_units)?;
    check_verb(&args.args)?;
    let command = host_command(&executable, &args.args, args.low_priority);
    let emit_ctx = ctx.clone();
    run_host(
        command,
        &executable,
        args.low_priority,
        move |event| match event {
            HostEvent::Started(pid) => emit_ctx.emit(&AssetHostStarted {
                request_id: request_id.clone(),
                pid,
            }),
            HostEvent::Line(line_json) => emit_ctx.emit(&AssetHostLine {
                request_id: request_id.clone(),
                line_json,
            }),
        },
        ctx.cancelled(),
    )
    .await
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![asset_host_run]
}

#[cfg(test)]
#[path = "asset_host_run_tests.rs"]
mod tests;
