use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::time::Instant;

use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_ATTRIBUTE_REPARSE_POINT, FILE_DISPOSITION_INFO, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_READ,
    FILE_WRITE_ATTRIBUTES, FileDispositionInfo, SetFileInformationByHandle,
};

use crate::mod_files::metadata_is_link;

/// CRC-32, size and path of every file of the published Electron releases that the Tauri package does not have.
const LIST: &str = include_str!("electron_files.txt");
/// Present in every Electron installation, and removed last.
const MARKER: &str = "resources/app/package.json";
/// The programs of the Tauri package at its root (test/packageTauri.node.test.ts compares them with the manifest).
const SHIPPED_EXES: [&str; 3] = ["wh3mm.exe", "whmm-cli.exe", "node.exe"];
const GENERIC_READ: u32 = 0x8000_0000;

/// The folder of a packaged `wh3mm.exe`: `None` for another program name and for anything under a cargo target folder.
pub(super) fn install_folder(exe: &Path) -> Option<PathBuf> {
    if !exe.file_name()?.to_str()?.eq_ignore_ascii_case("wh3mm.exe") {
        return None;
    }
    let folder = exe.parent()?;
    let in_cargo_target = folder.ancestors().any(|dir| {
        [".rustc_info.json", ".cargo-lock", "CACHEDIR.TAG"]
            .iter()
            .any(|name| dir.join(name).exists())
    });
    (!in_cargo_target).then(|| folder.to_path_buf())
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Event {
    Removed(String, u64),
    /// Not the file a release shipped.
    Kept(String, &'static str),
    /// To be tried again at the next start.
    Failed(String, String),
    /// Somebody else's program is at the root: the root files and `locales` are left alone.
    RootLeftAlone(String),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Summary {
    pub(super) removed: usize,
    pub(super) bytes: u64,
    pub(super) kept: usize,
    pub(super) failed: usize,
    pub(super) folders: usize,
}

struct Listed {
    path: String,
    /// `(size, CRC-32)` of every release that had the path.
    versions: Vec<(u64, u32)>,
}

/// Plain relative paths only.
fn is_plain(path: &str) -> bool {
    !path.contains(['\\', ':']) && !path.split('/').any(|part| matches!(part, "" | "." | ".."))
}

/// The files by lower-case path, and the folders that were shipped without files.
fn parse(list: &str) -> (HashMap<String, Listed>, Vec<&str>) {
    let mut files: HashMap<String, Listed> = HashMap::new();
    let mut empty_folders = Vec::new();
    for line in list.lines().filter(|line| !line.starts_with('#')) {
        let mut fields = line.split('\t');
        let (Some(crc), Some(size), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        if let Some(folder) = path.strip_suffix('/') {
            if is_plain(folder) {
                empty_folders.push(folder);
            }
            continue;
        }
        let (Ok(crc), Ok(size)) = (u32::from_str_radix(crc, 16), size.parse()) else {
            continue;
        };
        if !is_plain(path) {
            continue;
        }
        files
            .entry(path.to_lowercase())
            .or_insert_with(|| Listed {
                path: path.to_owned(),
                versions: Vec::new(),
            })
            .versions
            .push((size, crc));
    }
    (files, empty_folders)
}

enum Folder {
    Real,
    Missing,
    Link,
}

/// Whether every one of these components below `root` is a real folder.
fn folder_below(root: &Path, parts: &[&str]) -> io::Result<Folder> {
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata_is_link(&metadata) => return Ok(Folder::Link),
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Ok(Folder::Missing),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Folder::Missing),
            Err(error) => return Err(error),
        }
    }
    Ok(Folder::Real)
}

fn delete_open_file(file: &File) -> io::Result<()> {
    let info = FILE_DISPOSITION_INFO { DeleteFile: true };
    // SAFETY: the handle is open with DELETE access and the structure matches the information class.
    let done = unsafe {
        SetFileInformationByHandle(
            file.as_raw_handle(),
            FileDispositionInfo,
            (&raw const info).cast(),
            size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    };
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn crc32(file: &mut File) -> io::Result<u32> {
    let mut crc = flate2::Crc::new();
    let mut buffer = vec![0; 1 << 16];
    loop {
        match file.read(&mut buffer)? {
            0 => return Ok(crc.sum()),
            read => crc.update(&buffer[..read]),
        }
    }
}

/// Removes the file if it is one of the listed versions. It is checked and deleted through one handle, which keeps
/// others from writing to it meanwhile. `None`: there is no such file.
fn remove_listed(root: &Path, listed: &Listed) -> Option<Event> {
    let name = || listed.path.clone();
    let failed = |error: io::Error| Some(Event::Failed(name(), error.to_string()));
    let parts: Vec<&str> = listed.path.split('/').collect();
    match folder_below(root, &parts[..parts.len() - 1]) {
        Ok(Folder::Real) => {}
        Ok(Folder::Missing) => return None,
        Ok(Folder::Link) => return Some(Event::Kept(name(), "in a linked folder")),
        Err(error) => return failed(error),
    }
    let path = parts.iter().fold(root.to_path_buf(), |path, part| path.join(part));
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => return failed(error),
    };
    if metadata_is_link(&metadata) {
        return Some(Event::Kept(name(), "is a link"));
    }
    if !metadata.is_file() {
        return Some(Event::Kept(name(), "is not a file"));
    }
    let size = metadata.len();
    if !listed.versions.iter().any(|version| version.0 == size) {
        return Some(Event::Kept(name(), "changed (size)"));
    }
    let mut file = match OpenOptions::new()
        .access_mode(GENERIC_READ | DELETE | FILE_WRITE_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) => return failed(error),
    };
    // What was opened, which is what gets deleted.
    let opened = match file.metadata() {
        Ok(opened) => opened,
        Err(error) => return failed(error),
    };
    if opened.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || !opened.is_file() {
        return Some(Event::Kept(name(), "is a link"));
    }
    let size = opened.len();
    let crc = match crc32(&mut file) {
        Ok(crc) => crc,
        Err(error) => return failed(error),
    };
    if !listed.versions.contains(&(size, crc)) {
        return Some(Event::Kept(name(), "changed (content)"));
    }
    let permissions = opened.permissions();
    if permissions.readonly() {
        let mut writable = permissions.clone();
        #[allow(clippy::permissions_set_readonly_false)]
        writable.set_readonly(false);
        if let Err(error) = file.set_permissions(writable) {
            return failed(error);
        }
    }
    match delete_open_file(&file) {
        Ok(()) => Some(Event::Removed(name(), size)),
        Err(error) => {
            if permissions.readonly() {
                let _ = file.set_permissions(permissions);
            }
            failed(error)
        }
    }
}

fn is_electron_installation(root: &Path) -> bool {
    if !matches!(folder_below(root, &["resources", "app"]), Ok(Folder::Real)) {
        return false;
    }
    let path = root.join("resources").join("app").join("package.json");
    fs::symlink_metadata(&path).is_ok_and(|m| m.is_file() && !metadata_is_link(&m) && m.len() < 1 << 20)
        && fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|json| json["name"] == "wh3mm")
}

/// An `.exe` at the root that neither app ever shipped.
fn foreign_program(root: &Path, files: &HashMap<String, Listed>) -> io::Result<Option<String>> {
    for entry in fs::read_dir(root)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let lower = name.to_lowercase();
        if lower.ends_with(".exe") && !SHIPPED_EXES.contains(&lower.as_str()) && !files.contains_key(&lower) {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// Removes the folders the list implies that are empty, deepest first.
fn remove_empty_folders(root: &Path, folders: &BTreeSet<String>) -> usize {
    let mut removed = 0;
    // A folder sorts before what it holds.
    for folder in folders.iter().rev() {
        let parts: Vec<&str> = folder.split('/').collect();
        // `remove_dir` would remove a junction itself, so only real folders get that far.
        if !matches!(folder_below(root, &parts), Ok(Folder::Real)) {
            continue;
        }
        let path = parts.iter().fold(root.to_path_buf(), |path, part| path.join(part));
        match fs::remove_dir(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {}
            Err(error) => log::warn!("Electron leftovers: could not remove the folder {folder}: {error}"),
        }
    }
    removed
}

/// `None`: not an Electron installation, or nothing could be looked at.
pub(super) fn clean(root: &Path, list: &str, report: &mut dyn FnMut(&Event)) -> Option<Summary> {
    if !is_electron_installation(root) {
        return None;
    }
    let (files, empty_folders) = parse(list);
    let foreign = match foreign_program(root, &files) {
        Ok(foreign) => foreign,
        Err(error) => {
            log::warn!("Electron leftovers: could not read {}: {error}", root.display());
            return None;
        }
    };
    let mut summary = Summary::default();
    let mut note = |summary: &mut Summary, event: Event| {
        match &event {
            Event::Removed(_, size) => {
                summary.removed += 1;
                summary.bytes += size;
            }
            Event::Kept(..) => summary.kept += 1,
            Event::Failed(..) => summary.failed += 1,
            Event::RootLeftAlone(_) => {}
        }
        report(&event);
    };
    let left_alone = |path: &str| foreign.is_some() && (!path.contains('/') || path.starts_with("locales/"));
    if let Some(name) = &foreign {
        note(&mut summary, Event::RootLeftAlone(name.clone()));
    }

    let mut names: Vec<&String> = files.keys().filter(|name| !left_alone(name)).collect();
    names.sort();
    // Every folder a listed path implies.
    let mut folders = BTreeSet::new();
    let shipped_empty = empty_folders
        .iter()
        .filter(|folder| !left_alone(&format!("{}/", folder.to_lowercase())))
        .map(|folder| format!("{folder}/"));
    for path in names.iter().map(|name| files[*name].path.clone()).chain(shipped_empty) {
        folders.extend(path.match_indices('/').map(|(end, _)| path[..end].to_owned()));
    }
    for name in names.iter().filter(|name| name.as_str() != MARKER) {
        if let Some(event) = remove_listed(root, &files[*name]) {
            note(&mut summary, event);
        }
    }
    summary.folders = remove_empty_folders(root, &folders);
    // Without this file later starts do not look again, so it stays while anything is left to try.
    if summary.failed == 0 {
        if let Some(event) = files.get(MARKER).and_then(|marker| remove_listed(root, marker)) {
            note(&mut summary, event);
            summary.folders += remove_empty_folders(root, &folders);
        }
    }
    Some(summary)
}

pub(super) fn run_logged(root: &Path) {
    let started = Instant::now();
    let summary = clean(root, LIST, &mut |event| match event {
        Event::Removed(path, _) => log::info!("Electron leftovers: removed {path}"),
        Event::Kept(path, why) => log::warn!("Electron leftovers: kept {path}: {why}"),
        Event::Failed(path, error) => log::warn!("Electron leftovers: could not remove {path}: {error}"),
        Event::RootLeftAlone(program) => log::warn!(
            "Electron leftovers: {program} in the installation folder is not part of WHMM, so the files at its root and \
             in locales are left alone"
        ),
    });
    if let Some(summary) = summary {
        log::info!(
            "Electron leftovers in {}: removed {} files ({} bytes) and {} folders, kept {} changed, {} failed, in {} ms",
            root.display(),
            summary.removed,
            summary.bytes,
            summary.folders,
            summary.kept,
            summary.failed,
            started.elapsed().as_millis()
        );
    }
}
