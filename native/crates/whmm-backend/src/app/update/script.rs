//! The helper that replaces the installed files once the app has closed: `update.ps1` (from `helper.ps1`) behind a
//! `cmd` bootstrap, because directly detached PowerShell skips `-File` on some Windows systems.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const SCRIPT_NAME: &str = "update.ps1";
pub(crate) const BOOTSTRAP_NAME: &str = "update.cmd";
pub(crate) const READY_NAME: &str = "update-ready";
pub(crate) const CANCEL_NAME: &str = "update-cancelled";
/// Held open by a running helper, so its temp folder is not taken for a stale one.
pub(crate) const LOCK_NAME: &str = "helper.lock";

const TEMPLATE: &str = include_str!("helper.ps1");

#[derive(Debug, Clone)]
pub(crate) struct ScriptOptions {
    pub(crate) app_pid: u32,
    pub(crate) source_dir: PathBuf,
    pub(crate) app_dir: PathBuf,
    pub(crate) exe_name: String,
    pub(crate) log_path: PathBuf,
    pub(crate) temp_dir: PathBuf,
    pub(crate) process_wait_seconds: u32,
    /// How long one file operation is retried while something else holds the file.
    pub(crate) retry_seconds: u32,
    pub(crate) show_window: bool,
    /// Test seam: PowerShell run between a failed copy and its undo.
    #[cfg(test)]
    pub(crate) before_undo: String,
}

/// A PowerShell single-quoted literal. PowerShell also ends it at the typographic quotes.
pub(crate) fn quote(value: &str) -> String {
    let mut out = String::from("'");
    for c in value.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Without the verbatim prefix `canonicalize` adds.
pub(crate) fn plain(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned(),
    }
}

/// The script is addressed relative to the bootstrap: cmd reads `.cmd` files in the OEM code page, so an absolute path
/// would be mangled under a non-ASCII temp folder. `exit` is on the same line because cmd reads line by line and the
/// script deletes this file.
pub(crate) fn bootstrap() -> String {
    format!(
        "@echo off\r\npowershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -WindowStyle Hidden -File \"%~dp0{SCRIPT_NAME}\" & exit\r\n"
    )
}

pub(crate) fn script(options: &ScriptOptions) -> String {
    let path = |path: &Path| quote(&plain(path));
    #[cfg(test)]
    let before_undo = options.before_undo.as_str();
    #[cfg(not(test))]
    let before_undo = "";
    let header = [
        format!("$appPid = {}", options.app_pid),
        format!("$updateSourceDir = {}", path(&options.source_dir)),
        format!("$appDir = {}", path(&options.app_dir)),
        format!(
            "$appExecutablePath = {}",
            path(&options.app_dir.join(&options.exe_name))
        ),
        format!("$updateLogPath = {}", path(&options.log_path)),
        format!("$updateTempDir = {}", path(&options.temp_dir)),
        format!("$readyPath = {}", path(&options.temp_dir.join(READY_NAME))),
        format!("$cancelPath = {}", path(&options.temp_dir.join(CANCEL_NAME))),
        format!("$lockPath = {}", path(&options.temp_dir.join(LOCK_NAME))),
        format!("$processWaitSeconds = {}", options.process_wait_seconds),
        format!("$retrySeconds = {}", options.retry_seconds),
        format!("$showWindow = ${}", options.show_window),
    ]
    .join("\n");
    TEMPLATE
        .replace("\r\n", "\n")
        .replace("#__BEFORE_UNDO__", before_undo)
        // Last, so that no path can be taken for a placeholder.
        .replace("#__SETTINGS__", &header)
}

/// Writes both helper files. Windows PowerShell reads a script without a byte order mark in the ANSI code page.
pub(crate) fn write_helper(options: &ScriptOptions) -> std::io::Result<()> {
    fs::write(
        options.temp_dir.join(SCRIPT_NAME),
        format!("\u{feff}{}", script(options)),
    )?;
    fs::write(options.temp_dir.join(BOOTSTRAP_NAME), bootstrap())
}

fn system32(name: &str) -> PathBuf {
    std::env::var_os("SystemRoot")
        .map(|root| PathBuf::from(root).join("System32").join(name))
        .unwrap_or_else(|| PathBuf::from(name))
}

/// Starts the helper of `temp_dir`, detached. The command line holds only the folder's own ASCII name.
pub(crate) fn spawn_helper(temp_dir: &Path, log_path: &Path) -> std::io::Result<Child> {
    let (Some(root), Some(folder)) = (temp_dir.parent(), temp_dir.file_name()) else {
        return Err(std::io::Error::other("the update folder has no parent"));
    };
    if let Some(parent) = log_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let log = fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    let mut command = Command::new(system32("cmd.exe"));
    command
        .args(["/d", "/c"])
        .arg(format!(".\\{}\\{BOOTSTRAP_NAME}", folder.to_string_lossy()))
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }
    command.spawn()
}

fn append_log(log_path: &Path, message: &str) {
    use std::io::Write as _;
    if let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = write!(log, "{message}\r\n");
    }
}

/// Waits for the ready marker. A helper that is too slow is cancelled and its whole process tree stopped: otherwise it
/// would apply the update when the user next closes the app.
pub(crate) fn wait_until_ready(
    helper: &mut Child,
    temp_dir: &Path,
    log_path: &Path,
    timeout: Duration,
) -> Result<(), String> {
    let ready = temp_dir.join(READY_NAME);
    let deadline = Instant::now() + timeout;
    loop {
        if ready.exists() {
            return Ok(());
        }
        if let Some(status) = helper.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("Update helper exited before becoming ready ({status})."));
        }
        if Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if let Err(error) = fs::write(temp_dir.join(CANCEL_NAME), "cancelled") {
        log::error!("Could not write the update cancellation marker: {error}");
    }
    // The Linux helper is one process.
    if cfg!(windows) {
        let mut kill = Command::new(system32("taskkill.exe"));
        kill.args(["/pid", &helper.id().to_string(), "/t", "/f"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if let Err(error) = kill.status() {
            log::error!("Could not terminate the update helper: {error}");
        }
    }
    let _ = helper.kill();
    let _ = helper.wait();
    append_log(
        log_path,
        &format!(
            "The application gave up after {} seconds waiting for the updater to become ready and stopped it.",
            timeout.as_secs()
        ),
    );
    Err(format!(
        "Update helper did not become ready. See {} for details.",
        log_path.display()
    ))
}
