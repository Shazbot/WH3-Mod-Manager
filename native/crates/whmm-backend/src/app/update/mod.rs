//! The app updater: check, prepare (download, verify, unpack, write the helper), apply (start the helper, then the shell
//! exits) or cancel. Shells ask the user between prepare and apply. Windows (a PowerShell helper, `script.rs`) and the
//! packaged Linux app (the launcher is the helper, `linux.rs`).
#[cfg(unix)]
pub(crate) mod linux;
pub(crate) mod processes;
pub(crate) mod release;
pub(crate) mod script;
pub(crate) mod unpack;

#[cfg(test)]
mod tests;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use crate::error::CommandError;
use crate::http_lookup::Cancel;
pub use release::AppUpdateData;
use release::Endpoint;

const TEMP_PREFIX: &str = "wh3mm-update-";
/// The list of its own files in the Linux package.
const FILE_LIST: &str = "package-files.txt";

/// The texts of the question and of the error box, in the current language.
#[derive(Debug, Clone)]
pub struct UpdateTexts {
    pub ready: String,
    pub ready_message: String,
    pub now: String,
    pub cancel: String,
    pub failed: String,
    pub failed_message: String,
}

#[derive(Debug, Clone)]
pub(crate) struct UpdateContext {
    pub(crate) is_dev: bool,
    pub(crate) windows: bool,
    pub(crate) version: String,
    pub(crate) install_dir: PathBuf,
    pub(crate) exe_name: String,
    /// `wh3mm` of the Linux package that started this app.
    #[cfg_attr(windows, expect(dead_code, reason = "only the Linux restart reads it"))]
    pub(crate) launcher: Option<PathBuf>,
    pub(crate) temp_root: PathBuf,
    pub(crate) log_path: PathBuf,
    pub(crate) pid: u32,
    pub(crate) endpoint: Endpoint,
    pub(crate) max_download: u64,
    pub(crate) unpack_limits: unpack::UnpackLimits,
    pub(crate) stall_timeout: Duration,
    pub(crate) ready_timeout: Duration,
    pub(crate) process_wait_seconds: u32,
    pub(crate) retry_seconds: u32,
    pub(crate) show_window: bool,
    /// The environment of the helper in tests, so that it and the app it restarts stay out of the user's folders.
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) helper_env: Vec<(&'static str, PathBuf)>,
}

impl UpdateContext {
    pub(crate) fn new(is_dev: bool, version: String, user_data_dir: &str) -> Self {
        let exe = std::env::current_exe().unwrap_or_default();
        UpdateContext {
            is_dev,
            windows: cfg!(windows),
            version,
            install_dir: exe.parent().map(Path::to_path_buf).unwrap_or_default(),
            exe_name: exe
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "wh3mm.exe".to_owned()),
            launcher: std::env::var_os("WHMM_LAUNCHER").map(PathBuf::from),
            temp_root: std::env::temp_dir(),
            log_path: Path::new(user_data_dir).join("update.log"),
            pid: std::process::id(),
            endpoint: Endpoint::default(),
            max_download: 1 << 30,
            unpack_limits: unpack::UnpackLimits {
                entries: 50_000,
                bytes: 4 << 30,
            },
            stall_timeout: Duration::from_secs(60),
            // Generous: a cold Windows PowerShell start under antivirus scanning can take well over ten seconds.
            ready_timeout: Duration::from_secs(30),
            process_wait_seconds: 30,
            retry_seconds: 15,
            show_window: true,
            #[cfg(all(test, target_os = "linux"))]
            helper_env: Vec::new(),
        }
    }

    fn temp_dir(&self) -> PathBuf {
        self.temp_root.join(format!("{TEMP_PREFIX}{}", self.pid))
    }
}

#[derive(Debug, Default)]
enum Slot {
    #[default]
    Idle,
    Busy,
    Prepared(PathBuf),
}

/// One update at a time.
#[derive(Debug, Default)]
pub(crate) struct UpdateSlot(Mutex<Slot>);

impl UpdateSlot {
    fn lock(&self) -> MutexGuard<'_, Slot> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn set(&self, slot: Slot) {
        *self.lock() = slot;
    }
}

/// Frees the slot unless the update got as far as a question to the user.
struct Claim {
    slot: Arc<UpdateSlot>,
    keep: bool,
}

impl Drop for Claim {
    fn drop(&mut self) {
        if !self.keep {
            self.slot.set(Slot::Idle);
        }
    }
}

/// Keeps updates out while the guard lives; `None` while one is in progress.
#[cfg(windows)]
pub(crate) fn hold(slot: &Arc<UpdateSlot>) -> Option<impl Drop + use<>> {
    let mut state = slot.lock();
    if !matches!(*state, Slot::Idle) {
        return None;
    }
    *state = Slot::Busy;
    Some(Claim {
        slot: slot.clone(),
        keep: false,
    })
}

#[cfg(unix)]
fn check_linux(context: &UpdateContext) -> Result<(), CommandError> {
    if !cfg!(target_os = "linux") {
        return Err(failed("In-app updates are not supported on this system."));
    }
    linux::check_install(context).map_err(failed)
}

#[cfg(not(unix))]
fn check_linux(_: &UpdateContext) -> Result<(), CommandError> {
    Err(failed("In-app updates are not supported on this system."))
}

fn failed(message: impl Into<String>) -> CommandError {
    CommandError::new("UPDATE_FAILED", message)
}

fn remove_folder(path: &Path) {
    // `remove_dir_all` removes a link itself and never what it points to.
    if let Err(error) = fs::remove_dir_all(path) {
        if error.kind() != std::io::ErrorKind::NotFound {
            log::warn!("Could not remove {}: {error}", path.display());
        }
    }
}

fn require_space(folder: &Path, needed: u64) -> Result<(), CommandError> {
    match crate::mod_file_actions::free_bytes(folder) {
        Ok(free) if free < needed => Err(failed(format!(
            "Not enough free disk space for the update in {}: {} MB needed, {} MB free.",
            folder.display(),
            needed.div_ceil(1 << 20),
            free >> 20
        ))),
        Ok(_) => Ok(()),
        Err(error) => {
            log::warn!("Could not read the free space of {}: {error}", folder.display());
            Ok(())
        }
    }
}

fn has_write_access(folder: &Path) -> bool {
    let probe = folder.join(format!(".wh3mm-write-probe-{}", std::process::id()));
    let written = fs::write(&probe, "").is_ok();
    let _ = fs::remove_file(probe);
    written
}

pub(crate) async fn prepare(
    slot: &Arc<UpdateSlot>,
    context: &UpdateContext,
    url: &str,
    cancel: &impl Cancel,
) -> Result<(), CommandError> {
    if context.is_dev {
        return Err(failed("Updates not available in development mode"));
    }
    if !context.windows {
        check_linux(context)?;
    }
    {
        let mut state = slot.lock();
        if !matches!(*state, Slot::Idle) {
            return Err(failed("An update is already in progress."));
        }
        *state = Slot::Busy;
    }
    let mut claim = Claim {
        slot: slot.clone(),
        keep: false,
    };
    if !has_write_access(&context.install_dir) {
        return Err(failed(format!(
            "Cannot write to the installation directory {}, so the update cannot be applied. Reinstall somewhere writable or update through your package manager.",
            context.install_dir.display()
        )));
    }

    let platform = if context.windows { "win32" } else { "linux" };
    let (_, asset) = release::fetch_update(cancel, &context.endpoint, &context.version, platform).await?;
    let asset = asset
        .filter(|asset| asset.url == url)
        .ok_or_else(|| failed("The download address is not the one of the latest release."))?;
    // The archive and its unpacked copy.
    require_space(&context.temp_root, asset.size.unwrap_or(0).saturating_mul(4))?;

    let temp_dir = context.temp_dir();
    remove_folder(&temp_dir);
    create_temp_dir(&temp_dir).map_err(|e| failed(format!("Cannot create {}: {e}", temp_dir.display())))?;
    let result = stage(context, &asset, &temp_dir, cancel).await;
    if let Err(error) = result {
        remove_folder(&temp_dir);
        return Err(error);
    }
    claim.keep = true;
    slot.set(Slot::Prepared(temp_dir));
    Ok(())
}

async fn stage(
    context: &UpdateContext,
    asset: &release::Asset,
    temp_dir: &Path,
    cancel: &impl Cancel,
) -> Result<(), CommandError> {
    let zip = temp_dir.join("update.zip");
    release::download(
        cancel,
        &context.endpoint,
        asset,
        &zip,
        context.max_download,
        context.stall_timeout,
    )
    .await
    .map_err(failed)?;

    let staging = temp_dir.join("staging");
    let limits = context.unpack_limits;
    let windows = context.windows;
    let (source_dir, unpacked) = tokio::task::spawn_blocking(move || {
        let unpacked = unpack::unpack(&zip, &staging, limits)?;
        Ok::<_, String>((unpack::update_source_dir(&staging, windows)?, unpacked))
    })
    .await
    .map_err(|e| failed(e.to_string()))?
    .map_err(failed)?;
    // The new files are copied before the old ones go.
    require_space(&context.install_dir, unpacked)?;
    #[cfg(unix)]
    if !context.windows {
        return linux::write_plan(context, &source_dir, temp_dir).map_err(|e| failed(e.to_string()));
    }

    let options = script::ScriptOptions {
        app_pid: context.pid,
        source_dir,
        app_dir: fs::canonicalize(&context.install_dir).unwrap_or_else(|_| context.install_dir.clone()),
        exe_name: context.exe_name.clone(),
        log_path: context.log_path.clone(),
        temp_dir: temp_dir.to_path_buf(),
        process_wait_seconds: context.process_wait_seconds,
        retry_seconds: context.retry_seconds,
        show_window: context.show_window,
        #[cfg(test)]
        before_undo: String::new(),
    };
    script::write_helper(&options).map_err(|e| failed(e.to_string()))
}

/// The user said no.
pub(crate) fn cancel(slot: &UpdateSlot) {
    let mut state = slot.lock();
    if let Slot::Prepared(temp_dir) = &*state {
        remove_folder(temp_dir);
        *state = Slot::Idle;
    }
}

fn spawn_helper(context: &UpdateContext, temp_dir: &Path) -> std::io::Result<std::process::Child> {
    #[cfg(unix)]
    if !context.windows {
        return linux::spawn_helper(context, temp_dir);
    }
    script::spawn_helper(temp_dir, &context.log_path)
}

/// A new folder. On Linux the temporary folder is everybody's: only this user may see into ours, and one that
/// somebody else made under our name is not used.
fn create_temp_dir(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    fs::create_dir_all(path)
}

/// Starts the helper and waits until it is ready. On success the shell must exit; the slot stays taken. Blocking.
pub(crate) fn apply(slot: &Arc<UpdateSlot>, context: &UpdateContext) -> Result<(), CommandError> {
    let temp_dir = {
        let mut state = slot.lock();
        match std::mem::replace(&mut *state, Slot::Busy) {
            Slot::Prepared(temp_dir) => temp_dir,
            other => {
                *state = other;
                return Err(failed("No update is ready to be installed."));
            }
        }
    };
    let mut claim = Claim {
        slot: slot.clone(),
        keep: false,
    };
    let blocking = processes::blocking_processes(&context.install_dir).map_err(|e| failed(e.to_string()))?;
    if !blocking.is_empty() {
        remove_folder(&temp_dir);
        let names: Vec<String> = blocking
            .iter()
            .map(|running| {
                let name = running.path.file_name().unwrap_or(running.path.as_os_str());
                format!("{} (process {})", name.to_string_lossy(), running.pid)
            })
            .collect();
        return Err(failed(format!(
            "Close these programs that run from the installation folder, then update again: {}.",
            names.join(", ")
        )));
    }
    let mut helper = spawn_helper(context, &temp_dir).map_err(|e| failed(e.to_string()))?;
    script::wait_until_ready(&mut helper, &temp_dir, &context.log_path, context.ready_timeout).map_err(failed)?;
    claim.keep = true;
    Ok(())
}

impl crate::app::AppApi<'_> {
    fn update_context(&self) -> Result<UpdateContext, CommandError> {
        let facts = self
            .state()
            .facts()
            .ok_or_else(|| failed("The app state is not initialised"))?;
        Ok(UpdateContext::new(
            facts.is_dev,
            facts.app_version,
            &facts.user_data_dir,
        ))
    }

    /// `getUpdateData`: removes what earlier updates left in the temp folder, then asks for the latest release.
    pub async fn update_check(&self) -> Result<AppUpdateData, CommandError> {
        let context = self.update_context()?;
        let temp_root = context.temp_root.clone();
        let pid = context.pid;
        let _ = tokio::task::spawn_blocking(move || remove_stale_temp_dirs(&temp_root, pid)).await;
        let platform = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            _ => "linux",
        };
        let (data, _) = release::fetch_update(
            &crate::http_lookup::NeverCancel,
            &context.endpoint,
            &context.version,
            platform,
        )
        .await?;
        Ok(data)
    }

    /// Downloads and stages the update of `url`. On success follow with `update_apply` or `update_cancel`.
    pub async fn update_prepare(&self, url: &str) -> Result<(), CommandError> {
        let context = self.update_context()?;
        prepare(&self.state().update, &context, url, &crate::http_lookup::NeverCancel).await
    }

    /// Starts the update helper; the shell exits when this succeeds. Blocking.
    pub fn update_apply(&self) -> Result<(), CommandError> {
        apply(&self.state().update, &self.update_context()?)
    }

    pub fn update_cancel(&self) {
        cancel(&self.state().update);
    }

    pub fn update_texts(&self) -> UpdateTexts {
        let language = self.state().read(|inner| {
            inner
                .fields
                .get("currentLanguage")
                .and_then(|value| value.as_str())
                .unwrap_or("en")
                .to_owned()
        });
        let text = |key| crate::app::launch_i18n::translate(&language, key, None, &[]);
        UpdateTexts {
            ready: text("updateReady"),
            ready_message: text("updateReadyMessage"),
            now: text("updateNow"),
            cancel: text("cancel"),
            failed: text("updateFailed"),
            failed_message: text("updateFailedMessage"),
        }
    }
}

/// The pid of a folder named exactly `wh3mm-update-<digits>`.
fn temp_dir_pid(name: &str) -> Option<u32> {
    let digits = name.strip_prefix(TEMP_PREFIX)?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok()
}

fn is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

/// Whether the helper of this folder still holds its lock.
fn helper_at_work(folder: &Path) -> bool {
    let mut options = fs::OpenOptions::new();
    options.write(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(0);
    }
    match options.open(folder.join(script::LOCK_NAME)) {
        #[cfg(unix)]
        Ok(file) => linux::is_locked(&file),
        #[cfg(not(unix))]
        Ok(_) => false,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Removes the staging folders of earlier updates (hundreds of megabytes each).
pub(crate) fn remove_stale_temp_dirs(temp_root: &Path, own_pid: u32) {
    let Ok(entries) = fs::read_dir(temp_root) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(temp_dir_pid) else {
            continue;
        };
        let path = entry.path();
        let is_folder = fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_dir() && !is_link(&metadata));
        if !is_folder || pid == own_pid || processes::is_running(pid) || helper_at_work(&path) {
            continue;
        }
        remove_folder(&path);
    }
}
