//! Processes that run from inside the install folder, and whether a process is still alive.
use std::path::{Path, PathBuf};

/// Children of the app that its exit path stops.
#[cfg(windows)]
const OWN_HELPERS: [&str; 3] = ["whmm-steam.exe", "WH3AssetHost.exe", "WH3NativePatchHelper.exe"];
#[cfg(not(windows))]
const OWN_HELPERS: [&str; 4] = ["whmm-steam", "WebKitWebProcess", "WebKitNetworkProcess", "WebKitGPUProcess"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Running {
    pub(crate) pid: u32,
    pub(crate) path: PathBuf,
}

#[cfg(windows)]
mod system {
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    struct Handle(HANDLE);
    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by us and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }

    fn open(pid: u32) -> Option<Handle> {
        // SAFETY: no pointers; a null result is checked.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        (!handle.is_null()).then(|| Handle(handle))
    }

    /// `(pid, parent pid)` of every process.
    pub(super) fn list() -> std::io::Result<Vec<(u32, u32)>> {
        // SAFETY: no pointers.
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        let snapshot = Handle(snapshot);
        // SAFETY: plain data; `dwSize` is set as the API requires.
        let mut entry: PROCESSENTRY32W = unsafe { std::mem::zeroed() };
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut processes = Vec::new();
        // SAFETY: `entry` is a valid, writable PROCESSENTRY32W for both calls.
        let mut more = unsafe { Process32FirstW(snapshot.0, &mut entry) };
        while more != 0 {
            processes.push((entry.th32ProcessID, entry.th32ParentProcessID));
            more = unsafe { Process32NextW(snapshot.0, &mut entry) };
        }
        Ok(processes)
    }

    pub(super) fn image_path(pid: u32) -> Option<PathBuf> {
        let process = open(pid)?;
        let mut buffer = vec![0u16; 32 * 1024];
        let mut length = buffer.len() as u32;
        // SAFETY: `buffer` holds `length` units.
        let ok = unsafe { QueryFullProcessImageNameW(process.0, 0, buffer.as_mut_ptr(), &mut length) };
        (ok != 0).then(|| std::ffi::OsString::from_wide(&buffer[..length as usize]).into())
    }

    pub(super) fn created_at(pid: u32) -> Option<u64> {
        let process = open(pid)?;
        let zero = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
        // SAFETY: four valid, distinct out pointers.
        let ok = unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) };
        (ok != 0).then(|| (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
    }

    /// Whether `pid` runs. A process that may not be opened counts as running.
    pub(super) fn is_running(pid: u32) -> bool {
        match open(pid) {
            Some(process) => {
                let mut code = 0u32;
                // SAFETY: valid out pointer.
                let ok = unsafe { GetExitCodeProcess(process.0, &mut code) };
                ok == 0 || code == STILL_ACTIVE as u32
            }
            None => std::io::Error::last_os_error().raw_os_error() == Some(5),
        }
    }
}

/// `/proc`. Another user's processes cannot be read: they have no program path here, so they are not counted.
#[cfg(not(windows))]
mod system {
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    /// The fields of `/proc/<pid>/stat` after the name: state, parent, ..., start time (the 20th).
    fn stat(pid: u32) -> Option<Vec<String>> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        Some(stat.rsplit_once(')')?.1.split_whitespace().map(str::to_owned).collect())
    }

    pub(super) fn list() -> std::io::Result<Vec<(u32, u32)>> {
        let mut processes = Vec::new();
        for entry in std::fs::read_dir("/proc")? {
            let Some(pid) = entry?.file_name().to_str().and_then(|name| name.parse().ok()) else {
                continue;
            };
            if let Some(parent) = stat(pid).and_then(|fields| fields.get(1)?.parse().ok()) {
                processes.push((pid, parent));
            }
        }
        Ok(processes)
    }

    /// The file the process runs, as the kernel resolves it; a replaced or deleted file keeps its former name.
    pub(super) fn image_path(pid: u32) -> Option<PathBuf> {
        let mut bytes = std::fs::read_link(format!("/proc/{pid}/exe"))
            .ok()?
            .into_os_string()
            .into_vec();
        if bytes.ends_with(b" (deleted)") {
            bytes.truncate(bytes.len() - b" (deleted)".len());
        }
        Some(std::ffi::OsString::from_vec(bytes).into())
    }

    /// Clock ticks since boot; `None` for a process that has ended.
    pub(super) fn created_at(pid: u32) -> Option<u64> {
        let fields = stat(pid)?;
        if matches!(fields.first()?.as_str(), "Z" | "X") {
            return None;
        }
        fields.get(19)?.parse().ok()
    }

    pub(super) fn is_running(pid: u32) -> bool {
        created_at(pid).is_some()
    }
}

pub(crate) fn is_running(pid: u32) -> bool {
    system::is_running(pid)
}

/// When the process started, in the system's own unit.
#[cfg(unix)]
pub(crate) fn created_at(pid: u32) -> Option<u64> {
    system::created_at(pid)
}

/// Resolved through links, and without case on Windows.
fn comparable(path: &Path) -> String {
    let resolved = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let text = resolved.to_string_lossy();
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// The processes whose program lies inside `folder`, without this process and the children its exit stops.
pub(crate) fn blocking_processes(folder: &Path) -> std::io::Result<Vec<Running>> {
    let prefix = format!(
        "{}{}",
        comparable(folder).trim_end_matches(['\\', '/']),
        std::path::MAIN_SEPARATOR
    );
    let own_pid = std::process::id();
    let own_exe = std::env::current_exe().map(|path| comparable(&path)).ok();
    let all = system::list()?;
    // A child is younger than its parent; otherwise the parent pid was reused.
    let descends = |pid: u32| {
        let mut current = pid;
        for _ in 0..32 {
            let Some(&(_, parent)) = all.iter().find(|(id, _)| *id == current) else {
                return false;
            };
            match (system::created_at(parent), system::created_at(current)) {
                (Some(parent_time), Some(time)) if parent_time <= time => {}
                _ => return false,
            }
            if parent == own_pid {
                return true;
            }
            current = parent;
        }
        false
    };
    let mut blocking = Vec::new();
    for &(pid, _) in &all {
        if pid == own_pid {
            continue;
        }
        let Some(path) = system::image_path(pid) else {
            continue;
        };
        let text = comparable(&path);
        if !text.starts_with(&prefix) {
            continue;
        }
        // The Linux package's launcher is the app's parent and ends with it.
        #[cfg(unix)]
        if pid == std::os::unix::process::parent_id() && text == format!("{prefix}wh3mm") {
            continue;
        }
        let own_kind = own_exe.as_deref() == Some(text.as_str())
            || path
                .file_name()
                .is_some_and(|name| OWN_HELPERS.iter().any(|helper| name.eq_ignore_ascii_case(helper)));
        if own_kind && descends(pid) {
            continue;
        }
        blocking.push(Running { pid, path });
    }
    Ok(blocking)
}
