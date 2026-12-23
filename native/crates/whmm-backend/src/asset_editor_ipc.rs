//! `asset_editor_open` (S19-1): asks a running AssetEditor to open a Visuals file through its named pipe
//! `\\.\pipe\TheAssetEditor.Ipc`. Not wired yet (S19-2 moves the `openInAssetEditor` handler onto it). Main-only.
//!
//! The steps and strings are those of the TypeScript handler (`openInAssetEditor`) and `sendAssetEditorOpenRequest`,
//! pinned by `test/fixtures/assetEditorOpenCases.json`: mode, platform, `visuals_resolve` (called as a Rust function),
//! the pipe, then the ENOENT process check. Domain failures are `{ success: false, error }` results, never rejections.
//!
//! **Pipe client.** One request line per connection (`{"action":"open","path","bringToFront":true,
//! "openInExistingKitbashTab","packPathOnDisk"}` + `\n`, in that key order), the reply is the bytes up to the first
//! `\n`, trimmed like JS `trim()`. 5 s to connect (an absent pipe, error 2 or 3, is immediately `ENOENT`; a busy pipe,
//! error 231, is retried until the deadline and then reads as the code-less timeout, like libuv + the JS timer), then
//! 60 s for the reply. A reply that ends without a newline is "closed before a response" even when complete JSON.
//! Any JSON value passes through; `ok` follows JS truthiness.
//!
//! The inner [`run`] takes the pipe path, the timeouts, the platform flag, the resolve step and the process check as
//! arguments, so tests drive it with a fake pipe server and no production knob exists.
use std::future::Future;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use specta_typescript::Unknown;

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::error::CommandError;
use crate::registry::Command;
use crate::visuals_session::commands::{visuals_resolve, VisualsResolveArgs, VisualsResolveResult};

#[cfg_attr(not(windows), allow(dead_code))]
const PIPE_PATH: &str = r"\\.\pipe\TheAssetEditor.Ipc";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(60);
const EXPIRED: &str = "Visuals session expired or missing";
const NOT_RUNNING: &str = "AssetEditor isn't running. Start AssetEditor, then try again.";
const NOT_ACCEPTING: &str = "AssetEditor is running but isn't accepting requests from WHMM. It may still be starting, or it may be a build without WHMM IPC support.";
const UNREACHABLE: &str = "Couldn't reach AssetEditor. Make sure it is running, then try again.";
const REJECTED: &str = "AssetEditor rejected the open request";
/// D-NULL-REPLY: TypeScript throws a TypeError for a `null` reply (`Cannot read properties of null (reading 'ok')`).
const NULL_REPLY: &str = "AssetEditor IPC returned a null response";

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetEditorOpenArgs {
    pub session_id: String,
    pub pack_internal_path: String,
    /// `new` or `existing`; anything else is refused with the TypeScript text.
    pub mode: String,
    #[serde(default)]
    #[specta(optional)]
    pub preferred_pack_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetEditorResolved {
    pub pack_path: String,
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssetEditorOpenResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub resolved: Option<AssetEditorResolved>,
    /// The editor's reply, untouched (any JSON value).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional, type = Unknown)]
    pub response: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

fn failure(error: impl Into<String>) -> AssetEditorOpenResult {
    AssetEditorOpenResult { success: false, resolved: None, response: None, error: Some(error.into()) }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Timeouts {
    pub connect: Duration,
    pub response: Duration,
}

/// Why the pipe request failed: `enoent` is the TypeScript `error.code === "ENOENT"`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PipeError {
    pub enoent: bool,
    pub message: String,
}

impl PipeError {
    fn plain(message: impl Into<String>) -> Self {
        Self { enoent: false, message: message.into() }
    }
}

// ---- JS semantics ----------------------------------------------------------------------------------------------

/// `String.prototype.trim` whitespace (differs from Rust's: U+FEFF is trimmed, U+0085 is not).
#[cfg_attr(not(windows), allow(dead_code))]
fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{2028}' | '\u{2029}' | '\u{202F}' | '\u{205F}' | '\u{3000}' | '\u{FEFF}'
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// JS truthiness of a JSON value.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_)) | Some(Value::Object(_)) => true,
    }
}

/// Parses the reply line; `Ok(value)` for any JSON value.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_line(line: &str) -> Result<Value, PipeError> {
    let line = js_trim(line);
    if line.is_empty() {
        return Err(PipeError::plain("AssetEditor IPC returned an empty response"));
    }
    serde_json::from_str::<Value>(line)
        .map_err(|error| PipeError::plain(format!("Failed to parse AssetEditor IPC response: {error}")))
}

/// The request line, keys in the order the editor's Node client wrote them.
fn request_line(path: &str, existing_tab: bool, pack_path_on_disk: &str) -> String {
    let text = |value: &str| serde_json::to_string(value).expect("a string always serialises");
    format!(
        "{{\"action\":\"open\",\"path\":{},\"bringToFront\":true,\"openInExistingKitbashTab\":{},\"packPathOnDisk\":{}}}\n",
        text(path),
        existing_tab,
        text(pack_path_on_disk)
    )
}

// ---- the pipe --------------------------------------------------------------------------------------------------

#[cfg(windows)]
async fn send_request(pipe: &str, timeouts: Timeouts, request: &str) -> Result<Value, PipeError> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::windows::named_pipe::ClientOptions;

    const ERROR_PIPE_BUSY: i32 = 231;
    let describe = |error: &std::io::Error| PipeError {
        // libuv maps ERROR_FILE_NOT_FOUND (2) and ERROR_PATH_NOT_FOUND (3) to ENOENT; both are `NotFound` here.
        enoent: error.kind() == std::io::ErrorKind::NotFound,
        message: format!("Failed to connect to {pipe}: {error}"),
    };
    let connect = async {
        loop {
            match ClientOptions::new().open(pipe) {
                Ok(client) => return Ok(client),
                // every instance is in use: wait for one like libuv's WaitNamedPipe, within the connect deadline
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err(error) => return Err(describe(&error)),
            }
        }
    };
    let mut client = match tokio::time::timeout(timeouts.connect, connect).await {
        Ok(result) => result?,
        Err(_) => return Err(PipeError::plain(format!("Timed out connecting to AssetEditor IPC pipe {pipe}"))),
    };
    let exchange = async {
        log::info!("sending asset editor request: {}", request.trim_end());
        if let Err(error) = client.write_all(request.as_bytes()).await {
            return Err(if error.kind() == std::io::ErrorKind::BrokenPipe {
                PipeError::plain("AssetEditor IPC connection closed before a response was received")
            } else {
                describe(&error)
            });
        }
        let mut bytes: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            // search only the new bytes: the line ends at the first `\n`
            let read = match client.read(&mut chunk).await {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::BrokenPipe => 0,
                Err(error) => return Err(describe(&error)),
            };
            if read == 0 {
                return Err(PipeError::plain("AssetEditor IPC connection closed before a response was received"));
            }
            let from = bytes.len();
            bytes.extend_from_slice(&chunk[..read]);
            if let Some(offset) = bytes[from..].iter().position(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(&bytes[..from + offset]).into_owned();
                return parse_line(&line);
            }
        }
    };
    match tokio::time::timeout(timeouts.response, exchange).await {
        Ok(result) => result,
        Err(_) => Err(PipeError::plain("AssetEditor accepted the request but did not respond within 60 seconds")),
    }
}

/// The pipe is Windows only; `run` returns before this on any other platform.
#[cfg(not(windows))]
async fn send_request(_pipe: &str, _timeouts: Timeouts, _request: &str) -> Result<Value, PipeError> {
    Err(PipeError::plain("AssetEditor IPC is supported only on Windows."))
}

// ---- the handler -----------------------------------------------------------------------------------------------

/// The body of the command with every outside dependency passed in. `windows` is the platform check; `resolve` is
/// `visuals_resolve`; `process_running` answers the ENOENT question (`None` = unknown) and runs on a blocking thread.
pub(crate) async fn run<R, Fut, P>(
    args: AssetEditorOpenArgs,
    windows: bool,
    resolve: R,
    pipe: &str,
    timeouts: Timeouts,
    process_running: P,
) -> AssetEditorOpenResult
where
    R: FnOnce(VisualsResolveArgs) -> Fut,
    Fut: Future<Output = Result<VisualsResolveResult, CommandError>>,
    P: FnOnce() -> Option<bool> + Send + 'static,
{
    let existing_tab = match args.mode.as_str() {
        "new" => false,
        "existing" => true,
        other => return failure(format!("Invalid AssetEditor open mode: {other}")),
    };
    if !windows {
        return failure("AssetEditor IPC is supported only on Windows.");
    }
    let resolved = match resolve(VisualsResolveArgs {
        session_id: args.session_id,
        file_name: args.pack_internal_path,
        variant_mesh_definition_fallback: Some(true),
        preferred_pack_path: args.preferred_pack_path,
    })
    .await
    {
        Ok(resolved) => resolved,
        Err(error) => {
            log::error!("Error sending AssetEditor open request: {}", error.message);
            return failure(error.message);
        }
    };
    if !resolved.success {
        return failure(resolved.error.filter(|e| !e.is_empty()).unwrap_or_else(|| EXPIRED.to_owned()));
    }
    if resolved.requested_path.is_empty() {
        return failure("Missing file path");
    }
    let (pack_path, file_name) = match (resolved.pack_path, resolved.file_name) {
        (Some(pack), Some(file)) if !pack.is_empty() && !file.is_empty() => (pack, file),
        _ => {
            return failure(format!(
                "File not found in enabled mods or vanilla visuals packs (variants*.pack/data.pack): {}",
                resolved.requested_path
            ))
        }
    };
    let request = request_line(&file_name, existing_tab, &pack_path);
    let response = match send_request(pipe, timeouts, &request).await {
        Ok(response) => response,
        Err(error) => {
            log::error!("Error sending AssetEditor open request: {}", error.message);
            if error.enoent {
                // Nothing is listening on the pipe; say whether that is because AssetEditor is closed.
                let running = tokio::task::spawn_blocking(process_running).await.ok().flatten();
                return failure(match running {
                    Some(false) => NOT_RUNNING,
                    Some(true) => NOT_ACCEPTING,
                    None => UNREACHABLE,
                });
            }
            return failure(error.message);
        }
    };
    if response.is_null() {
        log::error!("Error sending AssetEditor open request: {NULL_REPLY}");
        return failure(NULL_REPLY);
    }
    let resolved = AssetEditorResolved { pack_path, file_name };
    let field = |name: &str| response.as_object().and_then(|object| object.get(name));
    if !truthy(field("ok")) {
        let error = match field("error") {
            Some(Value::String(text)) if !text.is_empty() => text.clone(),
            Some(other) if truthy(Some(other)) => other.to_string(),
            _ => REJECTED.to_owned(),
        };
        return AssetEditorOpenResult { success: false, resolved: Some(resolved), response: Some(response), error: Some(error) };
    }
    AssetEditorOpenResult { success: true, resolved: Some(resolved), response: Some(response), error: None }
}

/// `openInAssetEditor`'s work: the editor opens `fileName` of the pack that holds it, in a new or the existing tab.
#[specta::specta]
pub async fn asset_editor_open(ctx: CommandContext, args: AssetEditorOpenArgs) -> Result<AssetEditorOpenResult, CommandError> {
    // AssetEditor is a Windows program: nothing is resolved or contacted elsewhere.
    if !cfg!(windows) {
        return Ok(failure(ctx.backend().app().windows_only_text()));
    }
    let resolve_ctx = ctx.clone();
    Ok(run(
        args,
        cfg!(windows),
        move |resolve_args| visuals_resolve(resolve_ctx, resolve_args),
        PIPE_PATH,
        Timeouts { connect: CONNECT_TIMEOUT, response: RESPONSE_TIMEOUT },
        || crate::launch_io::is_windows_process_running("AssetEditor.exe"),
    )
    .await)
}

pub fn commands() -> Vec<Command> {
    collect_commands![asset_editor_open]
}

#[cfg(test)]
#[path = "asset_editor_ipc_tests.rs"]
mod tests;
