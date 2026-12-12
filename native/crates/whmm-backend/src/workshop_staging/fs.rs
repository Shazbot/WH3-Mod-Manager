//! Workshop staging filesystem primitives (S6-3 step 1). Planning, compression, optimizer decisions, and the
//! order of checkpoints remain in TypeScript. Paths cross N-API as UTF-16 units, as they do in Node on Windows.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::events::WorkshopStagingCopyProgress;
use crate::game_paths::path_from_units;
use crate::registry::Command;
use serde::{Deserialize, Serialize};

const CHUNK: usize = 8 * 1024 * 1024;

fn bad_path() -> CommandError {
    CommandError::new("INVALID_PATH", "The path is not valid on this platform")
}
fn io_error(e: &io::Error) -> CommandError {
    CommandError::new(error_code(e).unwrap_or_else(|| "IO".into()), e.to_string())
}
fn staging_error_code(e: &io::Error) -> String {
    if e.raw_os_error() == Some(17) {
        "EXDEV".into()
    } else {
        error_code(e).unwrap_or_else(|| "IO".into())
    }
}
fn path(units: &[u16]) -> Result<PathBuf, CommandError> {
    let path = path_from_units(units).ok_or_else(bad_path)?;
    if !path.is_absolute() {
        return Err(bad_path());
    }
    Ok(path)
}
pub(crate) fn path_to_units(path: &Path) -> Vec<u16> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        path.as_os_str().encode_wide().collect()
    }
    #[cfg(not(windows))]
    {
        path.to_string_lossy().encode_utf16().collect()
    }
}
pub(crate) fn normalize_link_target_units(units: Vec<u16>) -> Vec<u16> {
    #[cfg(windows)]
    {
        let prefixes: [Vec<u16>; 2] = [
            r"\\?\".encode_utf16().collect(),
            r"\??\".encode_utf16().collect(),
        ];
        for prefix in prefixes {
            if units.starts_with(&prefix) {
                let rest = &units[prefix.len()..];
                let drive = rest.len() >= 2
                    && (rest[0] as u8).is_ascii_alphabetic()
                    && rest[1] == b':' as u16
                    && (rest.len() == 2 || matches!(rest[2], 47 | 92));
                if drive {
                    return rest.to_vec();
                }
                let unc = rest.len() >= 4
                    && matches!(rest[0], 85 | 117)
                    && matches!(rest[1], 78 | 110)
                    && matches!(rest[2], 67 | 99)
                    && matches!(rest[3], 47 | 92);
                if unc {
                    let mut out = vec![92, 92];
                    out.extend_from_slice(&rest[4..]);
                    return out;
                }
            }
        }
    }
    units
}
fn create_staging_temp(dest: &Path, manifest_style: bool) -> io::Result<(PathBuf, File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    for _ in 0..1024 {
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut name = std::ffi::OsString::new();
        if !manifest_style {
            name.push(".");
        }
        if let Some(base) = dest.file_name() {
            name.push(base);
        }
        name.push(format!(".{}-{n}.tmp", std::process::id()));
        let candidate = dest.parent().unwrap_or_else(|| Path::new(".")).join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => return Ok((candidate, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other(
        "too many Workshop staging temp-name collisions",
    ))
}
fn time_from_ms(ms: f64) -> Result<SystemTime, CommandError> {
    if !ms.is_finite() {
        return Err(CommandError::invalid_args("mtimeMs must be finite"));
    }
    let nanos = (ms * 1_000_000.0).round();
    if !nanos.is_finite() || nanos.abs() > (u64::MAX as f64) {
        return Err(CommandError::invalid_args("mtimeMs is out of range"));
    }
    let duration = Duration::from_nanos(nanos.abs() as u64);
    if nanos < 0.0 {
        UNIX_EPOCH.checked_sub(duration)
    } else {
        UNIX_EPOCH.checked_add(duration)
    }
    .ok_or_else(|| CommandError::invalid_args("mtimeMs is out of range"))
}
fn set_times(file: &File, ms: f64) -> Result<(), CommandError> {
    let modified = time_from_ms(ms)?;
    let times = fs::FileTimes::new()
        .set_accessed(modified)
        .set_modified(modified);
    file.set_times(times).map_err(|e| io_error(&e))
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PathArgs {
    pub path_units: Vec<u16>,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MetadataArgs {
    pub path_units: Vec<u16>,
    /// `stat` for sources, `lstat` for destinations and managed outputs.
    pub follow_links: bool,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MetadataResult {
    pub exists: bool,
    pub size: f64,
    pub mtime_ms: f64,
    pub is_file: bool,
    pub is_directory: bool,
    pub is_link: bool,
    pub link_target_units: Option<Vec<u16>>,
}
fn inspect(path: &Path, follow: bool) -> Result<MetadataResult, CommandError> {
    let meta = if follow {
        fs::metadata(path)
    } else {
        fs::symlink_metadata(path)
    };
    let meta = match meta {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(MetadataResult {
                exists: false,
                size: 0.0,
                mtime_ms: 0.0,
                is_file: false,
                is_directory: false,
                is_link: false,
                link_target_units: None,
            });
        }
        Err(e) => return Err(io_error(&e)),
    };
    let link = !follow && crate::mod_files::metadata_is_link(&meta);
    let target = if link {
        fs::read_link(path)
            .ok()
            .map(|p| normalize_link_target_units(path_to_units(&p)))
    } else {
        None
    };
    let size = if link {
        target
            .as_ref()
            .map(|u: &Vec<u16>| String::from_utf16_lossy(u).len() as f64)
            .unwrap_or(meta.len() as f64)
    } else {
        meta.len() as f64
    };
    let modified = meta.modified().unwrap_or(UNIX_EPOCH);
    let mtime_ms = whmm_core::js::node_mtime_ms(modified).unwrap_or_else(|| {
        let d = UNIX_EPOCH.duration_since(modified).unwrap_or_default();
        -(d.as_secs() as f64 * 1_000.0 + f64::from(d.subsec_nanos()) / 1_000_000.0)
    });
    Ok(MetadataResult {
        exists: true,
        size,
        mtime_ms,
        is_file: meta.is_file() && !link,
        is_directory: meta.is_dir() && !link,
        is_link: link,
        link_target_units: target,
    })
}

#[specta::specta]
pub async fn workshop_staging_inspect(
    ctx: CommandContext,
    args: MetadataArgs,
) -> Result<MetadataResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || inspect(&path(&args.path_units)?, args.follow_links))
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListArgs {
    pub path_units: Vec<u16>,
    pub managed_packs_only: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ListResult {
    pub names: Vec<String>,
}
#[specta::specta]
pub async fn workshop_staging_list(
    ctx: CommandContext,
    args: ListArgs,
) -> Result<ListResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let root = path(&args.path_units)?;
            let entries = match fs::read_dir(root) {
                Ok(x) => x,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(ListResult { names: vec![] });
                }
                Err(e) => return Err(io_error(&e)),
            };
            let mut names = Vec::new();
            for item in entries {
                let item = item.map_err(|e| io_error(&e))?;
                let name = item.file_name().to_string_lossy().into_owned();
                let m = item.file_type().map_err(|e| io_error(&e))?;
                if !args.managed_packs_only
                    || (name.to_lowercase().ends_with(".pack")
                        && (m.is_file()
                            || m.is_symlink()
                            || fs::symlink_metadata(item.path())
                                .map(|x| crate::mod_files::metadata_is_link(&x))
                                .unwrap_or(false)))
                {
                    names.push(name);
                }
            }
            Ok(ListResult { names })
        })
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReadTextArgs {
    pub path_units: Vec<u16>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ReadTextResult {
    pub contents: Option<String>,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
}
#[specta::specta]
pub async fn workshop_staging_read_text(
    ctx: CommandContext,
    args: ReadTextArgs,
) -> Result<ReadTextResult, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let p = path(&args.path_units)?;
            match fs::read(p) {
                Ok(bytes) => Ok(ReadTextResult {
                    contents: Some(String::from_utf8_lossy(&bytes).into_owned()),
                    error_code: None,
                    error_message: None,
                }),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(ReadTextResult {
                    contents: None,
                    error_code: Some("ENOENT".into()),
                    error_message: Some(e.to_string()),
                }),
                Err(e) => Ok(ReadTextResult {
                    contents: None,
                    error_code: error_code(&e),
                    error_message: Some(e.to_string()),
                }),
            }
        })
        .await?
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WriteTextArgs {
    pub path_units: Vec<u16>,
    pub contents: String,
}
#[specta::specta]
pub async fn workshop_staging_write_text(
    ctx: CommandContext,
    args: WriteTextArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let p = path(&args.path_units)?;
            let (temp, mut f) = create_staging_temp(&p, true).map_err(|e| io_error(&e))?;
            let result = (|| {
                f.write_all(args.contents.as_bytes())
                    .map_err(|e| io_error(&e))?;
                drop(f);
                match fs::rename(&temp, &p) {
                    Ok(()) => Ok(()),
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::AlreadyExists
                                | io::ErrorKind::PermissionDenied
                                | io::ErrorKind::DirectoryNotEmpty
                        ) =>
                    {
                        fs::remove_file(&p).map_err(|e| io_error(&e))?;
                        fs::rename(&temp, &p).map_err(|e| io_error(&e))
                    }
                    Err(e) => Err(io_error(&e)),
                }
            })();
            if result.is_err() {
                let _ = fs::remove_file(temp);
            }
            result
        })
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyArgs {
    pub source_path_units: Vec<u16>,
    pub destination_path_units: Vec<u16>,
    pub source_size: f64,
    pub source_mtime_ms: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CopyResult {
    pub bytes_copied: f64,
}
fn rename_replace(temp: &Path, dest: &Path, ctx: &CommandContext) -> Result<(), CommandError> {
    match fs::rename(temp, dest) {
        Ok(()) => Ok(()),
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::AlreadyExists
                    | io::ErrorKind::PermissionDenied
                    | io::ErrorKind::DirectoryNotEmpty
                    | io::ErrorKind::IsADirectory
                    | io::ErrorKind::NotADirectory
            ) =>
        {
            ctx.check_cancelled()?;
            crate::mod_files::remove_entry(dest).map_err(|e| io_error(&e))?;
            fs::rename(temp, dest).map_err(|e| io_error(&e))
        }
        Err(e) => Err(io_error(&e)),
    }
}
pub(crate) fn copy_atomic_with_progress(
    ctx: &CommandContext,
    args: CopyArgs,
    mut on_progress: impl FnMut(u64, u64),
) -> Result<CopyResult, CommandError> {
    if !args.source_size.is_finite() || args.source_size < 0.0 || args.source_size.fract() != 0.0 {
        return Err(CommandError::invalid_args(
            "sourceSize must be a non-negative integer",
        ));
    }
    let source = path(&args.source_path_units)?;
    let dest = path(&args.destination_path_units)?;
    let total = args.source_size as u64;
    let before = fs::metadata(&source).map_err(|e| io_error(&e))?;
    if !before.is_file() {
        return Err(CommandError::new(
            "STAGING_FAILED",
            "Workshop source is not a file",
        ));
    }
    let (temp, mut output) = create_staging_temp(&dest, false).map_err(|e| io_error(&e))?;
    let result = (|| {
        let mut input = File::open(&source).map_err(|e| io_error(&e))?;
        let mut buf = vec![0; CHUNK.min(total.max(1) as usize)];
        let mut copied = 0u64;
        loop {
            ctx.check_cancelled()?;
            let want = (total - copied).min(buf.len() as u64) as usize;
            if want == 0 {
                break;
            }
            let n = input.read(&mut buf[..want]).map_err(|e| io_error(&e))?;
            if n != want {
                return Err(CommandError::new(
                    "STAGING_FAILED",
                    format!("short source read at {copied}"),
                ));
            }
            output.write_all(&buf[..n]).map_err(|e| io_error(&e))?;
            copied += n as u64;
            on_progress(copied, total);
        }
        ctx.check_cancelled()?;
        output.sync_all().map_err(|e| io_error(&e))?;
        set_times(&output, args.source_mtime_ms)?;
        ctx.check_cancelled()?;
        rename_replace(&temp, &dest, ctx)?;
        set_times(&output, args.source_mtime_ms)?;
        drop(output);
        Ok(CopyResult {
            bytes_copied: copied as f64,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
fn copy_atomic(ctx: &CommandContext, args: CopyArgs) -> Result<CopyResult, CommandError> {
    copy_atomic_with_progress(ctx, args, |copied, total| {
        ctx.emit(&WorkshopStagingCopyProgress {
            request_id: ctx.request_id().map(str::to_string),
            bytes_copied: copied,
            total_bytes: total,
        });
    })
}
#[specta::specta]
pub async fn workshop_staging_copy(
    ctx: CommandContext,
    args: CopyArgs,
) -> Result<CopyResult, CommandError> {
    let backend = ctx.backend().clone();
    backend.spawn_cpu(move || copy_atomic(&ctx, args)).await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PairArgs {
    pub source_path_units: Vec<u16>,
    pub destination_path_units: Vec<u16>,
    pub source_size: f64,
    pub source_mtime_ms: f64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct PlaceResult {
    pub method: String,
    pub reason: Option<String>,
    pub bytes_copied: Option<f64>,
}
fn link_temp_path(dest: &Path, attempt: u64) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let sequence = NEXT
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        .wrapping_add(attempt);
    let mut name = std::ffi::OsString::from(".");
    if let Some(base) = dest.file_name() {
        name.push(base)
    }
    name.push(format!(".{}-{sequence}.tmp", std::process::id()));
    dest.parent().unwrap_or_else(|| Path::new(".")).join(name)
}
#[specta::specta]
pub async fn workshop_staging_place_cached(
    ctx: CommandContext,
    args: PairArgs,
) -> Result<PlaceResult, CommandError> {
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let src = path(&args.source_path_units)?;
            let dest = path(&args.destination_path_units)?;
            let mut linked = None;
            let mut link_error = None;
            for attempt in 0..32 {
                let candidate = link_temp_path(&dest, attempt);
                match fs::hard_link(&src, &candidate) {
                    Ok(()) => {
                        linked = Some(candidate);
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        link_error = Some(e);
                        break;
                    }
                }
            }
            if let Some(temp) = linked {
                if let Err(error) = ctx.check_cancelled() {
                    let _ = fs::remove_file(&temp);
                    return Err(error);
                }
                let r = rename_replace(&temp, &dest, &ctx);
                if r.is_err() {
                    let _ = fs::remove_file(temp);
                }
                r?;
                Ok(PlaceResult {
                    method: "hard link".into(),
                    reason: None,
                    bytes_copied: None,
                })
            } else {
                let e = link_error
                    .unwrap_or_else(|| io::Error::other("too many temporary name collisions"));
                let reason = staging_error_code(&e);
                let copied = copy_atomic(
                    &ctx,
                    CopyArgs {
                        source_path_units: args.source_path_units,
                        destination_path_units: args.destination_path_units,
                        source_size: args.source_size,
                        source_mtime_ms: args.source_mtime_ms,
                    },
                )?;
                Ok(PlaceResult {
                    method: "copy".into(),
                    reason: Some(reason),
                    bytes_copied: Some(copied.bytes_copied),
                })
            }
        })
        .await?
}

#[specta::specta]
pub async fn workshop_staging_remove_entry(
    ctx: CommandContext,
    args: PathArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            crate::mod_files::remove_entry(&path(&args.path_units)?).map_err(|e| io_error(&e))
        })
        .await?
}

#[specta::specta]
pub async fn workshop_staging_create_directory(
    ctx: CommandContext,
    args: PathArgs,
) -> Result<(), CommandError> {
    ctx.backend()
        .spawn_cpu(move || fs::create_dir_all(path(&args.path_units)?).map_err(|e| io_error(&e)))
        .await?
}

#[specta::specta]
pub async fn workshop_staging_cleanup_root(
    ctx: CommandContext,
    args: PathArgs,
) -> Result<bool, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let root = path(&args.path_units)?;
            let meta = match fs::symlink_metadata(&root) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(e) => {
                    return Err(CommandError::new(
                        "CLEANUP_FAILED",
                        format!(
                            "Unable to inspect Workshop staging destination {}: {e}",
                            root.display()
                        ),
                    ));
                }
            };
            if crate::mod_files::metadata_is_link(&meta) || !meta.is_dir() {
                return Err(CommandError::new(
                    "CLEANUP_FAILED",
                    format!(
                        "Refusing to remove a non-directory Workshop staging destination: {}",
                        root.display()
                    ),
                ));
            }
            crate::mod_files::remove_entry(&root).map_err(|error| {
                CommandError::new(
                    "CLEANUP_FAILED",
                    format!(
                        "Unable to clean Workshop staging destination {}: {error}",
                        root.display()
                    ),
                )
            })?;
            Ok(true)
        })
        .await?
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FolderInfo {
    pub size: f64,
    pub has_contents: bool,
}
fn link_count(path: &Path, meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        let _ = path;
        use std::os::unix::fs::MetadataExt;
        meta.nlink()
    }
    #[cfg(windows)]
    {
        use std::{
            ffi::c_void,
            os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        };
        #[repr(C)]
        struct FileTime {
            low: u32,
            high: u32,
        }
        #[repr(C)]
        struct Info {
            attributes: u32,
            creation: FileTime,
            access: FileTime,
            write: FileTime,
            volume: u32,
            size_high: u32,
            size_low: u32,
            links: u32,
            index_high: u32,
            index_low: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetFileInformationByHandle(handle: *mut c_void, info: *mut Info) -> i32;
        }
        let _ = meta;
        if let Ok(file) = fs::OpenOptions::new()
            .access_mode(0x80)
            .share_mode(0x7)
            .open(path)
        {
            let mut info = std::mem::MaybeUninit::<Info>::uninit();
            // SAFETY: `file` owns a valid Windows handle and `info` points to writable storage of the documented ABI size.
            if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } != 0 {
                return unsafe { info.assume_init() }.links as u64;
            }
        }
        1
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        1
    }
}
fn folder_file_size(root: &Path) -> Result<u64, CommandError> {
    let entries = fs::read_dir(root).map_err(|e| io_error(&e))?;
    let mut total = 0u64;
    for entry in entries {
        let entry = entry.map_err(|e| io_error(&e))?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).map_err(|e| io_error(&e))?;
        if crate::mod_files::metadata_is_link(&meta) {
            continue;
        }
        if meta.is_dir() {
            total = total.saturating_add(folder_file_size(&path)?)
        } else if meta.is_file() && link_count(&path, &meta) <= 1 {
            total = total.saturating_add(meta.len())
        }
    }
    Ok(total)
}
#[specta::specta]
pub async fn workshop_staging_folder_info(
    ctx: CommandContext,
    args: PathArgs,
) -> Result<FolderInfo, CommandError> {
    ctx.backend()
        .spawn_cpu(move || {
            let root = path(&args.path_units)?;
            let meta = match fs::symlink_metadata(&root) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    return Ok(FolderInfo {
                        size: 0.0,
                        has_contents: false,
                    });
                }
                Err(e) => {
                    return Err(CommandError::new(
                        "CLEANUP_FAILED",
                        format!(
                            "Unable to inspect Workshop staging destination {}: {e}",
                            root.display()
                        ),
                    ));
                }
            };
            if crate::mod_files::metadata_is_link(&meta) || !meta.is_dir() {
                return Err(CommandError::new(
                    "CLEANUP_FAILED",
                    format!(
                        "Refusing to inspect a non-directory Workshop staging destination: {}",
                        root.display()
                    ),
                ));
            }
            let mut entries = fs::read_dir(&root).map_err(|e| io_error(&e))?;
            let has_contents = entries
                .next()
                .transpose()
                .map_err(|e| io_error(&e))?
                .is_some();
            Ok(FolderInfo {
                size: folder_file_size(&root)? as f64,
                has_contents,
            })
        })
        .await?
}
pub(crate) fn reclaimable_size(path: &Path) -> Result<u64, CommandError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(io_error(&e)),
    };
    if crate::mod_files::metadata_is_link(&meta) {
        return Ok(0);
    }
    if meta.is_file() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            return Ok(meta.blocks().saturating_mul(512));
        }
        #[cfg(not(unix))]
        {
            return Ok(meta.len());
        }
    }
    if meta.is_dir() {
        let mut total = 0u64;
        for entry in fs::read_dir(path).map_err(|e| io_error(&e))? {
            total =
                total.saturating_add(reclaimable_size(&entry.map_err(|e| io_error(&e))?.path())?)
        }
        return Ok(total);
    }
    Ok(0)
}
#[specta::specta]
pub async fn workshop_staging_reclaimable_size(
    ctx: CommandContext,
    args: PathArgs,
) -> Result<f64, CommandError> {
    ctx.backend()
        .spawn_cpu(move || Ok(reclaimable_size(&path(&args.path_units)?)? as f64))
        .await?
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SymlinkArgs {
    pub source_path_units: Vec<u16>,
    pub destination_path_units: Vec<u16>,
}
#[specta::specta]
pub async fn workshop_staging_create_symlink(
    ctx: CommandContext,
    args: SymlinkArgs,
) -> Result<(), CommandError> {
    let backend = ctx.backend().clone();
    backend
        .spawn_cpu(move || {
            ctx.check_cancelled()?;
            let src = path(&args.source_path_units)?;
            let dest = path(&args.destination_path_units)?;
            let mut selected = None;
            let mut create_error = None;
            for attempt in 0..32 {
                let temp = link_temp_path(&dest, attempt);
                #[cfg(windows)]
                let created = std::os::windows::fs::symlink_file(&src, &temp);
                #[cfg(unix)]
                let created = std::os::unix::fs::symlink(&src, &temp);
                #[cfg(not(any(windows, unix)))]
                let created: io::Result<()> =
                    Err(io::Error::other("file symlinks are unsupported"));
                match created {
                    Ok(()) => {
                        selected = Some(temp);
                        break;
                    }
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => {
                        create_error = Some(e);
                        break;
                    }
                }
            }
            let temp = selected.ok_or_else(|| {
                io_error(
                    &create_error
                        .unwrap_or_else(|| io::Error::other("too many temporary name collisions")),
                )
            })?;
            let result = (|| {
                ctx.check_cancelled()?;
                rename_replace(&temp, &dest, &ctx)?;
                Ok(())
            })();
            if result.is_err() {
                let _ = crate::mod_files::remove_entry(&temp);
            }
            result
        })
        .await?
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        workshop_staging_inspect,
        workshop_staging_list,
        workshop_staging_read_text,
        workshop_staging_write_text,
        workshop_staging_copy,
        workshop_staging_place_cached,
        workshop_staging_remove_entry,
        workshop_staging_create_directory,
        workshop_staging_cleanup_root,
        workshop_staging_folder_info,
        workshop_staging_reclaimable_size,
        workshop_staging_create_symlink
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventSink, NullSink};
    use std::sync::{Arc, Mutex};
    struct CancelSink {
        backend: Mutex<Option<crate::Backend>>,
    }
    impl EventSink for CancelSink {
        fn emit(&self, name: &str, _payload_json: String) {
            if name == "workshop_staging_copy_progress" {
                if let Some(b) = self.backend.lock().unwrap().as_ref() {
                    b.cancel("cancel-copy")
                }
            }
        }
    }
    fn temp() -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let p = std::env::temp_dir().join(format!(
            "whmm-staging-test-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&p).unwrap();
        p
    }
    fn units(p: &Path) -> Vec<u16> {
        path_to_units(p)
    }
    #[cfg(windows)]
    #[test]
    fn readlink_prefixes_match_libuv_path_code_units() {
        for (input, expected) in [
            (r"\\?\C:\Mods\x.pack", r"C:\Mods\x.pack"),
            (r"\??\C:\Mods\x.pack", r"C:\Mods\x.pack"),
            (r"\\?\UNC\server\share\x.pack", r"\\server\share\x.pack"),
        ] {
            assert_eq!(
                normalize_link_target_units(input.encode_utf16().collect()),
                expected.encode_utf16().collect::<Vec<_>>()
            );
        }
    }
    #[tokio::test]
    async fn atomic_copy_preserves_bytes_and_mtime_and_replaces() {
        let root = temp();
        let src = root.join("in.pack");
        let dst = root.join("out.pack");
        fs::write(&src, b"staging bytes").unwrap();
        fs::write(&dst, b"old").unwrap();
        let ms = 1_700_000_000_000.0;
        let backend = crate::Backend::new("test", Arc::new(NullSink));
        let args = CopyArgs {
            source_path_units: units(&src),
            destination_path_units: units(&dst),
            source_size: 13.0,
            source_mtime_ms: ms,
        };
        let json = serde_json::to_string(&args).unwrap();
        let result = serde_json::from_str::<CopyResult>(
            &backend
                .call("workshop_staging_copy", &json, Some("copy-test"))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result.bytes_copied, 13.0);
        let metadata = fs::metadata(&dst).unwrap();
        let actual = whmm_core::js::node_mtime_ms(metadata.modified().unwrap()).unwrap();
        let accessed = whmm_core::js::node_mtime_ms(metadata.accessed().unwrap()).unwrap();
        assert!((actual - ms).abs() < 2.0);
        assert!((accessed - ms).abs() < 2.0);
        assert_eq!(fs::read(&dst).unwrap(), b"staging bytes");
        let _ = fs::remove_dir_all(root);
    }
    #[test]
    fn removal_does_not_follow_symlink() {
        let root = temp();
        let target = root.join("target");
        let link = root.join("link");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"safe").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&target, &link).unwrap();
        crate::mod_files::remove_entry(&link).unwrap();
        assert!(target.join("keep").exists());
        assert!(!link.exists());
        let _ = fs::remove_dir_all(root);
    }
    #[tokio::test]
    async fn cancellation_removes_only_the_temp_and_releases_request_id() {
        let root = temp();
        let src = root.join("big.pack");
        let dst = root.join("published.pack");
        let mut f = File::create(&src).unwrap();
        f.write_all(&vec![7u8; CHUNK * 2]).unwrap();
        drop(f);
        let sink = Arc::new(CancelSink {
            backend: Mutex::new(None),
        });
        let backend = crate::Backend::new("test", sink.clone());
        *sink.backend.lock().unwrap() = Some(backend.clone());
        let args = CopyArgs {
            source_path_units: units(&src),
            destination_path_units: units(&dst),
            source_size: (CHUNK * 2) as f64,
            source_mtime_ms: 1_700_000_000_000.0,
        };
        let json = serde_json::to_string(&args).unwrap();
        assert!(
            backend
                .call("workshop_staging_copy", &json, Some("cancel-copy"))
                .await
                .is_err()
        );
        assert!(!dst.exists());
        assert!(
            backend
                .call("native_status", "{}", Some("cancel-copy"))
                .await
                .is_ok()
        );
        let leftovers = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p != &src)
            .collect::<Vec<_>>();
        assert!(
            leftovers.is_empty(),
            "leftover staging temps: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(root);
    }
    #[tokio::test]
    async fn cached_pack_uses_a_real_hard_link_when_supported() {
        let root = temp();
        let src = root.join("cached.pack");
        let dst = root.join("stage.pack");
        fs::write(&src, b"hard link").unwrap();
        let backend = crate::Backend::new("test", Arc::new(NullSink));
        let args = PairArgs {
            source_path_units: units(&src),
            destination_path_units: units(&dst),
            source_size: 9.0,
            source_mtime_ms: 1_700_000_000_000.0,
        };
        let json = serde_json::to_string(&args).unwrap();
        let result = serde_json::from_str::<PlaceResult>(
            &backend
                .call("workshop_staging_place_cached", &json, None)
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(result.method, "hard link");
        assert_eq!(
            fs::metadata(&src).unwrap().len(),
            fs::metadata(&dst).unwrap().len()
        );
        assert!(link_count(&src, &fs::metadata(&src).unwrap()) >= 2);
        let _ = fs::remove_dir_all(root);
    }
    #[tokio::test]
    async fn copy_rejects_wrong_size_without_touching_destination() {
        let root = temp();
        let src = root.join("s");
        let dst = root.join("d");
        fs::write(&src, b"abc").unwrap();
        fs::write(&dst, b"old").unwrap();
        let backend = crate::Backend::new("test", Arc::new(NullSink));
        let args = CopyArgs {
            source_path_units: units(&src),
            destination_path_units: units(&dst),
            source_size: 4.0,
            source_mtime_ms: 0.0,
        };
        let json = serde_json::to_string(&args).unwrap();
        assert!(
            backend
                .call("workshop_staging_copy", &json, Some("copy-test"))
                .await
                .is_err()
        );
        assert_eq!(fs::read(dst).unwrap(), b"old");
        let _ = fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn cleanup_refuses_root_links_but_removes_nested_links_without_following() {
        let parent = temp();
        let target = parent.join("outside");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("keep"), b"safe").unwrap();
        let root_link = parent.join("root-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &root_link).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&target, &root_link).unwrap();
        let backend = crate::Backend::new("test", Arc::new(NullSink));
        let json = serde_json::to_string(&PathArgs {
            path_units: units(&root_link),
        })
        .unwrap();
        assert!(
            backend
                .call("workshop_staging_cleanup_root", &json, None)
                .await
                .is_err()
        );
        assert!(target.join("keep").exists());
        let staging = parent.join("staging");
        let nested = staging.join("nested-link");
        fs::create_dir(&staging).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, &nested).unwrap();
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&target, &nested).unwrap();
        let json = serde_json::to_string(&PathArgs {
            path_units: units(&staging),
        })
        .unwrap();
        backend
            .call("workshop_staging_cleanup_root", &json, None)
            .await
            .unwrap();
        assert!(!staging.exists());
        assert!(target.join("keep").exists());
        let _ = fs::remove_dir_all(parent);
    }

    #[tokio::test]
    async fn manifest_write_never_recursively_removes_a_same_name_directory() {
        let root = temp();
        let manifest = root.join("manifest.json");
        fs::create_dir(&manifest).unwrap();
        fs::write(manifest.join("keep"), b"safe").unwrap();
        let backend = crate::Backend::new("test", Arc::new(NullSink));
        let args = WriteTextArgs {
            path_units: units(&manifest),
            contents: "{}\n".into(),
        };
        let json = serde_json::to_string(&args).unwrap();
        assert!(
            backend
                .call("workshop_staging_write_text", &json, None)
                .await
                .is_err()
        );
        assert_eq!(fs::read(manifest.join("keep")).unwrap(), b"safe");
        let leftovers = fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p != &manifest)
            .collect::<Vec<_>>();
        assert!(
            leftovers.is_empty(),
            "leftover manifest temps: {leftovers:?}"
        );
        let _ = fs::remove_dir_all(root);
    }
}
