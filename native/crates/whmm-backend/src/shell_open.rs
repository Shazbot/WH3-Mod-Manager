//! Shell opens (S19-1): `shell_open { kind, target }` opens a path, reveals a file in the file manager or opens a URL
//! with the OS handler. Main-only like every
//! command (`RENDERER_COMMANDS` is empty).
//!
//! **Validation (decision 2).** A `url` is accepted only as `http:`/`https:` (scheme case-insensitive, non-empty host)
//! or `steam://openurl/` followed by such an http(s) URL; everything else is refused with `ok: false` and nothing is
//! opened. `path` and `reveal` need an absolute path. Refusals never reach the platform layer.
//!
//! **Windows.** On a blocking thread with COM initialised (STA): `path` and `url` use `ShellExecuteExW("open")`; a
//! `path` without an association (`ERROR_NO_ASSOCIATION`) falls back to the "Open with" dialog (`SHOpenWithDialog`).
//! `reveal` is `SHParseDisplayName` + `SHOpenFolderAndSelectItems`, and the parent folder when that
//! fails. Failures read `Failed to open path` / `Failed to open: <url>`.
//!
//! **Unix.** `path` and `url` spawn `xdg-open <target>` detached (null stdio, own session, reaped by a thread)
//! and watch it for [`XDG_WAIT`]: a spawn failure or a failing exit within that time is reported, a program that
//! still runs is not waited for. `reveal` calls `org.freedesktop.FileManager1.ShowItems`
//! through `gdbus` (waiting at most [`GDBUS_WAIT`]) and falls back to `xdg-open <parent>` when that fails or
//! `gdbus` is missing.
//!
//! The decisions and argv building are pure functions over small traits, so the tests run on every OS without
//! opening anything.
#[cfg(any(unix, test))]
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
#[cfg(any(test, feature = "test-harness"))]
use crate::collect_commands;
use crate::error::CommandError;
#[cfg(any(test, feature = "test-harness"))]
use crate::registry::Command;

/// How long `xdg-open` is watched for an immediate failure; a program that still runs then is left alone.
#[cfg(unix)]
const XDG_WAIT: Duration = Duration::from_secs(1);
/// How long `gdbus` may take before the reveal falls back to `xdg-open <parent>`.
#[cfg(any(unix, test))]
const GDBUS_WAIT: Duration = Duration::from_secs(2);
const PATH_FAILED: &str = "Failed to open path";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ShellOpenKind {
    Path,
    Reveal,
    Url,
}

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShellOpenArgs {
    pub kind: ShellOpenKind,
    pub target: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShellOpenResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub error: Option<String>,
}

impl ShellOpenResult {
    fn ok() -> Self {
        Self { ok: true, error: None }
    }
    fn fail(error: impl Into<String>) -> Self {
        Self { ok: false, error: Some(error.into()) }
    }
}

// ---- validation (pure) ----------------------------------------------------------------------------------------

fn has_control_char(text: &str) -> bool {
    text.chars().any(|c| c.is_control())
}

/// `http://host...` / `https://host...` with a non-empty host (userinfo and port are stripped before the check).
fn is_http_url(text: &str) -> bool {
    if has_control_char(text) {
        return false;
    }
    let Some(colon) = text.find(':') else { return false };
    let scheme = &text[..colon];
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    let Some(rest) = text[colon + 1..].strip_prefix("//") else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if host_port.starts_with('[') {
        // IPv6 literal: the host is whatever sits inside the brackets.
        host_port.find(']').map(|end| &host_port[1..end]).unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    !host.is_empty()
}

/// The URLs `shell_open` may open: http(s), and `steam://openurl/` + http(s).
pub(crate) fn validate_url(target: &str) -> Result<(), String> {
    const STEAM: &str = "steam://openurl/";
    let refuse = || Err(format!("Refused to open URL (only http, https and steam://openurl/ with an http(s) URL are allowed): {target}"));
    if is_http_url(target) {
        return Ok(());
    }
    let steam_inner = target.get(..STEAM.len()).filter(|head| head.eq_ignore_ascii_case(STEAM)).map(|_| &target[STEAM.len()..]);
    if steam_inner.is_some_and(is_http_url) {
        return Ok(());
    }
    refuse()
}

pub(crate) fn validate_path(target: &str) -> Result<(), String> {
    if target.is_empty() || target.contains('\0') || !std::path::Path::new(target).is_absolute() {
        return Err(format!("Refused to open a path that is not absolute: {target}"));
    }
    Ok(())
}

/// Percent-encodes a path as a `file://` URI (UTF-8 bytes; unreserved characters and `/` stay). A Windows path
/// (`C:\x`) becomes `file:///C%3A/x`.
#[cfg(any(unix, test))]
pub(crate) fn file_uri(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let mut out = String::from(if normalized.starts_with('/') { "file://" } else { "file:///" });
    for byte in normalized.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => out.push(byte as char),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// The folder holding `path`, split on either separator so the same logic runs on every OS (`C:\a` -> `C:\`).
fn parent_of(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let index = trimmed.rfind(['/', '\\'])?;
    let parent = &trimmed[..index];
    Some(if parent.is_empty() {
        trimmed[..=index].to_owned()
    } else if parent.ends_with(':') {
        format!("{parent}\\")
    } else {
        parent.to_owned()
    })
}

// ---- platform seam --------------------------------------------------------------------------------------------

/// What `shell_open` asks of the OS after validation. The tests use a recording fake.
pub(crate) trait Platform {
    fn open_path(&self, target: &str) -> Result<(), String>;
    fn open_url(&self, target: &str) -> Result<(), String>;
    fn reveal(&self, target: &str) -> Result<(), String>;
}

/// Validates, then forwards to the platform. A refusal never reaches `platform`.
pub(crate) fn dispatch(platform: &dyn Platform, args: &ShellOpenArgs) -> ShellOpenResult {
    let validated = match args.kind {
        ShellOpenKind::Url => validate_url(&args.target),
        ShellOpenKind::Path | ShellOpenKind::Reveal => validate_path(&args.target),
    };
    if let Err(error) = validated {
        return ShellOpenResult::fail(error);
    }
    let outcome = match args.kind {
        ShellOpenKind::Path => platform.open_path(&args.target),
        ShellOpenKind::Url => platform.open_url(&args.target),
        ShellOpenKind::Reveal => platform.reveal(&args.target),
    };
    match outcome {
        Ok(()) => ShellOpenResult::ok(),
        Err(error) => ShellOpenResult::fail(error),
    }
}

// ---- Unix logic (pure over `Proc`) ----------------------------------------------------------------------------

/// One program with its arguments.
#[cfg(any(unix, test))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Argv {
    pub program: &'static str,
    pub args: Vec<String>,
}

#[cfg(any(unix, test))]
pub(crate) fn xdg_open_argv(target: &str) -> Argv {
    Argv { program: "xdg-open", args: vec![target.to_owned()] }
}

#[cfg(any(unix, test))]
pub(crate) fn gdbus_show_items_argv(path: &str) -> Argv {
    Argv {
        program: "gdbus",
        args: [
            "call",
            "--session",
            "--dest",
            "org.freedesktop.FileManager1",
            "--object-path",
            "/org/freedesktop/FileManager1",
            "--method",
            "org.freedesktop.FileManager1.ShowItems",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .chain([format!("['{}']", file_uri(path)), String::new()])
        .collect(),
    }
}

/// Process spawning, faked in the tests.
#[cfg(any(unix, test))]
pub(crate) trait Proc {
    /// Starts `argv` detached. A spawn failure or a failing exit within [`XDG_WAIT`] is an error; a program that
    /// still runs after that is not waited for.
    fn spawn_detached(&self, argv: &Argv) -> std::io::Result<()>;
    /// Runs `argv` and waits at most `limit`; `Ok(true)` only for a normal exit with status 0.
    fn run_waiting(&self, argv: &Argv, limit: Duration) -> std::io::Result<bool>;
}

#[cfg(any(unix, test))]
pub(crate) fn open_with_xdg(proc: &dyn Proc, target: &str, failure: &str) -> Result<(), String> {
    proc.spawn_detached(&xdg_open_argv(target)).map_err(|_| failure.to_owned())
}

/// ShowItems through gdbus, then `xdg-open <parent>` when gdbus fails, times out or is missing.
#[cfg(any(unix, test))]
pub(crate) fn reveal_unix(proc: &dyn Proc, path: &str) -> Result<(), String> {
    if let Ok(true) = proc.run_waiting(&gdbus_show_items_argv(path), GDBUS_WAIT) {
        return Ok(());
    }
    let parent = parent_of(path).ok_or_else(|| "Failed to reveal path".to_owned())?;
    proc.spawn_detached(&xdg_open_argv(&parent)).map_err(|_| "Failed to reveal path".to_owned())
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::process::{Command as Process, Stdio};
    use std::time::Instant;

    fn command(argv: &Argv) -> Process {
        let mut process = Process::new(argv.program);
        process.args(&argv.args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        whmm_core::host_env::detach(&mut process);
        whmm_core::host_env::restore(&mut process);
        process
    }

    pub(super) struct SystemProc;

    impl Proc for SystemProc {
        fn spawn_detached(&self, argv: &Argv) -> std::io::Result<()> {
            let mut child = command(argv).spawn()?;
            let deadline = Instant::now() + XDG_WAIT;
            while Instant::now() < deadline {
                if let Some(status) = child.try_wait()? {
                    if status.success() {
                        return Ok(());
                    }
                    return Err(std::io::Error::other(format!("{} failed: {status}", argv.program)));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            // reap it when it ends, so no zombie stays
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            Ok(())
        }

        fn run_waiting(&self, argv: &Argv, limit: Duration) -> std::io::Result<bool> {
            let mut child = command(argv).spawn()?;
            let deadline = Instant::now() + limit;
            loop {
                if let Some(status) = child.try_wait()? {
                    return Ok(status.success());
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Ok(false);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    pub(super) struct SystemPlatform;

    impl Platform for SystemPlatform {
        fn open_path(&self, target: &str) -> Result<(), String> {
            open_with_xdg(&SystemProc, target, super::PATH_FAILED)
        }
        fn open_url(&self, target: &str) -> Result<(), String> {
            open_with_xdg(&SystemProc, target, &format!("Failed to open: {target}"))
        }
        fn reveal(&self, target: &str) -> Result<(), String> {
            reveal_unix(&SystemProc, target)
        }
    }
}

// ---- Windows logic (pure over `WinApi`) -----------------------------------------------------------------------

/// The Win32 calls, faked in the tests. Every method runs with COM initialised on the calling thread.
#[cfg(any(windows, test))]
pub(crate) trait WinApi {
    /// `ShellExecuteExW("open", target)`.
    fn execute_open(&self, target: &str) -> ExecuteOutcome;
    /// `SHOpenWithDialog` for `path`.
    fn open_with_dialog(&self, path: &str) -> bool;
    /// `SHParseDisplayName` + `SHOpenFolderAndSelectItems`.
    fn select_in_folder(&self, path: &str) -> bool;
}

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExecuteOutcome {
    Opened,
    NoAssociation,
    Failed,
}

#[cfg(any(windows, test))]
pub(crate) fn open_path_windows(api: &dyn WinApi, path: &str) -> Result<(), String> {
    match api.execute_open(path) {
        ExecuteOutcome::Opened => Ok(()),
        ExecuteOutcome::NoAssociation if api.open_with_dialog(path) => Ok(()),
        _ => Err(PATH_FAILED.to_owned()),
    }
}

#[cfg(any(windows, test))]
pub(crate) fn open_url_windows(api: &dyn WinApi, url: &str) -> Result<(), String> {
    match api.execute_open(url) {
        ExecuteOutcome::Opened => Ok(()),
        _ => Err(format!("Failed to open: {url}")),
    }
}

/// Select the item in its folder; when that fails open the parent folder.
#[cfg(any(windows, test))]
pub(crate) fn reveal_windows(api: &dyn WinApi, path: &str) -> Result<(), String> {
    if api.select_in_folder(path) {
        return Ok(());
    }
    let parent = parent_of(path).ok_or_else(|| "Failed to reveal path".to_owned())?;
    match api.execute_open(&parent) {
        ExecuteOutcome::Opened => Ok(()),
        _ => Err("Failed to reveal path".to_owned()),
    }
}

/// Opens an `com.epicgames.launcher://apps/` URL the launch built itself (`launch_epic.rs` checks it). Not reachable from
/// the renderer, whose URL allowlist does not include the scheme.
#[cfg(windows)]
pub(crate) fn open_launcher_url(url: &str) -> Result<(), String> {
    windows::open_trusted(url)
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_NO_ASSOCIATION, ERROR_CANCELLED};
    use windows_sys::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE};
    use windows_sys::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows_sys::Win32::UI::Shell::{
        SHOpenFolderAndSelectItems, SHOpenWithDialog, SHParseDisplayName, ShellExecuteExW, OAIF_ALLOW_REGISTRATION, OAIF_EXEC,
        OPENASINFO, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SE_ERR_NOASSOC, SHELLEXECUTEINFOW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// COM on this thread for the life of the guard (STA). A thread already in another mode is left alone.
    struct Com(bool);

    impl Com {
        fn init() -> Self {
            // S_OK (0) and S_FALSE (1) both need a CoUninitialize; RPC_E_CHANGED_MODE does not.
            let hr = unsafe { CoInitializeEx(null(), (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32) };
            Com(hr >= 0)
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    pub(super) fn open_trusted(url: &str) -> Result<(), String> {
        let _com = Com::init();
        super::open_url_windows(&SystemApi, url)
    }

    pub(super) struct SystemApi;

    impl WinApi for SystemApi {
        fn execute_open(&self, target: &str) -> ExecuteOutcome {
            let verb = wide("open");
            let file = wide(target);
            let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
            info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
            info.fMask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
            info.lpVerb = verb.as_ptr();
            info.lpFile = file.as_ptr();
            info.nShow = SW_SHOWNORMAL;
            if unsafe { ShellExecuteExW(&mut info) } != 0 {
                return ExecuteOutcome::Opened;
            }
            let error = unsafe { GetLastError() };
            if error == ERROR_NO_ASSOCIATION || info.hInstApp as usize == SE_ERR_NOASSOC as usize {
                ExecuteOutcome::NoAssociation
            } else {
                ExecuteOutcome::Failed
            }
        }

        fn open_with_dialog(&self, path: &str) -> bool {
            let file = wide(path);
            let info = OPENASINFO { pcszFile: file.as_ptr(), pcszClass: null(), oaifInFlags: OAIF_EXEC | OAIF_ALLOW_REGISTRATION };
            let hr = unsafe { SHOpenWithDialog(null_mut(), &info) };
            // the user closing the dialog is not a failure to open
            hr >= 0 || hr == ((0x8007_0000u32 | ERROR_CANCELLED) as i32)
        }

        fn select_in_folder(&self, path: &str) -> bool {
            let name = wide(path);
            let mut pidl: *mut ITEMIDLIST = null_mut();
            let hr = unsafe { SHParseDisplayName(name.as_ptr(), null_mut(), &mut pidl, 0, null_mut()) };
            if hr < 0 || pidl.is_null() {
                return false;
            }
            let hr = unsafe { SHOpenFolderAndSelectItems(pidl, 0, null(), 0) };
            unsafe { CoTaskMemFree(pidl as *const _) };
            hr >= 0
        }
    }

    pub(super) struct SystemPlatform;

    impl Platform for SystemPlatform {
        fn open_path(&self, target: &str) -> Result<(), String> {
            let _com = Com::init();
            open_path_windows(&SystemApi, target)
        }
        fn open_url(&self, target: &str) -> Result<(), String> {
            let _com = Com::init();
            open_url_windows(&SystemApi, target)
        }
        fn reveal(&self, target: &str) -> Result<(), String> {
            let _com = Com::init();
            reveal_windows(&SystemApi, target)
        }
    }
}

#[cfg(windows)]
use windows::SystemPlatform;
#[cfg(unix)]
use unix::SystemPlatform;

/// `shell_open`. Opens run on a blocking thread (Windows: COM initialised on it); nothing is awaited that the user
/// has to finish. A refusal or failure is the result `{ ok: false, error }`, never a rejection.
pub async fn shell_open(_ctx: CommandContext, args: ShellOpenArgs) -> Result<ShellOpenResult, CommandError> {
    #[cfg(any(windows, unix))]
    {
        tokio::task::spawn_blocking(move || dispatch(&SystemPlatform, &args))
            .await
            .map_err(|error| CommandError::internal(format!("shell_open task failed: {error}")))
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = args;
        Ok(ShellOpenResult::fail("Opening is not supported on this platform"))
    }
}

#[cfg(any(test, feature = "test-harness"))]
pub fn commands() -> Vec<Command> {
    collect_commands![shell_open]
}

#[cfg(all(test, unix))]
pub(crate) fn unix_processes() -> impl Proc {
    unix::SystemProc
}

#[cfg(test)]
#[path = "shell_open_tests.rs"]
mod tests;
