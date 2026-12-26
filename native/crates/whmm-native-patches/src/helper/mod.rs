//! The launch protocol with `WH3NativePatchHelper.exe` (`src/nativePatches/launch.ts`, S8-2): the run folder and its
//! `plan.json`, the helper copy, the launcher invocation, the status/signal/decision files, the helper state machine and
//! the retry loop over smaller package sets.
//!
//! Everything that touches the clock, the process table or the PATH goes through [`host::LaunchHost`], so tests drive the
//! state machine with a manual clock and a fake helper. Differences from the TypeScript (accepted in S8-0):
//! D-NP-ORPHAN (a failed write of the run files removes the run folder it created), D-NP-LINUX-EXIT (a launcher that exits
//! before any status of this run fails the attempt after [`LINUX_LAUNCHER_EXIT_GRACE_MS`]) and D-NP-CANCEL-RELEASED (a
//! `released` status seen while waiting for a cancellation acknowledgement is a start).
use std::path::{Path, PathBuf};

pub mod files;
pub mod host;
pub mod invocation;
pub mod launch;
pub mod protontricks;
pub mod status;

pub use files::{ensure_helper_in_app_data, node_path_resolve, to_wine_path, write_launch_files, WriteFilesInput};
pub use host::{HelperProcess, LaunchHost, SpawnRequest, SystemHost};
pub use invocation::resolve_launch_invocation;
pub use launch::{launch_helper, launch_plan, HelperFailure, HelperLaunch, LaunchOutcome, LaunchPlanInput, LaunchResult};
pub use status::{read_status, write_decision, write_signal, Decision, HelperStatus};

/// `STATUS_POLL_MS`.
pub const STATUS_POLL_MS: u64 = 200;
/// `MANAGER_ACTIVATION_TIMEOUT_MS`: the activation window, also sent to the helper as `sessionTimeoutMs`.
pub const MANAGER_ACTIVATION_TIMEOUT_MS: u64 = 120_000;
/// The window in which the helper must acknowledge a release (`launchNativePatchHelper`).
pub const RELEASE_WINDOW_MS: u64 = 15_000;
/// `CANCEL_ACK_TIMEOUT_MS`.
pub const CANCEL_ACK_TIMEOUT_MS: u64 = 12_000;
/// D-NP-LINUX-EXIT: how long a non-Windows launcher may be gone before any status of this run appears. The helper writes
/// `starting` before it creates the game, so a launcher that exited without one has not started a game.
pub const LINUX_LAUNCHER_EXIT_GRACE_MS: u64 = 10_000;

/// Every wait of the state machine, in (virtual) milliseconds. One struct so tests can scale them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    pub poll_ms: u64,
    pub activation_timeout_ms: u64,
    pub release_window_ms: u64,
    pub cancel_ack_ms: u64,
    pub linux_exit_grace_ms: u64,
}

impl Default for Timings {
    fn default() -> Self {
        Self {
            poll_ms: STATUS_POLL_MS,
            activation_timeout_ms: MANAGER_ACTIVATION_TIMEOUT_MS,
            release_window_ms: RELEASE_WINDOW_MS,
            cancel_ack_ms: CANCEL_ACK_TIMEOUT_MS,
            linux_exit_grace_ms: LINUX_LAUNCHER_EXIT_GRACE_MS,
        }
    }
}

/// The `NodeJS.Platform` of a launch. Only `win32` and `linux` can start the helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Platform {
    Win32,
    Linux,
    Other(String),
}

impl Platform {
    pub fn parse(name: &str) -> Self {
        match name {
            "win32" => Platform::Win32,
            "linux" => Platform::Linux,
            other => Platform::Other(other.to_string()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Platform::Win32 => "win32",
            Platform::Linux => "linux",
            Platform::Other(name) => name,
        }
    }
}

/// `NativePatchLaunchFiles`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchFiles {
    pub run_directory: PathBuf,
    pub plan_path: PathBuf,
    pub status_path: PathBuf,
    pub release_path: PathBuf,
    pub cancel_path: PathBuf,
    pub decision_path: PathBuf,
}

impl LaunchFiles {
    /// The five protocol files of a run folder.
    pub fn in_directory(run_directory: &Path) -> Self {
        Self {
            run_directory: run_directory.to_path_buf(),
            plan_path: run_directory.join("plan.json"),
            status_path: run_directory.join("status.json"),
            release_path: run_directory.join("release.signal"),
            cancel_path: run_directory.join("cancel.signal"),
            decision_path: run_directory.join("decision.json"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launcher {
    Windows,
    Protontricks,
    FlatpakProtontricks,
}

impl Launcher {
    pub fn name(self) -> &'static str {
        match self {
            Launcher::Windows => "windows",
            Launcher::Protontricks => "protontricks",
            Launcher::FlatpakProtontricks => "flatpak-protontricks",
        }
    }
}

/// `NativePatchLaunchInvocation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub command: String,
    pub args: Vec<String>,
    pub helper_path: String,
    pub launcher: Launcher,
}

/// Node's text for a failed fs call: `<CODE>: <description>, <syscall> '<path>'`.
pub(crate) fn node_fs_error(syscall: &str, path: &str, error: &std::io::Error) -> String {
    use std::io::ErrorKind;
    let (code, description) = match error.kind() {
        ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        ErrorKind::AlreadyExists => ("EEXIST", "file already exists"),
        _ => return format!("{error}, {syscall} '{path}'"),
    };
    format!("{code}: {description}, {syscall} '{path}'")
}

#[cfg(test)]
mod tests;
