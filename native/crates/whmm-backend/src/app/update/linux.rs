//! The Linux side of the updater (docs/NATIVE.md, "App updater on Linux"): which installation may be updated, the plan
//! for the helper, and the helper itself, which is the package's own launcher (`whmm-launcher`, `update.rs`).
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use super::{FILE_LIST, UpdateContext, processes};

pub(super) const PLAN_NAME: &str = "update.plan";
const LAUNCHER: &str = "wh3mm";
const APP: &str = "wh3mm-app";

/// Only the packaged app, started through its launcher and with all its files, may be updated in place.
pub(super) fn check_install(context: &UpdateContext) -> Result<(), String> {
    let resolved = |path: &Path| fs::canonicalize(path).ok();
    let started_by_launcher = context.exe_name == APP
        && context
            .launcher
            .as_deref()
            .and_then(resolved)
            .is_some_and(|launcher| Some(launcher) == resolved(&context.install_dir.join(LAUNCHER)));
    if !started_by_launcher {
        return Err(
            "In-app updates work only for the packaged Linux app, started with its 'wh3mm' program. Update this \
             installation the way you installed it."
                .to_owned(),
        );
    }
    let incomplete = |name: &str| {
        format!("The installation is incomplete ({name} is missing). Download the current release and unpack it again.")
    };
    let list = fs::read_to_string(context.install_dir.join(FILE_LIST)).map_err(|_| incomplete(FILE_LIST))?;
    match list.lines().find(|name| !context.install_dir.join(name).is_file()) {
        Some(name) => Err(incomplete(name)),
        None => Ok(()),
    }
}

/// What the helper needs to know, as `key NUL value NUL`: any path can be named, and nothing is interpreted.
pub(super) fn write_plan(context: &UpdateContext, source: &Path, temp_dir: &Path) -> std::io::Result<()> {
    let app_dir = fs::canonicalize(&context.install_dir)?;
    let launcher = std::os::unix::process::parent_id();
    let is_launcher = fs::read_link(format!("/proc/{launcher}/exe")).is_ok_and(|exe| exe == app_dir.join(LAUNCHER));
    let launcher = if is_launcher { launcher } else { 0 };
    let start = |pid: u32| processes::created_at(pid).unwrap_or(0).to_string();
    let fields: [(&str, Vec<u8>); 10] = [
        ("app_pid", context.pid.to_string().into_bytes()),
        ("app_start", start(context.pid).into_bytes()),
        ("launcher_pid", launcher.to_string().into_bytes()),
        ("launcher_start", start(launcher).into_bytes()),
        ("source", source.as_os_str().as_bytes().to_vec()),
        ("app_dir", app_dir.as_os_str().as_bytes().to_vec()),
        ("temp_dir", temp_dir.as_os_str().as_bytes().to_vec()),
        ("log", context.log_path.as_os_str().as_bytes().to_vec()),
        ("wait_seconds", context.process_wait_seconds.to_string().into_bytes()),
        ("show_window", u8::from(context.show_window).to_string().into_bytes()),
    ];
    let mut plan = Vec::new();
    for (key, value) in fields {
        plan.extend_from_slice(key.as_bytes());
        plan.push(0);
        plan.extend_from_slice(&value);
        plan.push(0);
    }
    fs::write(temp_dir.join(PLAN_NAME), plan)
}

/// Starts the installed launcher as the helper. It runs from the installation folder, so the temporary folder needs no
/// permission to run programs, and the user's own environment goes with it to the restarted app.
pub(super) fn spawn_helper(context: &UpdateContext, temp_dir: &Path) -> std::io::Result<Child> {
    if let Some(parent) = context.log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let log = fs::OpenOptions::new().create(true).append(true).open(&context.log_path)?;
    let mut command = Command::new(context.install_dir.join(LAUNCHER));
    whmm_core::host_env::restore(&mut command);
    command
        .arg("--apply-update")
        .arg(temp_dir.join(PLAN_NAME))
        .current_dir(&context.install_dir)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(test)]
    command.envs(context.helper_env.iter().map(|(name, value)| (name, value)));
    command.spawn()
}

/// Whether another open file holds a lock on this one.
pub(super) fn is_locked(file: &fs::File) -> bool {
    // SAFETY: a descriptor that is open for the call; the lock goes when the file is closed.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) != 0 }
}
