//! S13: the Steam sidecar (`whmm-steam`) run from the backend instead of Node `child_process`.
//!
//! `steam_worker_run` spawns one sidecar with the `sub.js` argument list, streams each stdout envelope
//! (`{"msg": …}` per line) as a `steam_worker_message` event and resolves with the exit code and signal once
//! stdout is drained, so every message precedes the exit, as the S6-4 adapter guaranteed. Cancellation kills
//! the child. `steam_download_wait_start` owns the download-wait poll that `index.ts` ran every 3.5 s: it keeps
//! the waited-for Workshop IDs, drops the ones whose `<content>/<id>` folder has a pack, and runs one
//! `download` sidecar for the rest (never for an empty list, never two at a time).
//!
//! Both commands are main-only: the executable path must be an absolute `whmm-steam(.exe)` file.
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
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

#[cfg(any(test, feature = "test-harness"))]
#[cfg(windows)]
const SIDECAR_FILE_NAME: &str = "whmm-steam.exe";
#[cfg(not(windows))]
const SIDECAR_FILE_NAME: &str = "whmm-steam";

/// Same cap as `reportProtocolFailure` (`line.slice(0, 512)`, UTF-16 units).
const PROTOCOL_LINE_LIMIT_UTF16: usize = 512;
const INVALID_ENVELOPE: &str = "expected a JSON object with a \"msg\" field";

// ---------------------------------------------------------------------------------------------------------------
// Events

#[cfg(any(test, feature = "test-harness"))]
/// One message of a running sidecar. `msgJson` is the envelope's `msg` value, byte for byte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkerMessage {
    pub request_id: String,
    pub msg_json: String,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for SteamWorkerMessage {
    const NAME: &'static str = "steam_worker_message";
}

#[cfg(any(test, feature = "test-harness"))]
/// A stdout line that is not a `{"msg": …}` envelope; `line` is cut to 512 UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkerProtocolError {
    pub request_id: String,
    pub line: String,
    pub error: String,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for SteamWorkerProtocolError {
    const NAME: &'static str = "steam_worker_protocol_error";
}

#[cfg(any(test, feature = "test-harness"))]
/// The wait set changed: `readyIds` now have a pack and left the set, `pendingIds` is what is still waited for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamDownloadWaitUpdate {
    pub request_id: String,
    pub ready_ids: Vec<String>,
    pub pending_ids: Vec<String>,
}
#[cfg(any(test, feature = "test-harness"))]
impl BackendEvent for SteamDownloadWaitUpdate {
    const NAME: &'static str = "steam_download_wait_update";
}

// ---------------------------------------------------------------------------------------------------------------
// Lines

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SidecarLine {
    Message(String),
    Invalid { line: String, error: String },
}

fn truncate_utf16(text: &str, limit: usize) -> String {
    let mut units = 0;
    let mut end = 0;
    for (index, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > limit {
            break;
        }
        end = index + ch.len_utf8();
    }
    text[..end].to_string()
}

/// One stdout line without its `\n`. A trailing `\r` is dropped and an empty line is skipped, as in
/// `adaptSteamSidecarChild`. Invalid UTF-8 is replaced, as Node's `toString("utf8")` does.
pub(crate) fn parse_line(bytes: &[u8]) -> Option<SidecarLine> {
    let bytes = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    if bytes.is_empty() {
        return None;
    }
    let line = String::from_utf8_lossy(bytes);
    let invalid = |error: String| SidecarLine::Invalid {
        line: truncate_utf16(&line, PROTOCOL_LINE_LIMIT_UTF16),
        error,
    };
    // A map keeps the last duplicate key, as `JSON.parse` does.
    match serde_json::from_str::<HashMap<String, Box<RawValue>>>(&line) {
        Ok(mut envelope) => match envelope.remove("msg") {
            Some(msg) => Some(SidecarLine::Message(msg.get().to_string())),
            None => Some(invalid(INVALID_ENVELOPE.to_string())),
        },
        Err(error) if error.is_data() => Some(invalid(INVALID_ENVELOPE.to_string())),
        Err(error) => Some(invalid(error.to_string())),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Process

/// How the sidecar ended: Node's `exit(code, signal)` pair.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkerExit {
    pub code: Option<i32>,
    pub signal: Option<String>,
}

pub(crate) fn exit_of(status: std::process::ExitStatus) -> SteamWorkerExit {
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return SteamWorkerExit {
                code: None,
                signal: Some(signal_name(signal)),
            };
        }
    }
    SteamWorkerExit {
        code: status.code(),
        signal: None,
    }
}

#[cfg(unix)]
fn signal_name(signal: i32) -> String {
    match signal {
        1 => "SIGHUP".into(),
        2 => "SIGINT".into(),
        3 => "SIGQUIT".into(),
        4 => "SIGILL".into(),
        6 => "SIGABRT".into(),
        7 => "SIGBUS".into(),
        8 => "SIGFPE".into(),
        9 => "SIGKILL".into(),
        11 => "SIGSEGV".into(),
        13 => "SIGPIPE".into(),
        15 => "SIGTERM".into(),
        other => format!("SIG{other}"),
    }
}

/// Node's `spawn <file> <errno>` message, so the `error` event reads as before.
pub(crate) fn spawn_error(executable: &Path, error: &std::io::Error) -> CommandError {
    let code = match error.kind() {
        std::io::ErrorKind::NotFound => "ENOENT".to_string(),
        std::io::ErrorKind::PermissionDenied => "EACCES".to_string(),
        _ => error
            .raw_os_error()
            .map(|code| format!("errno {code}"))
            .unwrap_or_else(|| error.to_string()),
    };
    CommandError::new(
        "SPAWN_FAILED",
        format!("spawn {} {code}", executable.display()),
    )
}

/// The parent's stderr for the child. Node marks its stdio descriptors close-on-exec, so `Stdio::inherit()` would
/// leave the child without fd 2; a duplicate is `dup2`-ed onto fd 2 in the child, which clears the flag.
fn inherited_stderr() -> Stdio {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        if let Ok(fd) = std::io::stderr().as_fd().try_clone_to_owned() {
            return Stdio::from(fd);
        }
    }
    Stdio::inherit()
}

/// Builds the sidecar command: no stdin, piped stdout, inherited stderr, no console window, killed when dropped.
/// On Linux the executable's folder leads `LD_LIBRARY_PATH` so `libsteam_api.so` beside it is found even without
/// the build's `$ORIGIN` rpath.
pub(crate) fn sidecar_command(executable: &Path, args: &[String]) -> ProcessCommand {
    let mut command = ProcessCommand::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(inherited_stderr())
        .kill_on_drop(true);
    whmm_core::host_env::restore(command.as_std_mut());
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(target_os = "linux")]
    if let Some(folder) = executable.parent() {
        let mut value = std::ffi::OsString::from(folder);
        if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
            value.push(":");
            value.push(existing);
        }
        command.env("LD_LIBRARY_PATH", value);
    }
    command
}

/// Reads `stdout` to its end, handing each line (a last one without `\n` included) to `on_line`.
async fn drain_lines<R: AsyncRead + Unpin>(stdout: R, mut on_line: impl FnMut(SidecarLine)) {
    let mut reader = BufReader::new(stdout);
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer).await {
            Ok(0) => return,
            Ok(_) => {
                let line = buffer.strip_suffix(b"\n").unwrap_or(&buffer);
                if let Some(line) = parse_line(line) {
                    on_line(line);
                }
            }
            Err(error) => {
                log::warn!("Steam sidecar stdout read failed: {error}");
                return;
            }
        }
    }
}

/// Spawns `command`, streams its lines, drains stdout and waits. Dropping the future kills the child
/// (`kill_on_drop`); `cancel` resolving kills it and waits for it before returning `CANCELLED`.
pub(crate) async fn run_process(
    mut command: ProcessCommand,
    executable: &Path,
    on_line: impl FnMut(SidecarLine),
    cancel: impl Future<Output = ()>,
) -> Result<SteamWorkerExit, CommandError> {
    let mut child = command
        .spawn()
        .map_err(|error| spawn_error(executable, &error))?;
    let stdout = child.stdout.take();
    let run = async {
        if let Some(stdout) = stdout {
            drain_lines(stdout, on_line).await;
        }
        child.wait().await
    };
    let status = tokio::select! {
        status = run => Some(status),
        _ = cancel => None,
    };
    match status {
        Some(Ok(status)) => Ok(exit_of(status)),
        Some(Err(error)) => Err(CommandError::internal(format!(
            "Steam sidecar wait failed: {error}"
        ))),
        None => {
            let _ = child.start_kill();
            let _ = child.wait().await;
            Err(CommandError::cancelled())
        }
    }
}

/// The sidecars this app has running, so that quitting can end one that hangs. Each is ended through its own child
/// handle, never by name.
#[derive(Clone, Default)]
pub(crate) struct Sidecars {
    /// The grace period, once the app is quitting.
    ending: Arc<tokio::sync::watch::Sender<Option<Duration>>>,
    running: Arc<tokio::sync::watch::Sender<usize>>,
}

struct Running(Arc<tokio::sync::watch::Sender<usize>>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

impl Sidecars {
    /// [`run_process`], with the child also killed when it outlives the grace period of [`Sidecars::end`].
    pub(crate) async fn run(
        &self,
        command: ProcessCommand,
        executable: &Path,
        on_line: impl FnMut(SidecarLine),
        cancel: impl Future<Output = ()>,
    ) -> Result<SteamWorkerExit, CommandError> {
        self.running.send_modify(|count| *count += 1);
        let _running = Running(self.running.clone());
        let mut ending = self.ending.subscribe();
        let overdue = async move {
            let grace = ending.wait_for(Option::is_some).await.ok().and_then(|grace| *grace);
            match grace {
                Some(grace) => tokio::time::sleep(grace).await,
                None => std::future::pending().await,
            }
        };
        let stop = async {
            tokio::select! {
                () = cancel => {}
                () = overdue => {}
            }
        };
        run_process(command, executable, on_line, stop).await
    }

    /// The app is quitting: running sidecars get `grace` to finish, then they are killed. Returns when none is left.
    pub(crate) async fn end(&self, grace: Duration) {
        self.ending.send_replace(Some(grace));
        let mut running = self.running.subscribe();
        let _ = tokio::time::timeout(grace + Duration::from_secs(1), running.wait_for(|count| *count == 0)).await;
    }
}

#[cfg(any(test, feature = "test-harness"))]
/// The path must be absolute and name the sidecar, so this main-only command never runs another program.
pub(crate) fn sidecar_path(units: &[u16]) -> Result<PathBuf, CommandError> {
    let path = path_from_units(units)
        .ok_or_else(|| CommandError::invalid_args("Invalid Steam sidecar path"))?;
    let named = path
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| {
            if cfg!(windows) {
                name.eq_ignore_ascii_case(SIDECAR_FILE_NAME)
            } else {
                name == SIDECAR_FILE_NAME
            }
        });
    if !path.is_absolute() || !named {
        return Err(CommandError::invalid_args(format!(
            "Steam sidecar path must be an absolute {SIDECAR_FILE_NAME}"
        )));
    }
    Ok(path)
}

// ---------------------------------------------------------------------------------------------------------------
// steam_worker_run

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamWorkerRunArgs {
    pub executable_units: Vec<u16>,
    /// The `sub.js` arguments after the script: app id, mode, mode arguments.
    pub args: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
/// Runs one Steam sidecar until it exits; needs a request id (events and cancellation are scoped to it).
#[specta::specta]
pub async fn steam_worker_run(
    ctx: CommandContext,
    args: SteamWorkerRunArgs,
) -> Result<SteamWorkerExit, CommandError> {
    let Some(request_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args(
            "steam_worker_run needs a request id",
        ));
    };
    let executable = sidecar_path(&args.executable_units)?;
    let command = sidecar_command(&executable, &args.args);
    let emit_ctx = ctx.clone();
    let sidecars = ctx.backend().shared.app.sidecars.clone();
    sidecars.run(
        command,
        &executable,
        move |line| match line {
            SidecarLine::Message(msg_json) => emit_ctx.emit(&SteamWorkerMessage {
                request_id: request_id.clone(),
                msg_json,
            }),
            SidecarLine::Invalid { line, error } => emit_ctx.emit(&SteamWorkerProtocolError {
                request_id: request_id.clone(),
                line,
                error,
            }),
        },
        ctx.cancelled(),
    )
    .await
}

// ---------------------------------------------------------------------------------------------------------------
// Download wait

#[cfg(any(test, feature = "test-harness"))]
/// Waited-for IDs per running `steam_download_wait_start`, keyed by its request id.
#[derive(Default)]
pub(crate) struct DownloadWaits {
    sets: Mutex<HashMap<String, Arc<Mutex<Vec<String>>>>>,
}

#[cfg(any(test, feature = "test-harness"))]
impl DownloadWaits {
    fn entry(&self, request_id: &str) -> Arc<Mutex<Vec<String>>> {
        let mut sets = self
            .sets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sets.entry(request_id.to_string()).or_default().clone()
    }
    fn remove(&self, request_id: &str) {
        let mut sets = self
            .sets
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        sets.remove(request_id);
    }
}

#[cfg(any(test, feature = "test-harness"))]
fn is_workshop_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.bytes().all(|b| b.is_ascii_digit())
}

/// Appends the IDs not yet in `set`, in order.
pub(crate) fn add_ids(set: &mut Vec<String>, ids: &[String]) {
    for id in ids {
        if !set.contains(id) {
            set.push(id.clone());
        }
    }
}

/// `globSync("*.pack", { cwd: <content>/<id> }).length > 0`: a direct entry (file or folder) named `*.pack`,
/// not a dot entry; the extension is case-insensitive on Windows, as glob's `nocase` default is there.
pub(crate) fn has_pack(folder: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with('.') || name.len() <= ".pack".len() {
            return false;
        }
        let extension = &name[name.len() - ".pack".len()..];
        if cfg!(windows) {
            extension.eq_ignore_ascii_case(".pack")
        } else {
            extension == ".pack"
        }
    })
}

/// Splits `ids` into (ready, missing) by `has_pack(<content>/<id>)`.
pub(crate) fn partition_ready(content_folder: &Path, ids: &[String]) -> (Vec<String>, Vec<String>) {
    ids.iter()
        .cloned()
        .partition(|id| has_pack(&content_folder.join(id)))
}

pub(crate) type DownloadFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
/// Runs one `download` sidecar for the given argument list; dropping the future kills it.
pub(crate) type DownloadRunner = Arc<dyn Fn(Vec<String>) -> DownloadFuture + Send + Sync>;

pub(crate) fn real_runner(executable: PathBuf, sidecars: Sidecars) -> DownloadRunner {
    Arc::new(move |args: Vec<String>| {
        let (executable, sidecars) = (executable.clone(), sidecars.clone());
        Box::pin(async move {
            let command = sidecar_command(&executable, &args);
            let result = sidecars.run(command, &executable, |_| {}, std::future::pending::<()>()).await;
            match result {
                Ok(SteamWorkerExit { code: Some(0), .. }) => {}
                Ok(exit) => log::warn!("Steam download worker exited unexpectedly ({exit:?})"),
                Err(error) => {
                    log::error!("Steam download worker failed to start: {}", error.message)
                }
            }
        })
    })
}

/// The poll loop, separated from the command for tests. Returns when `cancel` resolves.
pub(crate) async fn download_wait_loop(
    set: Arc<Mutex<Vec<String>>>,
    content_folder: PathBuf,
    app_id: String,
    interval: Duration,
    backend: crate::Backend,
    runner: DownloadRunner,
    mut on_update: impl FnMut(Vec<String>, Vec<String>),
    cancel: impl Future<Output = ()>,
) {
    tokio::pin!(cancel);
    let mut in_flight: Option<tokio::task::JoinHandle<()>> = None;
    loop {
        tokio::select! {
            _ = &mut cancel => break,
            _ = tokio::time::sleep(interval) => {}
        }
        let ids = set
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if ids.is_empty() {
            continue;
        }
        let folder = content_folder.clone();
        let checked = ids.clone();
        let Ok((ready, missing)) = backend
            .spawn_cpu(move || partition_ready(&folder, &checked))
            .await
        else {
            continue;
        };
        if !ready.is_empty() {
            let pending = {
                let mut set = set.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                set.retain(|id| !ready.contains(id));
                set.clone()
            };
            on_update(ready, pending);
        }
        if missing.is_empty() || in_flight.as_ref().is_some_and(|task| !task.is_finished()) {
            continue;
        }
        let args = vec![app_id.clone(), "download".to_string(), missing.join(";")];
        in_flight = Some(tokio::spawn(runner(args)));
    }
    if let Some(task) = in_flight {
        // Aborting drops the runner future, and `kill_on_drop` kills its child.
        task.abort();
        let _ = task.await;
    }
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamDownloadWaitStartArgs {
    pub executable_units: Vec<u16>,
    pub app_id: String,
    pub content_folder_units: Vec<u16>,
    pub interval_ms: u32,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamDownloadWaitStartResult {}

#[cfg(any(test, feature = "test-harness"))]
/// Polls the waited-for Workshop IDs until cancelled; needs a request id, which `steam_download_wait_add` names.
#[specta::specta]
pub async fn steam_download_wait_start(
    ctx: CommandContext,
    args: SteamDownloadWaitStartArgs,
) -> Result<SteamDownloadWaitStartResult, CommandError> {
    let Some(request_id) = ctx.request_id().map(str::to_string) else {
        return Err(CommandError::invalid_args(
            "steam_download_wait_start needs a request id",
        ));
    };
    let executable = sidecar_path(&args.executable_units)?;
    let content_folder = path_from_units(&args.content_folder_units)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| CommandError::invalid_args("Invalid content folder"))?;
    if !is_workshop_id(&args.app_id) {
        return Err(CommandError::invalid_args("Invalid Steam app id"));
    }
    let backend = ctx.backend().clone();
    let waits = &backend.shared.download_waits;
    let set = waits.entry(&request_id);
    let emit_ctx = ctx.clone();
    let update_id = request_id.clone();
    download_wait_loop(
        set,
        content_folder,
        args.app_id,
        Duration::from_millis(u64::from(args.interval_ms.max(100))),
        backend.clone(),
        real_runner(executable, ctx.backend().shared.app.sidecars.clone()),
        move |ready_ids, pending_ids| {
            emit_ctx.emit(&SteamDownloadWaitUpdate {
                request_id: update_id.clone(),
                ready_ids,
                pending_ids,
            })
        },
        ctx.cancelled(),
    )
    .await;
    waits.remove(&request_id);
    Err(CommandError::cancelled())
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamDownloadWaitAddArgs {
    pub wait_request_id: String,
    pub ids: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SteamDownloadWaitAddResult {
    pub pending_ids: Vec<String>,
}

#[cfg(any(test, feature = "test-harness"))]
/// Adds Workshop IDs to a wait set (created if its start command has not registered yet).
#[specta::specta]
pub async fn steam_download_wait_add(
    ctx: CommandContext,
    args: SteamDownloadWaitAddArgs,
) -> Result<SteamDownloadWaitAddResult, CommandError> {
    if args.wait_request_id.is_empty() || args.wait_request_id.len() > 200 {
        return Err(CommandError::invalid_args(
            "Invalid download wait request id",
        ));
    }
    if let Some(bad) = args.ids.iter().find(|id| !is_workshop_id(id)) {
        return Err(CommandError::invalid_args(format!(
            "Invalid Workshop id {bad:?}"
        )));
    }
    let set = ctx
        .backend()
        .shared
        .download_waits
        .entry(&args.wait_request_id);
    let mut set = set.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    add_ids(&mut set, &args.ids);
    Ok(SteamDownloadWaitAddResult {
        pending_ids: set.clone(),
    })
}

#[cfg(any(test, feature = "test-harness"))]
pub(crate) fn commands() -> Vec<Command> {
    collect_commands![
        steam_worker_run,
        steam_download_wait_start,
        steam_download_wait_add
    ]
}

#[cfg(test)]
#[path = "steam_worker_tests.rs"]
mod tests;
