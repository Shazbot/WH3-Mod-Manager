//! Mod file actions (S11-1): the file operations behind `copyToData`, `copyToDataAsSymbolicLink`, `copyModToData`,
//! `makePackBackup`, the `updateMod` upload folder and the custom-folder copy, sync and status handlers. TypeScript
//! (`src/utility/modFileActionsNative.ts`) keeps the selection from main's own list, the messages, toasts and replies;
//! Rust only runs the file system calls, one blocking task per command, with the semantics Node had.
//!
//! * **Copy** never writes the destination itself (T9g). The bytes go to a new temporary file in the destination
//!   folder (`<name>.whmm-tmp-<pid>-<n>`, created exclusively), by `std::fs::copy` (`CopyFileExW` on Windows, so the
//!   last-write time and attributes come along as before), which is flushed, checked against the source's size and
//!   renamed over the destination in one step. Any failure leaves the previous file as it was and removes the
//!   temporary file. A link at the destination is itself replaced, its target is not written; hard links of the
//!   previous file keep the previous bytes. A folder at the destination is an error, and so is a file that cannot be
//!   opened for writing (read-only, or held open by the game), before anything is copied. When source
//!   and destination are the same file nothing is written: `EBUSY` on Windows, success elsewhere (as libuv).
//!   A temporary file a crash or power loss leaves behind stays; no scan, watcher or list takes it for a mod (it does
//!   not end in `.pack`, `.png` or `.jpg`) and nothing deletes files by pattern. On Linux `std::fs::copy` copies the
//!   permission bits and not the times.
//! * **Symlink** is plain `fs.symlink`: never replaces, an existing destination (an identical link too) is `EEXIST`,
//!   the parent folder is not created, and on Windows the link type follows the target (directory or file).
//! * **Errors** are results, not rejections, so one failed item never hides the others: `{status:"error", code,
//!   message}` with the OS code mapped like the C5/C7 commands plus the few Windows codes libuv names differently.
//!
//! * **Replace** (S11-2) is `std::fs::rename` over an existing destination (`MoveFileExW` with
//!   `MOVEFILE_REPLACE_EXISTING` on Windows): one atomic step, so unlike fs-extra's remove-then-rename there is never
//!   a moment without the destination, and a failure leaves it untouched. Source and destination must share a volume
//!   (`EXDEV` otherwise; fs-extra would have copied).
//! * **Remove file** deletes one regular file (a missing one is success, as `fsExtra.remove`) and refuses folders
//!   (`EISDIR`) and links (`EPERM`).
//!
//! * **Free bytes** (S11-3) is the space the calling user can still use on the volume holding a path:
//!   `GetDiskFreeSpaceExW` (caller-available bytes, quota aware) on Windows, `statfs` `f_bavail * f_bsize` on Linux (what
//!   libuv's `uv_fs_statfs`, behind `fs.statfs`, reports; libuv's source is not in the repository, so that is
//!   **unverified** beyond libuv's documented fields).
//!
//! Paths travel as UTF-16 units like the other commands. These commands are main-only (not in the renderer allow-list `RENDERER_COMMANDS`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileCopyItem {
    pub source_units: Vec<u16>,
    pub dest_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileCopyManyArgs {
    pub items: Vec<ModFileCopyItem>,
    /// Copies in flight at once (libuv's default pool has 4 threads); at least 1.
    pub concurrency: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileSymlinkArgs {
    pub target_units: Vec<u16>,
    pub link_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileHardLinkArgs {
    pub source_units: Vec<u16>,
    pub link_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileCreateDirectoryArgs {
    pub path_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileStatKindsArgs {
    pub paths_units: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileReplaceArgs {
    pub source_units: Vec<u16>,
    pub dest_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileRemoveFileArgs {
    pub path_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileFreeBytesArgs {
    pub path_units: Vec<u16>,
}

/// Bytes the caller can still write on the volume of the path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ModFileFreeBytesResult {
    Ok { bytes: f64 },
    Error { code: Option<String>, message: String },
}

/// `code` is the Node-style OS code (`ENOENT`, `EEXIST`, `EBUSY`, ...) when the OS error has one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ModFileActionResult {
    Ok,
    Error { code: Option<String>, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileCopyManyResult {
    /// One result per input item, in input order.
    pub results: Vec<ModFileActionResult>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ModFileStatKind {
    Directory,
    File,
    Missing,
    Error,
}

/// What `fs.statSync` reports (links followed): the kind, and the size of a file (0 otherwise).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileStatEntry {
    pub kind: ModFileStatKind,
    pub size: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModFileStatKindsResult {
    pub entries: Vec<ModFileStatEntry>,
}

/// The `error_code` mapping of C5/C7, plus the Windows codes libuv names differently (`uv_translate_sys_error`).
fn action_code(error: &io::Error) -> Option<String> {
    if crate::workshop_staging::fs::is_cross_device(error) {
        return Some("EXDEV".to_owned());
    }
    #[cfg(windows)]
    if let Some(name) = match error.raw_os_error() {
        Some(1314) => Some("EPERM"),
        Some(267) => Some("ENOTDIR"),
        Some(123 | 161) => Some("ENOENT"),
        Some(206) => Some("ENAMETOOLONG"),
        _ => None,
    } {
        return Some(name.to_owned());
    }
    error_code(error)
}

/// Free bytes available to the calling user on the volume of `path`.
pub(crate) fn free_bytes(path: &Path) -> io::Result<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetDiskFreeSpaceExW(directory: *const u16, available: *mut u64, total: *mut u64, free: *mut u64) -> i32;
        }
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        if wide[..wide.len() - 1].contains(&0) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "The path contains a NUL"));
        }
        let (mut available, mut total, mut free) = (0u64, 0u64, 0u64);
        // SAFETY: `wide` is NUL terminated and outlives the call; the three out pointers are valid, distinct `u64`s.
        let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut available, &mut total, &mut free) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(available)
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "The path contains a NUL"))?;
        // SAFETY: `statfs` is plain data, so all-zero is a valid value; `c_path` is NUL terminated and outlives the call.
        let mut stats: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut stats) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // libuv: `bsize = f_bsize`, `bavail = f_bavail`; the field types differ per target.
        #[allow(clippy::unnecessary_cast)]
        Ok((stats.f_bavail as u64).saturating_mul(stats.f_bsize as u64))
    }
}

fn outcome(result: io::Result<()>) -> ModFileActionResult {
    match result {
        Ok(()) => ModFileActionResult::Ok,
        Err(error) => ModFileActionResult::Error { code: action_code(&error), message: error.to_string() },
    }
}

fn path(units: &[u16]) -> io::Result<PathBuf> {
    path_from_units(units).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "The path is not valid on this platform"))
}

/// The steps of a copy. Production uses [`RealCopy`]; tests inject a failure at each step.
trait CopySteps {
    fn create_temp(&mut self, dest: &Path) -> io::Result<PathBuf>;
    /// Fills the temporary file this copy created.
    fn copy(&mut self, source: &Path, temp: &Path) -> io::Result<()>;
    fn flush(&mut self, temp: &Path) -> io::Result<()>;
    fn rename(&mut self, temp: &Path, dest: &Path) -> io::Result<()>;
}

struct RealCopy;

impl CopySteps for RealCopy {
    fn create_temp(&mut self, dest: &Path) -> io::Result<PathBuf> {
        // A file name near the 255 character limit leaves no room for the suffix.
        let long = dest.file_name().is_some_and(|name| name.len() > 200);
        let base = if long { dest.with_file_name("whmm-copy") } else { dest.to_path_buf() };
        whmm_core::fs_safe::create_unique_temp(base.as_os_str()).map(|(temp, _)| temp)
    }
    fn copy(&mut self, source: &Path, temp: &Path) -> io::Result<()> {
        fs::copy(source, temp).map(|_| ())
    }
    fn flush(&mut self, temp: &Path) -> io::Result<()> {
        // Flushing needs write access, which a read-only file (a copy of a read-only source) refuses.
        let permissions = fs::metadata(temp)?.permissions();
        let read_only = permissions.readonly();
        if read_only {
            set_read_only(temp, false)?;
        }
        let flushed = fs::OpenOptions::new().write(true).open(temp).and_then(|file| file.sync_all());
        if read_only {
            fs::set_permissions(temp, permissions)?;
        }
        flushed
    }
    fn rename(&mut self, temp: &Path, dest: &Path) -> io::Result<()> {
        retry_while_held(|| fs::rename(temp, dest))
    }
}

/// Windows refuses to open or replace a name another copy of the batch is just renaming onto: tried again briefly.
fn retry_while_held<T>(mut step: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut result = step();
    for _ in 0..5 {
        if !matches!(&result, Err(error) if cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32))) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        result = step();
    }
    result
}

#[allow(clippy::permissions_set_readonly_false)]
fn set_read_only(path: &Path, read_only: bool) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions)
}

/// Whether both names are one file: the same file behind the destination entry (another spelling, a junction on the
/// way, a hard link, a source that is a link to it) or the same entry (a link copied onto itself). A link at the
/// destination that merely points at the source is not.
fn is_same_file(source: &Path, dest: &Path) -> bool {
    let followed = |path: &Path| crate::file_identity::stat(path).ok().map(|stat| (stat.dev, stat.ino));
    let Ok(entry) = fs::symlink_metadata(dest) else { return false };
    if !entry.file_type().is_symlink() {
        return followed(dest).is_some() && followed(dest) == followed(source);
    }
    fs::symlink_metadata(source).is_ok_and(|source_entry| source_entry.file_type().is_symlink())
        && matches!((canonical_entry(source), canonical_entry(dest)), (Some(a), Some(b)) if a == b)
}

/// A link's own path with the links of its folder resolved.
fn canonical_entry(path: &Path) -> Option<PathBuf> {
    Some(fs::canonicalize(path.parent()?).ok()?.join(path.file_name()?))
}

fn os_error(windows: i32, unix: i32) -> io::Error {
    io::Error::from_raw_os_error(if cfg!(windows) { windows } else { unix })
}

fn copy_safely(source: &Path, dest: &Path) -> io::Result<()> {
    copy_safely_with(&mut RealCopy, source, dest)
}

fn copy_safely_with(steps: &mut impl CopySteps, source: &Path, dest: &Path) -> io::Result<()> {
    if is_same_file(source, dest) {
        // `CopyFileW` fails with a sharing violation; libuv's copy succeeds without copying.
        return if cfg!(windows) { Err(os_error(32, 0)) } else { Ok(()) };
    }
    // What an overwrite in place refused: a folder, and a file that cannot be opened for writing (read-only, or held
    // by a game without write sharing: `EACCES`, `EBUSY`). Opening changes nothing.
    if fs::metadata(dest).is_ok_and(|existing| existing.is_dir()) {
        return Err(os_error(5, 21));
    }
    if fs::symlink_metadata(dest).is_ok_and(|entry| entry.file_type().is_file()) {
        match retry_while_held(|| fs::OpenOptions::new().write(true).open(dest)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    let expected = fs::metadata(source)?;
    if expected.is_dir() {
        return Err(os_error(5, 21));
    }
    let temp = steps.create_temp(dest)?;
    let result = (|| {
        steps.copy(source, &temp)?;
        steps.flush(&temp)?;
        let (copied, size) = (fs::metadata(&temp)?.len(), fs::metadata(source)?.len());
        if copied != size || size != expected.len() {
            return Err(io::Error::other(format!("the copy is incomplete ({copied} of {size} bytes)")));
        }
        steps.rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = set_read_only(&temp, false);
        let _ = fs::remove_file(&temp);
    }
    result
}

fn copy_units(item: &ModFileCopyItem) -> io::Result<()> {
    copy_safely(&path(&item.source_units)?, &path(&item.dest_units)?)
}

fn copy_many(items: &[ModFileCopyItem], concurrency: u32) -> Vec<ModFileActionResult> {
    let slots: Vec<Mutex<Option<ModFileActionResult>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    let workers = (concurrency.max(1) as usize).min(items.len().max(1));
    let run = || loop {
        let index = next.fetch_add(1, Ordering::Relaxed);
        let Some(item) = items.get(index) else { break };
        let result = outcome(copy_units(item));
        *slots[index].lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(result);
    };
    if workers <= 1 {
        run();
    } else {
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(run);
            }
        });
    }
    slots
        .into_iter()
        .map(|slot| {
            slot.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner()).unwrap_or(ModFileActionResult::Error {
                code: None,
                message: "the copy did not run".to_owned(),
            })
        })
        .collect()
}

/// `fs.symlink(target, link)` without a type: on Windows the link is a directory link when the target (resolved from
/// the link's folder) is a directory, a file link otherwise.
fn create_symlink(target: &Path, link: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let resolved = link.parent().map(|parent| parent.join(target)).unwrap_or_else(|| target.to_path_buf());
        if fs::metadata(resolved).is_ok_and(|metadata| metadata.is_dir()) {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = (target, link);
        Err(io::Error::other("symbolic links are unsupported"))
    }
}

/// Atomic same-volume rename that replaces an existing destination file.
fn replace_file(source: &Path, dest: &Path) -> io::Result<()> {
    fs::rename(source, dest)
}

fn refusal(code: &str, message: &str) -> ModFileActionResult {
    ModFileActionResult::Error { code: Some(code.to_owned()), message: format!("{code}: {message}") }
}

/// Removes one regular file; a folder or a link (symlink, junction) is refused and left alone.
fn remove_regular_file(path: &Path) -> ModFileActionResult {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return ModFileActionResult::Ok,
        Err(error) => return outcome(Err(error)),
    };
    if crate::mod_files::metadata_is_link(&metadata) {
        return refusal("EPERM", "operation not permitted, the path is a link");
    }
    if metadata.is_dir() {
        return refusal("EISDIR", "illegal operation on a directory");
    }
    outcome(fs::remove_file(path))
}

fn stat_entry(units: &[u16]) -> ModFileStatEntry {
    let metadata = match path_from_units(units) {
        Some(path) => fs::metadata(path),
        None => return ModFileStatEntry { kind: ModFileStatKind::Error, size: 0.0 },
    };
    match metadata {
        Ok(metadata) if metadata.is_dir() => ModFileStatEntry { kind: ModFileStatKind::Directory, size: 0.0 },
        Ok(metadata) => ModFileStatEntry { kind: ModFileStatKind::File, size: metadata.len() as f64 },
        Err(error) if error.kind() == io::ErrorKind::NotFound => ModFileStatEntry { kind: ModFileStatKind::Missing, size: 0.0 },
        Err(_) => ModFileStatEntry { kind: ModFileStatKind::Error, size: 0.0 },
    }
}

// ---- the same operations for the app's own actions (`app/mod_actions.rs`), failures as Node worded them -------

/// `<CODE>: <description>, <syscall> '<path>' -> '<path>'`, the text of `modFileActionsNative.ts`.
pub(crate) fn node_error(error: &io::Error, syscall: &str, paths: &[&Path]) -> String {
    let code = action_code(error);
    let description = match code.as_deref() {
        Some("ENOENT") => "no such file or directory".to_owned(),
        Some("EEXIST") => "file already exists".to_owned(),
        Some("EACCES") => "permission denied".to_owned(),
        Some("EPERM") => "operation not permitted".to_owned(),
        Some("EBUSY") => "resource busy or locked".to_owned(),
        Some("ENOSPC") => "no space left on device".to_owned(),
        Some("EXDEV") => "cross-device link not permitted".to_owned(),
        Some("ENOTDIR") => "not a directory".to_owned(),
        _ => error.to_string(),
    };
    let place = paths.iter().map(|path| format!("'{}'", path.display())).collect::<Vec<_>>().join(" -> ");
    let prefix = code.map(|code| format!("{code}: ")).unwrap_or_default();
    format!("{prefix}{description}, {syscall} {place}")
}

pub(crate) fn copy_file(source: &Path, dest: &Path) -> Result<(), String> {
    copy_safely(source, dest).map_err(|error| node_error(&error, "copyfile", &[source, dest]))
}

/// Every copy runs; the failures in input order.
pub(crate) fn copy_files(items: &[(PathBuf, PathBuf)], concurrency: u32) -> Vec<String> {
    let results: Vec<Mutex<Option<String>>> = items.iter().map(|_| Mutex::new(None)).collect();
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..(concurrency.max(1) as usize).min(items.len()) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some((source, dest)) = items.get(index) else { break };
                *results[index].lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = copy_file(source, dest).err();
            });
        }
    });
    results.into_iter().filter_map(|result| result.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner())).collect()
}

pub(crate) fn symlink(target: &Path, link: &Path) -> Result<(), String> {
    create_symlink(target, link).map_err(|error| node_error(&error, "symlink", &[target, link]))
}

pub(crate) fn create_directory(folder: &Path) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|error| node_error(&error, "mkdir", &[folder]))
}

/// Removes a regular file of ours; a folder or a link of that name stays.
pub(crate) fn remove_file(path: &Path) {
    if let ModFileActionResult::Error { message, .. } = remove_regular_file(path) {
        log::warn!("Could not remove {}: {message}", path.display());
    }
}

/// A copy that replaces the destination only once it is complete.
#[specta::specta]
pub async fn mod_files_copy(ctx: CommandContext, args: ModFileCopyItem) -> Result<ModFileActionResult, CommandError> {
    ctx.backend().spawn_cpu(move || outcome(copy_units(&args))).await
}

/// Copies in input order with at most `concurrency` in flight; every item has its own result.
#[specta::specta]
pub async fn mod_files_copy_many(ctx: CommandContext, args: ModFileCopyManyArgs) -> Result<ModFileCopyManyResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || ModFileCopyManyResult { results: copy_many(&args.items, args.concurrency) })
        .await
}

/// Plain `fs.symlink`: an existing destination fails with `EEXIST`, nothing is replaced.
#[specta::specta]
pub async fn mod_files_symlink(ctx: CommandContext, args: ModFileSymlinkArgs) -> Result<ModFileActionResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            outcome(path(&args.target_units).and_then(|target| create_symlink(&target, &path(&args.link_units)?)))
        })
        .await
}

/// `fs.link`: an existing destination fails with `EEXIST`.
#[specta::specta]
pub async fn mod_files_hard_link(ctx: CommandContext, args: ModFileHardLinkArgs) -> Result<ModFileActionResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            outcome(path(&args.source_units).and_then(|source| fs::hard_link(source, path(&args.link_units)?)))
        })
        .await
}

/// `fs.mkdir(path, {recursive: true})`.
#[specta::specta]
pub async fn mod_files_create_directory(
    ctx: CommandContext,
    args: ModFileCreateDirectoryArgs,
) -> Result<ModFileActionResult, CommandError> {
    ctx.backend().spawn_cpu(move || outcome(path(&args.path_units).and_then(fs::create_dir_all))).await
}

/// `fs.statSync` per path (links followed): directory, file with its size, missing, or another error.
#[specta::specta]
pub async fn mod_files_stat_kinds(ctx: CommandContext, args: ModFileStatKindsArgs) -> Result<ModFileStatKindsResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || ModFileStatKindsResult { entries: args.paths_units.iter().map(|units| stat_entry(units)).collect() })
        .await
}

/// Replaces `dest` with `source` in one atomic rename (same volume). Nothing changes on failure.
#[specta::specta]
pub async fn mod_files_replace(ctx: CommandContext, args: ModFileReplaceArgs) -> Result<ModFileActionResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            outcome(path(&args.source_units).and_then(|source| replace_file(&source, &path(&args.dest_units)?)))
        })
        .await
}

/// Removes one regular file; refuses folders and links.
#[specta::specta]
pub async fn mod_files_remove_file(ctx: CommandContext, args: ModFileRemoveFileArgs) -> Result<ModFileActionResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path(&args.path_units) {
            Ok(path) => remove_regular_file(&path),
            Err(error) => outcome(Err(error)),
        })
        .await
}

/// `fs.statfs(path)`'s `bavail * bsize`: bytes the caller can still use on the volume of `path`.
#[specta::specta]
pub async fn mod_files_free_bytes(ctx: CommandContext, args: ModFileFreeBytesArgs) -> Result<ModFileFreeBytesResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || match path(&args.path_units).and_then(|path| free_bytes(&path)) {
            Ok(bytes) => ModFileFreeBytesResult::Ok { bytes: bytes as f64 },
            Err(error) => ModFileFreeBytesResult::Error { code: action_code(&error), message: error.to_string() },
        })
        .await
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        mod_files_copy,
        mod_files_copy_many,
        mod_files_symlink,
        mod_files_hard_link,
        mod_files_create_directory,
        mod_files_stat_kinds,
        mod_files_replace,
        mod_files_remove_file,
        mod_files_free_bytes
    ]
}

#[cfg(test)]
mod tests;
