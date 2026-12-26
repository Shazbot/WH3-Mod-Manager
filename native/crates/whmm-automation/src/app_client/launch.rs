//! Finding the app's executable and starting it.
#![allow(unsafe_code)]
use std::io;
use std::path::Path;

use whmm_platform::INFO_FILE_NAME as CONTROL_INFO_FILE_NAME;
use whmm_core::json::Json;

use super::{relay, AppHost, Link};
use crate::context::Context;
use crate::discovery::{Host as _, SystemHost};
use crate::error::{AutomationError, Code, Result};

const APP_NAME: &str = if cfg!(windows) { "wh3mm.exe" } else { "wh3mm" };

/// The user data folder of a packaged app, where it records its executable path.
async fn user_data_directory(context: &Context, host: &AppHost) -> Result<Option<String>> {
    let join = |base: &str, parts: &[&str]| {
        let mut path = Path::new(base).to_path_buf();
        path.extend(parts);
        path.to_string_lossy().into_owned()
    };
    if cfg!(windows) {
        return Ok(context
            .env("APPDATA")
            .filter(|folder| !folder.is_empty())
            .map(|folder| join(folder, &["wh3mm"])));
    }
    let home = || SystemHost(context).home();
    if cfg!(target_os = "macos") {
        return Ok(Some(join(
            &home(),
            &["Library", "Application Support", "wh3mm"],
        )));
    }
    if !matches!(host.link, Link::WindowsRelay) {
        return Ok(Some(match context.env("XDG_CONFIG_HOME") {
            Some(config) => join(config, &["wh3mm"]),
            None => join(&home(), &[".config", "wh3mm"]),
        }));
    }
    match relay::windows_app_data(host).await? {
        Some(folder) => Ok(Some(join(
            &relay::to_local_path(host, &folder).await?,
            &["wh3mm"],
        ))),
        None => Ok(None),
    }
}

/// The path the app recorded, when the file is there.
async fn recorded_executable(host: &AppHost, directory: &str) -> Option<String> {
    let file = Path::new(directory).join(CONTROL_INFO_FILE_NAME);
    // The app writes a path and a number.
    if std::fs::metadata(&file).ok()?.len() > 1024 * 1024 {
        return None;
    }
    let info = Json::parse(&String::from_utf8_lossy(&std::fs::read(file).ok()?)).ok()?;
    let executable = relay::to_local_path(host, info.get("exePath")?.as_str()?)
        .await
        .ok()?;
    Path::new(&executable).exists().then_some(executable)
}

/// `appPath`, `WHMM_APP_PATH`, the app beside this tool, then the path the app recorded.
async fn find_executable(
    context: &Context,
    host: &AppHost,
    app_path: Option<&str>,
) -> Result<String> {
    if let Some(explicit) = app_path
        .or_else(|| context.env("WHMM_APP_PATH"))
        .filter(|path| !path.is_empty())
    {
        return relay::to_local_path(host, explicit).await;
    }
    if let Some(folder) = &host.tool_directory {
        let beside = folder.join(APP_NAME);
        if beside.exists() {
            return Ok(beside.to_string_lossy().into_owned());
        }
    }
    if let Some(directory) = user_data_directory(context, host).await? {
        if let Some(executable) = recorded_executable(host, &directory).await {
            return Ok(executable);
        }
    }
    Err(AutomationError::new(
        Code::IoAccess,
        "WHMM is not running and its executable is unknown. Pass --app-path or set WHMM_APP_PATH, or start WHMM once so it records its location.",
    ))
}

fn spawn_error(error: &io::Error, executable: &str) -> AutomationError {
    let code = match error.kind() {
        io::ErrorKind::NotFound => "ENOENT",
        io::ErrorKind::PermissionDenied if cfg!(windows) => "EPERM",
        io::ErrorKind::PermissionDenied => "EACCES",
        io::ErrorKind::NotADirectory => "ENOTDIR",
        io::ErrorKind::ExecutableFileBusy => "ETXTBSY",
        _ => {
            return AutomationError::new(
                Code::IoAccess,
                format!("Could not start WHMM: spawn {executable} {error}"),
            )
        }
    };
    AutomationError::new(
        Code::IoAccess,
        format!("Could not start WHMM: spawn {executable} {code}"),
    )
}

/// Starts the program on its own: in its folder, in a new session, with no stream of this process. It runs on after
/// this process ends.
#[cfg(unix)]
fn spawn_detached(executable: &str) -> io::Result<()> {
    use std::os::unix::process::CommandExt as _;
    use std::process::{Command, Stdio};

    let folder = Path::new(executable)
        .parent()
        .filter(|folder| !folder.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut command = Command::new(executable);
    command
        .current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env_remove("ELECTRON_RUN_AS_NODE");
    // SAFETY: `setsid` is async-signal-safe and touches no memory of this process.
    unsafe {
        command.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = command.spawn()?;
    // Only so that it leaves no zombie in a process that lives on.
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// As on Unix. `std::process::Command` always lets the child inherit every inheritable handle, among them the pipes a
/// caller reads this tool through, so the call is made directly.
#[cfg(windows)]
fn spawn_detached(executable: &str) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        CreateProcessW, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS, PROCESS_INFORMATION,
        STARTF_USESTDHANDLES, STARTUPINFOW,
    };

    let path = std::path::absolute(executable)?;
    let wide = |text: &std::ffi::OsStr| -> Vec<u16> { text.encode_wide().chain([0]).collect() };
    let application = wide(path.as_os_str());
    let folder = wide(path.parent().unwrap_or(&path).as_os_str());
    // A file name cannot hold a quote.
    let mut line: Vec<u16> = [u16::from(b'"')]
        .into_iter()
        .chain(path.as_os_str().encode_wide())
        .chain([u16::from(b'"'), 0])
        .collect();
    // SAFETY: both structures are plain data for which zero is valid.
    let (mut startup, mut process): (STARTUPINFOW, PROCESS_INFORMATION) =
        unsafe { (std::mem::zeroed(), std::mem::zeroed()) };
    startup.cb = size_of::<STARTUPINFOW>() as u32;
    // With null handles: the app gets no standard streams.
    startup.dwFlags = STARTF_USESTDHANDLES;
    // SAFETY: the strings are zero-terminated and live over the call; `line` is writable, as the call requires.
    let made = unsafe {
        CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            std::ptr::null(),
            folder.as_ptr(),
            &startup,
            &mut process,
        )
    };
    if made == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles were just returned and are not used again.
    unsafe {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

pub(super) async fn start_app(
    context: &Context,
    host: &AppHost,
    app_path: Option<&str>,
) -> Result<()> {
    let executable = find_executable(context, host, app_path).await?;
    if matches!(host.link, Link::WindowsRelay) {
        return relay::start_app(host, &executable).await;
    }
    spawn_detached(&executable).map_err(|error| spawn_error(&error, &executable))
}
