//! Read-only mod discovery records, from the filesystem enumeration only; `app/scan.rs` builds the mods from them
//! (thumbnails, sidecar metadata, Workshop subscription values). Names are returned only when Rust can represent them
//! losslessly as UTF-8.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::CommandError;

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModScanCustomFolder {
    pub id: String,
    pub path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModScanArgs {
    /// Game root. The manifest is always read from `<gamePath>/data/manifest.txt`.
    pub game_path: String,
    /// The selected game data folder (`<gamePath>/data` in normal installations).
    pub data_path: String,
    /// The selected game modding folder (`<dataFolder>/modding`).
    pub modding_path: String,
    pub content_path: String,
    pub custom_folders: Vec<ModScanCustomFolder>,
    /// Used only when the game manifest cannot be read, matching `gameToManifest`.
    pub fallback_vanilla_pack_names: Vec<String>,
    /// Appended only when the manifest itself was read successfully.
    pub manifest_additions: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum ModScanKind {
    Data,
    /// A Workshop folder with a pack, fully described by the record.
    Workshop,
    /// A Workshop folder the caller has to handle itself: no pack in it (legacy conversion) or it could not be listed.
    WorkshopFallback,
    Custom,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModScanRecord {
    pub kind: ModScanKind,
    pub name: String,
    /// Workshop folder name or custom source id. Null for data mods.
    pub source_key: Option<String>,
    /// Configured custom-folder index; preserves duplicate ids and configured order.
    pub folder_index: Option<u32>,
    /// Parent entry name for a one-level custom child. Null for custom root files and other record kinds.
    pub parent_name: Option<String>,
    pub is_modding: bool,
    pub modified_ms: Option<f64>,
    pub size: Option<f64>,
    /// TypeScript repeats Node's `lstat` of the pack, with its error logging and fallback fields, when this is true.
    pub needs_node_stat: bool,
    /// Workshop folder creation time, as Node's `stat` (which follows links) reports it.
    pub directory_birthtime_ms: Option<f64>,
    /// TypeScript repeats Node's `stat` of the Workshop folder when this is true.
    pub directory_needs_node_stat: bool,
    /// Workshop image selected using the existing case-sensitive `.png`, then `.jpg` rule.
    pub image_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModScanResult {
    /// Entries left out because their names cannot be represented (lossy full paths); the rest of the scan is complete.
    pub skipped_names: Vec<String>,
    /// Manifest tokens in file order, including non-pack tokens. The adapter applies the existing `.pack` filter.
    pub vanilla_pack_names: Vec<String>,
    pub records: Vec<ModScanRecord>,
}

/// What Node's `Dirent` reports for an entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryKind {
    File,
    Dir,
    Link,
    /// Sockets, pipes and devices; Windows has none.
    #[cfg_attr(all(windows, not(test)), expect(dead_code, reason = "Windows has no sockets, pipes or devices to report"))]
    Other,
}

#[cfg(windows)]
fn kind_from_attributes(attributes: u32) -> EntryKind {
    const DIRECTORY: u32 = 0x10;
    const REPARSE_POINT: u32 = 0x400;
    // libuv treats every reparse point as a link, even one without a name-surrogate tag such as a cloud placeholder.
    if attributes & REPARSE_POINT != 0 {
        EntryKind::Link
    } else if attributes & DIRECTORY != 0 {
        EntryKind::Dir
    } else {
        EntryKind::File
    }
}

#[cfg(not(windows))]
fn kind_from_file_type(file_type: fs::FileType) -> EntryKind {
    if file_type.is_symlink() {
        EntryKind::Link
    } else if file_type.is_dir() {
        EntryKind::Dir
    } else if file_type.is_file() {
        EntryKind::File
    } else {
        EntryKind::Other
    }
}

/// Classifies a directory entry. On Windows `DirEntry::metadata` comes from the listing, with no extra disk read.
fn entry_kind(entry: &fs::DirEntry) -> io::Result<EntryKind> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        Ok(kind_from_attributes(entry.metadata()?.file_attributes()))
    }
    #[cfg(not(windows))]
    {
        Ok(kind_from_file_type(entry.file_type()?))
    }
}

fn metadata_kind(metadata: &fs::Metadata) -> EntryKind {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        kind_from_attributes(metadata.file_attributes())
    }
    #[cfg(not(windows))]
    {
        kind_from_file_type(metadata.file_type())
    }
}

/// Node reports times from 2^31 seconds on (and before 1970) through a 32-bit seconds field that may wrap.
const NODE_TIME_LIMIT_MS: f64 = 2_147_483_648_000.0;

fn time_needs_node_stat(time_ms: Option<f64>) -> bool {
    !time_ms.is_some_and(|ms| (0.0..NODE_TIME_LIMIT_MS).contains(&ms))
}

fn pack_needs_node_stat(kind: EntryKind, modified_ms: Option<f64>) -> bool {
    kind != EntryKind::File || time_needs_node_stat(modified_ms)
}

struct Entry {
    name: String,
    kind: EntryKind,
}

type RawEntry = io::Result<(OsString, EntryKind)>;

enum Listing {
    Entries(Vec<Entry>),
    /// Starting or continuing the listing failed; entries read before the failure are discarded.
    Failed(io::Error),
    /// Some names cannot be represented without changing them: the entries that can be, and the lossy names of the others.
    Partial(Vec<Entry>, Vec<String>),
}

fn collect_entries(items: io::Result<impl Iterator<Item = RawEntry>>) -> Listing {
    let mut entries = Vec::new();
    let mut skipped = Vec::new();
    match items {
        Ok(items) => {
            for item in items {
                match item {
                    Ok((name, kind)) => match name.into_string() {
                        Ok(name) => entries.push(Entry { name, kind }),
                        Err(name) => skipped.push(name.to_string_lossy().into_owned()),
                    },
                    Err(error) => return Listing::Failed(error),
                }
            }
            if skipped.is_empty() {
                Listing::Entries(entries)
            } else {
                Listing::Partial(entries, skipped)
            }
        }
        Err(error) => Listing::Failed(error),
    }
}

/// Entries in the file system's order, like Node's `readdir`.
fn read_entries(path: &Path) -> Listing {
    collect_entries(fs::read_dir(path).map(|items| {
        items.map(|item| {
            let entry = item?;
            Ok((entry.file_name(), entry_kind(&entry)?))
        })
    }))
}

#[derive(Debug)]
enum Stop {
    Error(String),
}

fn entries(list: &(impl Fn(&Path) -> Listing + Sync), path: &Path, what: &str) -> Result<Vec<Entry>, Stop> {
    match list(path) {
        Listing::Entries(entries) => Ok(entries),
        Listing::Failed(error) => Err(Stop::Error(format!("Cannot scan {what}: {error}"))),
        Listing::Partial(..) => unreachable!("scan_with folds partial listings"),
    }
}

/// Runs `work` on every item in parallel and returns the results in item order. Every item runs; the first failure
/// IN ORDER decides the outcome (an error), exactly as the sequential loop it replaces did. The ordered
/// collect below is deliberate: collecting the parallel iterator into a `Result` could return any of the failures.
fn ordered_parallel<T: Sync, R: Send>(items: &[T], work: impl Fn(&T) -> Result<R, Stop> + Sync) -> Result<Vec<R>, Stop> {
    let results: Vec<Result<R, Stop>> = items.par_iter().map(|item| work(item)).collect();
    results.into_iter().collect()
}

fn new_record(kind: ModScanKind, name: String) -> ModScanRecord {
    ModScanRecord {
        kind,
        name,
        source_key: None,
        folder_index: None,
        parent_name: None,
        is_modding: false,
        modified_ms: None,
        size: None,
        needs_node_stat: false,
        directory_birthtime_ms: None,
        directory_needs_node_stat: false,
        image_name: None,
    }
}

fn add_pack_stat(record: &mut ModScanRecord, path: &Path) {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            record.modified_ms = metadata.modified().ok().and_then(whmm_core::js::node_mtime_ms);
            record.size = Some(metadata.len() as f64);
            record.needs_node_stat = pack_needs_node_stat(metadata_kind(&metadata), record.modified_ms);
        }
        Err(_) => record.needs_node_stat = true,
    }
}

fn add_data_records(
    path: &Path,
    vanilla_names: &HashSet<&str>,
    is_modding: bool,
    list: &(impl Fn(&Path) -> Listing + Sync),
    records: &mut Vec<ModScanRecord>,
) -> Result<(), Stop> {
    if is_modding && !path.exists() {
        return Ok(());
    }
    let packs: Vec<Entry> = entries(list, path, "data folder")?
        .into_iter()
        .filter(|entry| {
            entry.kind != EntryKind::Dir && entry.name.ends_with(".pack") && !vanilla_names.contains(entry.name.as_str())
        })
        .collect();
    records.extend(ordered_parallel(&packs, |entry| {
        let mut record = new_record(ModScanKind::Data, entry.name.clone());
        record.is_modding = is_modding;
        add_pack_stat(&mut record, &path.join(&entry.name));
        Ok(record)
    })?);
    Ok(())
}

fn workshop_record(
    content_path: &Path,
    folder_name: String,
    list: &(impl Fn(&Path) -> Listing + Sync),
) -> Result<ModScanRecord, Stop> {
    let folder_path = content_path.join(&folder_name);
    let mut record = new_record(ModScanKind::WorkshopFallback, String::new());
    match fs::metadata(&folder_path) {
        Ok(metadata) => {
            record.directory_birthtime_ms = metadata.created().ok().and_then(whmm_core::js::node_mtime_ms);
            record.directory_needs_node_stat = time_needs_node_stat(record.directory_birthtime_ms);
        }
        Err(_) => record.directory_needs_node_stat = true,
    }
    let files = match list(&folder_path) {
        Listing::Entries(files) => files,
        Listing::Failed(_) => {
            record.source_key = Some(folder_name);
            return Ok(record);
        }
        Listing::Partial(..) => unreachable!("scan_with folds partial listings"),
    };
    let find = |suffix: &str| files.iter().find(|file| file.name.ends_with(suffix));
    if let Some(pack) = find(".pack") {
        record.kind = ModScanKind::Workshop;
        record.name = pack.name.clone();
        record.image_name = find(".png").or_else(|| find(".jpg")).map(|image| image.name.clone());
        add_pack_stat(&mut record, &folder_path.join(&pack.name));
    }
    record.source_key = Some(folder_name);
    Ok(record)
}

fn add_workshop_records(
    content_path: &Path,
    list: &(impl Fn(&Path) -> Listing + Sync),
    records: &mut Vec<ModScanRecord>,
) -> Result<(), Stop> {
    let folders: Vec<String> = entries(list, content_path, "Workshop content folder")?
        .into_iter()
        .filter(|entry| entry.kind == EntryKind::Dir)
        .map(|entry| entry.name)
        .collect();
    records.extend(ordered_parallel(&folders, |name| workshop_record(content_path, name.clone(), list))?);
    Ok(())
}

fn custom_record(
    folder: &ModScanCustomFolder,
    folder_index: u32,
    parent_name: Option<&str>,
    name: String,
    path: &Path,
) -> ModScanRecord {
    let mut record = new_record(ModScanKind::Custom, name);
    record.source_key = Some(folder.id.clone());
    record.folder_index = Some(folder_index);
    record.parent_name = parent_name.map(str::to_owned);
    add_pack_stat(&mut record, path);
    record
}

fn is_pack_file(entry: &Entry) -> bool {
    entry.kind == EntryKind::File && entry.name.ends_with(".pack")
}

fn add_custom_records(
    folder: &ModScanCustomFolder,
    folder_index: u32,
    list: &(impl Fn(&Path) -> Listing + Sync),
    records: &mut Vec<ModScanRecord>,
) -> Result<(), Stop> {
    let root = Path::new(&folder.path);
    if !root.exists() {
        return Ok(());
    }
    let root_entries = entries(list, root, "custom mod folder")?;
    let root_packs: Vec<&Entry> = root_entries.iter().filter(|entry| is_pack_file(entry)).collect();
    records.extend(ordered_parallel(&root_packs, |entry| {
        Ok(custom_record(folder, folder_index, None, entry.name.clone(), &root.join(&entry.name)))
    })?);
    let directories: Vec<&Entry> = root_entries
        .iter()
        .filter(|entry| entry.kind == EntryKind::Dir && entry.name != "whmm_backups")
        .collect();
    let children = ordered_parallel(&directories, |directory| {
        let parent = root.join(&directory.name);
        let children = match list(&parent) {
            Listing::Entries(children) => children,
            Listing::Failed(_) => return Ok(Vec::new()),
            Listing::Partial(..) => unreachable!("scan_with folds partial listings"),
        };
        Ok(children
            .iter()
            .filter(|child| is_pack_file(child))
            .map(|child| {
                custom_record(folder, folder_index, Some(&directory.name), child.name.clone(), &parent.join(&child.name))
            })
            .chain(deeper_records(folder, folder_index, &directory.name, &parent, &children, list))
            .collect::<Vec<_>>())
    })?;
    records.extend(children.into_iter().flatten());
    Ok(())
}

/// An Epic game's `<game>\mods` is also listed one level further down; `parent_name` is then `a/b`.
fn deeper_records(
    folder: &ModScanCustomFolder,
    folder_index: u32,
    directory_name: &str,
    directory: &Path,
    children: &[Entry],
    list: &(impl Fn(&Path) -> Listing + Sync),
) -> Vec<ModScanRecord> {
    if folder.id != crate::app::epic::MODS_SOURCE_ID {
        return Vec::new();
    }
    let mut records = Vec::new();
    for child in children.iter().filter(|child| child.kind == EntryKind::Dir && child.name != "whmm_backups") {
        let path = directory.join(&child.name);
        let Listing::Entries(files) = list(&path) else { continue };
        let parent_name = format!("{directory_name}/{}", child.name);
        records.extend(
            files
                .iter()
                .filter(|file| is_pack_file(file))
                .map(|file| custom_record(folder, folder_index, Some(&parent_name), file.name.clone(), &path.join(&file.name))),
        );
    }
    records
}

fn manifest_names(game_path: &Path, fallback: &[String], additions: &[String]) -> Vec<String> {
    match fs::read(game_path.join("data").join("manifest.txt")) {
        Ok(bytes) => {
            let contents = String::from_utf8_lossy(&bytes);
            let mut names: Vec<String> = contents.split('\n').filter_map(js_first_token).collect();
            names.extend(additions.iter().cloned());
            names
        }
        Err(_) => fallback.to_vec(),
    }
}

/// First token from one line using the ECMAScript `\s` character set used by `/([^\s]+)/` in TypeScript.
fn js_first_token(line: &str) -> Option<String> {
    use whmm_core::js::is_js_whitespace_char as is_space;
    let token: String = line.chars().skip_while(|ch| is_space(*ch)).take_while(|ch| !is_space(*ch)).collect();
    (!token.is_empty()).then_some(token)
}

fn scan_with(args: &ModScanArgs, listing: &(impl Fn(&Path) -> Listing + Sync)) -> Result<ModScanResult, Stop> {
    // An entry whose name cannot be represented is left out (and reported); the rest of its folder is listed normally.
    let skipped = std::sync::Mutex::new(Vec::<String>::new());
    let list = |path: &Path| match listing(path) {
        Listing::Partial(entries, names) => {
            let mut skipped = skipped.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
            skipped.extend(names.into_iter().map(|name| path.join(name).to_string_lossy().into_owned()));
            Listing::Entries(entries)
        }
        other => other,
    };
    let list = &list;
    let vanilla_pack_names = manifest_names(
        Path::new(&args.game_path),
        &args.fallback_vanilla_pack_names,
        &args.manifest_additions,
    );
    let vanilla_lookup: HashSet<&str> = vanilla_pack_names.iter().map(String::as_str).collect();
    let mut records = Vec::new();
    add_data_records(Path::new(&args.modding_path), &vanilla_lookup, true, list, &mut records)?;
    add_data_records(Path::new(&args.data_path), &vanilla_lookup, false, list, &mut records)?;
    // An Epic game has no Workshop folder.
    if !args.content_path.is_empty() {
        add_workshop_records(Path::new(&args.content_path), list, &mut records)?;
    }
    for (folder_index, folder) in args.custom_folders.iter().enumerate() {
        add_custom_records(folder, folder_index as u32, list, &mut records)?;
    }
    let mut skipped_names = skipped.into_inner().unwrap_or_else(|poisoned| poisoned.into_inner());
    skipped_names.sort();
    Ok(ModScanResult { skipped_names, vanilla_pack_names, records })
}

pub(crate) fn scan_mods(args: &ModScanArgs) -> Result<ModScanResult, CommandError> {
    match scan_with(args, &read_entries) {
        Ok(result) => Ok(result),
        Err(Stop::Error(message)) => Err(CommandError::internal(message)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{Duration, UNIX_EPOCH};

    /// Creates a new, empty folder with a name no earlier call or process used; never removes an existing one.
    fn temp_dir(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::time::SystemTime;
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        loop {
            let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
            let name = format!(
                "whmm-mod-scan-{}-{}-{nanos}-{label}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            );
            let path = std::env::temp_dir().join(name);
            match fs::create_dir(&path) {
                Ok(()) => return path,
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("cannot create {path:?}: {error}"),
            }
        }
    }

    fn write(path: &Path, contents: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn args(root: &Path) -> ModScanArgs {
        let game = root.join("game");
        let data = game.join("data");
        let content = root.join("content");
        let custom = root.join("custom");
        fs::create_dir_all(data.join("modding")).unwrap();
        fs::create_dir_all(&content).unwrap();
        fs::create_dir_all(&custom).unwrap();
        ModScanArgs {
            game_path: game.to_string_lossy().into_owned(),
            data_path: data.to_string_lossy().into_owned(),
            modding_path: data.join("modding").to_string_lossy().into_owned(),
            content_path: content.to_string_lossy().into_owned(),
            custom_folders: vec![ModScanCustomFolder { id: "local".into(), path: custom.to_string_lossy().into_owned() }],
            fallback_vanilla_pack_names: vec!["fallback.pack".into()],
            manifest_additions: vec![],
        }
    }

    fn names(records: &[ModScanRecord]) -> Vec<&str> {
        records.iter().map(|record| record.name.as_str()).collect()
    }

    fn scan(args: &ModScanArgs) -> ModScanResult {
        scan_mods(args).unwrap()
    }

    /// A listing that returns `names` as files, then fails.
    fn listing_failing_after(names: &[&str]) -> Listing {
        let items: Vec<RawEntry> = names
            .iter()
            .map(|name| Ok((OsString::from(*name), EntryKind::File)))
            .chain([Err(io::Error::other("synthetic listing failure"))])
            .collect();
        collect_entries(Ok(items.into_iter()))
    }

    fn failing_listing() -> Listing {
        collect_entries(Err::<std::vec::IntoIter<RawEntry>, _>(io::Error::other("synthetic listing failure")))
    }

    #[cfg(windows)]
    #[test]
    fn windows_attributes_classify_like_libuv() {
        assert_eq!(kind_from_attributes(0x20), EntryKind::File);
        assert_eq!(kind_from_attributes(0x80), EntryKind::File);
        assert_eq!(kind_from_attributes(0x10), EntryKind::Dir);
        assert_eq!(kind_from_attributes(0x410), EntryKind::Link);
        assert_eq!(kind_from_attributes(0x420), EntryKind::Link);
        assert_eq!(kind_from_attributes(0x400), EntryKind::Link);
        assert_eq!(kind_from_attributes(0x1420), EntryKind::Link);
    }

    #[test]
    fn node_stat_is_needed_unless_a_regular_file_has_a_plain_time() {
        let plain = Some(1_700_000_000_123.456);
        assert!(!pack_needs_node_stat(EntryKind::File, plain));
        assert!(!pack_needs_node_stat(EntryKind::File, Some(0.0)));
        assert!(!pack_needs_node_stat(EntryKind::File, Some(NODE_TIME_LIMIT_MS - 1.0)));
        assert!(pack_needs_node_stat(EntryKind::File, Some(NODE_TIME_LIMIT_MS)));
        assert!(pack_needs_node_stat(EntryKind::File, None));
        for kind in [EntryKind::Dir, EntryKind::Link, EntryKind::Other] {
            assert!(pack_needs_node_stat(kind, plain));
        }
        assert!(time_needs_node_stat(None));
        assert!(time_needs_node_stat(Some(-1.0)));
        assert!(!time_needs_node_stat(plain));
    }

    #[test]
    fn real_file_times_set_needs_node_stat() {
        let root = temp_dir("times");
        let args = args(&root);
        let data = Path::new(&args.data_path);
        let files = [
            ("a-plain.pack", UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_789)),
            ("b-limit.pack", UNIX_EPOCH + Duration::from_secs(1 << 31)),
            ("c-last.pack", UNIX_EPOCH + Duration::from_secs((1 << 31) - 1)),
            ("d-before1970.pack", UNIX_EPOCH - Duration::new(1, 500_000_000)),
        ];
        for (name, time) in files {
            write(&data.join(name), "x");
            fs::File::options().write(true).open(data.join(name)).unwrap().set_modified(time).unwrap();
        }
        let result = scan(&args);
        let record = |name: &str| result.records.iter().find(|r| r.name == name).unwrap();
        assert!(!record("a-plain.pack").needs_node_stat);
        assert_eq!(record("a-plain.pack").modified_ms, Some(1_700_000_000_123.456_8));
        assert!(record("b-limit.pack").needs_node_stat);
        assert!(!record("c-last.pack").needs_node_stat);
        assert!(record("d-before1970.pack").needs_node_stat);
        assert_eq!(record("d-before1970.pack").modified_ms, None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_workshop_folder_named_like_a_pack_is_picked_and_needs_node_stat() {
        let root = temp_dir("workshop-folder-pack");
        let args = args(&root);
        let content = Path::new(&args.content_path);
        fs::create_dir_all(content.join("1").join("x.pack")).unwrap();
        write(&content.join("2").join("y.pack"), "pack");
        let result = scan(&args);
        assert_eq!(result.records.len(), 2);
        let by_key = |key: &str| result.records.iter().find(|r| r.source_key.as_deref() == Some(key)).unwrap();
        assert_eq!(by_key("1").kind, ModScanKind::Workshop);
        assert_eq!(by_key("1").name, "x.pack");
        assert!(by_key("1").needs_node_stat);
        assert_eq!(by_key("2").name, "y.pack");
        assert!(!by_key("2").needs_node_stat);
        assert!(!by_key("2").directory_needs_node_stat);
        assert!(by_key("2").directory_birthtime_ms.is_some());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn workshop_folder_without_a_pack_or_listing_goes_to_the_normal_path() {
        let root = temp_dir("workshop-fallback");
        let args = args(&root);
        let content = Path::new(&args.content_path);
        write(&content.join("empty").join("readme.txt"), "x");
        write(&content.join("broken-start").join("a.pack"), "x");
        write(&content.join("broken-mid").join("a.pack"), "x");
        write(&content.join("fine").join("b.pack"), "x");
        let broken_start = content.join("broken-start");
        let broken_mid = content.join("broken-mid");
        let list = |path: &Path| {
            if path == broken_start {
                failing_listing()
            } else if path == broken_mid {
                listing_failing_after(&["a.pack", "a.png"])
            } else {
                read_entries(path)
            }
        };
        let result = scan_with(&args, &list).unwrap();
        let kinds: Vec<_> = result.records.iter().map(|r| (r.source_key.clone().unwrap(), r.kind)).collect();
        let expected: Vec<_> = fs::read_dir(content)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .map(|name| {
                let kind = if name == "fine" { ModScanKind::Workshop } else { ModScanKind::WorkshopFallback };
                (name, kind)
            })
            .collect();
        assert_eq!(kinds, expected);
        let fine = result.records.iter().find(|r| r.name == "b.pack").unwrap();
        assert_eq!(fine.kind, ModScanKind::Workshop);
        for record in result.records.iter().filter(|r| r.kind == ModScanKind::WorkshopFallback) {
            assert_eq!(record.name, "");
            assert_eq!(record.image_name, None);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_custom_child_listing_adds_no_records_from_it() {
        let root = temp_dir("custom-child-failure");
        let args = args(&root);
        let custom = Path::new(&args.custom_folders[0].path);
        write(&custom.join("root.pack"), "x");
        write(&custom.join("broken-start").join("a.pack"), "x");
        write(&custom.join("broken-mid").join("b.pack"), "x");
        write(&custom.join("fine").join("c.pack"), "x");
        let broken_start = custom.join("broken-start");
        let broken_mid = custom.join("broken-mid");
        let list = |path: &Path| {
            if path == broken_start {
                failing_listing()
            } else if path == broken_mid {
                listing_failing_after(&["b.pack"])
            } else {
                read_entries(path)
            }
        };
        let result = scan_with(&args, &list).unwrap();
        assert_eq!(names(&result.records), ["root.pack", "c.pack"]);
        assert_eq!(result.records[1].parent_name.as_deref(), Some("fine"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_root_listings_fail_the_command_like_node() {
        let root = temp_dir("root-failures");
        let args = args(&root);
        for failing in [&args.modding_path, &args.data_path, &args.content_path, &args.custom_folders[0].path] {
            let failing = PathBuf::from(failing);
            for mid in [false, true] {
                let list = |path: &Path| {
                    if path != failing {
                        read_entries(path)
                    } else if mid {
                        listing_failing_after(&["a.pack"])
                    } else {
                        failing_listing()
                    }
                };
                assert!(matches!(scan_with(&args, &list), Err(Stop::Error(_))), "{failing:?} mid={mid}");
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_unrepresentable_name_is_skipped_and_reported_and_the_rest_is_scanned() {
        let root = temp_dir("unrepresentable-injected");
        let args = args(&root);
        write(&Path::new(&args.data_path).join("a.pack"), "x");
        let list = |path: &Path| {
            if path == Path::new(&args.content_path) {
                Listing::Partial(Vec::new(), vec!["bad".to_owned()])
            } else {
                read_entries(path)
            }
        };
        let partial = scan_with(&args, &list).unwrap();
        assert_eq!(partial.skipped_names, [Path::new(&args.content_path).join("bad").to_string_lossy().into_owned()]);
        // The data pack is still listed.
        assert_eq!(names(&partial.records), ["a.pack"]);
        let result = scan(&args);
        assert!(result.skipped_names.is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn an_unpaired_surrogate_name_is_skipped_and_the_other_entries_are_listed() {
        use std::os::windows::ffi::OsStringExt;
        for place in ["data", "workshop-root", "workshop-child", "custom-root", "custom-child"] {
            let root = temp_dir(&format!("surrogate-{place}"));
            let args = args(&root);
            let custom = Path::new(&args.custom_folders[0].path);
            let bad: OsString = OsString::from_wide(&[0x61, 0xD800, 0x2E, 0x70, 0x61, 0x63, 0x6B]);
            write(&Path::new(&args.data_path).join("ok.pack"), "x");
            let parent = match place {
                "data" => PathBuf::from(&args.data_path),
                "workshop-root" => PathBuf::from(&args.content_path),
                "workshop-child" => Path::new(&args.content_path).join("1"),
                "custom-root" => custom.to_path_buf(),
                _ => custom.join("child"),
            };
            fs::create_dir_all(&parent).unwrap();
            if place == "workshop-root" {
                fs::create_dir(parent.join(&bad)).unwrap();
            } else {
                fs::write(parent.join(&bad), "x").unwrap();
            }
            let result = scan(&args);
            assert_eq!(result.skipped_names.len(), 1, "{place}");
            assert!(result.skipped_names[0].starts_with(parent.to_string_lossy().as_ref()), "{place}");
            assert!(result.records.iter().any(|record| record.name == "ok.pack"), "{place}");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn preserves_the_file_systems_order_filtering_and_source_groups() {
        let root = temp_dir("order");
        let mut args = args(&root);
        let data = PathBuf::from(&args.data_path);
        let modding = PathBuf::from(&args.modding_path);
        let content = PathBuf::from(&args.content_path);
        let custom = PathBuf::from(&args.custom_folders[0].path);
        write(&PathBuf::from(&args.game_path).join("data/manifest.txt"), "base.pack extra.pack ignored-token\nsecond.pack more\n");
        for name in ["z-mod.pack", "\u{00C4}-mod.pack", "m-mod.pack", "B-mod.pack"] {
            write(&modding.join(name), "m");
        }
        for name in ["Z-data.pack", "a-data.pack", "BASE.PACK", "base.pack", "upper.PACK", "m-data.pack"] {
            write(&data.join(name), "d");
        }
        for folder in ["44", "9", "100"] {
            write(&content.join(folder).join("b.pack"), "w");
            write(&content.join(folder).join("A.pack"), "w");
        }
        write(&content.join("invalid/readme.txt"), "x");
        for name in ["root-z.pack", "root-a.pack", "root-M.pack"] {
            write(&custom.join(name), "c");
        }
        for folder in ["child-b", "child-a", "child-c"] {
            write(&custom.join(folder).join("n2.pack"), "c");
            write(&custom.join(folder).join("n1.pack"), "c");
        }
        write(&custom.join("whmm_backups/old.pack"), "c");
        args.fallback_vanilla_pack_names = vec!["not-used.pack".into()];

        let listed = |dir: &Path| -> Vec<(String, bool)> {
            fs::read_dir(dir)
                .unwrap()
                .map(|e| {
                    let e = e.unwrap();
                    (e.file_name().into_string().unwrap(), e.file_type().unwrap().is_dir())
                })
                .collect()
        };
        let mut expected: Vec<(String, Option<String>)> = Vec::new();
        for (name, _) in listed(&modding).into_iter().filter(|(n, d)| n.ends_with(".pack") && !d) {
            expected.push((name, None));
        }
        for (name, _) in listed(&data).into_iter().filter(|(n, d)| n.ends_with(".pack") && !d && n != "base.pack") {
            expected.push((name, None));
        }
        for (name, _) in listed(&content).into_iter().filter(|(_, d)| *d) {
            let pack = listed(&content.join(&name)).into_iter().find(|(n, _)| n.ends_with(".pack"));
            expected.push((pack.map(|(n, _)| n).unwrap_or_default(), Some(name)));
        }
        for (name, _) in listed(&custom).into_iter().filter(|(n, d)| n.ends_with(".pack") && !d) {
            expected.push((name, None));
        }
        for (dir, _) in listed(&custom).into_iter().filter(|(n, d)| *d && n != "whmm_backups") {
            for (name, _) in listed(&custom.join(&dir)).into_iter().filter(|(n, d)| n.ends_with(".pack") && !d) {
                expected.push((name, Some(dir.clone())));
            }
        }

        let result = scan(&args);
        assert_eq!(result.vanilla_pack_names, ["base.pack", "second.pack"]);
        let actual: Vec<(String, Option<String>)> = result
            .records
            .iter()
            .map(|record| {
                let key = match record.kind {
                    ModScanKind::Custom => record.parent_name.clone(),
                    ModScanKind::Data => None,
                    _ => record.source_key.clone(),
                };
                (record.name.clone(), key)
            })
            .collect();
        assert_eq!(actual, expected);
        assert!(result.records.iter().all(|record| record.name != "old.pack" && record.name != "base.pack"));
        let kinds: Vec<_> = result.records.iter().map(|r| r.kind).collect();
        let mut sorted = kinds.clone();
        sorted.sort_by_key(|kind| match kind {
            ModScanKind::Data => 0,
            ModScanKind::Workshop => 1,
            ModScanKind::WorkshopFallback => 1,
            ModScanKind::Custom => 2,
        });
        assert_eq!(kinds, sorted);
        assert_eq!(result.records.iter().filter(|r| r.is_modding).count(), 4);
        assert!(result.records[..4].iter().all(|r| r.is_modding));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_manifest_uses_fallback_without_success_only_additions() {
        let root = temp_dir("fallback");
        let mut args = args(&root);
        args.manifest_additions = vec!["extra.pack".into()];
        assert_eq!(scan(&args).vanilla_pack_names, ["fallback.pack"]);
        write(&Path::new(&args.game_path).join("data/manifest.txt"), "one.pack\n");
        assert_eq!(scan(&args).vanilla_pack_names, ["one.pack", "extra.pack"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn manifest_tokens_use_javascript_whitespace() {
        let token = |line: &str| js_first_token(line);
        assert_eq!(token("\u{FEFF}base.pack rest"), Some("base.pack".into()));
        assert_eq!(token("\u{00A0}\u{3000}a.pack\u{2028}b.pack"), Some("a.pack".into()));
        assert_eq!(token("\u{1F600}.pack x"), Some("\u{1F600}.pack".into()));
        assert_eq!(token("a\u{1F600} b"), Some("a\u{1F600}".into()));
        assert_eq!(token("\u{0085}x.pack y"), Some("\u{0085}x.pack".into()));
        assert_eq!(token("\u{180E}x.pack"), Some("\u{180E}x.pack".into()));
        assert_eq!(token("  \t\r"), None);
        assert_eq!(token(""), None);
        let root = temp_dir("manifest-bytes");
        let args = args(&root);
        fs::write(
            Path::new(&args.game_path).join("data/manifest.txt"),
            b"\xEF\xBB\xBFfirst.pack\r\n\xC2\xA0 second.pack tail\n\xFF third.pack\n",
        )
        .unwrap();
        assert_eq!(scan(&args).vanilla_pack_names, ["first.pack", "second.pack", "\u{FFFD}"]);
        fs::remove_dir_all(root).unwrap();
    }

    fn test_pool() -> rayon::ThreadPool {
        rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap()
    }

    const SLOW: std::time::Duration = std::time::Duration::from_millis(120);

    #[test]
    fn parallel_results_keep_item_order_when_early_items_finish_last() {
        use std::sync::Mutex;
        let items: Vec<u64> = (0..16).collect();
        let completed = Mutex::new(Vec::new());
        let results = test_pool()
            .install(|| {
                ordered_parallel(&items, |item| {
                    std::thread::sleep(std::time::Duration::from_millis((16 - item) * 6));
                    completed.lock().unwrap().push(*item);
                    Ok(*item)
                })
            })
            .unwrap();
        assert_eq!(results, items);
        // The early items really did finish after later ones, so the order above comes from the collection.
        assert_ne!(*completed.lock().unwrap(), items);
        assert_ne!(completed.lock().unwrap().first(), Some(&0));
    }

    fn failing_at(first: (u64, bool), second: (u64, bool)) -> Result<Vec<u64>, Stop> {
        let items: Vec<u64> = (0..16).collect();
        test_pool().install(|| {
            ordered_parallel(&items, |item| {
                // The earlier failure is the slow one, so the later one is observed first.
                let fail = |is_error: bool| -> Result<u64, Stop> {
                    if is_error { Err(Stop::Error(format!("error at {item}"))) } else { Ok(*item) }
                };
                if *item == first.0 {
                    std::thread::sleep(SLOW);
                    return fail(first.1);
                }
                if *item == second.0 {
                    return fail(second.1);
                }
                Ok(*item)
            })
        })
    }

    #[test]
    fn the_first_failure_in_item_order_wins_even_when_it_finishes_last() {
        assert!(matches!(failing_at((2, true), (9, false)), Err(Stop::Error(message)) if message == "error at 2"));
        assert!(matches!(failing_at((2, false), (9, true)), Err(Stop::Error(message)) if message == "error at 9"));
        // Two errors: the earlier item's message.
        assert!(matches!(failing_at((2, true), (9, true)), Err(Stop::Error(message)) if message == "error at 2"));
        // The same failures in the other speed order give the same answers.
        assert!(matches!(failing_at((9, true), (2, false)), Err(Stop::Error(message)) if message == "error at 9"));
        assert!(matches!(failing_at((9, false), (2, true)), Err(Stop::Error(message)) if message == "error at 2"));
    }

    /// Folder `w<index>` lists after a delay that makes the early folders the last to finish.
    fn delayed_listing(folder_count: u64) -> impl Fn(&Path) -> Listing + Sync {
        move |path: &Path| {
            let index = path
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| name.strip_prefix('w'))
                .and_then(|digits| digits.parse::<u64>().ok());
            if let Some(index) = index {
                std::thread::sleep(std::time::Duration::from_millis(folder_count.saturating_sub(index) * 6));
            }
            read_entries(path)
        }
    }

    #[test]
    fn workshop_records_stay_in_listing_order_when_early_folders_finish_last() {
        let root = temp_dir("parallel-order");
        let args = args(&root);
        let content = Path::new(&args.content_path);
        let count = 16u64;
        for index in 0..count {
            let folder = content.join(format!("w{index:02}"));
            write(&folder.join(format!("m{index:02}.pack")), "x");
            write(&folder.join(format!("m{index:02}.png")), "x");
        }
        // A folder without a pack, in the middle: a fallback record in its place.
        write(&content.join("w99").join("readme.txt"), "x");
        write(&Path::new(&args.custom_folders[0].path).join("root.pack"), "x");
        for child in ["c0", "c1", "c2"] {
            write(&Path::new(&args.custom_folders[0].path).join(child).join(format!("{child}.pack")), "x");
        }
        let expected: Vec<String> = fs::read_dir(content)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        let list = delayed_listing(count);
        let result = test_pool().install(|| scan_with(&args, &list)).unwrap();
        let workshop: Vec<&ModScanRecord> = result.records.iter().filter(|r| r.folder_index.is_none()).collect();
        let keys: Vec<&str> = workshop.iter().map(|r| r.source_key.as_deref().unwrap()).collect();
        assert_eq!(keys, expected.iter().map(String::as_str).collect::<Vec<_>>());
        for record in &workshop {
            if record.source_key.as_deref() == Some("w99") {
                assert_eq!((record.kind, record.name.as_str()), (ModScanKind::WorkshopFallback, ""));
            } else {
                assert_eq!(record.kind, ModScanKind::Workshop);
                assert_eq!(record.name, format!("m{}.pack", &record.source_key.as_deref().unwrap()[1..]));
                assert_eq!(record.image_name.as_deref(), Some(format!("m{}.png", &record.source_key.as_deref().unwrap()[1..]).as_str()));
            }
        }
        let custom: Vec<_> = result.records.iter().filter(|r| r.folder_index.is_some()).map(|r| (r.name.as_str(), r.parent_name.as_deref())).collect();
        assert_eq!(custom.len(), 4);
        assert_eq!(custom[0], ("root.pack", None));
        let mut children = custom[1..].to_vec();
        let child_order: Vec<_> = children.iter().map(|c| c.1.unwrap().to_owned()).collect();
        children.sort();
        let listed: Vec<String> = fs::read_dir(&args.custom_folders[0].path)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with('c') && name != "custom")
            .collect();
        assert_eq!(child_order, listed);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_slow_early_unrepresentable_folder_is_skipped_and_the_first_error_still_wins() {
        let root = temp_dir("parallel-failure-order");
        let args = args(&root);
        let content = Path::new(&args.content_path);
        for index in 0..12u64 {
            write(&content.join(format!("w{index:02}")).join("a.pack"), "x");
        }
        let first_listed = fs::read_dir(content).unwrap().next().unwrap().unwrap().file_name();
        let slow = content.join(&first_listed);
        let list = |path: &Path| {
            if path == slow {
                std::thread::sleep(SLOW);
                match read_entries(path) {
                    Listing::Entries(entries) => Listing::Partial(entries, vec!["bad".to_owned()]),
                    other => other,
                }
            } else {
                read_entries(path)
            }
        };
        let slow_result = test_pool().install(|| scan_with(&args, &list)).unwrap();
        assert_eq!(slow_result.skipped_names.len(), 1);
        // The slow folder's own pack is still listed, with the other eleven.
        assert_eq!(slow_result.records.iter().filter(|record| record.kind == ModScanKind::Workshop).count(), 12);
        // An error in an earlier group (the data folder) is the one reported; a later group's error is reported when
        // nothing earlier failed.
        let data = PathBuf::from(&args.data_path);
        let custom = PathBuf::from(&args.custom_folders[0].path);
        let earlier_error = |path: &Path| if path == data { failing_listing() } else { list(path) };
        assert!(matches!(test_pool().install(|| scan_with(&args, &earlier_error)), Err(Stop::Error(_))));
        let later_error = |path: &Path| if path == custom { failing_listing() } else { list(path) };
        assert!(matches!(test_pool().install(|| scan_with(&args, &later_error)), Err(Stop::Error(_))));
        fs::remove_dir_all(root).unwrap();
    }
}
