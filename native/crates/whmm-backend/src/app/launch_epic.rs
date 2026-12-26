//! The launch of an Epic Games Store game. A game started on its own only asks Epic to open the publisher's launcher and
//! loses the mod list, so the launch is handed over: Epic is asked to start the game, the process it starts (the
//! launcher, inside the game folder) is read for Epic's sign-in arguments and ended, and the game is started with the
//! mod list followed by those arguments.
//!
//! Those arguments are credentials. They only ever live in [`Secret`], which shows nothing in `Debug`, and are never
//! logged, stored or put into a message.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::super::epic;
use super::{Captured, Launch};
use crate::launch_io::StartProcessResult;

/// Text that must not be shown: a process command line or Epic's arguments.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// The text itself, for the process that needs it.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Secret(<redacted>)")
    }
}

/// A process whose executable is in the game folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpicProcess {
    pub pid: u32,
    pub executable: PathBuf,
    /// The creation time, on the clock of [`EpicHost::now`].
    pub created: u64,
}

/// What the handoff needs from the machine; tests replace it.
pub trait EpicHost: Send + Sync {
    /// `%ProgramData%`, where the Epic launcher keeps what it installed.
    fn program_data(&self) -> Option<PathBuf>;
    fn now(&self) -> u64;
    /// The processes running an executable inside `folder`.
    fn processes_in(&self, folder: &Path) -> Vec<EpicProcess>;
    fn command_line(&self, pid: u32) -> Option<Secret>;
    /// Ends the process and waits for it to be gone.
    fn terminate(&self, pid: u32);
    fn open_url(&self, url: &str) -> Result<(), String>;
    /// Starts the game with `args`, followed by `tail` exactly as written.
    fn start(&self, executable: &Path, args: &[String], tail: &Secret, cwd: &Path, early_exit_ms: u32) -> StartProcessResult;
}

/// How the handoff ended without a started game.
pub(super) enum EpicError {
    Canceled,
    /// The message for the user.
    Failed(String),
}

/// The only URL the handoff opens.
pub(super) fn launch_url(app_name: &str) -> Option<String> {
    epic::is_valid_app_name(app_name).then(|| format!("com.epicgames.launcher://apps/{app_name}?action=launch&silent=true"))
}

/// Everything after the executable of a Windows command line, verbatim but for the space before it.
pub(super) fn argument_tail(command_line: &str) -> &str {
    let line = command_line.trim_start();
    let rest = if let Some(quoted) = line.strip_prefix('"') {
        quoted.find('"').map_or("", |end| &quoted[end + 1..])
    } else {
        // An unquoted path may hold spaces: it ends with its `.exe`.
        let lower = line.to_ascii_lowercase();
        let end = lower
            .match_indices(".exe")
            .map(|(start, found)| start + found.len())
            .find(|end| line[*end..].is_empty() || line[*end..].starts_with([' ', '\t']))
            .or_else(|| line.find([' ', '\t']))
            .unwrap_or(line.len());
        &line[end..]
    };
    rest.trim_start()
}

const AUTH_MARKER: &str = "-AUTH_PASSWORD=";

fn is_launcher(process: &EpicProcess) -> bool {
    let key = epic::path_key(&process.executable.to_string_lossy());
    key.rsplit('\\').next() == Some("launcher.exe")
}

/// The processes of the install, with anything outside the folder left out whatever the host said.
fn processes(host: &dyn EpicHost, folder: &Path) -> Vec<EpicProcess> {
    let folder_text = folder.to_string_lossy();
    host.processes_in(folder)
        .into_iter()
        .filter(|process| epic::is_within(&process.executable.to_string_lossy(), &folder_text))
        .collect()
}

/// Ends a launcher of this install that is already running, so the arguments of the next one are fresh, asks Epic to
/// start the game and returns the arguments of the process it started. Blocking steps run off the async threads.
async fn take_arguments(launch: &Launch<'_>, folder: &Path) -> Result<Secret, EpicError> {
    let host = launch.env.epic.clone();
    let message = |key: &str| EpicError::Failed(launch.translate(key, None, &[]));
    let blocking_failed = |error: crate::error::CommandError| EpicError::Failed(error.message);

    let (finder, install) = (host.clone(), folder.to_path_buf());
    let url = launch
        .backend
        .spawn_cpu(move || epic::find_app_name(finder.program_data().as_deref(), &install).and_then(|name| launch_url(&name)))
        .await
        .map_err(blocking_failed)?
        .ok_or_else(|| message("epicAppNameNotFound"))?;

    let (closer, install) = (host.clone(), folder.to_path_buf());
    launch
        .backend
        .spawn_cpu(move || {
            for process in processes(&*closer, &install).iter().filter(|process| is_launcher(process)) {
                closer.terminate(process.pid);
            }
        })
        .await
        .map_err(blocking_failed)?;
    if launch.canceled() {
        return Err(EpicError::Canceled);
    }

    let since = host.now();
    let opener = host.clone();
    launch
        .backend
        .spawn_cpu(move || opener.open_url(&url))
        .await
        .map_err(blocking_failed)?
        .map_err(|_| message("epicOpenFailed"))?;

    let deadline = tokio::time::Instant::now() + launch.env.epic_timeout;
    loop {
        if launch.canceled() {
            return Err(EpicError::Canceled);
        }
        let (watcher, install): (Arc<dyn EpicHost>, PathBuf) = (host.clone(), folder.to_path_buf());
        let found = launch
            .backend
            .spawn_cpu(move || {
                processes(&*watcher, &install).into_iter().filter(|process| process.created >= since).find_map(|process| {
                    let line = watcher.command_line(process.pid)?;
                    if !line.expose().contains(AUTH_MARKER) {
                        return None;
                    }
                    let tail = Secret::new(argument_tail(line.expose()));
                    watcher.terminate(process.pid);
                    Some(tail)
                })
            })
            .await
            .map_err(blocking_failed)?;
        if let Some(tail) = found {
            return Ok(tail);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(message("epicLaunchTimeout"));
        }
        tokio::select! {
            () = tokio::time::sleep(launch.env.epic_poll) => {}
            () = launch.token.cancelled() => return Err(EpicError::Canceled),
        }
    }
}

/// Starts the game through Epic: the game's own arguments (save and mod list) first, Epic's after them, since the game
/// ignores anything of its own that follows them.
pub(super) async fn start_game(
    launch: &Launch<'_>,
    captured: &Captured,
    executable: &Path,
    game_args: Vec<String>,
) -> Result<(), EpicError> {
    launch.log("Asking the Epic Games launcher to start the game.");
    let folder = PathBuf::from(&captured.game_path);
    let tail = take_arguments(launch, &folder).await?;
    if launch.canceled() {
        return Err(EpicError::Canceled);
    }
    let (host, executable, early_exit_ms) = (launch.env.epic.clone(), executable.to_path_buf(), launch.env.early_exit_ms);
    let started = launch
        .backend
        .spawn_cpu(move || host.start(&executable, &game_args, &tail, &folder, early_exit_ms))
        .await
        .map_err(|error| EpicError::Failed(error.message))?;
    match started {
        StartProcessResult::Started => Ok(()),
        StartProcessResult::Failed { error, .. } => Err(EpicError::Failed(format!("Unable to launch the game. {error}"))),
    }
}

/// The real machine. Windows only; elsewhere Epic games are not started this way.
pub struct SystemEpicHost;

impl EpicHost for SystemEpicHost {
    fn program_data(&self) -> Option<PathBuf> {
        epic::program_data_folder()
    }

    fn now(&self) -> u64 {
        #[cfg(windows)]
        return windows::now();
        #[cfg(not(windows))]
        0
    }

    fn processes_in(&self, folder: &Path) -> Vec<EpicProcess> {
        #[cfg(windows)]
        return windows::processes_in(folder);
        #[cfg(not(windows))]
        {
            let _ = folder;
            Vec::new()
        }
    }

    fn command_line(&self, pid: u32) -> Option<Secret> {
        #[cfg(windows)]
        return windows::command_line(pid);
        #[cfg(not(windows))]
        {
            let _ = pid;
            None
        }
    }

    fn terminate(&self, pid: u32) {
        #[cfg(windows)]
        windows::terminate(pid);
        #[cfg(not(windows))]
        let _ = pid;
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        #[cfg(windows)]
        return crate::shell_open::open_launcher_url(url);
        #[cfg(not(windows))]
        {
            let _ = url;
            Err("The Epic Games launcher is only supported on Windows".to_owned())
        }
    }

    fn start(&self, executable: &Path, args: &[String], tail: &Secret, cwd: &Path, early_exit_ms: u32) -> StartProcessResult {
        crate::launch_io::start_process_with_tail(&executable.to_string_lossy(), args, Some(tail.expose()), cwd, early_exit_ms)
    }
}

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, UNICODE_STRING};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    use super::{EpicProcess, Secret};
    use crate::app::epic;

    /// `PROCESSINFOCLASS::ProcessCommandLineInformation`: a `UNICODE_STRING` followed by its text.
    const PROCESS_COMMAND_LINE_INFORMATION: u32 = 60;
    /// A command line is at most 32767 UTF-16 units; anything much larger is not one.
    const COMMAND_LINE_LIMIT: u32 = 128 * 1024;
    const TERMINATE_WAIT_MS: u32 = 5_000;

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(process: HANDLE, class: u32, information: *mut c_void, length: u32, returned: *mut u32) -> i32;
    }

    struct Handle(HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by this module and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32, access: u32) -> Option<Handle> {
        // SAFETY: no pointers; a null result is a process that cannot be opened.
        let handle = unsafe { OpenProcess(access, 0, pid) };
        (!handle.is_null()).then(|| Handle(handle))
    }

    fn ticks(time: FILETIME) -> u64 {
        (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
    }

    pub(super) fn now() -> u64 {
        let mut time = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        // SAFETY: writes the one structure passed to it.
        unsafe { GetSystemTimeAsFileTime(&mut time) };
        ticks(time)
    }

    fn process_ids() -> Vec<u32> {
        // SAFETY: the snapshot handle is checked and owned by `Handle`; `entry` has its size set as the API requires.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Vec::new();
            }
            let snapshot = Handle(snapshot);
            let mut entry: PROCESSENTRY32W = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ids = Vec::new();
            let mut more = Process32FirstW(snapshot.0, &mut entry);
            while more != 0 {
                ids.push(entry.th32ProcessID);
                more = Process32NextW(snapshot.0, &mut entry);
            }
            ids
        }
    }

    fn executable_of(process: &Handle) -> Option<PathBuf> {
        let mut buffer = vec![0u16; 32_768];
        let mut length = buffer.len() as u32;
        // SAFETY: `length` is the size of `buffer`, and is set to the units written.
        let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut length) };
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..length as usize])))
    }

    fn created(process: &Handle) -> Option<u64> {
        let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
        let (mut creation, mut exit, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: writes the four structures passed to it.
        let ok = unsafe { GetProcessTimes(process.0, &mut creation, &mut exit, &mut kernel, &mut user) };
        (ok != 0).then(|| ticks(creation))
    }

    /// The path with links and junctions resolved, when it can be.
    fn resolved(path: &Path) -> String {
        std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()).to_string_lossy().into_owned()
    }

    pub(super) fn processes_in(folder: &Path) -> Vec<EpicProcess> {
        let listed = folder.to_string_lossy().into_owned();
        let real_folder = resolved(folder);
        process_ids()
            .into_iter()
            .filter_map(|pid| {
                let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
                let mut executable = executable_of(&process)?;
                if !epic::is_within(&executable.to_string_lossy(), &listed) {
                    // Through a junction or link: name it the way the caller names the folder.
                    let real = resolved(&executable);
                    if !epic::is_within(&real, &real_folder) {
                        return None;
                    }
                    let relative = epic::path_key(&real)[epic::path_key(&real_folder).len()..].trim_start_matches('\\').to_owned();
                    executable = folder.join(relative);
                }
                Some(EpicProcess { pid, executable, created: created(&process)? })
            })
            .collect()
    }

    pub(super) fn command_line(pid: u32) -> Option<Secret> {
        let process = open(pid, PROCESS_QUERY_LIMITED_INFORMATION)?;
        let mut needed = 0u32;
        // SAFETY: a null buffer of length 0 only asks for the size.
        unsafe { NtQueryInformationProcess(process.0, PROCESS_COMMAND_LINE_INFORMATION, std::ptr::null_mut(), 0, &mut needed) };
        if needed < std::mem::size_of::<UNICODE_STRING>() as u32 || needed > COMMAND_LINE_LIMIT {
            return None;
        }
        // `u64` units keep the buffer aligned for the `UNICODE_STRING` at its start.
        let mut buffer = vec![0u64; needed.div_ceil(8) as usize];
        let size = (buffer.len() * 8) as u32;
        // SAFETY: `size` is the size of `buffer` in bytes.
        let status = unsafe {
            NtQueryInformationProcess(process.0, PROCESS_COMMAND_LINE_INFORMATION, buffer.as_mut_ptr().cast(), size, &mut needed)
        };
        if status < 0 {
            return None;
        }
        // SAFETY: on success the buffer starts with a `UNICODE_STRING` whose text is inside the same buffer; that is
        // checked before the text is read.
        unsafe {
            let text = buffer.as_ptr().cast::<UNICODE_STRING>().read();
            let start = buffer.as_ptr() as usize;
            let from = text.Buffer as usize;
            let bytes = usize::from(text.Length);
            if from < start || from + bytes > start + size as usize {
                return None;
            }
            Some(Secret::new(String::from_utf16_lossy(std::slice::from_raw_parts(text.Buffer, bytes / 2))))
        }
    }

    pub(super) fn terminate(pid: u32) {
        let Some(process) = open(pid, PROCESS_TERMINATE | PROCESS_SYNCHRONIZE) else { return };
        // SAFETY: the handle has the terminate and synchronize rights.
        unsafe {
            if TerminateProcess(process.0, 0) != 0 {
                WaitForSingleObject(process.0, TERMINATE_WAIT_MS);
            }
        }
    }
}

#[cfg(test)]
#[path = "launch_epic_tests.rs"]
mod tests;
