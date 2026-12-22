//! Checked deletes of user mods (C5 part 3). TypeScript (`src/utility/userModDelete.ts`) keeps choosing the mod from
//! main's own list, Steam, toasts and the IPC handlers; the checks and the removals run here, in one blocking task per
//! command, so nothing sits between a check and its delete beyond what the OS forces.
//!
//! Every comparison is lexical against the configured roots and mirrors Node's `path.win32` for absolute paths
//! (`normalizePathForCompare`): users junction `data` and libraries onto other drives, so no root is ever
//! canonicalised. Only the final entry is examined with `symlink_metadata` and never followed. Every reparse point is
//! a link (junction, symlink, cloud placeholder, any tag) and is removed as a link; the recursive walk never
//! descends into one. `removeDataLinkPointingAt` is the one synchronous entry here ([`remove_data_link_pointing_at`], a
//! plain function the Node addon exports as a sync call, S11-3: it must have no await between it and the scope check).
//! Paths travel as UTF-16 units like the other commands. A relative path or root is a command error (Node resolves
//! it against the cwd).

use std::fs;
use std::io;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::backend::CommandContext;
use crate::collect_commands;
use crate::config_io::error_code;
use crate::error::CommandError;
use crate::game_paths::path_from_units;
use crate::registry::Command;

#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRootsArgs {
    pub game_path_units: Option<Vec<u16>>,
    pub data_folder_units: Option<Vec<u16>>,
    pub content_folder_units: Option<Vec<u16>>,
    pub custom_mod_folder_units: Vec<Vec<u16>>,
    pub protected_folder_units: Vec<Vec<u16>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoveUserPackArgs {
    pub roots: DeleteRootsArgs,
    pub path_units: Vec<u16>,
    /// The listed mod's size / `lastChangedLocal`; absent or not a usable number means "not compared".
    pub size: Option<f64>,
    pub last_changed_local: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoveDataEntryArgs {
    pub roots: DeleteRootsArgs,
    pub path_units: Vec<u16>,
    pub allow_modding: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoveWorkshopFolderArgs {
    pub roots: DeleteRootsArgs,
    pub mod_path_units: Vec<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RemoveFolderArgs {
    pub path_units: Vec<u16>,
}

/// `reason` is the exact text the UI shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum ModFilesResult {
    Removed,
    Refused { reason: String },
}

fn refused(reason: impl Into<String>) -> io::Result<ModFilesResult> {
    Ok(ModFilesResult::Refused { reason: reason.into() })
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_owned())
}

// ---- lexical path rules: Node's path.win32 for absolute paths, on UTF-16 units ----

const SEP: u16 = b'\\' as u16;

fn is_sep(unit: u16) -> bool {
    unit == SEP || unit == b'/' as u16
}

fn is_drive_letter(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|b| b.is_ascii_alphabetic())
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// JS `toLowerCase()` (full Unicode mapping incl. final sigma); lone surrogates stay as they are.
fn js_lower(input: &[u16]) -> Vec<u16> {
    fn flush(run: &mut String, out: &mut Vec<u16>) {
        out.extend(run.to_lowercase().encode_utf16());
        run.clear();
    }
    let mut out = Vec::with_capacity(input.len());
    let mut run = String::new();
    for decoded in char::decode_utf16(input.iter().copied()) {
        match decoded {
            Ok(character) => run.push(character),
            Err(lone) => {
                flush(&mut run, &mut out);
                out.push(lone.unpaired_surrogate());
            }
        }
    }
    flush(&mut run, &mut out);
    out
}

/// `(device, root end, absolute)` exactly as `path.win32.resolve` reads the start of a path.
fn parse_root(p: &[u16]) -> (Vec<u16>, usize, bool) {
    let len = p.len();
    let mut device = Vec::new();
    let mut root_end = 0;
    let mut absolute = false;
    if len == 0 {
        return (device, 0, false);
    }
    let first = p[0];
    if len == 1 {
        if is_sep(first) {
            root_end = 1;
            absolute = true;
        }
    } else if is_sep(first) {
        absolute = true;
        if is_sep(p[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_sep(p[j]) {
                j += 1;
            }
            if j < len && j != last {
                let first_part = &p[last..j];
                last = j;
                while j < len && is_sep(p[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_sep(p[j]) {
                        j += 1;
                    }
                    if j == len || j != last {
                        device.extend([SEP, SEP]);
                        device.extend_from_slice(first_part);
                        device.push(SEP);
                        device.extend_from_slice(&p[last..j]);
                        root_end = j;
                    }
                }
            }
        } else {
            root_end = 1;
        }
    } else if is_drive_letter(first) && p[1] == b':' as u16 {
        device.extend_from_slice(&p[..2]);
        root_end = 2;
        if len > 2 && is_sep(p[2]) {
            absolute = true;
            root_end = 3;
        }
    }
    (device, root_end, absolute)
}

/// `path.win32.resolve(p)` for an absolute `p` (`C:\...` or `\\server\share\...`), case kept; `None` when `p` would be
/// resolved against the cwd or a drive's cwd.
fn resolve_absolute(p: &[u16]) -> Option<Vec<u16>> {
    let (device, root_end, absolute) = parse_root(p);
    if device.is_empty() || !absolute {
        return None;
    }
    let mut stack: Vec<&[u16]> = Vec::new();
    for segment in p[root_end..].split(|&unit| is_sep(unit)) {
        if segment.is_empty() || segment == [b'.' as u16] {
            continue;
        }
        if segment == [b'.' as u16, b'.' as u16] {
            stack.pop();
        } else {
            stack.push(segment);
        }
    }
    let mut out = device;
    out.push(SEP);
    for (index, segment) in stack.iter().enumerate() {
        if index > 0 {
            out.push(SEP);
        }
        out.extend_from_slice(segment);
    }
    Some(out)
}

fn absolute(p: &[u16]) -> io::Result<Vec<u16>> {
    resolve_absolute(p).ok_or_else(|| invalid("the path is not absolute"))
}

/// `normalizePathForCompare`: `\\?\` and `\\?\UNC\` stripped, resolved, lower case. A resolved path only ends with a
/// separator when it is a root.
fn norm(p: &[u16]) -> io::Result<Vec<u16>> {
    let unc_prefix = units("\\\\?\\UNC\\");
    let verbatim_prefix = units("\\\\?\\");
    let stripped: Vec<u16> = if p.starts_with(&unc_prefix) {
        let mut text = vec![SEP, SEP];
        text.extend_from_slice(&p[unc_prefix.len()..]);
        text
    } else if p.starts_with(&verbatim_prefix) {
        p[verbatim_prefix.len()..].to_vec()
    } else {
        p.to_vec()
    };
    Ok(js_lower(&absolute(&stripped)?))
}

fn is_root(normalized: &[u16]) -> bool {
    normalized.last() == Some(&SEP)
}

/// `path.win32.dirname`.
fn dirname(p: &[u16]) -> Vec<u16> {
    let len = p.len();
    let dot = vec![b'.' as u16];
    if len == 0 {
        return dot;
    }
    let first = p[0];
    if len == 1 {
        return if is_sep(first) { p.to_vec() } else { dot };
    }
    let mut root_end: Option<usize> = None;
    let mut offset = 0;
    if is_sep(first) {
        root_end = Some(1);
        offset = 1;
        if is_sep(p[1]) {
            let mut j = 2;
            let mut last = j;
            while j < len && !is_sep(p[j]) {
                j += 1;
            }
            if j < len && j != last {
                last = j;
                while j < len && is_sep(p[j]) {
                    j += 1;
                }
                if j < len && j != last {
                    last = j;
                    while j < len && !is_sep(p[j]) {
                        j += 1;
                    }
                    if j == len {
                        return p.to_vec();
                    }
                    if j != last {
                        root_end = Some(j + 1);
                        offset = j + 1;
                    }
                }
            }
        }
    } else if is_drive_letter(first) && p[1] == b':' as u16 {
        let end = if len > 2 && is_sep(p[2]) { 3 } else { 2 };
        root_end = Some(end);
        offset = end;
    }
    let mut end: Option<usize> = None;
    let mut matched_slash = true;
    for index in (offset..len).rev() {
        if is_sep(p[index]) {
            if !matched_slash {
                end = Some(index);
                break;
            }
        } else {
            matched_slash = false;
        }
    }
    match end.or(root_end) {
        Some(end) => p[..end].to_vec(),
        None => dot,
    }
}

/// `path.win32.basename`.
fn basename(p: &[u16]) -> Vec<u16> {
    let mut start = 0;
    if p.len() >= 2 && is_drive_letter(p[0]) && p[1] == b':' as u16 {
        start = 2;
    }
    let mut end = p.len();
    while end > start && is_sep(p[end - 1]) {
        end -= 1;
    }
    let begin = p[start..end].iter().rposition(|&unit| is_sep(unit)).map_or(start, |index| start + index + 1);
    p[begin..end].to_vec()
}

/// `path.join(base, name)` for an absolute `base` and a plain `name`, case kept.
fn join_name(base: &[u16], name: &[u16]) -> io::Result<Vec<u16>> {
    let mut text = base.to_vec();
    text.push(SEP);
    text.extend_from_slice(name);
    absolute(&text)
}

/// `normalized child` sits exactly one level below `normalized parent` (never a prefix match).
fn is_direct_child(parent: &[u16], child: &[u16]) -> bool {
    child != parent && dirname(child) == parent
}

/// `isDirectChildOf(contentFolder, path.dirname(modPath))` on texts: the pack's folder sits directly in the content folder.
pub(crate) fn mod_is_in_content_folder(content_folder: &str, mod_path: &str) -> bool {
    match (norm(&units(content_folder)), norm(&dirname(&units(mod_path)))) {
        (Ok(parent), Ok(child)) => is_direct_child(&parent, &child),
        _ => false,
    }
}

/// `path.basename(path.dirname(modPath))`: the Workshop id folder of a pack.
pub(crate) fn parent_folder_name(mod_path: &str) -> String {
    to_text(&basename(&dirname(&units(mod_path))))
}

/// `normalizePathForCompare`; `None` for a path that is not absolute.
pub(crate) fn compare_key(path: &str) -> Option<Vec<u16>> {
    norm(&units(path)).ok()
}

/// `path.basename` of a path text.
pub(crate) fn base_name(path: &str) -> String {
    to_text(&basename(&units(path)))
}

fn all_ascii_digits(name: &[u16]) -> bool {
    !name.is_empty() && name.iter().all(|&unit| (b'0' as u16..=b'9' as u16).contains(&unit))
}

fn to_text(p: &[u16]) -> String {
    String::from_utf16_lossy(p)
}

fn to_path(p: &[u16]) -> io::Result<PathBuf> {
    path_from_units(p).ok_or_else(|| invalid("the path is not valid on this platform"))
}

// ---- the configured roots ----

struct Roots {
    game: Option<Vec<u16>>,
    data: Option<Vec<u16>>,
    modding: Option<Vec<u16>>,
    content: Option<Vec<u16>>,
    content_raw: Option<Vec<u16>>,
    custom: Vec<Vec<u16>>,
    protected: Vec<Vec<u16>>,
}

fn usable_root(value: &Option<Vec<u16>>) -> io::Result<Option<Vec<u16>>> {
    match value {
        Some(raw) if !raw.is_empty() => Ok(Some(norm(raw)?)),
        _ => Ok(None),
    }
}

fn usable_roots(values: &[Vec<u16>]) -> io::Result<Vec<Vec<u16>>> {
    values.iter().filter(|raw| !raw.is_empty()).map(|raw| norm(raw)).collect()
}

impl Roots {
    fn new(args: &DeleteRootsArgs) -> io::Result<Self> {
        let data = usable_root(&args.data_folder_units)?;
        let modding = match &args.data_folder_units {
            Some(raw) if !raw.is_empty() => Some(norm(&join_name(&absolute(raw)?, &units("modding"))?)?),
            _ => None,
        };
        Ok(Self {
            game: usable_root(&args.game_path_units)?,
            data,
            modding,
            content: usable_root(&args.content_folder_units)?,
            content_raw: args.content_folder_units.clone().filter(|raw| !raw.is_empty()),
            custom: usable_roots(&args.custom_mod_folder_units)?,
            protected: usable_roots(&args.protected_folder_units)?,
        })
    }

    /// A drive or UNC root, or exactly one of the configured folders.
    fn is_root_path(&self, target: &[u16]) -> bool {
        if is_root(target) {
            return true;
        }
        [&self.game, &self.data, &self.modding, &self.content]
            .into_iter()
            .flatten()
            .chain(self.custom.iter())
            .chain(self.protected.iter())
            .any(|root| root.as_slice() == target)
    }
}

// ---- entries and removal ----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Dir,
    /// Any reparse point; `dir` is its directory attribute.
    Link {
        dir: bool,
    },
}

pub(crate) fn metadata_is_link(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        metadata.file_type().is_symlink()
    }
}

fn kind_of(metadata: &fs::Metadata) -> Kind {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const DIRECTORY: u32 = 0x10;
        let attributes = metadata.file_attributes();
        if metadata_is_link(metadata) {
            Kind::Link { dir: attributes & DIRECTORY != 0 }
        } else if attributes & DIRECTORY != 0 {
            Kind::Dir
        } else {
            Kind::File
        }
    }
    #[cfg(not(windows))]
    {
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            Kind::Link { dir: false }
        } else if file_type.is_dir() {
            Kind::Dir
        } else {
            Kind::File
        }
    }
}

/// Node's `lstatOrUndefined`: any failure counts as "not there".
fn lstat(path: &std::path::Path) -> Option<fs::Metadata> {
    fs::symlink_metadata(path).ok()
}

/// Node's lstat size of a link is the length of its target (UTF-8 bytes, libuv strips `\??\` / `\\?\`); other
/// entries report their own size.
fn node_size(path: &std::path::Path, metadata: &fs::Metadata, kind: Kind) -> u64 {
    if matches!(kind, Kind::Link { .. }) {
        if let Ok(target) = fs::read_link(path) {
            return libuv_target_len(&target);
        }
    }
    metadata.len()
}

fn libuv_target_len(target: &std::path::Path) -> u64 {
    let text = target.to_string_lossy();
    let mut text: &str = &text;
    let unc;
    for prefix in ["\\??\\", "\\\\?\\"] {
        if let Some(rest) = text.strip_prefix(prefix) {
            let bytes = rest.as_bytes();
            if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes.len() == 2 || bytes[2] == b'\\')
            {
                text = rest;
            } else if let Some(share) = rest.strip_prefix("UNC\\") {
                unc = format!("\\\\{share}");
                text = &unc;
            }
            break;
        }
    }
    text.len() as u64
}

fn clear_readonly(path: &std::path::Path) -> io::Result<()> {
    let mut permissions = fs::symlink_metadata(path)?.permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

/// What Node's rimraf (and libuv's unlink) do on Windows: a read-only entry is made writable and retried once.
fn with_readonly_retry(path: &std::path::Path, op: impl Fn(&std::path::Path) -> io::Result<()>) -> io::Result<()> {
    match op(path) {
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied && clear_readonly(path).is_ok() => op(path),
        other => other,
    }
}

/// A symlink or junction (any reparse point) goes as a link and its target is untouched: `remove_dir` when it has the
/// directory attribute, `remove_file` otherwise. Never recursive.
pub(crate) fn remove_link(path: &std::path::Path, dir: bool) -> io::Result<()> {
    if dir {
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// `fs.rm(path, { recursive: true, force: true })` that never descends into a reparse point.
pub(crate) fn remove_entry(path: &std::path::Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    match kind_of(&metadata) {
        Kind::Link { dir } => remove_link(path, dir),
        Kind::Dir => {
            let children = fs::read_dir(path)?.map(|entry| entry.map(|entry| entry.path())).collect::<io::Result<Vec<_>>>()?;
            for child in children {
                remove_entry(&child)?;
            }
            with_readonly_retry(path, |p| fs::remove_dir(p))
        }
        Kind::File => with_readonly_retry(path, |p| fs::remove_file(p)),
    }
}

fn remove_file_entry(path: &std::path::Path, kind: Kind) -> io::Result<()> {
    match kind {
        Kind::Link { dir } => remove_link(path, dir),
        _ => with_readonly_retry(path, |p| fs::remove_file(p)),
    }
}

// ---- the checks (1:1 with src/utility/userModDelete.ts) ----

fn ends_with_pack(path: &[u16]) -> bool {
    js_lower(path).ends_with(&units(".pack"))
}

pub(crate) fn remove_user_pack(args: &RemoveUserPackArgs) -> io::Result<ModFilesResult> {
    if args.path_units.is_empty() {
        return refused("the mod is not in the current mod list");
    }
    let roots = Roots::new(&args.roots)?;
    let (Some(data), modding) = (&roots.data, &roots.modding) else {
        return refused("no data folder is configured");
    };
    if !ends_with_pack(&args.path_units) {
        return refused("only .pack files can be deleted");
    }
    let target = norm(&args.path_units)?;
    if roots.is_root_path(&target) {
        return refused("that path is a protected folder");
    }
    if !is_direct_child(data, &target) && !modding.as_ref().is_some_and(|folder| is_direct_child(folder, &target)) {
        return refused("only packs directly in the data folder or its modding folder can be deleted");
    }
    let path = to_path(&absolute(&args.path_units)?)?;
    let Some(metadata) = lstat(&path) else {
        return refused("the pack no longer exists");
    };
    let kind = kind_of(&metadata);
    if kind == Kind::Dir {
        return refused("the entry is not a pack file");
    }
    if let Some(size) = args.size {
        if size >= 0.0 && node_size(&path, &metadata, kind) as f64 != size {
            return refused("the pack changed since it was listed; rescan and retry");
        }
    }
    if let Some(listed) = args.last_changed_local {
        let current = metadata.modified().ok().and_then(whmm_core::js::node_mtime_ms);
        if !current.is_some_and(|ms| (ms - listed).abs() <= 1.0) {
            return refused("the pack changed since it was listed; rescan and retry");
        }
    }
    remove_file_entry(&path, kind)?;
    Ok(ModFilesResult::Removed)
}

pub(crate) fn remove_data_entry(args: &RemoveDataEntryArgs) -> io::Result<ModFilesResult> {
    let roots = Roots::new(&args.roots)?;
    let (Some(data), modding) = (&roots.data, &roots.modding) else {
        return refused("no data folder is configured");
    };
    if args.path_units.is_empty() {
        return refused("no data folder is configured");
    }
    if !ends_with_pack(&args.path_units) {
        return refused("only .pack files can be deleted");
    }
    let target = norm(&args.path_units)?;
    let in_scope = is_direct_child(data, &target)
        || (args.allow_modding && modding.as_ref().is_some_and(|folder| is_direct_child(folder, &target)));
    if !in_scope || roots.is_root_path(&target) {
        return refused("the entry is not directly in the data folder");
    }
    let path = to_path(&absolute(&args.path_units)?)?;
    let Some(metadata) = lstat(&path) else {
        return refused("the entry no longer exists");
    };
    let kind = kind_of(&metadata);
    if kind == Kind::Dir {
        return refused("the entry is not a file or link");
    }
    remove_file_entry(&path, kind)?;
    Ok(ModFilesResult::Removed)
}

pub(crate) fn remove_workshop_folder(args: &RemoveWorkshopFolderArgs) -> io::Result<ModFilesResult> {
    let roots = Roots::new(&args.roots)?;
    let (Some(content), Some(content_raw)) = (&roots.content, &roots.content_raw) else {
        return refused("no content folder is configured");
    };
    if args.mod_path_units.is_empty() {
        return refused("the mod has no path");
    }
    absolute(&args.mod_path_units)?;
    let folder = dirname(&args.mod_path_units);
    if !is_direct_child(content, &norm(&folder)?) {
        return refused("the mod is not in the current game's content folder");
    }
    let folder_name = basename(&folder);
    if !all_ascii_digits(&folder_name) {
        return refused(format!("the folder name \"{}\" is not a numeric Workshop id", to_text(&folder_name)));
    }
    let target_units = join_name(&absolute(content_raw)?, &folder_name)?;
    let target_norm = norm(&target_units)?;
    if roots.is_root_path(&target_norm) || js_lower(&basename(&target_units)).starts_with(&units("whmm_")) {
        return refused("that path is a protected folder");
    }
    let target = to_path(&target_units)?;
    let Some(metadata) = lstat(&target) else {
        return refused("the folder no longer exists");
    };
    match kind_of(&metadata) {
        Kind::Link { dir } => remove_link(&target, dir)?,
        Kind::Dir => remove_entry(&target)?,
        Kind::File => return refused("the entry is not a folder"),
    }
    Ok(ModFilesResult::Removed)
}

/// A fixed helper folder (or a link of that name) main built itself. A missing entry and a plain file are left alone.
pub(crate) fn remove_helper_folder(args: &RemoveFolderArgs) -> io::Result<ModFilesResult> {
    if args.path_units.is_empty() {
        return Ok(ModFilesResult::Removed);
    }
    let path = to_path(&absolute(&args.path_units)?)?;
    if let Some(metadata) = lstat(&path) {
        match kind_of(&metadata) {
            Kind::Link { dir } => remove_link(&path, dir)?,
            Kind::Dir => remove_entry(&path)?,
            Kind::File => {}
        }
    }
    Ok(ModFilesResult::Removed)
}

/// The `updateMod` reset of `<folder>\whmm_uploads_<digits>`: only that exact name (or a link of that name).
pub(crate) fn remove_upload_folder(args: &RemoveFolderArgs) -> io::Result<ModFilesResult> {
    let name = basename(&args.path_units);
    let prefix = units("whmm_uploads_");
    if !name.starts_with(&prefix) || !all_ascii_digits(&name[prefix.len()..]) {
        return refused("only a whmm_uploads_<id> folder can be reset");
    }
    remove_helper_folder(args)
}

fn io_error(error: io::Error) -> CommandError {
    let code = if error.kind() == io::ErrorKind::InvalidInput {
        "INVALID_PATH".to_owned()
    } else {
        error_code(&error).unwrap_or_else(|| "IO".to_owned())
    };
    CommandError::new(code, error.to_string())
}

/// Delete Mod: a `*.pack` file or link directly in data or data\modding.
#[specta::specta]
pub async fn mod_files_remove_user_pack(
    ctx: CommandContext,
    args: RemoveUserPackArgs,
) -> Result<ModFilesResult, CommandError> {
    ctx.backend().spawn_cpu(move || remove_user_pack(&args).map_err(io_error)).await?
}

/// Clean data / Clean symbolic links.
#[specta::specta]
pub async fn mod_files_remove_data_entry(
    ctx: CommandContext,
    args: RemoveDataEntryArgs,
) -> Result<ModFilesResult, CommandError> {
    ctx.backend().spawn_cpu(move || remove_data_entry(&args).map_err(io_error)).await?
}

/// Unsubscribe / force resubscribe: only `<content>\<numeric id>`.
#[specta::specta]
pub async fn mod_files_remove_workshop_folder(
    ctx: CommandContext,
    args: RemoveWorkshopFolderArgs,
) -> Result<ModFilesResult, CommandError> {
    ctx.backend().spawn_cpu(move || remove_workshop_folder(&args).map_err(io_error)).await?
}

/// `<game>\whmm_overwrites` and the like.
#[specta::specta]
pub async fn mod_files_remove_helper_folder(
    ctx: CommandContext,
    args: RemoveFolderArgs,
) -> Result<ModFilesResult, CommandError> {
    ctx.backend().spawn_cpu(move || remove_helper_folder(&args).map_err(io_error)).await?
}

/// The `updateMod` upload-folder reset.
#[specta::specta]
pub async fn mod_files_remove_upload_folder(
    ctx: CommandContext,
    args: RemoveFolderArgs,
) -> Result<ModFilesResult, CommandError> {
    ctx.backend().spawn_cpu(move || remove_upload_folder(&args).map_err(io_error)).await?
}

/// Result of [`remove_data_link_pointing_at`]; mirrors `removeDataLinkPointingAt`'s `DeleteOutcome`, plus the failure
/// `unlinkSync` would have thrown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DataLinkOutcome {
    Removed,
    Refused(&'static str),
    /// The unlink (or a relative / invalid input) failed; `code` is the Node-style OS code when there is one.
    Failed { code: Option<String>, message: String },
}

/// `path.win32.resolve(base, target)` for an absolute `base`; `None` when the answer would depend on a drive's cwd.
fn resolve_against(base: &[u16], target: &[u16]) -> Option<Vec<u16>> {
    let (device, _, rooted) = parse_root(target);
    if !device.is_empty() && rooted {
        return resolve_absolute(target);
    }
    let (base_device, _, _) = parse_root(base);
    let mut text = Vec::new();
    if !device.is_empty() {
        // `C:foo`: relative to that drive's cwd, which is only known when it is the base's own drive.
        if js_lower(&device) != js_lower(&base_device) {
            return None;
        }
        text.extend_from_slice(base);
        text.push(SEP);
        text.extend_from_slice(&target[device.len()..]);
    } else if rooted {
        // a rooted path without a drive: the base's drive (or share) with a new root.
        text.extend_from_slice(&base_device);
        text.extend_from_slice(target);
    } else {
        text.extend_from_slice(base);
        text.push(SEP);
        text.extend_from_slice(target);
    }
    resolve_absolute(&text)
}

/// `removeDataLinkPointingAt(dataFolder, deletedPackPath)`: removes `<dataFolder>\<basename>` only when it is a link
/// whose target, resolved against the data folder, is the deleted pack (same lexical comparison as the other checks).
/// Any readlink failure, or a name that is not a link, is "no link of that name in data".
pub fn remove_data_link_pointing_at(data_folder: &[u16], deleted_pack: &[u16]) -> DataLinkOutcome {
    let failed = |error: io::Error| DataLinkOutcome::Failed {
        code: error_code(&error),
        message: error.to_string(),
    };
    let prepared = (|| -> io::Result<(PathBuf, Vec<u16>, Vec<u16>)> {
        let data = absolute(data_folder)?;
        let link = to_path(&join_name(&data, &basename(deleted_pack))?)?;
        Ok((link, data, norm(deleted_pack)?))
    })();
    let (link_path, data, deleted) = match prepared {
        Ok(prepared) => prepared,
        Err(error) => return failed(error),
    };
    let Ok(target) = fs::read_link(&link_path) else {
        return DataLinkOutcome::Refused("no link of that name in data");
    };
    let target_units = crate::workshop_staging::normalize_link_target_units(crate::workshop_staging::path_to_units(&target));
    let same = resolve_against(&data, &target_units).and_then(|resolved| norm(&resolved).ok()) == Some(deleted);
    if !same {
        return DataLinkOutcome::Refused("the link in data points at a different pack");
    }
    let metadata = match fs::symlink_metadata(&link_path) {
        Ok(metadata) => metadata,
        Err(error) => return failed(error),
    };
    let dir = matches!(kind_of(&metadata), Kind::Link { dir: true });
    match remove_link(&link_path, dir) {
        Ok(()) => DataLinkOutcome::Removed,
        Err(error) => failed(error),
    }
}

pub fn commands() -> Vec<Command> {
    collect_commands![
        mod_files_remove_user_pack,
        mod_files_remove_data_entry,
        mod_files_remove_workshop_folder,
        mod_files_remove_helper_folder,
        mod_files_remove_upload_folder
    ]
}

#[cfg(test)]
mod tests;
